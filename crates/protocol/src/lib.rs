//! What the bridge and a Hexadian web page say to each other. `docs/protocol.md` explains it.
//!
//! This crate only describes and checks: it opens nothing, stores nothing and has no clock or source
//! of randomness, so it also builds for WebAssembly.

mod bytes;
pub mod handshake;
pub mod limits;
mod link;
mod message;
mod origin;
mod record;

pub use bytes::Bytes;
pub use link::{LINK_SCHEME, Link, LinkError};
pub use message::{
    BridgeMessage, CloseCode, ErrorCode, PageMessage, PairingInfo, PassphrasePresence, PutMode,
    PutOutcome, State,
};
pub use origin::Origin;
pub use record::{CONSENT_KIND, Record, RecordError, StoredRecord};

/// Port of the bridge on `127.0.0.1`.
pub const PORT: u16 = 42942;
/// Path of the WebSocket.
pub const PATH: &str = "/v1";
/// Versions this code speaks, the preferred one first.
pub const VERSIONS: [u32; 1] = [1];
