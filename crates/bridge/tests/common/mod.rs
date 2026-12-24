//! A bridge with a false operating system, and a page that speaks the protocol.
// Each test program uses a part of it, and clippy does not see that this is only for tests.
#![allow(dead_code, clippy::unwrap_used)]

use std::{
    net::SocketAddrV4,
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};

use futures_util::{SinkExt, StreamExt};
use hexadian_telemetry_bridge::{Arrival, Bridge, Config, Host, Listener, Vault, VaultError};
use hexadian_telemetry_protocol::{
    Bytes, Link, Origin,
    handshake::{Pairing, Side, Transcript},
};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::{
    net::{TcpListener, TcpStream},
    sync::mpsc,
    task::JoinHandle,
    time::timeout,
};
use tokio_tungstenite::{
    WebSocketStream, client_async,
    tungstenite::{Message, client::IntoClientRequest, http::HeaderValue},
};

pub const HAULING: Origin = Origin::Hauling;
pub const BLUEPRINTS: Origin = Origin::Blueprints;
pub const BUILD: &str = "5.0.205.1";
pub const PASSPHRASE: &str = "canary passphrase";
const SOON: Duration = Duration::from_secs(10);

pub struct FakeHost {
    game_port: u16,
    own_port: OnceLock<u16>,
    pub listener: Mutex<Listener>,
    pub peers_are_mine: Mutex<bool>,
    pub game_is_mine: Mutex<bool>,
}

impl Host for FakeHost {
    fn listener(&self, _: u16) -> Listener {
        self.listener.lock().unwrap().clone()
    }
    fn is_same_user(&self, theirs: SocketAddrV4, ours: SocketAddrV4) -> bool {
        // As in Windows, the two ends in the wrong order are of no connection.
        if theirs.port() == self.game_port {
            *self.game_is_mine.lock().unwrap()
        } else {
            Some(&ours.port()) == self.own_port.get() && *self.peers_are_mine.lock().unwrap()
        }
    }
}

#[derive(Default)]
pub struct FakeVault {
    pub kept: Mutex<Option<String>>,
    pub broken: Mutex<bool>,
}

impl FakeVault {
    fn check(&self) -> Result<(), VaultError> {
        if *self.broken.lock().unwrap() {
            return Err(VaultError(5));
        }
        Ok(())
    }
    pub fn kept(&self) -> Option<String> {
        self.kept.lock().unwrap().clone()
    }
}

impl Vault for FakeVault {
    fn read(&self) -> Result<Option<String>, VaultError> {
        self.check()?;
        Ok(self.kept())
    }
    fn write(&self, passphrase: &str) -> Result<(), VaultError> {
        self.check()?;
        *self.kept.lock().unwrap() = Some(passphrase.to_owned());
        Ok(())
    }
    fn delete(&self) -> Result<(), VaultError> {
        self.check()?;
        *self.kept.lock().unwrap() = None;
        Ok(())
    }
}

pub struct Running {
    pub host: Arc<FakeHost>,
    pub vault: Arc<FakeVault>,
    pub links: mpsc::Sender<Arrival>,
    pub port: u16,
    pub config: Config,
    pub task: JoinHandle<()>,
    folder: Arc<TempDir>,
    secrets: Mutex<u8>,
}

impl Running {
    pub async fn start(game_port: u16) -> Self {
        Self::start_with(game_port, |_, _| {}).await
    }

    pub async fn start_with(game_port: u16, edit: impl FnOnce(&mut Config, &FakeVault)) -> Self {
        let folder = Arc::new(TempDir::new().unwrap());
        let mut config = Config::new(folder.path().join("data"));
        config.game_port = game_port;
        let vault = Arc::new(FakeVault::default());
        edit(&mut config, &vault);
        Self::launch(folder, config, vault).await
    }

    async fn launch(folder: Arc<TempDir>, config: Config, vault: Arc<FakeVault>) -> Self {
        let host = Arc::new(FakeHost {
            game_port: config.game_port,
            own_port: OnceLock::new(),
            listener: Mutex::new(Listener::Program(Some(BUILD.to_owned()))),
            peers_are_mine: Mutex::new(true),
            game_is_mine: Mutex::new(true),
        });
        let bridge = Bridge::open(&config, host.clone(), vault.clone()).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        host.own_port.set(port).unwrap();
        let (links, received) = mpsc::channel(8);
        let task = tokio::spawn(bridge.serve(listener, received));
        Self {
            host,
            vault,
            links,
            port,
            config,
            task,
            folder,
            secrets: Mutex::new(0),
        }
    }

    /// Stops it through a page and starts another one with the same files.
    pub async fn restart(self, page: Page) -> Self {
        self.stop(page).await;
        self.relaunch().await
    }

    /// Starts another one with the same files when this one ends.
    pub async fn relaunch(self) -> Self {
        self.ended().await;
        Self::launch(self.folder, self.config, self.vault).await
    }

    /// Stops it through a page and waits until its files are closed.
    pub async fn stop(&self, mut page: Page) {
        assert_eq!(page.ask(json!({"type": "bridge.stop"})).await["type"], "ok");
        assert_eq!(page.closed().await, 4503);
        self.ended().await;
    }

    async fn ended(&self) {
        timeout(SOON, async {
            while !self.task.is_finished() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("the bridge ends");
    }

    pub async fn expect_pairing(&self, origin: Origin) -> Pairing {
        let secret = {
            let mut last = self.secrets.lock().unwrap();
            *last += 1;
            Bytes([*last; 32])
        };
        let (arrival, taken) = Arrival::new(Link::Pair { origin, secret });
        self.links.send(arrival).await.unwrap();
        taken.await.unwrap();
        Pairing::from_secret(&secret)
    }

    /// A page already paired and welcomed.
    pub async fn page(&self, origin: Origin) -> Page {
        let pairing = self.expect_pairing(origin).await;
        self.page_with(origin, &pairing).await
    }

    pub async fn page_with(&self, origin: Origin, pairing: &Pairing) -> Page {
        let mut page = Page::connect(self.port, origin).await;
        page.authenticate(origin, pairing).await;
        page
    }
}

pub struct Page {
    pub socket: WebSocketStream<TcpStream>,
    pub welcome: Value,
    pub proof: Value,
    pub pending: Vec<Value>,
    id: u64,
}

pub async fn open(
    port: u16,
    path: &str,
    headers: &[(&'static str, &str)],
) -> Result<WebSocketStream<TcpStream>, tokio_tungstenite::tungstenite::Error> {
    let mut request = format!("ws://127.0.0.1:{port}{path}")
        .into_client_request()
        .unwrap();
    for (name, value) in headers {
        if *name == "host" {
            request.headers_mut().remove("host");
        }
        request
            .headers_mut()
            .append(*name, HeaderValue::from_str(value).unwrap());
    }
    let stream = TcpStream::connect(("127.0.0.1", port)).await?;
    Ok(timeout(SOON, client_async(request, stream))
        .await
        .expect("an answer")?
        .0)
}

impl Page {
    pub async fn connect(port: u16, origin: Origin) -> Self {
        let socket = open(port, "/v1", &[("origin", origin.as_str())])
            .await
            .expect("the upgrade");
        Self {
            socket,
            welcome: Value::Null,
            proof: Value::Null,
            pending: Vec::new(),
            id: 0,
        }
    }

    pub async fn hello(&mut self, pairing: &Pairing, versions: &[u32]) {
        self.send(&json!({
            "type": "hello", "versions": versions, "pairing_id": pairing.id, "np": Bytes([9; 32])
        }))
        .await;
    }

    pub async fn authenticate(&mut self, origin: Origin, pairing: &Pairing) {
        self.hello(pairing, &[1]).await;
        let challenge = self.next().await;
        assert_eq!(challenge["type"], "challenge");
        let nb = serde_json::from_value(challenge["nb"].clone()).unwrap();
        let transcript = Transcript {
            chosen: 1,
            offered: &[1],
            origin,
            np: &Bytes([9; 32]),
            nb: &nb,
        };
        let proof = serde_json::from_value(challenge["proof"].clone()).unwrap();
        assert!(transcript.verify(pairing, Side::Bridge, &proof));
        self.proof = json!({"type": "prove", "proof": transcript.prove(pairing, Side::Page)});
        self.send(&self.proof.clone()).await;
        self.welcome = self.next().await;
        assert_eq!(self.welcome["type"], "welcome");
    }

    pub async fn send(&mut self, message: &Value) {
        self.send_text(&message.to_string()).await;
    }

    pub async fn send_text(&mut self, text: &str) {
        self.socket.send(Message::text(text)).await.unwrap();
    }

    /// The next message in order, kept ones first.
    pub async fn next(&mut self) -> Value {
        if !self.pending.is_empty() {
            return self.pending.remove(0);
        }
        self.receive().await
    }

    async fn receive(&mut self) -> Value {
        loop {
            match timeout(SOON, self.socket.next()).await.expect("a message") {
                Some(Ok(Message::Text(text))) => return serde_json::from_str(&text).unwrap(),
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                other => panic!("no message: {other:?}"),
            }
        }
    }

    /// The first message for which this holds; the others before it are lost.
    pub async fn wait_for(&mut self, wanted: impl Fn(&Value) -> bool) -> Value {
        loop {
            let message = self.next().await;
            if wanted(&message) {
                return message;
            }
        }
    }

    pub async fn state(&mut self, state: &str) -> Value {
        self.wait_for(|m| m["type"] == "status" && m["state"] == state)
            .await
    }

    /// Sends a request and returns its answer; what comes before is kept.
    pub async fn ask(&mut self, mut request: Value) -> Value {
        self.id += 1;
        request["id"] = self.id.into();
        self.send(&request).await;
        loop {
            let message = self.receive().await;
            if message["id"] == self.id {
                return message;
            }
            self.pending.push(message);
        }
    }

    pub async fn put(&mut self, mode: &str, kind: &str, id: &str, data: Value) -> Value {
        self.ask(json!({"type": "store.put", "mode": mode,
            "record": {"kind": kind, "id": id, "version": 1, "data": data}}))
            .await
    }

    pub async fn set_passphrase(&mut self, text: &str, remember: bool) -> Value {
        self.ask(json!({"type": "passphrase.set", "passphrase": text, "remember": remember}))
            .await
    }

    /// The code the bridge closes with. As a browser does, the page then waits for the bridge to end the
    /// connection, which has to be at once.
    pub async fn closed(&mut self) -> u16 {
        loop {
            match timeout(SOON, self.socket.next()).await.expect("a close") {
                Some(Ok(Message::Close(Some(frame)))) => {
                    let end = timeout(Duration::from_secs(1), self.socket.next()).await;
                    assert!(matches!(end, Ok(None)), "the connection goes on: {end:?}");
                    return frame.code.into();
                }
                Some(Ok(_)) => {}
                other => panic!("closed without a code: {other:?}"),
            }
        }
    }
}
