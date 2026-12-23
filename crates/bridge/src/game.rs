//! The one connection with the telemetry service of the game.

use std::{
    io,
    net::{Ipv4Addr, SocketAddr, SocketAddrV4},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use hexadian_telemetry_protocol::State;
use hexadian_telemetry_schema::{Frame, is_supported_build};
use hyper_util::rt::TokioIo;
use prost::Message;
use sc_telemetry_client::{
    Bearer, CONNECT_TIMEOUT, ClientError, ContractLatch, Link, Passphrase,
    list_triggerable_actions, retry_delay, service_client,
};
use sc_telemetry_proto::v1::{TelemetryStreamRequest, TelemetryStreamResponse};
use tokio::{
    net::TcpStream,
    sync::{mpsc, oneshot, watch},
    time::{Instant, sleep, timeout},
};
use tonic::{Code, transport::Endpoint};

use crate::{Host, Listener, Vault, VaultError, hub::Hub, log, now_ms};

/// A session shorter than this does not start the backoff again.
const STABLE: Duration = Duration::from_secs(1);

/// What the pages are told.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    /// The state.
    pub state: State,
    /// Build of the game, if known.
    pub build: Option<String>,
    /// Whether the bridge has a passphrase.
    pub present: bool,
    /// Whether one is kept on this computer.
    pub remembered: bool,
}

/// A request about the passphrase, with where to answer.
pub enum Command {
    /// Use this one.
    Set {
        /// The checked passphrase.
        passphrase: Passphrase,
        /// Its text, if the player chose to keep it.
        remember: Option<String>,
        /// Fails if the one kept before could not be deleted.
        done: oneshot::Sender<Result<(), VaultError>>,
    },
    /// Forget it everywhere.
    Forget {
        /// Fails if the one kept could not be deleted.
        done: oneshot::Sender<Result<(), VaultError>>,
    },
}

/// Why a session with the game ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum End {
    Unreachable,
    UnsupportedBuild,
    Rejected,
    PassphraseUnset,
    Exhausted,
}

/// What a session needs.
pub struct Game {
    /// The operating system.
    pub host: Arc<dyn Host>,
    /// Where a passphrase is remembered.
    pub vault: Arc<dyn Vault>,
    /// Who gets the frames.
    pub hub: Arc<Hub>,
    /// What the pages are told.
    pub status: watch::Sender<Status>,
    /// Port of the game service.
    pub port: u16,
}

struct Secret {
    passphrase: Passphrase,
    /// Kept in the vault once the game accepts it.
    to_remember: Option<String>,
}

impl Game {
    /// The first status, before anything is dialled.
    pub fn initial_status() -> Status {
        Status {
            state: State::PassphraseMissing,
            build: None,
            present: false,
            remembered: false,
        }
    }

    /// Runs until every sender of commands is gone. `audience` counts the authenticated pages.
    pub async fn run(
        self,
        mut commands: mpsc::Receiver<Command>,
        mut audience: watch::Receiver<usize>,
    ) {
        let mut secret = self.remembered();
        if secret.is_some() {
            self.status.send_modify(|status| {
                status.present = true;
                status.remembered = true;
                status.state = State::Connecting;
            });
        }
        let mut attempt = 0;
        loop {
            let command = match &mut secret {
                None => commands.recv().await,
                Some(_) if *audience.borrow_and_update() == 0 => {
                    self.set_state(State::Connecting);
                    tokio::select! {
                        command = commands.recv() => command,
                        changed = audience.changed() => match changed {
                            Ok(()) => continue,
                            Err(_) => return,
                        },
                    }
                }
                Some(current) => {
                    tokio::select! {
                        command = commands.recv() => command,
                        () = nobody(&mut audience) => continue,
                        rejected = self.keep_trying(current, &mut attempt) => {
                            self.forget_rejected(&rejected);
                            secret = None;
                            continue;
                        }
                    }
                }
            };
            attempt = 0;
            match command {
                None => return,
                Some(Command::Set {
                    passphrase,
                    remember,
                    done,
                }) => {
                    let deleted = match remember {
                        Some(_) => Ok(()),
                        None => self.delete_remembered(),
                    };
                    secret = Some(Secret {
                        passphrase,
                        to_remember: remember,
                    });
                    self.status.send_modify(|status| {
                        status.present = true;
                        status.state = State::Connecting;
                    });
                    let _ = done.send(deleted);
                }
                Some(Command::Forget { done }) => {
                    secret = None;
                    self.status.send_modify(|status| {
                        status.present = false;
                        status.state = State::PassphraseMissing;
                    });
                    let _ = done.send(self.delete_remembered());
                }
            }
        }
    }

    /// Dials again and again; returns the passphrase when the game rejects it.
    async fn keep_trying(&self, secret: &mut Secret, attempt: &mut u32) -> Passphrase {
        loop {
            self.set_state(State::Connecting);
            let mut opened = None;
            let end = self.session(secret, &mut opened).await;
            log!("game_session_ended", "{end:?}");
            let this = this_attempt(*attempt, opened.map(|since| since.elapsed()));
            let mut delay = retry_delay(this, Instant::now(), None);
            *attempt = this.saturating_add(1);
            self.set_state(match end {
                End::Rejected => return secret.passphrase.clone(),
                End::Unreachable => State::GameUnreachable,
                End::UnsupportedBuild => State::UnsupportedBuild,
                End::PassphraseUnset => State::GamePassphraseUnset,
                End::Exhausted => {
                    delay = delay.max(Duration::from_secs(1));
                    State::Connecting
                }
            });
            sleep(delay).await;
        }
    }

    async fn session(&self, secret: &mut Secret, opened: &mut Option<Instant>) -> End {
        let port = self.port;
        let build = match self.ask(move |host| host.listener(port)).await {
            Listener::Nobody | Listener::OtherUser => {
                self.set_build(None);
                return End::Unreachable;
            }
            Listener::Program(build) => build,
        };
        let supported = build.as_deref().is_some_and(is_supported_build);
        self.set_build(build);
        if !supported {
            return End::UnsupportedBuild;
        }

        let Some(link) = dial(Arc::clone(&self.host), port, &secret.passphrase).await else {
            return End::Unreachable;
        };
        // The answer is not used: this call only tells whether the passphrase is accepted.
        if let Err(error) = list_triggerable_actions(&link).await {
            return classify(error);
        }
        *opened = Some(Instant::now());
        self.remember(secret);
        self.set_state(State::Streaming);

        // The game may not answer this before its first frame, so it has no time limit.
        let mut stream = match service_client(&link)
            .telemetry_stream(TelemetryStreamRequest {})
            .await
        {
            Ok(response) => response.into_inner(),
            Err(status) => return classify(status.into()),
        };
        let mut latch = ContractLatch::default();
        loop {
            match stream.message().await {
                Ok(Some(mut frame)) => {
                    let received_at_ms = now_ms();
                    complete_details(&mut latch, &mut frame);
                    match Frame::decode(&frame.encode_to_vec()) {
                        Ok(frame) => self.hub.publish(&frame, received_at_ms),
                        Err(_) => return End::Unreachable,
                    }
                }
                Ok(None) => return End::Unreachable,
                Err(status) => return classify(status.into()),
            }
        }
    }

    /// Asks the operating system outside the async tasks.
    async fn ask<T: Send + 'static>(
        &self,
        question: impl FnOnce(&dyn Host) -> T + Send + 'static,
    ) -> T {
        let host = Arc::clone(&self.host);
        tokio::task::spawn_blocking(move || question(host.as_ref()))
            .await
            .expect("the question does not panic")
    }

    fn set_state(&self, state: State) {
        self.status.send_if_modified(|status| {
            let changed = status.state != state;
            status.state = state;
            changed
        });
    }

    fn set_build(&self, build: Option<String>) {
        self.status.send_if_modified(|status| {
            let changed = status.build != build;
            status.build = build;
            changed
        });
    }

    fn set_remembered(&self, remembered: bool) {
        self.status.send_if_modified(|status| {
            let changed = status.remembered != remembered;
            status.remembered = remembered;
            changed
        });
    }

    fn remembered(&self) -> Option<Secret> {
        let text = self
            .vault
            .read()
            .inspect_err(|error| log!("credential_read_failed", "{error}"))
            .ok()??;
        let passphrase = Passphrase::parse(&text).ok()??;
        Some(Secret {
            passphrase,
            to_remember: None,
        })
    }

    fn remember(&self, secret: &mut Secret) {
        let Some(text) = secret.to_remember.take() else {
            return;
        };
        match self.vault.write(&text) {
            Ok(()) => self.set_remembered(true),
            Err(error) => {
                log!("credential_write_failed", "{error}");
                // The one kept before, if any, is not the one in use.
                let _ = self.delete_remembered();
            }
        }
    }

    fn delete_remembered(&self) -> Result<(), VaultError> {
        let deleted = self.vault.delete();
        match &deleted {
            Ok(()) => self.set_remembered(false),
            Err(error) => log!("credential_delete_failed", "{error}"),
        }
        deleted
    }

    /// The one kept stays if it is another one: a bad paste must not destroy it.
    fn forget_rejected(&self, rejected: &Passphrase) {
        let kept = self.remembered().map(|secret| secret.passphrase);
        if kept.as_ref() == Some(rejected) {
            let _ = self.delete_remembered();
        }
        self.status.send_modify(|status| {
            status.present = false;
            status.state = State::PassphraseRejected;
        });
    }
}

/// Opens the one connection of a session. The passphrase travels only in it: the program at the other
/// end is checked on the connection itself, because the port may have changed hands since the first
/// look, and the channel cannot dial again by itself.
async fn dial(host: Arc<dyn Host>, port: u16, passphrase: &Passphrase) -> Option<Link> {
    let dialled = Arc::new(AtomicBool::new(false));
    let connector = tower::service_fn(move |_| {
        let (host, dialled) = (Arc::clone(&host), Arc::clone(&dialled));
        async move { connect_once(host, port, &dialled).await.map(TokioIo::new) }
    });
    let endpoint = Endpoint::from_shared(format!("http://127.0.0.1:{port}")).ok()?;
    let channel = timeout(CONNECT_TIMEOUT, endpoint.connect_with_connector(connector))
        .await
        .ok()?
        .ok()?;
    Some(Link::new(channel, Bearer::new(Some(passphrase))))
}

/// Connects the first time only, and only to a program of this user.
async fn connect_once(
    host: Arc<dyn Host>,
    port: u16,
    dialled: &AtomicBool,
) -> io::Result<TcpStream> {
    if dialled.swap(true, Ordering::Relaxed) {
        return Err(io::Error::other("a session has one connection"));
    }
    let game = SocketAddrV4::new(Ipv4Addr::LOCALHOST, port);
    let stream = TcpStream::connect(game).await?;
    let SocketAddr::V4(ours) = stream.local_addr()? else {
        return Err(io::ErrorKind::AddrNotAvailable.into());
    };
    if !tokio::task::spawn_blocking(move || host.is_same_user(game, ours)).await? {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    stream.set_nodelay(true)?;
    Ok(stream)
}

/// The number of this attempt: a session that lasted starts the count again.
fn this_attempt(attempt: u32, lasted: Option<Duration>) -> u32 {
    if lasted.is_some_and(|lasted| lasted >= STABLE) {
        0
    } else {
        attempt
    }
}

async fn nobody(audience: &mut watch::Receiver<usize>) {
    let _ = audience.wait_for(|pages| *pages == 0).await;
}

fn classify(error: ClientError) -> End {
    match error {
        ClientError::Unauthenticated => End::Rejected,
        ClientError::Rpc(status) => match status.code() {
            // An error of the connection itself has a source; an answer of the game has none.
            Code::Unavailable if std::error::Error::source(&status).is_none() => {
                End::PassphraseUnset
            }
            Code::ResourceExhausted => End::Exhausted,
            _ => End::Unreachable,
        },
        _ => End::Unreachable,
    }
}

/// The game sends the details of a contract once per revision; every frame of it gets them.
fn complete_details(latch: &mut ContractLatch, frame: &mut TelemetryStreamResponse) {
    latch.absorb(frame);
    let Some(kept) = latch.current().filter(|kept| !kept.pending()) else {
        return;
    };
    if let Some(contract) = frame
        .actor
        .as_mut()
        .and_then(|actor| actor.state.as_mut())
        .and_then(|state| state.tracked_contract.as_mut())
        && contract.details.is_none()
    {
        contract.details = kept.details.as_deref().cloned();
    }
}

/// Sends a command and waits for its answer.
pub async fn command(
    commands: &mpsc::Sender<Command>,
    build: impl FnOnce(oneshot::Sender<Result<(), VaultError>>) -> Command,
) -> Result<(), VaultError> {
    const ENDED: VaultError = VaultError(0);
    let (done, answer) = oneshot::channel();
    commands.send(build(done)).await.map_err(|_| ENDED)?;
    timeout(Duration::from_secs(10), answer)
        .await
        .map_or(Err(ENDED), |answer| answer.unwrap_or(Err(ENDED)))
}

#[cfg(test)]
mod tests {
    use sc_telemetry_proto::v1::{ActorContract, ActorFrame, ActorState, ContractDetails};

    use super::*;

    fn frame(revision: u32, title: Option<&str>) -> TelemetryStreamResponse {
        TelemetryStreamResponse {
            actor: Some(ActorFrame {
                state: Some(ActorState {
                    tracked_contract: Some(ActorContract {
                        revision,
                        details: title.map(|title| ContractDetails {
                            title: title.to_owned(),
                            ..Default::default()
                        }),
                    }),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    fn title(frame: TelemetryStreamResponse) -> Option<String> {
        let contract = frame.actor?.state?.tracked_contract?;
        Some(contract.details?.title)
    }

    #[test]
    fn details_are_in_every_frame_of_their_revision_only() {
        let mut latch = ContractLatch::default();
        let mut pass = |mut frame: TelemetryStreamResponse| {
            complete_details(&mut latch, &mut frame);
            title(frame)
        };
        assert_eq!(pass(frame(1, None)), None);
        assert_eq!(pass(frame(1, Some("one"))), Some("one".into()));
        assert_eq!(pass(frame(1, None)), Some("one".into()));
        assert_eq!(pass(frame(2, None)), None);
        assert_eq!(pass(frame(2, Some("two"))), Some("two".into()));
        assert_eq!(pass(TelemetryStreamResponse::default()), None);
        assert_eq!(pass(frame(2, None)), None);
    }

    #[test]
    fn only_a_session_that_lasted_starts_the_backoff_again() {
        assert_eq!(this_attempt(6, Some(STABLE)), 0);
        assert_eq!(this_attempt(6, Some(STABLE / 2)), 6);
        assert_eq!(this_attempt(6, None), 6);
    }

    #[tokio::test]
    async fn a_session_connects_once() {
        struct Mine;
        impl Host for Mine {
            fn listener(&self, _: u16) -> Listener {
                Listener::Nobody
            }
            fn is_same_user(&self, _: SocketAddrV4, _: SocketAddrV4) -> bool {
                true
            }
        }
        let game = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a port");
        let port = game.local_addr().expect("an address").port();
        let dialled = AtomicBool::new(false);
        assert!(connect_once(Arc::new(Mine), port, &dialled).await.is_ok());
        assert!(connect_once(Arc::new(Mine), port, &dialled).await.is_err());
        game.accept().await.expect("the first");
        let second = timeout(Duration::from_millis(200), game.accept()).await;
        assert!(second.is_err(), "the port is not touched again");
    }

    #[test]
    fn errors_of_the_game_and_of_the_connection_differ() {
        let rpc = |status: tonic::Status| classify(status.into());
        assert_eq!(rpc(tonic::Status::unavailable("x")), End::PassphraseUnset);
        let mut transport = tonic::Status::unavailable("x");
        transport.set_source(Arc::new(std::io::Error::other("reset")));
        assert_eq!(rpc(transport), End::Unreachable);
        assert_eq!(rpc(tonic::Status::unauthenticated("x")), End::Rejected);
        assert_eq!(rpc(tonic::Status::resource_exhausted("x")), End::Exhausted);
        assert_eq!(rpc(tonic::Status::internal("x")), End::Unreachable);
    }
}
