//! One connection of a page.

use std::{sync::Arc, time::Duration};

use futures_util::{SinkExt, StreamExt};
use hexadian_telemetry_protocol::{
    BridgeMessage, Bytes, CloseCode, ErrorCode, Origin, PageMessage, PassphrasePresence,
    RecordError,
    handshake::{Pairing, Side, Transcript, choose_version},
    limits,
};
use hexadian_telemetry_schema::{FieldPath, PathError, SCHEMA, SDK_TAG, signals};
use sc_telemetry_client::Passphrase;
use serde_json::Value;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::{Instant, timeout},
};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{
        Error as WsError, Message,
        protocol::{CloseFrame, frame::coding::CloseCode as WsCloseCode},
    },
};

use crate::{
    game::{self, Command, Status},
    hub::Outbox,
    log, random,
    server::{Shared, stopped},
    store::StoreError,
};

/// The page is gone or was told to go; there is nothing left to say.
struct Gone;

enum Stop {
    /// Close with this code.
    Close(CloseCode),
    /// The connection is already over.
    Gone,
}

impl From<CloseCode> for Stop {
    fn from(code: CloseCode) -> Self {
        Self::Close(code)
    }
}

impl From<Gone> for Stop {
    fn from(_: Gone) -> Self {
        Self::Gone
    }
}

/// A refusal of a request.
struct Refusal(ErrorCode, String);

impl Refusal {
    fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self(code, message.into())
    }
}

impl From<StoreError> for Refusal {
    fn from(error: StoreError) -> Self {
        let code = match &error {
            StoreError::Record(RecordError::Name) => ErrorCode::InvalidRequest,
            StoreError::Record(RecordError::TooLarge) => ErrorCode::LimitExceeded,
            StoreError::Record(RecordError::Forbidden) => ErrorCode::ForbiddenField,
            StoreError::Full => ErrorCode::StoreFull,
            StoreError::NotFound => ErrorCode::NotFound,
            StoreError::Unavailable(detail) | StoreError::Damaged(detail) => {
                log!("store_failed", "{detail}");
                return Self::new(ErrorCode::StoreFailed, "the store failed");
            }
        };
        Self::new(code, error.to_string())
    }
}

/// Allows bursts and a rate of messages.
struct Allowance {
    left: f64,
    since: Instant,
}

impl Allowance {
    fn new() -> Self {
        Self {
            left: f64::from(limits::MESSAGE_BURST),
            since: Instant::now(),
        }
    }

    fn take(&mut self) -> bool {
        let now = Instant::now();
        let earned = (now - self.since).as_secs_f64() * f64::from(limits::MESSAGES_PER_SECOND);
        self.since = now;
        self.left = (self.left + earned).min(f64::from(limits::MESSAGE_BURST));
        if self.left < 1.0 {
            return false;
        }
        self.left -= 1.0;
        true
    }
}

/// A page connected from an allowed origin.
pub struct Session {
    pub shared: Arc<Shared>,
    pub socket: WebSocketStream<TcpStream>,
    pub origin: Origin,
    pub number: u64,
}

impl Session {
    /// Talks with the page until one of the two leaves.
    pub async fn run(mut self) {
        let shared = Arc::clone(&self.shared);
        let mut stopping = shared.stopping.subscribe();
        let handshake = tokio::select! {
            biased;
            () = stopped(&mut stopping) => Ok(Err(CloseCode::Stopping.into())),
            result = timeout(shared.handshake, self.authenticate()) => result,
        };
        let result = match handshake {
            Err(_) => Err(CloseCode::HandshakeTimeout.into()),
            Ok(Err(stop)) => Err(stop),
            Ok(Ok(pairing)) => {
                let outbox = self.shared.hub.join(self.number);
                self.shared.audience.send_modify(|pages| *pages += 1);
                let result = self.converse(&pairing, &outbox).await;
                self.shared.audience.send_modify(|pages| *pages -= 1);
                self.shared.hub.leave(self.number);
                result
            }
        };
        if let Err(Stop::Close(code)) = result {
            log!("page_closed", "{code:?}");
            self.close(code).await;
        }
    }

    /// Tells the page why it cannot stay.
    pub async fn close(&mut self, code: CloseCode) {
        let frame = CloseFrame {
            code: WsCloseCode::from(code as u16),
            reason: "".into(),
        };
        let _ = timeout(Duration::from_secs(2), async {
            if self.socket.close(Some(frame)).await.is_ok() {
                // The page answers the close; without waiting, it could lose it.
                while let Some(Ok(_)) = self.socket.next().await {}
                // The page waits for this side to end the connection first. After an error the rest is
                // read here: Windows cuts a connection closed with something unread, and the page
                // would lose the close.
                let _ = self.socket.get_mut().shutdown().await;
                let mut rest = [0; 4096];
                while let Ok(1..) = self.socket.get_mut().read(&mut rest).await {}
            }
        })
        .await;
    }

    async fn authenticate(&mut self) -> Result<Bytes<16>, Stop> {
        let PageMessage::Hello {
            versions,
            pairing_id,
            np,
        } = self.receive_handshake().await?
        else {
            return Err(CloseCode::Malformed.into());
        };
        let chosen = choose_version(&versions).ok_or(CloseCode::NoCommonVersion)?;
        let pairing: Pairing = self
            .shared
            .pairings()
            .find(self.origin, &pairing_id, std::time::Instant::now())
            .ok_or(CloseCode::UnknownPairing)?;
        let nb = Bytes(random());
        let transcript = Transcript {
            chosen,
            offered: &versions,
            origin: self.origin,
            np: &np,
            nb: &nb,
        };
        self.send(&BridgeMessage::Challenge {
            version: chosen,
            nb,
            proof: transcript.prove(&pairing, Side::Bridge),
        })
        .await?;
        let PageMessage::Prove { proof } = self.receive_handshake().await? else {
            return Err(CloseCode::Malformed.into());
        };
        if !transcript.verify(&pairing, Side::Page, &proof) {
            return Err(CloseCode::ProofRefused.into());
        }
        let origin = self.origin;
        let used = self
            .shared
            .blocking(move |shared| {
                shared
                    .pairings()
                    .used(origin, &pairing_id, std::time::Instant::now())
            })
            .await;
        match used {
            Ok(true) => {}
            Ok(false) => return Err(CloseCode::UnknownPairing.into()),
            // The pairing works until the bridge exits; then the page connects again.
            Err(error) => log!("pairing_not_saved", "{}", error.kind()),
        }
        self.shared.pairings_changed();
        Ok(pairing_id)
    }

    async fn receive_handshake(&mut self) -> Result<PageMessage, Stop> {
        loop {
            if let Some(text) = self.read_text().await? {
                return serde_json::from_str(&text).map_err(|_| CloseCode::Malformed.into());
            }
        }
    }

    async fn converse(&mut self, pairing: &Bytes<16>, outbox: &Outbox) -> Result<(), Stop> {
        let shared = Arc::clone(&self.shared);
        let mut status = shared.status.clone();
        let mut position = shared.position.subscribe();
        let mut pairings = shared.pairing_changes.subscribe();
        let mut stopping = shared.stopping.subscribe();
        let mut allowance = Allowance::new();

        // It may have been revoked after the proof and before this subscription.
        if !shared.pairings().is_kept(self.origin, pairing) {
            return Err(CloseCode::Revoked.into());
        }
        self.welcome().await?;
        let first = status.borrow_and_update().clone();
        self.send_status(first).await?;
        loop {
            tokio::select! {
                // In this order: nothing is done for a page that must go, and the frames, which may
                // never end, let the rest pass.
                biased;
                () = stopped(&mut stopping) => {
                    return Err(CloseCode::Stopping.into());
                }
                Ok(()) = pairings.changed() => {
                    if !shared.pairings().is_kept(self.origin, pairing) {
                        return Err(CloseCode::Revoked.into());
                    }
                }
                Ok(()) = status.changed() => {
                    let now = status.borrow_and_update().clone();
                    self.send_status(now).await?;
                }
                Ok(()) = position.changed() => {
                    let (epoch, next) = position.borrow_and_update().clone();
                    self.send(&BridgeMessage::StoreChanged { epoch, next }).await?;
                }
                text = self.read_text() => {
                    let text = text?;
                    if !allowance.take() {
                        return Err(CloseCode::TooManyMessages.into());
                    }
                    if let Some(text) = text {
                        let answer = self.answer(&text, outbox).await?;
                        let stop = matches!(answer, Answer::Stop(_));
                        let (Answer::Say(message) | Answer::Stop(message)) = answer;
                        self.send(&message).await?;
                        if stop {
                            shared.stopping.send_replace(true);
                        }
                    }
                }
                frame = outbox.next() => self.send(&frame).await?,
            }
        }
    }

    async fn welcome(&mut self) -> Result<(), Gone> {
        let (epoch, _) = self.shared.position.borrow().clone();
        let present = self.shared.status.borrow().present;
        let replaced = self
            .shared
            .blocking(|shared| shared.store.is_replaced())
            .await
            .unwrap_or_else(|error| {
                log!("store_failed", "{error}");
                false
            });
        let welcome = BridgeMessage::Welcome {
            bridge_version: env!("CARGO_PKG_VERSION").to_owned(),
            sdk_tag: SDK_TAG.to_owned(),
            schema: SCHEMA.to_owned(),
            signals: signals(),
            passphrase: if present {
                PassphrasePresence::Present
            } else {
                PassphrasePresence::Missing
            },
            epoch,
            store_recovered: replaced,
        };
        self.send(&welcome).await?;
        if replaced
            && let Err(error) = self
                .shared
                .blocking(|shared| shared.store.replacement_told())
                .await
        {
            log!("store_failed", "{error}");
        }
        Ok(())
    }

    async fn send_status(&mut self, status: Status) -> Result<(), Gone> {
        self.send(&BridgeMessage::Status {
            state: status.state,
            game_build: status.build,
            sdk_tag: SDK_TAG.to_owned(),
            remembered: status.remembered,
        })
        .await
    }

    async fn send(&mut self, message: &BridgeMessage) -> Result<(), Gone> {
        let json = serde_json::to_string(message).expect("a message is always valid JSON");
        match timeout(self.shared.write, self.socket.send(Message::text(json))).await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(_)) => Err(Gone),
            Err(_) => {
                log!("page_stuck");
                Err(Gone)
            }
        }
    }

    /// The next message; `None` for the ones that only keep the connection alive.
    async fn read_text(&mut self) -> Result<Option<String>, Stop> {
        match self.socket.next().await {
            Some(Ok(Message::Text(text))) => Ok(Some(text.as_str().to_owned())),
            Some(Ok(Message::Ping(_) | Message::Pong(_))) => Ok(None),
            Some(Ok(Message::Close(_))) | None => Err(Stop::Gone),
            Some(Ok(_)) => Err(CloseCode::Malformed.into()),
            Some(Err(WsError::Capacity(_))) => Err(CloseCode::TooLarge.into()),
            Some(Err(_)) => Err(Stop::Gone),
        }
    }

    async fn answer(&self, text: &str, outbox: &Outbox) -> Result<Answer, Stop> {
        let message = match serde_json::from_str::<PageMessage>(text) {
            Ok(message) => message,
            Err(_) => return refuse_unreadable(text).map(Answer::Say),
        };
        let stop = matches!(message, PageMessage::BridgeStop { .. });
        let (id, result) = self.perform(message, outbox).await;
        let message = result.unwrap_or_else(|Refusal(code, message)| BridgeMessage::Error {
            id,
            code,
            message,
        });
        Ok(if stop {
            Answer::Stop(message)
        } else {
            Answer::Say(message)
        })
    }

    async fn perform(
        &self,
        message: PageMessage,
        outbox: &Outbox,
    ) -> (Option<u64>, Result<BridgeMessage, Refusal>) {
        let shared = &self.shared;
        let origin = self.origin;
        match message {
            PageMessage::Hello { .. } | PageMessage::Prove { .. } => (
                None,
                Err(Refusal::new(
                    ErrorCode::InvalidRequest,
                    "the handshake is over",
                )),
            ),
            PageMessage::PassphraseSet {
                id,
                passphrase,
                remember,
            } => (
                Some(id),
                self.set_passphrase(&passphrase, remember)
                    .await
                    .map(|()| BridgeMessage::Ok { id }),
            ),
            PageMessage::PassphraseForget { id } => (
                Some(id),
                game::command(&shared.commands, |done| Command::Forget { done })
                    .await
                    .map(|()| BridgeMessage::Ok { id })
                    .map_err(credential_failed),
            ),
            PageMessage::Subscribe { id, paths } => (
                Some(id),
                parse_paths(&paths).map(|paths| {
                    outbox.subscribe(paths);
                    BridgeMessage::Ok { id }
                }),
            ),
            PageMessage::StorePut { id, mode, record } => (
                Some(id),
                shared
                    .blocking(move |shared| shared.change(|store| store.put(origin, mode, record)))
                    .await
                    .map(|put| BridgeMessage::StorePutDone {
                        id,
                        outcome: put.outcome,
                        version: put.version,
                        written_by: put.written_by,
                        next: put.next,
                    })
                    .map_err(Into::into),
            ),
            PageMessage::StoreRead {
                id,
                kinds,
                epoch,
                after,
                limit,
            } => (
                Some(id),
                shared
                    .blocking(move |shared| {
                        shared.store.read(&kinds, epoch.as_deref(), after, limit)
                    })
                    .await
                    .map(|page| BridgeMessage::StorePage {
                        id,
                        epoch: page.epoch,
                        reset: page.reset,
                        records: page.records,
                        next: page.next,
                        more: page.more,
                    })
                    .map_err(Into::into),
            ),
            PageMessage::StoreDelete {
                id,
                kind,
                record_id,
            } => (
                Some(id),
                shared
                    .blocking(move |shared| shared.change(|store| store.delete(&kind, &record_id)))
                    .await
                    .map(|()| BridgeMessage::Ok { id })
                    .map_err(Into::into),
            ),
            PageMessage::StoreDeleteKind { id, kind } => (
                Some(id),
                shared
                    .blocking(move |shared| shared.change(|store| store.delete_kind(&kind)))
                    .await
                    .map(|()| BridgeMessage::Ok { id })
                    .map_err(Into::into),
            ),
            PageMessage::StoreDeleteAll { id } => (
                Some(id),
                shared
                    .blocking(|shared| shared.change(crate::store::Store::delete_all))
                    .await
                    .map(|()| BridgeMessage::Ok { id })
                    .map_err(Into::into),
            ),
            PageMessage::PairingList { id } => (
                Some(id),
                Ok(BridgeMessage::PairingPage {
                    id,
                    pairings: shared.pairings().list(origin),
                }),
            ),
            PageMessage::PairingRevoke { id, pairing_id } => {
                let revoked = shared
                    .blocking(move |shared| shared.pairings().revoke(origin, &pairing_id))
                    .await;
                shared.pairings_changed();
                let result = match revoked {
                    Ok(true) => Ok(BridgeMessage::Ok { id }),
                    Ok(false) => Err(Refusal::new(ErrorCode::NotFound, "no such pairing")),
                    Err(error) => {
                        log!("pairing_not_saved", "{}", error.kind());
                        Err(Refusal::new(ErrorCode::StoreFailed, "the store failed"))
                    }
                };
                (Some(id), result)
            }
            PageMessage::BridgeStop { id } => (Some(id), Ok(BridgeMessage::Ok { id })),
        }
    }

    async fn set_passphrase(&self, text: &str, remember: bool) -> Result<(), Refusal> {
        let invalid = |message: String| Refusal::new(ErrorCode::InvalidPassphrase, message);
        let passphrase = Passphrase::parse(text)
            .map_err(|error| invalid(error.to_string()))?
            .ok_or_else(|| invalid("the passphrase is empty".to_owned()))?;
        let remember = remember.then(|| text.trim().to_owned());
        game::command(&self.shared.commands, |done| Command::Set {
            passphrase,
            remember,
            done,
        })
        .await
        .map_err(credential_failed)
    }
}

enum Answer {
    Say(BridgeMessage),
    /// Say it and stop the bridge.
    Stop(BridgeMessage),
}

fn credential_failed(error: crate::VaultError) -> Refusal {
    Refusal::new(ErrorCode::CredentialFailed, error.to_string())
}

/// An unknown type and a wrong shape are answered; anything else is not this protocol.
fn refuse_unreadable(text: &str) -> Result<BridgeMessage, Stop> {
    let value: Value = serde_json::from_str(text).map_err(|_| CloseCode::Malformed)?;
    let name = value["type"].as_str().ok_or(CloseCode::Malformed)?;
    let (code, message) = if PageMessage::TYPES.contains(&name) {
        (
            ErrorCode::InvalidRequest,
            "the message has not the shape of its type",
        )
    } else {
        (ErrorCode::UnknownType, "the type is not known")
    };
    Ok(BridgeMessage::Error {
        id: value["id"].as_u64(),
        code,
        message: message.to_owned(),
    })
}

fn parse_paths(paths: &[String]) -> Result<Vec<FieldPath>, Refusal> {
    if paths.len() > limits::PATHS {
        return Err(Refusal::new(ErrorCode::LimitExceeded, "too many paths"));
    }
    let mut parsed: Vec<FieldPath> = Vec::with_capacity(paths.len());
    for (index, path) in paths.iter().enumerate() {
        let path = FieldPath::parse(path).map_err(|error| {
            let code = match error {
                PathError::TooLong => ErrorCode::LimitExceeded,
                PathError::Personal(_) => ErrorCode::PersonalField,
                _ => ErrorCode::UnknownPath,
            };
            Refusal::new(code, format!("path {index}: {error}"))
        })?;
        if !parsed.contains(&path) {
            parsed.push(path);
        }
    }
    Ok(parsed)
}
