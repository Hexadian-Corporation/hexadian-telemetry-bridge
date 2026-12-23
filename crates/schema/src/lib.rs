//! The telemetry schema of the pinned official SDK.
//!
//! - [`is_supported_build`] decides whether a game build may be read at all. A mismatched schema can
//!   decode into wrong values without an error, so the build decides, never the decoder.
//! - [`FieldPath`] names a field, such as `vehicle.state.class_name`, and reads it from a frame.
//! - [`signals`] lists every path that can be asked for.

mod build;
mod path;

use std::sync::LazyLock;

use prost_reflect::{DescriptorPool, DynamicMessage, MessageDescriptor};

pub use build::is_supported_build;
pub use path::{FieldPath, PERSONAL_FIELDS, PathError, signals};

include!(concat!(env!("OUT_DIR"), "/sdk.rs"));

/// Longest path accepted, in bytes.
pub const PATH_MAX: usize = 200;

static FRAME: LazyLock<MessageDescriptor> = LazyLock::new(|| {
    let pool = DescriptorPool::decode(
        include_bytes!(concat!(env!("OUT_DIR"), "/telemetry.bin")).as_slice(),
    )
    .expect("the build script wrote a valid descriptor set");
    pool.get_message_by_name(&format!("{SCHEMA}.TelemetryStreamResponse"))
        .expect("the schema has the frame message")
});

/// One telemetry frame.
#[derive(Clone, Debug)]
pub struct Frame(DynamicMessage);

impl Frame {
    /// Reads the protobuf encoding of a `TelemetryStreamResponse`. Unknown fields are ignored.
    pub fn decode(bytes: &[u8]) -> Result<Self, prost::DecodeError> {
        DynamicMessage::decode(FRAME.clone(), bytes).map(Self)
    }
}

/// The top-level sections of a frame, such as `actor`.
pub fn sections() -> impl Iterator<Item = String> {
    FRAME.fields().map(|field| field.name().to_owned())
}
