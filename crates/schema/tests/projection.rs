//! Paths and projection on frames built with the official crates.

use hexadian_telemetry_schema::{FieldPath, Frame, PERSONAL_FIELDS, PathError, sections, signals};
use prost::Message;
use sc_telemetry_proto::v1::{
    ActorContract, ActorFrame, ActorLocation, ActorState, ActorVitals, ContractDetails,
    EventsFrame, FrameHeader, GameEvent, LocationName, TelemetryStreamResponse, VehicleFrame,
    VehicleState,
};
use serde_json::json;

fn project(frame: &TelemetryStreamResponse, path: &str) -> Option<serde_json::Value> {
    let frame = Frame::decode(&frame.encode_to_vec()).expect("a valid frame");
    FieldPath::parse(path).expect(path).project(&frame)
}

fn frame() -> TelemetryStreamResponse {
    TelemetryStreamResponse {
        header: Some(FrameHeader {
            sequence: 7,
            game_time_unix_ms: 1_798_051_200_000,
        }),
        actor: Some(ActorFrame {
            state: Some(ActorState {
                uec_balance: 9_007_199_254_740_993,
                player_name: "canary".into(),
                location: Some(ActorLocation {
                    hierarchy: vec![LocationName {
                        id: "Stanton".into(),
                        display_name: "Stanton".into(),
                    }],
                    ..Default::default()
                }),
                tracked_contract: Some(ActorContract {
                    revision: 0,
                    details: Some(ContractDetails {
                        contract_id: "c-1".into(),
                        ..Default::default()
                    }),
                }),
                ..Default::default()
            }),
            ..Default::default()
        }),
        events: Some(EventsFrame {
            events: vec![GameEvent { r#type: 9999 }],
        }),
        ..Default::default()
    }
}

#[test]
fn nested_repeated_and_scalar_fields_are_read() {
    let frame = frame();
    assert_eq!(
        project(&frame, "actor.state.tracked_contract.details.contract_id"),
        Some(json!("c-1"))
    );
    assert_eq!(
        project(&frame, "actor.state.location.hierarchy"),
        Some(json!([{"id": "Stanton", "display_name": "Stanton"}]))
    );
    let contract = project(&frame, "actor.state.tracked_contract").expect("present");
    assert_eq!(contract["details"]["contract_id"], "c-1");
    assert_eq!(contract["details"]["giver_name"], "");
}

#[test]
fn a_64_bit_integer_keeps_every_digit() {
    assert_eq!(
        project(&frame(), "actor.state.uec_balance"),
        Some(json!("9007199254740993"))
    );
}

#[test]
fn an_unknown_enum_value_is_its_number() {
    let events = project(&frame(), "events.events").expect("present");
    assert_eq!(events[0]["type"], 9999);
}

#[test]
fn a_known_enum_value_is_its_name_and_a_number_that_is_none_is_text() {
    let mut frame = frame();
    frame.events = Some(EventsFrame {
        events: vec![GameEvent { r#type: 1 }],
    });
    frame.actor = Some(ActorFrame {
        vitals: Some(ActorVitals {
            heart_rate: f32::NAN,
            ..Default::default()
        }),
        ..Default::default()
    });
    let events = project(&frame, "events.events").expect("present");
    assert_eq!(events[0]["type"], "GAME_EVENT_TYPE_ACTOR_SPAWN");
    assert_eq!(
        project(&frame, "actor.vitals.heart_rate"),
        Some(json!("NaN"))
    );
}

#[test]
fn an_absent_field_differs_from_a_default_one() {
    let mut frame = frame();
    assert_eq!(project(&frame, "vehicle.state.class_name"), None);
    frame.vehicle = Some(VehicleFrame {
        state: Some(VehicleState::default()),
    });
    assert_eq!(project(&frame, "vehicle.state.class_name"), Some(json!("")));
    assert_eq!(project(&frame, "vehicle.state.quantum_travel"), None);
    assert_eq!(
        project(&frame, "actor.state.tracked_contract.revision"),
        Some(json!(0))
    );
    assert_eq!(
        project(
            &frame,
            "actor.state.tracked_contract.details.ends_at_unix_ms"
        ),
        None
    );
}

#[test]
fn a_bad_path_says_what_is_wrong() {
    let refused = |path: &str| FieldPath::parse(path).expect_err(path);
    assert_eq!(refused(""), PathError::Unknown(0));
    assert_eq!(refused("actor"), PathError::WholeSection);
    assert_eq!(refused("actor.nothing"), PathError::Unknown(1));
    assert_eq!(refused("actor.state."), PathError::Unknown(2));
    assert_eq!(refused("Actor.state"), PathError::Unknown(0));
    assert_eq!(refused("*"), PathError::Unknown(0));
    assert_eq!(
        refused("vehicle.state.class_name.x"),
        PathError::NotTraversable(2)
    );
    assert_eq!(
        refused("actor.state.location.hierarchy.id"),
        PathError::NotTraversable(3)
    );
    assert_eq!(refused(&"a.".repeat(200)), PathError::TooLong);
}

#[test]
fn a_personal_field_is_read_only_by_its_own_path() {
    assert!(matches!(
        FieldPath::parse("actor.state"),
        Err(PathError::Personal(_))
    ));
    let all = signals();
    for personal in PERSONAL_FIELDS {
        assert!(
            all.iter()
                .any(|path| path.ends_with(&format!(".{personal}"))),
            "{personal} is in the schema"
        );
    }
    let bytes = frame().encode_to_vec();
    let decoded = Frame::decode(&bytes).expect("a valid frame");
    for path in all.iter().filter(|path| !path.ends_with(".player_name")) {
        let value = FieldPath::parse(path).expect(path).project(&decoded);
        assert!(!format!("{value:?}").contains("canary"), "{path}");
    }
}

#[test]
fn every_signal_is_a_valid_path_and_none_is_a_section() {
    let all = signals();
    assert!(all.len() > 100, "{}", all.len());
    for section in sections() {
        assert!(!all.contains(&section));
    }
    assert!(all.contains(&"actor.state.tracked_contract".to_owned()));
    assert!(all.contains(&"vehicle.state.flight.state.is_landed".to_owned()));
}

#[test]
fn an_unknown_field_is_ignored_and_a_broken_frame_is_an_error() {
    let mut bytes = frame().encode_to_vec();
    // Field 500, length-delimited, "new".
    bytes.extend([0xa2, 0x1f, 0x03, b'n', b'e', b'w']);
    let decoded = Frame::decode(&bytes).expect("unknown fields are fine");
    let path = FieldPath::parse("header.sequence").expect("a path");
    assert_eq!(path.project(&decoded), Some(json!("7")));

    let whole = frame().encode_to_vec();
    for cut in 0..whole.len() {
        let _ = Frame::decode(&whole[..cut]);
    }
    assert!(Frame::decode(&[0xff; 40]).is_err());
}
