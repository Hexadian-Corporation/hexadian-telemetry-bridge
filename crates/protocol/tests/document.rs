//! The examples of `docs/protocol.md` are messages of this crate, and every message has one.

use std::collections::BTreeSet;

use hexadian_telemetry_protocol::{BridgeMessage, CloseCode, ErrorCode, PageMessage, State};
use serde_json::Value;

const DOCUMENT: &str = include_str!("../../../docs/protocol.md");

fn examples(heading: &str) -> Vec<Value> {
    let section = DOCUMENT.split(heading).nth(1).expect(heading);
    let block = section
        .split("```json\n")
        .nth(1)
        .and_then(|rest| rest.split("```").next())
        .expect("a json block");
    block
        .lines()
        .map(|line| {
            let line = line
                .replace(
                    "\"pairing_id\":\"<base64url>\"",
                    &format!("\"pairing_id\":\"{}\"", "A".repeat(22)),
                )
                .replace("<base64url>", &"A".repeat(43));
            serde_json::from_str(&line).unwrap_or_else(|error| panic!("{line}: {error}"))
        })
        .collect()
}

fn round_trip<T: serde::Serialize + serde::de::DeserializeOwned>(examples: &[Value]) {
    for example in examples {
        let message: T = serde_json::from_value(example.clone())
            .unwrap_or_else(|error| panic!("{example}: {error}"));
        assert_eq!(&serde_json::to_value(&message).expect("json"), example);
    }
}

fn types(examples: &[Value]) -> BTreeSet<&str> {
    examples.iter().filter_map(|e| e["type"].as_str()).collect()
}

/// The names serde lists when it does not know a type.
fn known<T: serde::de::DeserializeOwned>() -> BTreeSet<String> {
    let error = serde_json::from_str::<T>(r#"{"type":"?"}"#)
        .err()
        .expect("an unknown type")
        .to_string();
    error
        .split('`')
        .skip(3)
        .step_by(2)
        .map(str::to_owned)
        .collect()
}

#[test]
fn every_page_message_is_documented_as_it_is() {
    let examples = examples("### From the page");
    round_trip::<PageMessage>(&examples);
    assert_eq!(
        types(&examples),
        PageMessage::TYPES.into_iter().collect::<BTreeSet<_>>()
    );
    assert!(known::<PageMessage>().iter().eq(types(&examples)));
}

#[test]
fn every_bridge_message_is_documented_as_it_is() {
    let examples = examples("### From the bridge");
    round_trip::<BridgeMessage>(&examples);
    assert!(known::<BridgeMessage>().iter().eq(types(&examples)));
}

#[test]
fn states_errors_and_close_codes_are_documented() {
    for state in [
        State::PassphraseMissing,
        State::GameUnreachable,
        State::UnsupportedBuild,
        State::Connecting,
        State::GamePassphraseUnset,
        State::PassphraseRejected,
        State::Streaming,
    ] {
        let name = serde_json::to_value(state).expect("json");
        let row = format!("| `{}` |", name.as_str().expect("text"));
        assert!(DOCUMENT.contains(&row), "{row}");
    }
    for code in [
        ErrorCode::UnknownType,
        ErrorCode::InvalidRequest,
        ErrorCode::UnknownPath,
        ErrorCode::PersonalField,
        ErrorCode::LimitExceeded,
        ErrorCode::InvalidPassphrase,
        ErrorCode::ForbiddenField,
        ErrorCode::StoreFull,
        ErrorCode::StoreFailed,
        ErrorCode::NotFound,
        ErrorCode::CredentialFailed,
    ] {
        let name = serde_json::to_value(code).expect("json");
        let quoted = format!("`{}`", name.as_str().expect("text"));
        assert!(DOCUMENT.contains(&quoted), "{quoted}");
    }
    for code in [
        CloseCode::TooLarge,
        CloseCode::Malformed,
        CloseCode::ProofRefused,
        CloseCode::UnknownPairing,
        CloseCode::HandshakeTimeout,
        CloseCode::NoCommonVersion,
        CloseCode::Revoked,
        CloseCode::TooManyMessages,
        CloseCode::TooManyConnections,
        CloseCode::Stopping,
    ] {
        let row = format!("| {} |", code as u16);
        assert!(DOCUMENT.contains(&row), "{row}");
    }
}

#[test]
fn unknown_members_are_ignored_and_a_passphrase_is_not_printed() {
    let message: PageMessage = serde_json::from_str(
        r#"{"type":"passphrase.set","id":1,"passphrase":"canary","remember":true,"new":1}"#,
    )
    .expect("a message");
    assert!(!format!("{message:?}").contains("canary"));
}

#[test]
fn no_message_names_a_game_action() {
    for name in known::<PageMessage>()
        .iter()
        .chain(&known::<BridgeMessage>())
    {
        assert!(
            !name.contains("action") && !name.contains("trigger"),
            "{name}"
        );
    }
}
