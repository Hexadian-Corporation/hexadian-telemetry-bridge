//! Accepts pages and runs until nobody needs the bridge.

use std::{
    collections::HashMap,
    io,
    net::{SocketAddr, SocketAddrV4},
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use hexadian_telemetry_protocol::{CloseCode, Link, Origin, PATH, limits};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::{Semaphore, mpsc, oneshot, watch},
    task::JoinSet,
    time::{Instant, sleep_until, timeout},
};
use tokio_tungstenite::{
    WebSocketStream, accept_hdr_async_with_config,
    tungstenite::{
        handshake::server::{ErrorResponse, Request, Response},
        http::{HeaderMap, StatusCode, header},
        protocol::WebSocketConfig,
    },
};

use crate::{
    Host, Vault,
    game::{Command, Game, Status},
    hub::Hub,
    log,
    pairings::Pairings,
    session::Session,
    store::{Store, StoreError},
};

/// Time the pages have to hear that the bridge stops.
const FAREWELL: Duration = Duration::from_secs(3);

/// Where the bridge works.
#[derive(Clone, Debug)]
pub struct Config {
    /// Folder of its two files; created if missing.
    pub folder: PathBuf,
    /// Port of the game service on `127.0.0.1`.
    pub game_port: u16,
    /// Time without authenticated pages, or since the last link, after which it stops.
    pub idle: Duration,
    /// Longest time links can keep it without authenticated pages.
    pub idle_total: Duration,
    /// Time for the upgrade, and again for the handshake.
    pub handshake: Duration,
    /// Time a write to a page may be blocked.
    pub write: Duration,
}

impl Config {
    /// The values of the protocol, with the files in this folder.
    pub fn new(folder: PathBuf) -> Self {
        Self {
            folder,
            game_port: 2942,
            idle: limits::IDLE,
            idle_total: limits::IDLE_TOTAL,
            handshake: limits::HANDSHAKE,
            write: limits::WRITE,
        }
    }
}

/// A link that the operating system passes to the bridge.
pub struct Arrival {
    pub(crate) link: Link,
    pub(crate) taken: oneshot::Sender<()>,
}

impl Arrival {
    /// The link, and what is told once the bridge has taken it. A bridge that is stopping takes none,
    /// and then the second part ends without a word.
    pub fn new(link: Link) -> (Self, oneshot::Receiver<()>) {
        let (taken, told) = oneshot::channel();
        (Self { link, taken }, told)
    }
}

/// Why the bridge could not start.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct StartError(String);

impl From<io::Error> for StartError {
    fn from(error: io::Error) -> Self {
        Self(error.to_string())
    }
}

impl From<StoreError> for StartError {
    fn from(error: StoreError) -> Self {
        Self(error.to_string())
    }
}

/// What every connection shares.
pub struct Shared {
    pub store: Store,
    pub hub: Arc<Hub>,
    pub commands: mpsc::Sender<Command>,
    pub status: watch::Receiver<Status>,
    /// Number of authenticated pages.
    pub audience: watch::Sender<usize>,
    /// Epoch and last cursor of the store.
    pub position: watch::Sender<(String, u64)>,
    pub pairing_changes: watch::Sender<()>,
    pub stopping: watch::Sender<bool>,
    pub handshake: Duration,
    pub write: Duration,
    pairings: Mutex<Pairings>,
    open: Mutex<HashMap<Origin, usize>>,
}

impl Shared {
    pub fn pairings(&self) -> MutexGuard<'_, Pairings> {
        lock(&self.pairings)
    }

    /// Makes every connection check that its pairing still exists.
    pub fn pairings_changed(&self) {
        self.pairing_changes.send_replace(());
    }

    /// Runs something that touches the disk outside the async tasks.
    pub async fn blocking<T: Send + 'static>(
        self: &Arc<Self>,
        work: impl FnOnce(&Self) -> T + Send + 'static,
    ) -> T {
        let shared = Arc::clone(self);
        tokio::task::spawn_blocking(move || work(&shared))
            .await
            .expect("work on the disk does not panic")
    }

    /// Changes the store and tells every page if something changed.
    pub fn change<T>(
        &self,
        change: impl FnOnce(&Store) -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        let result = change(&self.store);
        self.position.send_if_modified(|position| {
            let now = self.store.position();
            let changed = *position != now;
            *position = now;
            changed
        });
        result
    }
}

/// A place among the open connections, given back when dropped.
struct Seat {
    shared: Arc<Shared>,
    origin: Origin,
}

impl Seat {
    fn take(shared: &Arc<Shared>, origin: Origin) -> Option<Self> {
        let mut open = lock(&shared.open);
        let total: usize = open.values().sum();
        let of_origin = open.entry(origin).or_default();
        if total >= limits::CONNECTIONS || *of_origin >= limits::CONNECTIONS_PER_ORIGIN {
            return None;
        }
        *of_origin += 1;
        Some(Self {
            shared: Arc::clone(shared),
            origin,
        })
    }
}

impl Drop for Seat {
    fn drop(&mut self) {
        if let Some(count) = lock(&self.shared.open).get_mut(&self.origin) {
            *count -= 1;
        }
    }
}

/// The bridge, ready to serve.
pub struct Bridge {
    shared: Arc<Shared>,
    host: Arc<dyn Host>,
    game: Game,
    commands: mpsc::Receiver<Command>,
    idle: Duration,
    idle_total: Duration,
}

impl Bridge {
    /// Opens the files.
    pub fn open(
        config: &Config,
        host: Arc<dyn Host>,
        vault: Arc<dyn Vault>,
    ) -> Result<Self, StartError> {
        std::fs::create_dir_all(&config.folder)?;
        let store = Store::open(&config.folder.join("store.redb"))?;
        let pairings = Pairings::open(&config.folder.join("pairings.json"))?;
        let hub = Arc::new(Hub::default());
        let (commands, received) = mpsc::channel(16);
        let (status, status_seen) = watch::channel(Game::initial_status());
        let shared = Arc::new(Shared {
            position: watch::Sender::new(store.position()),
            store,
            hub: Arc::clone(&hub),
            commands,
            status: status_seen,
            audience: watch::Sender::new(0),
            pairing_changes: watch::Sender::new(()),
            stopping: watch::Sender::new(false),
            handshake: config.handshake,
            write: config.write,
            pairings: Mutex::new(pairings),
            open: Mutex::default(),
        });
        let game = Game {
            host: Arc::clone(&host),
            vault,
            hub,
            status,
            port: config.game_port,
        };
        Ok(Self {
            shared,
            host,
            game,
            commands: received,
            idle: config.idle,
            idle_total: config.idle_total,
        })
    }

    /// Serves pages on this listener until a page stops the bridge or nobody uses it. `links` are
    /// the ones the operating system passes, the one that started the bridge included.
    pub async fn serve(self, listener: TcpListener, mut links: mpsc::Receiver<Arrival>) {
        let Self {
            shared,
            host,
            game,
            commands,
            idle,
            idle_total,
        } = self;
        let mut audience = shared.audience.subscribe();
        let game = tokio::spawn(game.run(commands, audience.clone()));
        let mut stopping = shared.stopping.subscribe();
        let raw = Arc::new(Semaphore::new(limits::CONNECTIONS));
        let mut pages = JoinSet::new();
        let mut number = 0;
        let mut alone_since = Instant::now();
        let mut idle_until = alone_since + idle;

        loop {
            // Not marked as seen, or the arm below would miss a page that has just left.
            let alone = *audience.borrow() == 0;
            tokio::select! {
                // In this order: a page that has just left starts the time again before the old
                // time, already over, can end the bridge.
                biased;
                () = stopped(&mut stopping) => break,
                Ok(()) = audience.changed() => {
                    alone_since = Instant::now();
                    idle_until = alone_since + idle;
                }
                () = sleep_until(idle_until), if alone => {
                    log!("idle");
                    break;
                }
                Some(Arrival { link, taken }) = links.recv() => {
                    if let Link::Pair { origin, secret } = link {
                        shared.pairings().expect(origin, &secret, std::time::Instant::now());
                        log!("pairing_expected", "{origin}");
                    }
                    idle_until = (Instant::now() + idle)
                        .min(alone_since + idle_total);
                    let _ = taken.send(());
                }
                Some(_) = pages.join_next() => {}
                accepted = listener.accept() => match accepted {
                    Ok((stream, _)) => {
                        let Ok(place) = Arc::clone(&raw).try_acquire_owned() else {
                            log!("too_many_raw_connections");
                            continue;
                        };
                        number += 1;
                        let (shared, host) = (Arc::clone(&shared), Arc::clone(&host));
                        pages.spawn(async move {
                            let upgraded = timeout(shared.handshake, upgrade(stream, host)).await;
                            drop(place);
                            if let Ok(Some((socket, origin))) = upgraded {
                                attend(shared, socket, origin, number).await;
                            }
                        });
                    }
                    Err(error) => {
                        log!("accept_failed", "{}", error.kind());
                        tokio::time::sleep(Duration::from_millis(100)).await;
                    }
                },
            }
        }

        drop(listener);
        // Whoever brings a link now hears that nobody takes it, and starts the next bridge.
        drop(links);
        shared.stopping.send_replace(true);
        let _ = timeout(FAREWELL, async {
            while pages.join_next().await.is_some() {}
        })
        .await;
        pages.shutdown().await;
        game.abort();
        log!("stopped");
    }
}

async fn attend(
    shared: Arc<Shared>,
    socket: WebSocketStream<TcpStream>,
    origin: Origin,
    number: u64,
) {
    let seat = Seat::take(&shared, origin);
    let mut session = Session {
        shared,
        socket,
        origin,
        number,
    };
    if seat.is_some() {
        session.run().await;
    } else {
        log!("too_many_connections", "{origin}");
        session.close(CloseCode::TooManyConnections).await;
    }
}

async fn upgrade(
    stream: TcpStream,
    host: Arc<dyn Host>,
) -> Option<(WebSocketStream<TcpStream>, Origin)> {
    let (theirs, ours) = (v4(stream.peer_addr())?, v4(stream.local_addr())?);
    let same_user = tokio::task::spawn_blocking(move || host.is_same_user(theirs, ours))
        .await
        .unwrap_or(false);
    if !same_user {
        log!("foreign_peer");
        return None;
    }
    let _ = stream.set_nodelay(true);
    let config = WebSocketConfig::default()
        .max_message_size(Some(limits::PAGE_MESSAGE_BYTES))
        .max_frame_size(Some(limits::PAGE_MESSAGE_BYTES));
    let mut origin = None;
    let socket = accept_hdr_async_with_config(
        stream,
        |request: &Request, response: Response| {
            origin = allowed_origin(request, ours);
            if origin.is_some() {
                Ok(response)
            } else {
                log!("upgrade_refused");
                let mut refusal = ErrorResponse::new(None);
                *refusal.status_mut() = StatusCode::FORBIDDEN;
                Err(refusal)
            }
        },
        Some(config),
    )
    .await
    .ok()?;
    Some((socket, origin?))
}

/// The origin, if the request is for this server and comes from an allowed page.
fn allowed_origin(request: &Request, ours: SocketAddrV4) -> Option<Origin> {
    let uri = request.uri();
    if uri.path() != PATH || uri.query().is_some() || uri.authority().is_some() {
        return None;
    }
    if only(request.headers(), &header::HOST)? != ours.to_string() {
        return None;
    }
    Origin::parse(only(request.headers(), &header::ORIGIN)?)
}

/// The value of a header that is there exactly once.
fn only<'a>(headers: &'a HeaderMap, name: &header::HeaderName) -> Option<&'a str> {
    let mut values = headers.get_all(name).iter();
    let value = values.next()?;
    values.next().is_none().then(|| value.to_str().ok())?
}

fn v4(address: io::Result<SocketAddr>) -> Option<SocketAddrV4> {
    match address.ok()? {
        SocketAddr::V4(address) => Some(address),
        SocketAddr::V6(_) => None,
    }
}

/// Waits until the bridge stops.
pub async fn stopped(stopping: &mut watch::Receiver<bool>) {
    let _ = stopping.wait_for(|stopping| *stopping).await;
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
