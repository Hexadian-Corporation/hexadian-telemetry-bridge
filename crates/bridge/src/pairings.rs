//! The sites this bridge knows, and the links waiting for their page.

use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    time::Instant,
};

use hexadian_telemetry_protocol::{Bytes, Origin, PairingInfo, handshake::Pairing, limits};
use serde::{Deserialize, Serialize};

use crate::{log, now_ms};

#[derive(Clone, Serialize, Deserialize)]
struct Kept {
    origin: Origin,
    id: Bytes<16>,
    key: Bytes<32>,
    created_at_ms: u64,
    last_used_at_ms: u64,
}

struct Pending {
    origin: Origin,
    pairing: Pairing,
    since: Instant,
}

/// The pairings of this user.
pub struct Pairings {
    path: PathBuf,
    kept: Vec<Kept>,
    pending: Vec<Pending>,
}

impl Pairings {
    /// Reads the file. One that cannot be understood counts as empty: the sites pair again.
    pub fn open(path: &Path) -> io::Result<Self> {
        let kept = match fs::read(path) {
            Ok(json) => serde_json::from_slice(&json).unwrap_or_else(|error| {
                log!("pairings_damaged", "{error}");
                Vec::new()
            }),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(error),
        };
        Ok(Self {
            path: path.to_owned(),
            kept,
            pending: Vec::new(),
        })
    }

    /// Expects a page of this origin with this secret. The same link again changes nothing: it works
    /// once.
    pub fn expect(&mut self, origin: Origin, secret: &Bytes<32>, now: Instant) {
        self.expire(now);
        let pairing = Pairing::from_secret(secret);
        let waiting = self
            .pending
            .iter()
            .any(|pending| pending.origin == origin && pending.pairing.id == pairing.id);
        if waiting || self.is_kept(origin, &pairing.id) {
            return;
        }
        if self.pending.len() == limits::PENDING_PAIRINGS {
            self.pending.remove(0);
        }
        self.pending.push(Pending {
            origin,
            pairing,
            since: now,
        });
    }

    /// Finds a kept or expected pairing of this origin.
    pub fn find(&mut self, origin: Origin, id: &Bytes<16>, now: Instant) -> Option<Pairing> {
        self.expire(now);
        let kept = self
            .kept
            .iter()
            .find(|kept| kept.origin == origin && kept.id == *id)
            .map(|kept| Pairing {
                id: kept.id,
                key: kept.key,
            });
        kept.or_else(|| {
            self.pending
                .iter()
                .find(|pending| pending.origin == origin && pending.pairing.id == *id)
                .map(|pending| pending.pairing.clone())
        })
    }

    /// Records that a page proved this pairing. `false` if it is gone since it was found.
    pub fn used(&mut self, origin: Origin, id: &Bytes<16>, now: Instant) -> io::Result<bool> {
        self.expire(now);
        let at = now_ms();
        if let Some(kept) = self
            .kept
            .iter_mut()
            .find(|kept| kept.origin == origin && kept.id == *id)
        {
            kept.last_used_at_ms = at;
        } else if let Some(index) = self
            .pending
            .iter()
            .position(|pending| pending.origin == origin && pending.pairing.id == *id)
        {
            let pairing = self.pending.remove(index).pairing;
            self.make_room(origin);
            self.kept.push(Kept {
                origin,
                id: pairing.id,
                key: pairing.key,
                created_at_ms: at,
                last_used_at_ms: at,
            });
        } else {
            return Ok(false);
        }
        self.write(&self.kept)?;
        Ok(true)
    }

    /// Whether an origin still has this pairing.
    pub fn is_kept(&self, origin: Origin, id: &Bytes<16>) -> bool {
        self.kept
            .iter()
            .any(|kept| kept.origin == origin && kept.id == *id)
    }

    /// The pairings of an origin.
    pub fn list(&self, origin: Origin) -> Vec<PairingInfo> {
        self.kept
            .iter()
            .filter(|kept| kept.origin == origin)
            .map(|kept| PairingInfo {
                pairing_id: kept.id,
                created_at_ms: kept.created_at_ms,
                last_used_at_ms: kept.last_used_at_ms,
            })
            .collect()
    }

    /// Removes a pairing of an origin; `false` if it has no such pairing.
    pub fn revoke(&mut self, origin: Origin, id: &Bytes<16>) -> io::Result<bool> {
        if !self.is_kept(origin, id) {
            return Ok(false);
        }
        let mut left = self.kept.clone();
        left.retain(|kept| kept.origin != origin || kept.id != *id);
        // Written first: one that is gone only from memory would be back after a restart, and the
        // page could not ask again.
        self.write(&left)?;
        self.kept = left;
        Ok(true)
    }

    fn make_room(&mut self, origin: Origin) {
        let of_origin = || {
            self.kept
                .iter()
                .enumerate()
                .filter(|(_, k)| k.origin == origin)
        };
        if of_origin().count() < limits::PAIRINGS_PER_ORIGIN {
            return;
        }
        if let Some((oldest, _)) = of_origin().min_by_key(|(_, kept)| kept.last_used_at_ms) {
            self.kept.remove(oldest);
        }
    }

    fn expire(&mut self, now: Instant) {
        self.pending
            .retain(|pending| now.saturating_duration_since(pending.since) < limits::IDLE);
    }

    fn write(&self, kept: &[Kept]) -> io::Result<()> {
        let new = self.path.with_extension("new");
        let mut file = fs::File::create(&new)?;
        file.write_all(&serde_json::to_vec(kept)?)?;
        // Without this, a power cut could bring a revoked pairing back or leave an empty file.
        file.sync_all()?;
        drop(file);
        fs::rename(&new, &self.path)
    }
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    const HAULING: Origin = Origin::Hauling;
    const BLUEPRINTS: Origin = Origin::Blueprints;

    fn secret(n: u8) -> (Bytes<32>, Bytes<16>) {
        let secret = Bytes([n; 32]);
        (secret, Pairing::from_secret(&secret).id)
    }

    fn open(dir: &TempDir) -> Pairings {
        Pairings::open(&dir.path().join("pairings.json")).expect("opens")
    }

    #[test]
    fn a_link_becomes_a_pairing_of_its_own_origin_only() {
        let dir = TempDir::new().expect("dir");
        let mut pairings = open(&dir);
        let now = Instant::now();
        let (secret, id) = secret(1);
        pairings.expect(HAULING, &secret, now);
        assert!(pairings.find(BLUEPRINTS, &id, now).is_none());
        assert!(!pairings.used(BLUEPRINTS, &id, now).expect("saves"));
        assert!(pairings.find(HAULING, &id, now).is_some());
        assert!(pairings.used(HAULING, &id, now).expect("saves"));
        assert!(pairings.pending.is_empty());

        let mut pairings = open(&dir);
        assert!(pairings.find(HAULING, &id, now).is_some());
        assert_eq!(pairings.list(HAULING).len(), 1);
        assert!(pairings.list(BLUEPRINTS).is_empty());
        assert!(!pairings.revoke(BLUEPRINTS, &id).expect("saves"));
        assert!(pairings.revoke(HAULING, &id).expect("saves"));
        assert!(open(&dir).find(HAULING, &id, now).is_none());
    }

    #[test]
    fn a_revocation_that_cannot_be_saved_fails_and_can_be_repeated() {
        let dir = TempDir::new().expect("dir");
        let mut pairings = open(&dir);
        let (secret, id) = secret(1);
        pairings.expect(HAULING, &secret, Instant::now());
        assert!(pairings.used(HAULING, &id, Instant::now()).expect("saves"));
        // A folder with the name of the new file does not let it be written.
        let obstacle = dir.path().join("pairings.new");
        fs::create_dir(&obstacle).expect("a folder");
        assert!(pairings.revoke(HAULING, &id).is_err());
        assert!(pairings.is_kept(HAULING, &id));
        fs::remove_dir(&obstacle).expect("removed");
        assert!(pairings.revoke(HAULING, &id).expect("saves"));
        assert!(open(&dir).list(HAULING).is_empty());
    }

    #[test]
    fn links_expire_and_are_few() {
        let dir = TempDir::new().expect("dir");
        let mut pairings = open(&dir);
        let now = Instant::now();
        for n in 0..5 {
            pairings.expect(HAULING, &secret(n).0, now);
        }
        assert!(pairings.find(HAULING, &secret(0).1, now).is_none());
        assert!(pairings.find(HAULING, &secret(4).1, now).is_some());
        let later = now + limits::IDLE;
        assert!(pairings.find(HAULING, &secret(4).1, later).is_none());
        assert!(!pairings.used(HAULING, &secret(4).1, later).expect("saves"));
    }

    #[test]
    fn a_link_opened_twice_works_once() {
        let dir = TempDir::new().expect("dir");
        let mut pairings = open(&dir);
        let now = Instant::now();
        let (secret, id) = secret(1);
        pairings.expect(HAULING, &secret, now);
        pairings.expect(HAULING, &secret, now);
        assert!(pairings.used(HAULING, &id, now).expect("saves"));
        pairings.expect(HAULING, &secret, now);
        assert!(pairings.revoke(HAULING, &id).expect("saves"));
        assert!(pairings.find(HAULING, &id, now).is_none());
        assert!(!pairings.used(HAULING, &id, now).expect("saves"));
    }

    #[test]
    fn the_least_used_pairing_of_the_same_origin_makes_room() {
        let dir = TempDir::new().expect("dir");
        let mut pairings = open(&dir);
        let now = Instant::now();
        let mut pair = |origin, n| {
            let (secret, id) = secret(n);
            pairings.expect(origin, &secret, now);
            assert!(pairings.used(origin, &id, now).expect("saves"));
        };
        pair(BLUEPRINTS, 100);
        for n in 0..8 {
            pair(HAULING, n);
        }
        for kept in &mut pairings.kept {
            kept.last_used_at_ms = match kept.id {
                id if id == secret(100).1 => 0,
                id if id == secret(3).1 => 1,
                _ => 2,
            };
        }
        let (ninth, id) = secret(9);
        pairings.expect(HAULING, &ninth, now);
        assert!(pairings.used(HAULING, &id, now).expect("saves"));
        assert_eq!(pairings.list(HAULING).len(), limits::PAIRINGS_PER_ORIGIN);
        assert_eq!(pairings.list(BLUEPRINTS).len(), 1);
        assert!(!pairings.is_kept(HAULING, &secret(3).1));
        assert!(pairings.is_kept(HAULING, &secret(0).1));
    }

    #[test]
    fn a_damaged_file_only_loses_the_pairings() {
        let dir = TempDir::new().expect("dir");
        fs::write(dir.path().join("pairings.json"), "{").expect("writes");
        assert!(open(&dir).list(HAULING).is_empty());
    }
}
