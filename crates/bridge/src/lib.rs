//! The bridge between the telemetry of Star Citizen and the Hexadian web applications.
//!
//! `docs/protocol.md` describes what it does and why. It only reads the game, only listens and dials
//! on `127.0.0.1`, derives nothing and uploads nothing.

mod game;
mod host;
mod hub;
mod pairings;
mod server;
mod session;
mod store;
mod vault;
#[cfg(windows)]
pub mod welcome;
#[cfg(windows)]
pub mod windows;

pub use host::{Host, Listener};
pub use server::{Arrival, Bridge, Config, StartError};
pub use vault::{Vault, VaultError};

use std::time::{SystemTime, UNIX_EPOCH};

/// Writes one line to standard error. Never pass it a received value, a passphrase, a key or a link.
macro_rules! log {
    ($event:literal) => { eprintln!("{}", $event) };
    ($event:literal, $($detail:tt)+) => { eprintln!("{}: {}", $event, format_args!($($detail)+)) };
}
pub(crate) use log;

pub(crate) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| {
            u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
        })
}

/// Random bytes of the operating system.
pub(crate) fn random<const N: usize>() -> [u8; N] {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).expect("the system gives random bytes");
    bytes
}
