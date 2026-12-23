//! One bridge per user: the first one listens on a named pipe, and later ones hand it their link.

use std::{io, os::windows::io::AsRawHandle, ptr, time::Duration};

use hexadian_telemetry_protocol::{Link, limits};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::windows::named_pipe::{ClientOptions, NamedPipeServer, ServerOptions},
    sync::mpsc,
    time::{Instant, timeout},
};
use windows_sys::Win32::{
    Foundation::{ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, ERROR_PIPE_BUSY, LocalFree},
    Security::{
        Authorization::{
            ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo, SDDL_REVISION_1,
            SE_KERNEL_OBJECT,
        },
        OWNER_SECURITY_INFORMATION, SECURITY_ATTRIBUTES,
    },
    Storage::FileSystem::SECURITY_IDENTIFICATION,
};

use super::{user, wide};
use crate::{Arrival, log};

/// Time for one link to pass.
const PATIENCE: Duration = Duration::from_secs(2);
/// Time for a bridge that is stopping to be gone.
const CLAIM: Duration = Duration::from_secs(10);

/// What this process is.
pub enum Instance {
    /// The bridge of this user.
    First(PipeServer),
    /// Another one is running and has the link.
    Delivered,
}

/// Becomes the bridge of this user, or hands the link to the one that already is.
pub async fn claim(name: &str, link: &Link) -> io::Result<Instance> {
    let name = format!(r"\\.\pipe\{name}-{}", user::my_sid()?);
    let deadline = Instant::now() + CLAIM;
    while Instant::now() < deadline {
        match create(&name, true) {
            Ok(pipe) => return Ok(Instance::First(PipeServer { name, pipe })),
            Err(error) if is(&error, ERROR_ACCESS_DENIED) => {}
            Err(error) => return Err(error),
        }
        let delivery = timeout(PATIENCE, deliver(&name, link, user::my_sid()?));
        match delivery.await.unwrap_or_else(|late| Err(late.into())) {
            Ok(()) => return Ok(Instance::Delivered),
            // It is starting, busy with another link or stopping: try both again. A link that arrives
            // twice pairs once.
            Err(error)
                if is(&error, ERROR_PIPE_BUSY)
                    || is(&error, ERROR_FILE_NOT_FOUND)
                    || matches!(
                        error.kind(),
                        io::ErrorKind::BrokenPipe | io::ErrorKind::TimedOut
                    ) =>
            {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            Err(error) => return Err(error),
        }
    }
    Err(io::ErrorKind::TimedOut.into())
}

/// The end of the pipe of the running bridge.
pub struct PipeServer {
    name: String,
    pipe: NamedPipeServer,
}

impl PipeServer {
    /// Passes every valid link on. While the bridge stops nobody takes them, and the pipe stays until
    /// the end of the program: when its name is free, the files are free too.
    pub async fn run(mut self, links: mpsc::Sender<Arrival>) {
        loop {
            if self.pipe.connect().await.is_err() {
                log!("pipe_failed");
                return;
            }
            // The next end exists before this one is used, so the name never becomes free.
            let next = match create(&self.name, false) {
                Ok(next) => next,
                Err(error) => {
                    log!("pipe_failed", "{}", error.kind());
                    return;
                }
            };
            let connected = std::mem::replace(&mut self.pipe, next);
            if let Ok(Some(())) = timeout(PATIENCE, pass_on(connected, &links)).await {
                continue;
            }
            log!("link_refused");
        }
    }
}

/// Reads one line with a link and answers one byte once the bridge has taken it.
async fn pass_on(mut pipe: NamedPipeServer, links: &mpsc::Sender<Arrival>) -> Option<()> {
    let mut text = Vec::new();
    while text.last() != Some(&b'\n') {
        if text.len() > limits::LINK_BYTES || pipe.read_buf(&mut text).await.ok()? == 0 {
            return None;
        }
    }
    text.pop();
    let link = Link::parse(str::from_utf8(&text).ok()?).ok()?;
    let (arrival, taken) = Arrival::new(link);
    links.send(arrival).await.ok()?;
    taken.await.ok()?;
    pipe.write_all(&[1]).await.ok()?;
    // The other end closes when it has read the answer; closing before could lose it.
    let _ = pipe.read_u8().await;
    Some(())
}

/// Hands the link to the pipe of this user, and fails with `BrokenPipe` if it was not taken.
async fn deliver(name: &str, link: &Link, me: &str) -> io::Result<()> {
    let mut pipe = ClientOptions::new()
        .security_qos_flags(SECURITY_IDENTIFICATION)
        .open(name)?;
    if owner(&pipe)? != me {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "the pipe belongs to another user",
        ));
    }
    let passed = async {
        pipe.write_all(format!("{}\n", link.to_text()).as_bytes())
            .await?;
        pipe.read_u8().await
    };
    match passed.await {
        Ok(_) => Ok(()),
        Err(_) => Err(io::ErrorKind::BrokenPipe.into()),
    }
}

/// Only this user can open the pipe, and it says so as its owner.
fn create(name: &str, first: bool) -> io::Result<NamedPipeServer> {
    let sid = user::my_sid()?;
    let text = wide(&format!("O:{sid}D:P(A;;GA;;;{sid})"));
    let mut descriptor = ptr::null_mut();
    // SAFETY: the text ends in 0 and `descriptor` is a valid place for the pointer.
    let converted = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            text.as_ptr(),
            SDDL_REVISION_1,
            &raw mut descriptor,
            ptr::null_mut(),
        )
    };
    if converted == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor,
        bInheritHandle: 0,
    };
    // SAFETY: the attributes and the descriptor live through the call; the descriptor is freed once.
    unsafe {
        let pipe = ServerOptions::new()
            .first_pipe_instance(first)
            .reject_remote_clients(true)
            .create_with_security_attributes_raw(name, (&raw mut attributes).cast());
        LocalFree(descriptor);
        pipe
    }
}

fn owner(pipe: &impl AsRawHandle) -> io::Result<String> {
    let (mut owner, mut descriptor) = (ptr::null_mut(), ptr::null_mut());
    // SAFETY: the handle is open; the owner points inside the descriptor, which is freed once, after
    // its last use.
    unsafe {
        let result = GetSecurityInfo(
            pipe.as_raw_handle(),
            SE_KERNEL_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &raw mut owner,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            &raw mut descriptor,
        );
        if result != 0 {
            return Err(io::Error::from_raw_os_error(result.cast_signed()));
        }
        let sid = user::sid_text(owner);
        LocalFree(descriptor);
        sid
    }
}

fn is(error: &io::Error, code: u32) -> bool {
    error.raw_os_error() == Some(code.cast_signed())
}

#[cfg(test)]
mod tests {
    use hexadian_telemetry_protocol::{Bytes, Origin};

    use super::*;

    fn name(test: &str) -> String {
        format!(
            "hexadian-telemetry-bridge-test-{}-{test}",
            std::process::id()
        )
    }

    fn pair() -> Link {
        Link::Pair {
            origin: Origin::Blueprints,
            secret: Bytes([7; 32]),
        }
    }

    /// What the bridge does with an arrival.
    fn take(arrival: Option<Arrival>) -> Link {
        let Arrival { link, taken } = arrival.expect("a link");
        taken.send(()).expect("somebody waits");
        link
    }

    #[tokio::test]
    async fn the_second_instance_hands_its_link_to_the_first() {
        let name = name("two");
        let Instance::First(server) = claim(&name, &Link::Start).await.unwrap() else {
            panic!("there was another one");
        };
        let (links, mut received) = mpsc::channel(4);
        let running = tokio::spawn(server.run(links));
        for link in [pair(), Link::Start, pair()] {
            let taking = async { take(received.recv().await) };
            let (claimed, taken) = tokio::join!(claim(&name, &link), taking);
            assert_eq!(taken, link);
            assert!(matches!(claimed.unwrap(), Instance::Delivered));
        }
        running.abort();
        let _ = running.await;
        assert!(matches!(
            claim(&name, &pair()).await.unwrap(),
            Instance::First(_)
        ));
    }

    #[tokio::test]
    async fn a_bridge_that_is_slow_to_start_still_gets_the_link() {
        let name = name("slow");
        let Instance::First(server) = claim(&name, &Link::Start).await.unwrap() else {
            panic!("there was another one");
        };
        let second = tokio::spawn({
            let name = name.clone();
            async move { claim(&name, &pair()).await }
        });
        tokio::time::sleep(PATIENCE + Duration::from_millis(500)).await;
        let (links, mut received) = mpsc::channel(4);
        let running = tokio::spawn(server.run(links));
        let taking = tokio::spawn(async move {
            while let Some(arrival) = received.recv().await {
                assert_eq!(take(Some(arrival)), pair());
            }
        });
        assert!(matches!(
            second.await.unwrap().unwrap(),
            Instance::Delivered
        ));
        running.abort();
        let _ = running.await;
        taking.await.unwrap();
    }

    #[tokio::test]
    async fn text_that_is_not_a_link_is_dropped() {
        let name = name("bad");
        let Instance::First(server) = claim(&name, &Link::Start).await.unwrap() else {
            panic!("there was another one");
        };
        let path = server.name.clone();
        assert_eq!(owner(&server.pipe).unwrap(), user::my_sid().unwrap());
        let (links, mut received) = mpsc::channel(4);
        let running = tokio::spawn(server.run(links));
        for text in [
            vec![0xff, b'\n'],
            vec![b'a'; 4000],
            b"hexadian-telemetry://x?v=1\n".to_vec(),
        ] {
            let mut pipe = loop {
                match ClientOptions::new().open(&path) {
                    Ok(pipe) => break pipe,
                    Err(_) => tokio::time::sleep(Duration::from_millis(10)).await,
                }
            };
            let _ = pipe.write_all(&text).await;
        }
        let link = pair();
        let taking = async { take(received.recv().await) };
        let (claimed, taken) = tokio::join!(claim(&name, &link), taking);
        assert_eq!(taken, link);
        assert!(matches!(claimed.unwrap(), Instance::Delivered));
        running.abort();
    }

    #[tokio::test]
    async fn a_link_that_a_stopping_bridge_does_not_take_starts_the_next_one() {
        let name = name("stopping");
        let Instance::First(server) = claim(&name, &Link::Start).await.unwrap() else {
            panic!("there was another one");
        };
        let (links, received) = mpsc::channel(4);
        drop(received);
        let running = tokio::spawn(server.run(links));
        let next = tokio::spawn({
            let (name, link) = (name.clone(), pair());
            async move { claim(&name, &link).await }
        });
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(!next.is_finished(), "it waits until the first is gone");
        running.abort();
        assert!(matches!(next.await.unwrap().unwrap(), Instance::First(_)));
    }

    #[tokio::test]
    async fn the_pipe_of_another_user_gets_nothing() {
        let name = format!(r"\\.\pipe\{}", name("foreign"));
        let mut pipe = create(&name, true).unwrap();
        let error = deliver(&name, &pair(), "S-1-5-18").await.unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        let mut text = Vec::new();
        let _ = pipe.connect().await;
        let _ = pipe.read_to_end(&mut text).await;
        assert!(text.is_empty());
    }
}
