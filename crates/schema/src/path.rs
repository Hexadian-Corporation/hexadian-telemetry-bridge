use prost_reflect::{
    Cardinality, DynamicMessage, FieldDescriptor, Kind, MessageDescriptor, ReflectMessage,
    SerializeOptions, Value,
};
use serde_json::Value as Json;

use crate::{FRAME, Frame, PATH_MAX};

/// Fields about the player as a person. Each is readable only through its own path.
pub const PERSONAL_FIELDS: [&str; 5] = [
    "player_name",
    "uec_balance",
    "crime_stat",
    "shard_id",
    "shard_name",
];

/// Why a path was refused.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PathError {
    /// Longer than [`PATH_MAX`].
    #[error("the path is too long")]
    TooLong,
    /// A single name: a whole section, or everything.
    #[error("the path names a whole section")]
    WholeSection,
    /// The name at this position, counted from 0, is not a field there.
    #[error("name {0} of the path is not in the schema")]
    Unknown(usize),
    /// The path goes on through a repeated or scalar field at this position.
    #[error("the path cannot continue after name {0}")]
    NotTraversable(usize),
    /// The message at the end contains a personal field.
    #[error("the path contains personal field `{0}`, which must be named by itself")]
    Personal(&'static str),
}

/// A checked path to a field of a frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FieldPath {
    text: String,
    fields: Vec<FieldDescriptor>,
}

impl FieldPath {
    /// Checks a dotted path against the schema.
    pub fn parse(text: &str) -> Result<Self, PathError> {
        if text.len() > PATH_MAX {
            return Err(PathError::TooLong);
        }
        let names: Vec<&str> = text.split('.').collect();
        let mut message = Some(FRAME.clone());
        let mut fields = Vec::with_capacity(names.len());
        for (position, name) in names.iter().enumerate() {
            let parent = message
                .take()
                .ok_or_else(|| PathError::NotTraversable(position - 1))?;
            let field = parent
                .get_field_by_name(name)
                .ok_or(PathError::Unknown(position))?;
            message = nested(&field).filter(|_| field.cardinality() != Cardinality::Repeated);
            fields.push(field);
        }
        let last = fields.last().ok_or(PathError::WholeSection)?;
        if fields.len() < 2 {
            return Err(PathError::WholeSection);
        }
        if let Some(personal) = nested(last).and_then(|m| personal_inside(&m, &mut Vec::new())) {
            return Err(PathError::Personal(personal));
        }
        Ok(Self {
            text: text.to_owned(),
            fields,
        })
    }

    /// The path as text.
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// The value in this frame, or `None` when the game did not send it.
    ///
    /// Values follow the protobuf JSON mapping with the field names of the schema.
    pub fn project(&self, frame: &Frame) -> Option<Json> {
        let (last, way) = self.fields.split_last()?;
        let mut message = std::borrow::Cow::Borrowed(&frame.0);
        for field in way {
            if !message.has_field(field) {
                return None;
            }
            let next = match message.get_field(field).as_ref() {
                Value::Message(next) => next.clone(),
                _ => return None,
            };
            message = std::borrow::Cow::Owned(next);
        }
        if last.supports_presence() && !message.has_field(last) {
            return None;
        }
        let mut only = DynamicMessage::new(message.descriptor());
        only.set_field(last, message.get_field(last).into_owned());
        let options = SerializeOptions::new()
            .use_proto_field_name(true)
            .stringify_64_bit_integers(true)
            .skip_default_fields(false);
        let Json::Object(mut object) = only
            .serialize_with_options(serde_json::value::Serializer, &options)
            .ok()?
        else {
            return None;
        };
        object.remove(last.name())
    }
}

/// Every path [`FieldPath::parse`] accepts, in the order of the schema.
pub fn signals() -> Vec<String> {
    let mut found = Vec::new();
    for section in FRAME.fields() {
        if let Some(message) = nested(&section) {
            collect(&message, section.name(), &mut found);
        }
    }
    found
}

fn collect(message: &MessageDescriptor, prefix: &str, found: &mut Vec<String>) {
    for field in message.fields() {
        let path = format!("{prefix}.{}", field.name());
        if path.len() > PATH_MAX {
            continue;
        }
        if FieldPath::parse(&path).is_ok() {
            found.push(path.clone());
        }
        if let Some(inner) = nested(&field).filter(|_| field.cardinality() != Cardinality::Repeated)
        {
            collect(&inner, &path, found);
        }
    }
}

fn nested(field: &FieldDescriptor) -> Option<MessageDescriptor> {
    match field.kind() {
        Kind::Message(message) => Some(message),
        _ => None,
    }
}

fn personal_inside(message: &MessageDescriptor, seen: &mut Vec<String>) -> Option<&'static str> {
    if seen.iter().any(|name| name == message.full_name()) {
        return None;
    }
    seen.push(message.full_name().to_owned());
    message.fields().find_map(|field| {
        PERSONAL_FIELDS
            .into_iter()
            .find(|personal| *personal == field.name())
            .or_else(|| nested(&field).and_then(|inner| personal_inside(&inner, seen)))
    })
}
