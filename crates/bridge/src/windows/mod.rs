//! Everything the bridge asks of Windows. The only module with `unsafe` code.

mod folder;
mod pipe;
mod tcp;
mod user;
mod vault;
mod version;
mod window;

use std::net::SocketAddrV4;

pub use folder::local_data;
pub use pipe::{Instance, PipeServer, claim};
pub use tcp::{bind_exclusive, tcp_ends};
pub use vault::CredentialManager;
pub use window::{show_failure, show_welcome};

use crate::{Host, Listener};

/// The real operating system.
#[derive(Clone, Copy, Debug, Default)]
pub struct Windows;

impl Host for Windows {
    fn listener(&self, port: u16) -> Listener {
        tcp::listener(port).map_or(Listener::Nobody, whose)
    }

    fn is_same_user(&self, theirs: SocketAddrV4, ours: SocketAddrV4) -> bool {
        tcp::connected(theirs, ours).is_some_and(user::is_mine)
    }
}

fn whose(process: u32) -> Listener {
    if user::is_mine(process) {
        Listener::Program(version::of_process(process))
    } else {
        Listener::OtherUser
    }
}

/// Text for a Windows call.
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// A handle closed when dropped.
struct Handle(windows_sys::Win32::Foundation::HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: the handle was opened by the call that built this value and is closed only here.
        unsafe { windows_sys::Win32::Foundation::CloseHandle(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use std::net::{Ipv4Addr, TcpListener, TcpStream};

    use super::*;

    fn v4(address: std::io::Result<std::net::SocketAddr>) -> SocketAddrV4 {
        match address.unwrap() {
            std::net::SocketAddr::V4(address) => address,
            std::net::SocketAddr::V6(_) => panic!("not IPv4"),
        }
    }

    #[test]
    fn both_ends_of_a_connection_of_this_process_are_mine() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let ours = v4(listener.local_addr());
        let client = TcpStream::connect(ours).unwrap();
        let (_server, theirs) = listener.accept().unwrap();
        assert_eq!(theirs, client.local_addr().unwrap());
        assert!(Windows.is_same_user(v4(client.local_addr()), ours));
        assert!(Windows.is_same_user(ours, v4(client.local_addr())));
        let stranger = SocketAddrV4::new(Ipv4Addr::LOCALHOST, 1);
        assert!(!Windows.is_same_user(stranger, ours));
    }

    #[test]
    fn the_listener_of_a_port_is_found() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = v4(listener.local_addr()).port();
        assert!(matches!(Windows.listener(port), Listener::Program(_)));
        drop(listener);
        assert_eq!(Windows.listener(port), Listener::Nobody);
    }

    #[test]
    fn programs_of_the_system_are_not_mine() {
        // Process 4 is always the Windows kernel.
        assert!(!user::is_mine(4));
        assert_eq!(whose(4), Listener::OtherUser);
        assert!(user::is_mine(std::process::id()));
    }
}
