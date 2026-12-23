//! What the bridge does with the game, played by the mock server of the official SDK.

mod common;

use std::time::Duration;

use common::{BLUEPRINTS, HAULING, PASSPHRASE, Page, Running};
use hexadian_telemetry_bridge::Listener;
use sc_telemetry_mock::{AfterFrames, MockServer, MockServerBuilder, sample_frames};
use sc_telemetry_proto::v1::{
    ActorContract, ActorFrame, ActorState, ContractDetails, TelemetryStreamResponse,
};
use serde_json::{Value, json};
use tokio::net::{TcpListener, TcpStream};
use tonic::Code;

fn mock() -> MockServerBuilder {
    MockServer::builder()
        .passphrase(PASSPHRASE)
        .frames(sample_frames(5))
}

async fn bridge_with(game: &MockServer) -> Running {
    Running::start(game.addr().port()).await
}

async fn subscribe(page: &mut Page, paths: &[&str]) {
    let answer = page.ask(json!({"type": "subscribe", "paths": paths})).await;
    assert_eq!(answer["type"], "ok", "{answer}");
}

async fn frame(page: &mut Page) -> Value {
    page.wait_for(|m| m["type"] == "frame").await
}

fn contract(revision: u32, title: Option<&str>) -> TelemetryStreamResponse {
    TelemetryStreamResponse {
        actor: Some(ActorFrame {
            state: Some(ActorState {
                tracked_contract: Some(ActorContract {
                    revision,
                    details: title.map(|title| ContractDetails {
                        title: title.to_owned(),
                        ..Default::default()
                    }),
                }),
                ..Default::default()
            }),
            ..Default::default()
        }),
        ..Default::default()
    }
}

#[tokio::test]
async fn a_page_gets_the_fields_it_named_and_nothing_else() {
    let game = mock().start().await;
    let bridge = bridge_with(&game).await;
    let mut page = bridge.page(HAULING).await;
    page.state("passphrase_missing").await;
    assert_eq!(game.counters().stream_opens, 0);

    assert_eq!(page.set_passphrase(PASSPHRASE, false).await["type"], "ok");
    let status = page.state("streaming").await;
    assert_eq!(status["game_build"], common::BUILD);
    assert_eq!(status["remembered"], false);
    subscribe(&mut page, &["actor.vitals.heart_rate"]).await;
    let first = frame(&mut page).await;
    let fields = first["fields"].as_object().unwrap();
    assert_eq!(
        fields.keys().collect::<Vec<_>>(),
        ["actor.vitals.heart_rate"],
        "{first}"
    );
    assert!(first["n"].as_u64().unwrap() >= 1);

    let mut second = bridge.page(BLUEPRINTS).await;
    assert_eq!(second.welcome["passphrase"], "present");
    second.state("streaming").await;
    subscribe(&mut second, &["header.sequence"]).await;
    frame(&mut second).await;

    let counters = game.counters();
    assert_eq!(counters.stream_opens, 1, "one stream for every page");
    assert!(counters.trigger_calls.is_empty());
}

#[tokio::test]
async fn a_refused_subscription_keeps_the_one_before_and_an_empty_one_ends_it() {
    let game = mock().start().await;
    let bridge = bridge_with(&game).await;
    let mut page = bridge.page(HAULING).await;
    page.set_passphrase(PASSPHRASE, false).await;
    page.state("streaming").await;
    subscribe(&mut page, &["actor.vitals.heart_rate"]).await;
    let bad = json!({"type": "subscribe", "paths": ["header.sequence", "actor.nothing"]});
    assert_eq!(page.ask(bad).await["code"], "unknown_path");
    page.pending.clear();
    let after = frame(&mut page).await;
    assert_eq!(after["fields"].as_object().unwrap().len(), 1, "{after}");
    assert!(after["fields"]["actor.vitals.heart_rate"].is_number());

    subscribe(&mut page, &[]).await;
    page.pending.clear();
    let sent = game.counters().frames_sent;
    game.wait_for_frames_sent(sent + 5, Duration::from_secs(5))
        .await;
    page.ask(json!({"type": "pairing.list"})).await;
    assert!(page.pending.iter().all(|m| m["type"] != "frame"));
}

#[tokio::test]
async fn a_page_that_comes_late_has_the_contract_details() {
    let game = mock()
        .frames([contract(4, Some("Haul")), contract(4, None)])
        .start()
        .await;
    let bridge = bridge_with(&game).await;
    let mut early = bridge.page(HAULING).await;
    early.set_passphrase(PASSPHRASE, false).await;
    early.state("streaming").await;
    game.wait_for_frames_sent(6, Duration::from_secs(5)).await;

    let mut late = bridge.page(BLUEPRINTS).await;
    subscribe(&mut late, &["actor.state.tracked_contract"]).await;
    for _ in 0..3 {
        let frame = frame(&mut late).await;
        let tracked = &frame["fields"]["actor.state.tracked_contract"];
        assert_eq!(tracked["details"]["title"], "Haul", "{frame}");
    }
}

#[tokio::test]
async fn nobody_watching_means_nothing_is_dialled() {
    let game = mock().start().await;
    let bridge = Running::start_with(game.addr().port(), |_, vault| {
        *vault.kept.lock().unwrap() = Some(PASSPHRASE.to_owned());
    })
    .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(game.counters().list_actions_calls.is_empty());

    let mut page = bridge.page(HAULING).await;
    assert_eq!(page.welcome["passphrase"], "present");
    assert_eq!(page.state("streaming").await["remembered"], true);
    drop(page);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let sent = game.counters().frames_sent;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(game.counters().frames_sent, sent, "the stream is closed");
    bridge.page(HAULING).await.state("streaming").await;
}

#[tokio::test]
async fn a_passphrase_is_kept_only_once_accepted_and_only_if_asked() {
    let game = mock().start().await;
    let bridge = Running::start_with(game.addr().port(), |_, vault| {
        *vault.kept.lock().unwrap() = Some(PASSPHRASE.to_owned());
    })
    .await;
    let mut page = bridge.page(HAULING).await;
    page.state("streaming").await;

    page.set_passphrase("wrong", true).await;
    page.state("passphrase_rejected").await;
    assert_eq!(
        bridge.vault.kept().as_deref(),
        Some(PASSPHRASE),
        "a bad paste destroys nothing"
    );
    let calls = game.counters().rejected_calls;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(game.counters().rejected_calls, calls, "it does not insist");

    page.set_passphrase(PASSPHRASE, false).await;
    assert_eq!(bridge.vault.kept(), None);
    assert_eq!(page.state("streaming").await["remembered"], false);

    page.set_passphrase(PASSPHRASE, true).await;
    page.wait_for(|m| m["type"] == "status" && m["remembered"] == true)
        .await;
    assert_eq!(bridge.vault.kept().as_deref(), Some(PASSPHRASE));

    // The player changes it in the game.
    game.reconfigure(|game| game.passphrase = Some("another".into()));
    assert_eq!(page.state("passphrase_rejected").await["remembered"], false);
    assert_eq!(bridge.vault.kept(), None);

    page.set_passphrase("another", true).await;
    page.wait_for(|m| m["type"] == "status" && m["remembered"] == true)
        .await;
    page.ask(json!({"type": "passphrase.forget"})).await;
    page.state("passphrase_missing").await;
    assert_eq!(bridge.vault.kept(), None);
}

#[tokio::test]
async fn a_vault_that_fails_is_said_and_the_passphrase_works() {
    let game = mock().start().await;
    let bridge = bridge_with(&game).await;
    *bridge.vault.broken.lock().unwrap() = true;
    let mut page = bridge.page(HAULING).await;
    assert_eq!(
        page.set_passphrase(PASSPHRASE, false).await["code"],
        "credential_failed"
    );
    page.state("streaming").await;
    assert_eq!(page.set_passphrase(PASSPHRASE, true).await["type"], "ok");
    assert_eq!(page.state("streaming").await["remembered"], false);
    assert_eq!(
        page.ask(json!({"type": "passphrase.forget"})).await["code"],
        "credential_failed"
    );
}

#[tokio::test]
async fn an_unsupported_or_foreign_game_gets_nothing() {
    for (listener, reaches, state) in [
        (Listener::Nobody, true, "game_unreachable"),
        (Listener::OtherUser, true, "game_unreachable"),
        (Listener::Program(None), true, "unsupported_build"),
        (
            Listener::Program(Some("5.0.206.1".into())),
            true,
            "unsupported_build",
        ),
        (
            Listener::Program(Some(common::BUILD.into())),
            false,
            "game_unreachable",
        ),
    ] {
        let game = mock().start().await;
        let bridge = bridge_with(&game).await;
        *bridge.host.listener.lock().unwrap() = listener.clone();
        *bridge.host.game_is_mine.lock().unwrap() = reaches;
        let mut page = bridge.page(HAULING).await;
        page.set_passphrase(PASSPHRASE, false).await;
        page.state(state).await;
        let counters = game.counters();
        assert!(
            counters.list_actions_calls.is_empty() && counters.stream_opens == 0,
            "{listener:?}"
        );

        *bridge.host.listener.lock().unwrap() = Listener::Program(Some(common::BUILD.into()));
        *bridge.host.game_is_mine.lock().unwrap() = true;
        page.state("streaming").await;
    }
}

#[tokio::test]
async fn each_failure_of_the_game_has_its_state_and_is_retried() {
    for (code, state) in [
        (Code::Unavailable, "game_passphrase_unset"),
        (Code::Internal, "game_unreachable"),
        (Code::Unauthenticated, "passphrase_rejected"),
    ] {
        let game = mock().fail_list_actions(code, "x").start().await;
        let bridge = bridge_with(&game).await;
        let mut page = bridge.page(HAULING).await;
        page.set_passphrase(PASSPHRASE, false).await;
        page.state(state).await;
    }

    let game = mock()
        .fail_list_actions(Code::ResourceExhausted, "x")
        .start()
        .await;
    let bridge = bridge_with(&game).await;
    let mut page = bridge.page(HAULING).await;
    page.set_passphrase(PASSPHRASE, false).await;
    let calls = game
        .wait_for_list_actions_calls(2, Duration::from_secs(10))
        .await;
    assert!(calls[1] - calls[0] >= Duration::from_secs(1));
}

#[tokio::test]
async fn a_stream_that_ends_or_breaks_is_opened_again() {
    for behaviour in [mock().end_stream(), mock().corrupt_frames([1])] {
        let game = behaviour.start().await;
        let bridge = bridge_with(&game).await;
        let mut page = bridge.page(HAULING).await;
        page.set_passphrase(PASSPHRASE, false).await;
        page.state("game_unreachable").await;
        game.reconfigure(|game| {
            game.after_frames = AfterFrames::Freeze;
            game.corrupt_frames.clear();
        });
        page.state("streaming").await;
        subscribe(&mut page, &["header.sequence"]).await;
        frame(&mut page).await;
    }
}

#[tokio::test]
async fn a_game_that_closes_is_unreachable_and_not_without_passphrase() {
    let game = mock().start().await;
    // The mock closes politely; a game that exits cuts its connections, like this relay.
    let relay = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = relay.local_addr().unwrap().port();
    let address = game.addr();
    let relay = tokio::spawn(async move {
        let (mut from, _) = relay.accept().await.unwrap();
        let mut to = TcpStream::connect(address).await.unwrap();
        let _ = tokio::io::copy_bidirectional(&mut from, &mut to).await;
    });
    let bridge = Running::start(port).await;
    let mut page = bridge.page(HAULING).await;
    page.set_passphrase(PASSPHRASE, false).await;
    page.state("streaming").await;
    relay.abort();
    let status = page
        .wait_for(|m| {
            m["type"] == "status" && m["state"] != "streaming" && m["state"] != "connecting"
        })
        .await;
    assert_eq!(status["state"], "game_unreachable");
}

#[tokio::test]
async fn a_page_that_does_not_read_does_not_slow_the_other() {
    let title = "x".repeat(50_000);
    let game = mock()
        .interval(Duration::from_millis(1))
        .frames((0..5).map(|revision| contract(revision, Some(&title))))
        .start()
        .await;
    let bridge = Running::start_with(game.addr().port(), |config, _| {
        config.write = Duration::from_secs(60);
    })
    .await;
    let mut slow = bridge.page(HAULING).await;
    slow.set_passphrase(PASSPHRASE, false).await;
    subscribe(&mut slow, &["actor.state.tracked_contract"]).await;

    let mut quick = bridge.page(BLUEPRINTS).await;
    subscribe(&mut quick, &["actor.state.tracked_contract.revision"]).await;
    let mut last = frame(&mut quick).await["n"].as_u64().unwrap();
    for _ in 0..500 {
        let frame = frame(&mut quick).await;
        assert_eq!(
            (&frame["n"], &frame["dropped"]),
            (&json!(last + 1), &json!(0))
        );
        last += 1;
    }
    slow.wait_for(|m| m["type"] == "frame" && m["dropped"].as_u64() > Some(0))
        .await;
}
