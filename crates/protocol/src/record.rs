use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::{Origin, limits};

/// Kind of the records that hold what the player allowed.
pub const CONSENT_KIND: &str = "consent.signal";

/// Parts of a name that mark personal data, in lower case and without underscores.
const FORBIDDEN: [&str; 6] = [
    "playername",
    "uecbalance",
    "crimestat",
    "shardid",
    "shardname",
    "passphrase",
];

/// A record as a page writes it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Record {
    /// What it is, such as `contract.ended`.
    pub kind: String,
    /// Its identity inside its kind.
    pub id: String,
    /// Version of the shape of `data`.
    pub version: u32,
    /// Where it comes from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provenance: Option<String>,
    /// Its content.
    pub data: Map<String, Value>,
}

/// A record as the bridge keeps it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StoredRecord {
    /// What the page wrote.
    #[serde(flatten)]
    pub record: Record,
    /// The site that wrote it, as the bridge saw it.
    pub written_by: Origin,
    /// When, by the clock of the bridge.
    pub updated_at_ms: u64,
    /// Its place in the order of changes.
    pub cursor: u64,
}

/// Why a record is refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RecordError {
    /// An empty or malformed `kind`, `id` or `provenance`.
    #[error("the kind, id or provenance of the record is not valid")]
    Name,
    /// Larger or deeper than allowed.
    #[error("the record is too large")]
    TooLarge,
    /// A name of personal data.
    #[error("the record names personal data")]
    Forbidden,
}

impl Record {
    /// Checks names, size and the guard against personal data.
    pub fn check(&self) -> Result<(), RecordError> {
        let kind_like = |text: &str| {
            (1..=limits::KIND_CHARS).contains(&text.len())
                && text
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b))
        };
        let id_valid = (1..=limits::RECORD_ID_CHARS).contains(&self.id.chars().count())
            && !self.id.chars().any(char::is_control);
        if !kind_like(&self.kind) || !id_valid || !self.provenance.iter().all(|p| kind_like(p)) {
            return Err(RecordError::Name);
        }
        let largest = if self.kind == CONSENT_KIND {
            limits::CONSENT_BYTES
        } else {
            limits::RECORD_BYTES
        };
        if !fits(&self.data, 1) || self.data_bytes() > largest {
            return Err(RecordError::TooLarge);
        }
        let named = [&self.kind, &self.id].into_iter().chain(&self.provenance);
        if named.into_iter().any(|text| is_forbidden(text)) || object_forbidden(&self.data) {
            return Err(RecordError::Forbidden);
        }
        Ok(())
    }

    /// Size of `data` as JSON.
    pub fn data_bytes(&self) -> usize {
        serde_json::to_vec(&self.data).map_or(usize::MAX, |json| json.len())
    }
}

fn is_forbidden(name: &str) -> bool {
    name.split('.').any(|part| {
        let part: String = part
            .chars()
            .filter(|c| *c != '_')
            .flat_map(char::to_lowercase)
            .collect();
        FORBIDDEN.contains(&part.as_str())
    })
}

fn object_forbidden(object: &Map<String, Value>) -> bool {
    object
        .iter()
        .any(|(name, value)| is_forbidden(name) || value_forbidden(value))
}

fn value_forbidden(value: &Value) -> bool {
    match value {
        Value::Object(object) => object_forbidden(object),
        Value::Array(items) => items.iter().any(value_forbidden),
        _ => false,
    }
}

fn fits(object: &Map<String, Value>, depth: usize) -> bool {
    depth <= limits::RECORD_DEPTH && object.values().all(|value| value_fits(value, depth))
}

fn value_fits(value: &Value, depth: usize) -> bool {
    match value {
        Value::Object(object) => fits(object, depth + 1),
        Value::Array(items) => {
            depth < limits::RECORD_DEPTH && items.iter().all(|item| value_fits(item, depth + 1))
        }
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn record(data: Value) -> Record {
        Record {
            kind: "contract.ended".into(),
            id: "c-91".into(),
            version: 1,
            provenance: Some("tracked_contract".into()),
            data: data.as_object().cloned().expect("an object"),
        }
    }

    #[test]
    fn ordinary_records_pass() {
        let data = json!({"vehicle": "ANVL_Asgard", "events": [1], "player": {"name": "x"}});
        assert_eq!(record(data).check(), Ok(()));
    }

    #[test]
    fn personal_names_are_refused_in_any_spelling_and_place() {
        for name in [
            "player_name",
            "playerName",
            "UEC_BALANCE",
            "actor.state.player_name",
            "game.debug_info.shardId",
            "passphrase",
        ] {
            assert_eq!(
                record(json!({ name: 1 })).check(),
                Err(RecordError::Forbidden),
                "{name}"
            );
            let deep = json!({"list": [{"inner": { name: 1 }}]});
            assert_eq!(record(deep).check(), Err(RecordError::Forbidden), "{name}");
            let mut by_id = record(json!({}));
            by_id.id = name.into();
            assert_eq!(by_id.check(), Err(RecordError::Forbidden), "{name}");
        }
        // These two take only lower case.
        for name in ["player_name", "actor.state.player_name", "passphrase"] {
            let mut by_kind = record(json!({}));
            by_kind.kind = name.into();
            assert_eq!(by_kind.check(), Err(RecordError::Forbidden), "{name}");
            let mut by_provenance = record(json!({}));
            by_provenance.provenance = Some(name.into());
            assert_eq!(by_provenance.check(), Err(RecordError::Forbidden), "{name}");
        }
    }

    #[test]
    fn names_and_sizes_are_limited() {
        let with = |edit: fn(&mut Record)| {
            let mut record = record(json!({}));
            edit(&mut record);
            record.check()
        };
        assert_eq!(with(|r| r.kind = String::new()), Err(RecordError::Name));
        assert_eq!(with(|r| r.kind = "A b".into()), Err(RecordError::Name));
        assert_eq!(with(|r| r.kind = "k".repeat(65)), Err(RecordError::Name));
        assert_eq!(with(|r| r.id = String::new()), Err(RecordError::Name));
        assert_eq!(with(|r| r.id = "a\nb".into()), Err(RecordError::Name));
        assert_eq!(with(|r| r.id = "ñ".repeat(128)), Ok(()));
        assert_eq!(with(|r| r.id = "ñ".repeat(129)), Err(RecordError::Name));
        assert_eq!(
            with(|r| r.provenance = Some(String::new())),
            Err(RecordError::Name)
        );
        assert_eq!(
            record(json!({"x": "a".repeat(limits::RECORD_BYTES)})).check(),
            Err(RecordError::TooLarge)
        );
        let consent = |bytes: usize| {
            // The rest is `{"x":""}`.
            let mut consent = record(json!({"x": "a".repeat(bytes - 8)}));
            consent.kind = CONSENT_KIND.into();
            consent.check()
        };
        assert_eq!(consent(limits::CONSENT_BYTES), Ok(()));
        assert_eq!(
            consent(limits::CONSENT_BYTES + 1),
            Err(RecordError::TooLarge)
        );
    }

    #[test]
    fn depth_is_limited() {
        let nested = |levels: usize| {
            let mut value = json!(1);
            for _ in 1..levels {
                value = json!([value]);
            }
            record(json!({ "x": value })).check()
        };
        assert_eq!(nested(limits::RECORD_DEPTH), Ok(()));
        assert_eq!(nested(limits::RECORD_DEPTH + 1), Err(RecordError::TooLarge));
    }
}
