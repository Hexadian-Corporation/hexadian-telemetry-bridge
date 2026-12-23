use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{Bytes, Origin, Record, StoredRecord};

/// A message from the page.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum PageMessage {
    /// First message: who the page is and what it speaks.
    #[serde(rename = "hello")]
    Hello {
        /// Versions, in the order the page prefers.
        versions: Vec<u32>,
        /// The pairing it wants to use.
        pairing_id: Bytes<16>,
        /// Nonce of the page.
        np: Bytes<32>,
    },
    /// The page proves the key.
    #[serde(rename = "prove")]
    Prove {
        /// Its proof.
        proof: Bytes<32>,
    },
    /// The passphrase of the game.
    #[serde(rename = "passphrase.set")]
    PassphraseSet {
        /// Request number.
        id: u64,
        /// The text the player pasted.
        passphrase: String,
        /// Whether the player chose to keep it on this computer.
        remember: bool,
    },
    /// Forget the passphrase everywhere.
    #[serde(rename = "passphrase.forget")]
    PassphraseForget {
        /// Request number.
        id: u64,
    },
    /// Replace the fields this connection receives.
    #[serde(rename = "subscribe")]
    Subscribe {
        /// Request number.
        id: u64,
        /// Field paths.
        paths: Vec<String>,
    },
    /// Write a record.
    #[serde(rename = "store.put")]
    StorePut {
        /// Request number.
        id: u64,
        /// What to do if it exists.
        mode: PutMode,
        /// The record.
        record: Record,
    },
    /// Read records in the order of their changes.
    #[serde(rename = "store.read")]
    StoreRead {
        /// Request number.
        id: u64,
        /// Kinds to read; all when empty.
        #[serde(default)]
        kinds: Vec<String>,
        /// Epoch of the last answer.
        #[serde(default)]
        epoch: Option<String>,
        /// Cursor of the last answer.
        #[serde(default)]
        after: u64,
        /// Most records to receive.
        limit: usize,
    },
    /// Delete one record.
    #[serde(rename = "store.delete")]
    StoreDelete {
        /// Request number.
        id: u64,
        /// Its kind.
        kind: String,
        /// Its id.
        record_id: String,
    },
    /// Delete every record of a kind.
    #[serde(rename = "store.delete_kind")]
    StoreDeleteKind {
        /// Request number.
        id: u64,
        /// The kind.
        kind: String,
    },
    /// Delete every record.
    #[serde(rename = "store.delete_all")]
    StoreDeleteAll {
        /// Request number.
        id: u64,
    },
    /// List the pairings of this origin.
    #[serde(rename = "pairing.list")]
    PairingList {
        /// Request number.
        id: u64,
    },
    /// Remove a pairing of this origin.
    #[serde(rename = "pairing.revoke")]
    PairingRevoke {
        /// Request number.
        id: u64,
        /// The pairing.
        pairing_id: Bytes<16>,
    },
    /// Stop the bridge.
    #[serde(rename = "bridge.stop")]
    BridgeStop {
        /// Request number.
        id: u64,
    },
}

impl PageMessage {
    /// Every `type` a page can send.
    pub const TYPES: [&str; 13] = [
        "hello",
        "prove",
        "passphrase.set",
        "passphrase.forget",
        "subscribe",
        "store.put",
        "store.read",
        "store.delete",
        "store.delete_kind",
        "store.delete_all",
        "pairing.list",
        "pairing.revoke",
        "bridge.stop",
    ];
}

impl std::fmt::Debug for PageMessage {
    /// Nothing of the content: a message can carry the passphrase or a record.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PageMessage(..)")
    }
}

/// A message from the bridge.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum BridgeMessage {
    /// The bridge proves the key first.
    #[serde(rename = "challenge")]
    Challenge {
        /// The version it chose.
        version: u32,
        /// Nonce of the bridge.
        nb: Bytes<32>,
        /// Its proof.
        proof: Bytes<32>,
    },
    /// The connection is authenticated.
    #[serde(rename = "welcome")]
    Welcome {
        /// Version of this program.
        bridge_version: String,
        /// Tag of the official SDK.
        sdk_tag: String,
        /// Package of the telemetry schema.
        schema: String,
        /// Every path that can be subscribed to.
        signals: Vec<String>,
        /// Whether there is a passphrase.
        passphrase: PassphrasePresence,
        /// Epoch of the store.
        epoch: String,
        /// The store could not be read and started empty.
        #[serde(default)]
        store_recovered: bool,
    },
    /// What happens with the game.
    #[serde(rename = "status")]
    Status {
        /// The state.
        state: State,
        /// Build of the running game, if known.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        game_build: Option<String>,
        /// Tag of the official SDK.
        sdk_tag: String,
        /// Whether a passphrase is kept on this computer.
        #[serde(default)]
        remembered: bool,
    },
    /// The subscribed fields of one telemetry frame.
    #[serde(rename = "frame")]
    Frame {
        /// Number of the frame in this connection.
        n: u64,
        /// When the bridge received it.
        received_at_ms: u64,
        /// Frames discarded since the previous one.
        dropped: u64,
        /// Value of each path the game sent.
        fields: BTreeMap<String, Value>,
    },
    /// A request was done.
    #[serde(rename = "ok")]
    Ok {
        /// Request number.
        id: u64,
    },
    /// A write is on disk.
    #[serde(rename = "store.put.done")]
    StorePutDone {
        /// Request number.
        id: u64,
        /// What happened.
        outcome: PutOutcome,
        /// Version of the record that is there now.
        version: u32,
        /// Who wrote the record that is there now.
        written_by: Origin,
        /// Cursor of the last change of the store.
        next: u64,
    },
    /// Records.
    #[serde(rename = "store.page")]
    StorePage {
        /// Request number.
        id: u64,
        /// Epoch of the store.
        epoch: String,
        /// The reader must discard what it had.
        reset: bool,
        /// The records.
        records: Vec<StoredRecord>,
        /// Cursor to ask for the next ones.
        next: u64,
        /// There are more.
        more: bool,
    },
    /// The store changed.
    #[serde(rename = "store.changed")]
    StoreChanged {
        /// Epoch of the store.
        epoch: String,
        /// Cursor of the last change.
        next: u64,
    },
    /// Pairings of the origin.
    #[serde(rename = "pairing.page")]
    PairingPage {
        /// Request number.
        id: u64,
        /// The pairings.
        pairings: Vec<PairingInfo>,
    },
    /// A request was refused.
    #[serde(rename = "error")]
    Error {
        /// Request number, when it could be read.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<u64>,
        /// Why.
        code: ErrorCode,
        /// For developers.
        message: String,
    },
}

/// One pairing in a list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingInfo {
    /// The pairing.
    pub pairing_id: Bytes<16>,
    /// When it was made.
    pub created_at_ms: u64,
    /// When it was last used.
    pub last_used_at_ms: u64,
}

/// What `store.put` does with an existing record.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PutMode {
    /// Keep the existing one.
    IfAbsent,
    /// Overwrite it.
    Replace,
}

/// What `store.put` did.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PutOutcome {
    /// The record was written.
    Written,
    /// The same content was already there.
    Unchanged,
    /// Another content was there and stays.
    KeptExisting,
}

/// Whether the bridge has a passphrase.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PassphrasePresence {
    /// None.
    Missing,
    /// One, not shown.
    Present,
}

/// State of the connection with the game.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// No passphrase has been given.
    PassphraseMissing,
    /// The game is closed, or its telemetry is off.
    GameUnreachable,
    /// The build of the game is not supported or not known.
    UnsupportedBuild,
    /// Dialling.
    Connecting,
    /// The game has no passphrase yet.
    GamePassphraseUnset,
    /// The game refused the passphrase.
    PassphraseRejected,
    /// The stream is open.
    Streaming,
}

/// Why a request was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    /// The type of the message is not known.
    UnknownType,
    /// The message has not the shape of its type.
    InvalidRequest,
    /// A path is not in the schema or names a whole section.
    UnknownPath,
    /// A path contains a personal field.
    PersonalField,
    /// Something is larger than allowed.
    LimitExceeded,
    /// The passphrase cannot be one of the game.
    InvalidPassphrase,
    /// The record names personal data.
    ForbiddenField,
    /// No room for more records of this origin.
    StoreFull,
    /// The disk refused.
    StoreFailed,
    /// There is no such record or pairing.
    NotFound,
    /// Windows could not keep or delete the passphrase.
    CredentialFailed,
}

/// Codes the bridge closes a connection with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u16)]
pub enum CloseCode {
    /// Message too large.
    TooLarge = 1009,
    /// Not a valid message.
    Malformed = 4400,
    /// Proof refused.
    ProofRefused = 4401,
    /// The bridge does not know the pairing.
    UnknownPairing = 4404,
    /// The handshake took too long.
    HandshakeTimeout = 4408,
    /// No common version.
    NoCommonVersion = 4409,
    /// The pairing was revoked.
    Revoked = 4410,
    /// Too many messages.
    TooManyMessages = 4429,
    /// Too many connections.
    TooManyConnections = 4430,
    /// The bridge is stopping.
    Stopping = 4503,
}
