//! Limits of the protocol, the same for both sides.

use std::time::Duration;

/// Longest message from a page, in bytes.
pub const PAGE_MESSAGE_BYTES: usize = 64 * 1024;
/// Longest message from the bridge, in bytes.
pub const BRIDGE_MESSAGE_BYTES: usize = 1024 * 1024;
/// Open connections.
pub const CONNECTIONS: usize = 16;
/// Open connections of one origin.
pub const CONNECTIONS_PER_ORIGIN: usize = 8;
/// Time to finish the handshake.
pub const HANDSHAKE: Duration = Duration::from_secs(10);
/// Messages per second from a page, on average.
pub const MESSAGES_PER_SECOND: u32 = 50;
/// Messages a page may send at once.
pub const MESSAGE_BURST: u32 = 200;
/// Paths in a subscription.
pub const PATHS: usize = 128;
/// Frames waiting for a slow page.
pub const FRAME_QUEUE: usize = 64;
/// Events carried over from dropped frames.
pub const CARRIED_EVENTS: usize = 256;
/// Time a write to a page may be blocked.
pub const WRITE: Duration = Duration::from_secs(10);
/// Size of the `data` of a record, in bytes of JSON.
pub const RECORD_BYTES: usize = 16 * 1024;
/// Depth of the `data` of a record.
pub const RECORD_DEPTH: usize = 16;
/// Length of the kind of a record and of its provenance.
pub const KIND_CHARS: usize = 64;
/// Length of the id of a record.
pub const RECORD_ID_CHARS: usize = 128;
/// Records written by one origin.
pub const RECORDS_PER_ORIGIN: usize = 50_000;
/// Data written by one origin, in bytes.
pub const STORE_BYTES_PER_ORIGIN: usize = 32 * 1024 * 1024;
/// Consent records written by one origin. They are accepted even when it is full.
pub const CONSENT_RECORDS_PER_ORIGIN: usize = 128;
/// Size of the `data` of a consent record, in bytes of JSON.
pub const CONSENT_BYTES: usize = 1024;
/// Records in one answer.
pub const READ_RECORDS: usize = 500;
/// Pairings kept for one origin.
pub const PAIRINGS_PER_ORIGIN: usize = 8;
/// Pairing links waiting for their page.
pub const PENDING_PAIRINGS: usize = 4;
/// Life of a pairing link, and time without connections after which the bridge exits.
pub const IDLE: Duration = Duration::from_secs(120);
/// Longest time links can keep a bridge without connections alive.
pub const IDLE_TOTAL: Duration = Duration::from_secs(600);
/// Longest pairing link, in bytes.
pub const LINK_BYTES: usize = 512;
