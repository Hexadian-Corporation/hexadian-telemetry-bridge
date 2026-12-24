//! The one store of derived records of this Windows user.

use std::{
    collections::HashMap,
    fs, io,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard, PoisonError},
};

use hexadian_telemetry_protocol::{
    CONSENT_KIND, Origin, PutMode, PutOutcome, Record, RecordError, StoredRecord, limits,
};
use redb::{
    Database, ReadableDatabase, ReadableTable, ReadableTableMetadata, TableDefinition,
    WriteTransaction, backends::InMemoryBackend,
};

use crate::{log, now_ms, random};

/// `(kind, id)` to the JSON of a [`StoredRecord`].
const RECORDS: TableDefinition<(&str, &str), &[u8]> = TableDefinition::new("records");
/// Cursor to `(kind, id)`.
const ORDER: TableDefinition<u64, (&str, &str)> = TableDefinition::new("order");
/// `epoch`, `cursor` and, until a page knows that the file was replaced, `replaced`.
const META: TableDefinition<&str, &str> = TableDefinition::new("meta");

/// Answers stay under the limit of a message with room for the rest of it.
const PAGE_BYTES: usize = limits::BRIDGE_MESSAGE_BYTES * 3 / 4;

/// Why the store did not do something.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    /// The record itself is refused.
    #[error(transparent)]
    Record(#[from] RecordError),
    /// No room for this origin.
    #[error("no room for more records of this origin")]
    Full,
    /// No such record.
    #[error("no such record")]
    NotFound,
    /// The store cannot be used now: another program has it, or the disk refuses.
    #[error("the store cannot be used: {0}")]
    Unavailable(String),
    /// The content of the file is not a store of this program. Only this one replaces the file.
    #[error("the store is damaged: {0}")]
    Damaged(String),
}

impl From<io::Error> for StoreError {
    fn from(error: io::Error) -> Self {
        Self::Unavailable(error.to_string())
    }
}

impl From<serde_json::Error> for StoreError {
    fn from(error: serde_json::Error) -> Self {
        Self::Damaged(error.to_string())
    }
}

impl From<redb::TransactionError> for StoreError {
    fn from(error: redb::TransactionError) -> Self {
        match error {
            redb::TransactionError::Storage(error) => error.into(),
            _ => Self::Unavailable(error.to_string()),
        }
    }
}

impl From<redb::CommitError> for StoreError {
    fn from(error: redb::CommitError) -> Self {
        match error {
            redb::CommitError::Storage(error) => error.into(),
            _ => Self::Unavailable(error.to_string()),
        }
    }
}

impl From<redb::TableError> for StoreError {
    fn from(error: redb::TableError) -> Self {
        use redb::TableError::{
            Storage, TableIsMultimap, TableIsNotMultimap, TableTypeMismatch, TypeDefinitionChanged,
        };
        match error {
            Storage(error) => error.into(),
            TableIsMultimap(_)
            | TableIsNotMultimap(_)
            | TableTypeMismatch(_)
            | TypeDefinitionChanged(_) => Self::Damaged(error.to_string()),
            _ => Self::Unavailable(error.to_string()),
        }
    }
}

impl From<redb::StorageError> for StoreError {
    fn from(error: redb::StorageError) -> Self {
        use io::ErrorKind::{InvalidData, UnexpectedEof};
        let of_the_content = match &error {
            redb::StorageError::Corrupted(_) => true,
            redb::StorageError::Io(io) => matches!(io.kind(), InvalidData | UnexpectedEof),
            _ => false,
        };
        if of_the_content {
            Self::Damaged(error.to_string())
        } else {
            Self::Unavailable(error.to_string())
        }
    }
}

impl From<redb::DatabaseError> for StoreError {
    fn from(error: redb::DatabaseError) -> Self {
        match error {
            redb::DatabaseError::Storage(error) => error.into(),
            redb::DatabaseError::UpgradeRequired(_) => Self::Damaged(error.to_string()),
            _ => Self::Unavailable(error.to_string()),
        }
    }
}

/// What `put` did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Put {
    /// The outcome.
    pub outcome: PutOutcome,
    /// Version of the record that is there now.
    pub version: u32,
    /// Writer of the record that is there now.
    pub written_by: Origin,
    /// Cursor of the last change.
    pub next: u64,
}

/// What `read` found.
#[derive(Clone, Debug, PartialEq)]
pub struct Page {
    /// The epoch now.
    pub epoch: String,
    /// The reader must discard what it had.
    pub reset: bool,
    /// The records, in the order of their changes.
    pub records: Vec<StoredRecord>,
    /// Where to go on.
    pub next: u64,
    /// There are more.
    pub more: bool,
}

/// How much one origin has written.
#[derive(Clone, Copy, Default)]
struct Usage {
    records: usize,
    bytes: usize,
    consents: usize,
}

struct Inner {
    db: Database,
    epoch: String,
    cursor: u64,
    usage: HashMap<Origin, Usage>,
    /// The file could not be made again after deleting everything; there is nothing to use.
    lost: bool,
}

/// The store. Its methods write to disk before they return, so call them outside the async tasks.
pub struct Store {
    path: PathBuf,
    inner: Mutex<Inner>,
}

impl Store {
    /// Opens the file, or starts a new one. A file that is only busy is never replaced: that would
    /// destroy good records.
    pub fn open(path: &Path) -> Result<Self, StoreError> {
        let inner = match load(path) {
            Err(StoreError::Damaged(detail)) => {
                log!("store_damaged", "{detail}");
                fs::remove_file(path)?;
                let inner = load(path)?;
                inner.set_replaced(true)?;
                inner
            }
            result => result?,
        };
        Ok(Self {
            path: path.to_owned(),
            inner: Mutex::new(inner),
        })
    }

    /// Whether a damaged file was replaced and no page knows yet, in this run or an earlier one.
    pub fn is_replaced(&self) -> Result<bool, StoreError> {
        let read = self.usable()?.db.begin_read()?;
        Ok(read.open_table(META)?.get("replaced")?.is_some())
    }

    /// Records that a page knows it.
    pub fn replacement_told(&self) -> Result<(), StoreError> {
        self.usable()?.set_replaced(false)
    }

    /// The epoch and the cursor of the last change.
    pub fn position(&self) -> (String, u64) {
        let inner = self.lock();
        (inner.epoch.clone(), inner.cursor)
    }

    /// Writes a record.
    pub fn put(&self, origin: Origin, mode: PutMode, record: Record) -> Result<Put, StoreError> {
        record.check()?;
        let mut inner = self.usable()?;
        let existing = inner.get(&record.kind, &record.id)?;
        if let Some(existing) = &existing {
            let same = existing.record == record;
            if same || mode == PutMode::IfAbsent {
                return Ok(Put {
                    outcome: if same {
                        PutOutcome::Unchanged
                    } else {
                        PutOutcome::KeptExisting
                    },
                    version: existing.record.version,
                    written_by: existing.written_by,
                    next: inner.cursor,
                });
            }
        }
        inner.make_room(origin, &record, existing.as_ref())?;

        let stored = StoredRecord {
            written_by: origin,
            updated_at_ms: now_ms(),
            cursor: inner.cursor + 1,
            record,
        };
        let key = (stored.record.kind.as_str(), stored.record.id.as_str());
        let write = inner.db.begin_write()?;
        {
            let mut order = write.open_table(ORDER)?;
            if let Some(existing) = &existing {
                order.remove(existing.cursor)?;
            }
            order.insert(stored.cursor, key)?;
            write
                .open_table(RECORDS)?
                .insert(key, serde_json::to_vec(&stored)?.as_slice())?;
            // Kept apart from the records: after deleting the last one, its cursor is not used again.
            write
                .open_table(META)?
                .insert("cursor", stored.cursor.to_string().as_str())?;
        }
        write.commit()?;

        if let Some(existing) = &existing {
            inner.count(&Entry::of(existing), false);
        }
        inner.count(&Entry::of(&stored), true);
        inner.cursor = stored.cursor;
        Ok(Put {
            outcome: PutOutcome::Written,
            version: stored.record.version,
            written_by: origin,
            next: stored.cursor,
        })
    }

    /// Reads records changed after a cursor. Another epoch reads from the beginning.
    pub fn read(
        &self,
        kinds: &[String],
        epoch: Option<&str>,
        after: u64,
        limit: usize,
    ) -> Result<Page, StoreError> {
        let inner = self.usable()?;
        let reset = epoch != Some(inner.epoch.as_str());
        let after = if reset { 0 } else { after };
        let limit = limit.clamp(1, limits::READ_RECORDS);
        let mut page = Page {
            epoch: inner.epoch.clone(),
            reset,
            records: Vec::new(),
            next: after.max(inner.cursor),
            more: false,
        };
        let read = inner.db.begin_read()?;
        let records = read.open_table(RECORDS)?;
        let mut bytes = 0;
        for entry in read.open_table(ORDER)?.range(after.saturating_add(1)..)? {
            let (cursor, key) = entry?;
            let key = key.value();
            if !kinds.is_empty() && !kinds.iter().any(|kind| kind == key.0) {
                continue;
            }
            let json = records
                .get(key)?
                .ok_or_else(|| StoreError::Damaged("a record is missing".into()))?;
            bytes += json.value().len();
            if page.records.len() == limit || (bytes > PAGE_BYTES && !page.records.is_empty()) {
                page.more = true;
                page.next = page.records.last().map_or(after, |last| last.cursor);
                break;
            }
            debug_assert!(cursor.value() > after);
            page.records.push(serde_json::from_slice(json.value())?);
        }
        Ok(page)
    }

    /// Deletes one record.
    pub fn delete(&self, kind: &str, id: &str) -> Result<(), StoreError> {
        let mut inner = self.usable()?;
        let record = inner.get(kind, id)?.ok_or(StoreError::NotFound)?;
        inner.remove(&[Entry::of(&record)])
    }

    /// Deletes every record of a kind.
    pub fn delete_kind(&self, kind: &str) -> Result<(), StoreError> {
        let mut inner = self.usable()?;
        let found: Vec<Entry> = {
            let read = inner.db.begin_read()?;
            let mut found = Vec::new();
            for entry in read.open_table(RECORDS)?.range((kind, "")..)? {
                let (key, json) = entry?;
                if key.value().0 != kind {
                    break;
                }
                found.push(Entry::of(&serde_json::from_slice(json.value())?));
            }
            found
        };
        if found.is_empty() {
            return Ok(());
        }
        inner.remove(&found)
    }

    /// Deletes everything, the file included.
    pub fn delete_all(&self) -> Result<(), StoreError> {
        let mut inner = self.lock();
        // The file cannot be deleted while it is open. Until there is another, this one says that
        // nothing can be used and that whoever read before must start again.
        *inner = Inner {
            db: Database::builder().create_with_backend(InMemoryBackend::new())?,
            epoch: random_epoch(),
            cursor: 0,
            usage: HashMap::new(),
            lost: true,
        };
        match fs::remove_file(&self.path) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                *inner = load(&self.path)?;
                Err(error.into())
            }
            _ => {
                *inner = load(&self.path)?;
                Ok(())
            }
        }
    }

    /// The store, opened again if it was lost.
    fn usable(&self) -> Result<MutexGuard<'_, Inner>, StoreError> {
        let mut inner = self.lock();
        if inner.lost {
            *inner = load(&self.path)?;
        }
        Ok(inner)
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        // Every change is one transaction, so a panic leaves nothing half done.
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Inner {
    fn get(&self, kind: &str, id: &str) -> Result<Option<StoredRecord>, StoreError> {
        let read = self.db.begin_read()?;
        let records = read.open_table(RECORDS)?;
        let found = records.get((kind, id))?;
        Ok(found
            .map(|json| serde_json::from_slice(json.value()))
            .transpose()?)
    }

    fn make_room(
        &self,
        origin: Origin,
        record: &Record,
        existing: Option<&StoredRecord>,
    ) -> Result<(), StoreError> {
        let mut usage = self.usage.get(&origin).copied().unwrap_or_default();
        // Consents are few and small, and withdrawing one must always be possible.
        if record.kind == CONSENT_KIND {
            let few = usage.consents < limits::CONSENT_RECORDS_PER_ORIGIN;
            return if existing.is_some() || few {
                Ok(())
            } else {
                Err(StoreError::Full)
            };
        }
        let size = record.data_bytes();
        // A record of the other origin counts for this one from now on, so it is like a new one.
        if let Some(old) = existing.filter(|old| old.written_by == origin) {
            if size <= old.record.data_bytes() {
                return Ok(());
            }
            usage.records = usage.records.saturating_sub(1);
            usage.bytes = usage.bytes.saturating_sub(old.record.data_bytes());
        }
        let fits = usage.records < limits::RECORDS_PER_ORIGIN
            && usage.bytes + size <= limits::STORE_BYTES_PER_ORIGIN;
        if fits { Ok(()) } else { Err(StoreError::Full) }
    }

    fn set_replaced(&self, replaced: bool) -> Result<(), StoreError> {
        let write = self.db.begin_write()?;
        {
            let mut meta = write.open_table(META)?;
            if replaced {
                meta.insert("replaced", "")?;
            } else {
                meta.remove("replaced")?;
            }
        }
        Ok(write.commit()?)
    }

    fn count(&mut self, entry: &Entry, added: bool) {
        let usage = self.usage.entry(entry.written_by).or_default();
        let consent = usize::from(entry.kind == CONSENT_KIND);
        if added {
            usage.records += 1;
            usage.bytes += entry.bytes;
            usage.consents += consent;
        } else {
            usage.records = usage.records.saturating_sub(1);
            usage.bytes = usage.bytes.saturating_sub(entry.bytes);
            usage.consents = usage.consents.saturating_sub(consent);
        }
    }

    /// Removes records and starts a new epoch, so that every reader notices.
    fn remove(&mut self, found: &[Entry]) -> Result<(), StoreError> {
        let write = self.db.begin_write()?;
        let epoch = {
            let mut records = write.open_table(RECORDS)?;
            let mut order = write.open_table(ORDER)?;
            for entry in found {
                records.remove((entry.kind.as_str(), entry.id.as_str()))?;
                order.remove(entry.cursor)?;
            }
            new_epoch(&write)?
        };
        write.commit()?;
        for entry in found {
            self.count(entry, false);
        }
        self.epoch = epoch;
        Ok(())
    }
}

/// What the store needs to count or remove a record, without its content: the content of many records at
/// once may take a hundred times more memory than the file.
struct Entry {
    kind: String,
    id: String,
    cursor: u64,
    written_by: Origin,
    bytes: usize,
}

impl Entry {
    fn of(stored: &StoredRecord) -> Self {
        Self {
            kind: stored.record.kind.clone(),
            id: stored.record.id.clone(),
            cursor: stored.cursor,
            written_by: stored.written_by,
            bytes: stored.record.data_bytes(),
        }
    }
}

fn random_epoch() -> String {
    random::<8>()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn new_epoch(write: &WriteTransaction) -> Result<String, StoreError> {
    let epoch = random_epoch();
    write.open_table(META)?.insert("epoch", epoch.as_str())?;
    Ok(epoch)
}

fn load(path: &Path) -> Result<Inner, StoreError> {
    // Without the check, a file altered by something else could end the program at every start.
    let db = Database::builder()
        .set_check_integrity_on_open(true)
        .create(path)?;
    let write = db.begin_write()?;
    let stored = write
        .open_table(META)?
        .get("epoch")?
        .map(|epoch| epoch.value().to_owned());
    let epoch = match stored {
        Some(epoch) => epoch,
        None => new_epoch(&write)?,
    };
    let cursor = match write.open_table(META)?.get("cursor")? {
        Some(cursor) => cursor
            .value()
            .parse()
            .map_err(|_| StoreError::Damaged("the cursor is not a number".into()))?,
        None => 0,
    };
    let count = write.open_table(RECORDS)?.len()?;
    if write.open_table(ORDER)?.len()? != count {
        return Err(StoreError::Damaged("the order does not match".into()));
    }
    write.commit()?;

    let mut inner = Inner {
        db,
        epoch,
        cursor,
        usage: HashMap::new(),
        lost: false,
    };
    let read = inner.db.begin_read()?;
    for entry in read.open_table(RECORDS)?.iter()? {
        // One at a time: see `Entry`.
        let entry = Entry::of(&serde_json::from_slice(entry?.1.value())?);
        inner.count(&entry, true);
        if entry.cursor > cursor {
            return Err(StoreError::Damaged("a record is after the cursor".into()));
        }
    }
    drop(read);
    Ok(inner)
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};
    use tempfile::TempDir;

    use super::*;

    const HAULING: Origin = Origin::Hauling;
    const BLUEPRINTS: Origin = Origin::Blueprints;

    fn record(kind: &str, id: &str, data: Value) -> Record {
        Record {
            kind: kind.into(),
            id: id.into(),
            version: 1,
            provenance: None,
            data: data.as_object().cloned().expect("an object"),
        }
    }

    fn open(dir: &TempDir) -> Store {
        Store::open(&dir.path().join("store")).expect("opens")
    }

    fn all(store: &Store) -> Page {
        store.read(&[], None, 0, 500).expect("reads")
    }

    /// What the origin uses, as counted now and as counted by whoever opens the file.
    fn usage(store: Store, dir: &TempDir) -> [(usize, usize); 2] {
        let used = |store: &Store| {
            let usage = store.lock().usage.get(&HAULING).copied();
            usage.map_or((0, 0), |usage| (usage.records, usage.bytes))
        };
        let now = used(&store);
        drop(store);
        [now, used(&open(dir))]
    }

    #[test]
    fn the_space_used_is_the_same_after_any_number() {
        let dir = TempDir::new().expect("dir");
        let store = open(&dir);
        // Read back without care, many of these come as their neighbour, three times longer.
        let numbers = |from: i32| -> Value {
            let text: Vec<String> = (from..from + 280)
                .flat_map(|e| [format!("1e-{e}"), format!("7.3e{e}")])
                .collect();
            serde_json::from_str(&format!("{{\"a\":[{}]}}", text.join(","))).expect("JSON")
        };
        let mut bytes = 0;
        for from in [1, 20, 2, 21] {
            let record = record("a", "1", numbers(from));
            bytes = record.data_bytes();
            store
                .put(HAULING, PutMode::Replace, record)
                .expect("written");
        }
        assert_eq!(usage(store, &dir), [(1, bytes); 2]);
        let store = open(&dir);
        store.delete_kind("a").expect("deleted");
        assert_eq!(usage(store, &dir), [(0, 0); 2]);
    }

    #[test]
    fn a_record_survives_closing_and_keeps_its_writer() {
        let dir = TempDir::new().expect("dir");
        let store = open(&dir);
        let put = store
            .put(
                HAULING,
                PutMode::IfAbsent,
                record("a", "1", json!({"x": 1})),
            )
            .expect("writes");
        assert_eq!(put.outcome, PutOutcome::Written);
        let epoch = store.position().0;
        drop(store);

        let store = open(&dir);
        assert_eq!(store.position(), (epoch, put.next));
        let page = all(&store);
        assert_eq!(page.records.len(), 1);
        assert_eq!(page.records[0].written_by, HAULING);
        assert_eq!(page.records[0].record.data["x"], 1);
    }

    #[test]
    fn writing_twice_changes_nothing_and_says_so() {
        let dir = TempDir::new().expect("dir");
        let store = open(&dir);
        let one = record("a", "1", json!({"x": 1}));
        let first = store
            .put(HAULING, PutMode::IfAbsent, one.clone())
            .expect("writes");
        for mode in [PutMode::IfAbsent, PutMode::Replace] {
            let again = store.put(BLUEPRINTS, mode, one.clone()).expect("answers");
            assert_eq!(again.outcome, PutOutcome::Unchanged);
            assert_eq!(again.written_by, HAULING);
            assert_eq!(again.next, first.next);
        }
        let mut two = record("a", "1", json!({"x": 2}));
        two.version = 2;
        let kept = store
            .put(BLUEPRINTS, PutMode::IfAbsent, two.clone())
            .expect("answers");
        assert_eq!(
            (kept.outcome, kept.version, kept.written_by),
            (PutOutcome::KeptExisting, 1, HAULING)
        );
        let replaced = store
            .put(BLUEPRINTS, PutMode::Replace, two)
            .expect("writes");
        assert_eq!(
            (replaced.outcome, replaced.version, replaced.written_by),
            (PutOutcome::Written, 2, BLUEPRINTS)
        );
        assert_eq!(all(&store).records.len(), 1);
    }

    #[test]
    fn reading_goes_on_from_the_cursor_in_order_of_change() {
        let dir = TempDir::new().expect("dir");
        let store = open(&dir);
        for id in ["1", "2", "3"] {
            store
                .put(HAULING, PutMode::Replace, record("a", id, json!({})))
                .expect("writes");
        }
        store
            .put(HAULING, PutMode::Replace, record("a", "1", json!({"n": 1})))
            .expect("writes");
        let ids = |page: &Page| -> Vec<String> {
            page.records.iter().map(|r| r.record.id.clone()).collect()
        };
        let first = store.read(&[], None, 0, 2).expect("reads");
        assert_eq!(
            (ids(&first), first.more, first.reset),
            (vec!["2".into(), "3".into()], true, true)
        );
        let rest = store
            .read(&[], Some(&first.epoch), first.next, 2)
            .expect("reads");
        assert_eq!(
            (ids(&rest), rest.more, rest.reset),
            (vec!["1".to_owned()], false, false)
        );
        assert_eq!(rest.next, store.position().1);

        let none = store
            .read(&["other".into()], Some(&first.epoch), 0, 10)
            .expect("reads");
        assert!(none.records.is_empty() && !none.more);
    }

    #[test]
    fn a_page_of_large_records_is_split() {
        let dir = TempDir::new().expect("dir");
        let store = open(&dir);
        let large = "x".repeat(limits::RECORD_BYTES - 20);
        for id in 0..60 {
            store
                .put(
                    HAULING,
                    PutMode::Replace,
                    record("a", &id.to_string(), json!({"d": large})),
                )
                .expect("writes");
        }
        let page = all(&store);
        assert!(page.more && page.records.len() > 30 && page.records.len() < 60);
        assert!(
            serde_json::to_vec(&page.records).expect("json").len() < limits::BRIDGE_MESSAGE_BYTES
        );
    }

    #[test]
    fn a_removal_makes_readers_start_again() {
        let dir = TempDir::new().expect("dir");
        let store = open(&dir);
        for (kind, id) in [("a", "1"), ("a", "2"), ("ab", "1"), ("b", "1")] {
            store
                .put(HAULING, PutMode::Replace, record(kind, id, json!({})))
                .expect("writes");
        }
        let before = store.position();
        store.delete("a", "1").expect("deletes");
        let page = store
            .read(&[], Some(&before.0), before.1, 10)
            .expect("reads");
        assert!(page.reset);
        assert_eq!(page.records.len(), 3);
        assert!(matches!(store.delete("a", "1"), Err(StoreError::NotFound)));

        store.delete_kind("a").expect("deletes");
        assert_eq!(all(&store).records.len(), 2);
        let epoch = store.position().0;
        store.delete_kind("a").expect("nothing to delete");
        assert_eq!(store.position().0, epoch);
    }

    #[test]
    fn deleting_everything_leaves_no_trace_in_the_file() {
        let dir = TempDir::new().expect("dir");
        let store = open(&dir);
        store
            .put(
                HAULING,
                PutMode::Replace,
                record("a", "1", json!({"x": "canary"})),
            )
            .expect("writes");
        let epoch = store.position().0;
        store.delete_all().expect("deletes");
        assert_ne!(store.position().0, epoch);
        assert!(all(&store).records.is_empty());
        store
            .put(HAULING, PutMode::Replace, record("a", "2", json!({})))
            .expect("still writes");
        drop(store);
        let bytes = fs::read(dir.path().join("store")).expect("the file");
        assert!(!bytes.windows(6).any(|window| window == b"canary"));
        assert_eq!(fs::read_dir(dir.path()).expect("dir").count(), 1);
    }

    #[test]
    fn a_damaged_file_is_replaced_and_said() {
        let dir = TempDir::new().expect("dir");
        let path = dir.path().join("store");
        fs::write(&path, b"not a store, but long enough to look at").expect("writes");
        let store = open(&dir);
        assert!(store.is_replaced().expect("reads"));
        store
            .put(HAULING, PutMode::Replace, record("a", "1", json!({})))
            .expect("writes");
        drop(store);
        // Nobody knew before it closed, so it is still to be said.
        let store = open(&dir);
        assert!(store.is_replaced().expect("reads"));
        store.replacement_told().expect("writes");
        drop(store);
        let store = open(&dir);
        assert!(!store.is_replaced().expect("reads"));
        assert_eq!(all(&store).records.len(), 1);
    }

    #[test]
    fn damage_inside_the_file_is_found_and_not_a_crash() {
        let dir = TempDir::new().expect("dir");
        let path = dir.path().join("store");
        let store = open(&dir);
        assert!(!store.is_replaced().expect("reads"));
        for id in 0..50 {
            let data = json!({"d": "canary".repeat(50)});
            store
                .put(
                    HAULING,
                    PutMode::Replace,
                    record("a", &id.to_string(), data),
                )
                .expect("writes");
        }
        drop(store);
        let mut bytes = fs::read(&path).expect("the file");
        let places: Vec<usize> = (0..bytes.len() - 6)
            .filter(|at| &bytes[*at..*at + 6] == b"canary")
            .collect();
        assert!(!places.is_empty());
        for at in places {
            // Every record is still valid JSON: only the check of the whole file sees it.
            bytes[at] = b'X';
        }
        fs::write(&path, bytes).expect("writes");
        let store = open(&dir);
        assert!(store.is_replaced().expect("reads"));
        assert!(all(&store).records.is_empty());
    }

    #[test]
    fn only_what_speaks_of_the_content_is_damage() {
        use redb::{CommitError, DatabaseError, StorageError, TableError, TransactionError};
        let io = |kind: io::ErrorKind| StorageError::Io(kind.into());
        let errors: [fn(StorageError) -> StoreError; 5] = [
            |error| error.into(),
            |error| DatabaseError::Storage(error).into(),
            |error| TransactionError::Storage(error).into(),
            |error| TableError::Storage(error).into(),
            |error| CommitError::Storage(error).into(),
        ];
        for of in errors {
            for kind in [
                io::ErrorKind::StorageFull,
                io::ErrorKind::PermissionDenied,
                io::ErrorKind::Other,
            ] {
                assert!(matches!(of(io(kind)), StoreError::Unavailable(_)), "{kind}");
            }
            for error in [
                io(io::ErrorKind::InvalidData),
                io(io::ErrorKind::UnexpectedEof),
                StorageError::Corrupted("x".into()),
            ] {
                assert!(matches!(of(error), StoreError::Damaged(_)));
            }
        }
        for error in [
            DatabaseError::DatabaseAlreadyOpen,
            DatabaseError::LockProtocolMismatch,
            DatabaseError::RepairAborted,
        ] {
            assert!(matches!(error.into(), StoreError::Unavailable(_)));
        }
        assert!(matches!(
            CommitError::TransactionPoisoned.into(),
            StoreError::Unavailable(_)
        ));
    }

    #[test]
    fn a_cursor_is_never_used_again() {
        let dir = TempDir::new().expect("dir");
        let store = open(&dir);
        let put = |store: &Store, id| {
            store
                .put(HAULING, PutMode::Replace, record("a", id, json!({})))
                .expect("writes")
        };
        for id in ["1", "2", "3"] {
            put(&store, id);
        }
        store.delete("a", "3").expect("deletes");
        let seen = all(&store);
        drop(store);

        let store = open(&dir);
        assert_eq!(store.position(), (seen.epoch.clone(), seen.next));
        put(&store, "4");
        let page = store
            .read(&[], Some(&seen.epoch), seen.next, 10)
            .expect("reads");
        assert!(!page.reset);
        assert_eq!(page.records.len(), 1);
        assert_eq!(page.records[0].record.id, "4");
    }

    #[test]
    fn a_store_that_cannot_be_made_again_says_so_until_it_can() {
        let dir = TempDir::new().expect("dir");
        let path = dir.path().join("store");
        let store = open(&dir);
        store
            .put(HAULING, PutMode::Replace, record("a", "1", json!({})))
            .expect("writes");
        let before = store.position();
        // As if the disk had refused the new file.
        store.lock().db = Database::builder()
            .create_with_backend(InMemoryBackend::new())
            .expect("a store");
        fs::remove_file(&path).expect("removed");
        fs::create_dir(&path).expect("a folder");
        assert!(matches!(
            store.delete_all(),
            Err(StoreError::Unavailable(_))
        ));
        assert_ne!(store.position().0, before.0, "the readers are told");
        assert!(matches!(
            store.read(&[], None, 0, 10),
            Err(StoreError::Unavailable(_))
        ));
        fs::remove_dir(&path).expect("removed");
        store
            .put(HAULING, PutMode::Replace, record("a", "2", json!({})))
            .expect("writes again");
        drop(store);
        assert_eq!(all(&open(&dir)).records.len(), 1);
    }

    #[cfg(windows)]
    #[test]
    fn a_file_that_cannot_be_deleted_is_not_said_to_be() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = TempDir::new().expect("dir");
        let store = open(&dir);
        store
            .put(HAULING, PutMode::Replace, record("a", "1", json!({})))
            .expect("writes");
        let before = store.position();
        // As a backup that reads it: others may read and write (1 and 2), but not delete.
        let reader = fs::OpenOptions::new()
            .read(true)
            .share_mode(3)
            .open(dir.path().join("store"))
            .expect("opens");
        assert!(matches!(
            store.delete_all(),
            Err(StoreError::Unavailable(_))
        ));
        assert_eq!(store.position(), before);
        assert_eq!(all(&store).records.len(), 1);
        drop(reader);
        store.delete_all().expect("deletes");
        assert!(all(&store).records.is_empty());
    }

    #[test]
    fn a_store_in_use_is_not_replaced() {
        let dir = TempDir::new().expect("dir");
        let store = open(&dir);
        store
            .put(HAULING, PutMode::Replace, record("a", "1", json!({})))
            .expect("writes");
        assert!(matches!(
            Store::open(&dir.path().join("store")),
            Err(StoreError::Unavailable(_))
        ));
        assert!(matches!(
            Store::open(dir.path()),
            Err(StoreError::Unavailable(_))
        ));
        assert_eq!(all(&store).records.len(), 1);
    }

    #[test]
    fn a_full_origin_leaves_room_for_the_other_and_for_consent() {
        let dir = TempDir::new().expect("dir");
        let store = open(&dir);
        let put = |origin, kind, id: &str, data| {
            store
                .put(origin, PutMode::Replace, record(kind, id, data))
                .map(|put| put.outcome)
        };
        let full = |result| matches!(result, Err(StoreError::Full));
        let written = |result| matches!(result, Ok(PutOutcome::Written));
        assert!(written(put(HAULING, "a", "1", json!({"x": 12345}))));
        assert!(written(put(HAULING, "b", "1", json!({"x": 12345}))));
        assert!(written(put(BLUEPRINTS, "a", "2", json!({"x": 12345}))));

        // Each limit on its own.
        for usage in [
            Usage {
                records: limits::RECORDS_PER_ORIGIN,
                bytes: 100,
                consents: 1,
            },
            Usage {
                records: 2,
                bytes: limits::STORE_BYTES_PER_ORIGIN,
                consents: 1,
            },
        ] {
            store.lock().usage.insert(HAULING, usage);
            assert!(full(put(HAULING, "a", "3", json!({}))));
            // Taking a record of the other origin is like a new one, even if it shrinks.
            assert!(full(put(HAULING, "a", "2", json!({}))));
            assert!(written(put(
                BLUEPRINTS,
                "c",
                "1",
                json!({"r": usage.records})
            )));
            assert!(written(put(
                HAULING,
                CONSENT_KIND,
                "s",
                json!({"r": usage.records})
            )));
        }
        assert!(full(put(HAULING, "a", "1", json!({"x": 1_234_567_890}))));
        assert!(written(put(HAULING, "a", "1", json!({"x": 1}))), "shrinks");
    }

    #[test]
    fn consents_are_few_and_can_always_change() {
        let dir = TempDir::new().expect("dir");
        let store = open(&dir);
        let put = |origin, id: usize, data| {
            store.put(
                origin,
                PutMode::Replace,
                record(CONSENT_KIND, &id.to_string(), data),
            )
        };
        put(HAULING, 0, json!({"on": true})).expect("writes");
        store.lock().usage.entry(HAULING).or_default().consents =
            limits::CONSENT_RECORDS_PER_ORIGIN;
        put(HAULING, 0, json!({"on": false})).expect("withdraws");
        assert!(matches!(put(HAULING, 1, json!({})), Err(StoreError::Full)));
        put(BLUEPRINTS, 2, json!({})).expect("the other site has its own room");
        store.delete(CONSENT_KIND, "0").expect("deletes");
        put(HAULING, 1, json!({})).expect("there is room again");
    }
}
