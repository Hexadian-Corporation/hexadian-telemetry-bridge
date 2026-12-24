//! What a page can and cannot do, without a game.

mod common;

use std::time::Duration;

use common::{BLUEPRINTS, HAULING, PASSPHRASE, Page, Running, open};
use futures_util::{SinkExt, StreamExt};
use hexadian_telemetry_bridge::Arrival;
use hexadian_telemetry_protocol::{Bytes, Link, handshake::Pairing, limits};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::{Instant, timeout},
};
use tokio_tungstenite::tungstenite::{Error, Message};

/// No game listens here.
const NO_GAME: u16 = 1;

#[tokio::test]
async fn only_an_exact_request_from_an_allowed_page_is_upgraded() {
    let bridge = Running::start(NO_GAME).await;
    let site = HAULING.as_str();
    let other_port = format!("127.0.0.1:{}", bridge.port + 1);
    let localhost = format!("localhost:{}", bridge.port);
    let refused: [(&str, &[(&'static str, &str)]); 11] = [
        ("/v1", &[]),
        ("/v1", &[("origin", "null")]),
        ("/v1", &[("origin", "https://evil.example")]),
        ("/v1", &[("origin", "http://hauling.hexadian.com")]),
        (
            "/v1",
            &[("origin", "https://hauling.hexadian.com.evil.example")],
        ),
        ("/v1", &[("origin", "https://HAULING.hexadian.com")]),
        ("/v1", &[("origin", site), ("origin", site)]),
        ("/v1", &[("origin", site), ("host", "evil.example")]),
        ("/v1", &[("origin", site), ("host", &localhost)]),
        ("/v1", &[("origin", site), ("host", &other_port)]),
        ("/v2", &[("origin", site)]),
    ];
    for (path, headers) in refused {
        match open(bridge.port, path, headers).await {
            Err(Error::Http(response)) => {
                assert_eq!(response.status(), 403, "{path} {headers:?}");
                assert!(
                    response
                        .headers()
                        .keys()
                        .all(|name| !name.as_str().contains("access-control"))
                );
            }
            other => panic!("{path} {headers:?}: {other:?}"),
        }
    }
    assert!(open(bridge.port, "/v1", &[("origin", site)]).await.is_ok());
}

#[tokio::test]
async fn development_pages_need_a_development_build() {
    let bridge = Running::start(NO_GAME).await;
    for site in ["http://localhost:3000", "http://localhost:3010"] {
        let opened = open(bridge.port, "/v1", &[("origin", site)]).await;
        assert_eq!(opened.is_ok(), cfg!(feature = "dev-origins"), "{site}");
    }
    #[cfg(feature = "dev-origins")]
    bridge
        .page(hexadian_telemetry_protocol::Origin::DevHauling)
        .await;
}

#[tokio::test]
async fn a_program_of_another_user_is_not_even_read() {
    let bridge = Running::start(NO_GAME).await;
    *bridge.host.peers_are_mine.lock().unwrap() = false;
    let mut stream = TcpStream::connect(("127.0.0.1", bridge.port))
        .await
        .unwrap();
    // It would be accepted from this user.
    let key = tokio_tungstenite::tungstenite::handshake::client::generate_key();
    let request = format!(
        "GET /v1 HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nOrigin: {HAULING}\r\nConnection: Upgrade\r\n\
         Upgrade: websocket\r\nSec-WebSocket-Version: 13\r\n\
         Sec-WebSocket-Key: {key}\r\n\r\n",
        bridge.port
    );
    let _ = stream.write_all(request.as_bytes()).await;
    let mut answer = Vec::new();
    let closed = timeout(Duration::from_secs(1), stream.read_to_end(&mut answer)).await;
    assert!(closed.is_ok(), "it is closed at once");
    assert!(answer.is_empty());

    *bridge.host.peers_are_mine.lock().unwrap() = true;
    let mut stream = TcpStream::connect(("127.0.0.1", bridge.port))
        .await
        .unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut answer = [0; 12];
    stream.read_exact(&mut answer).await.unwrap();
    assert_eq!(&answer, b"HTTP/1.1 101", "the request is good");
}

#[tokio::test]
async fn whoever_says_nothing_is_closed() {
    let bridge = Running::start_with(NO_GAME, |config, _| {
        config.handshake = Duration::from_millis(500);
    })
    .await;
    let connect = || TcpStream::connect(("127.0.0.1", bridge.port));
    let mut raw = Vec::new();
    for _ in 0..limits::CONNECTIONS {
        raw.push(connect().await.unwrap());
    }
    let mut byte = [0];
    let extra = timeout(
        Duration::from_millis(300),
        connect().await.unwrap().read(&mut byte),
    )
    .await;
    assert!(matches!(extra, Ok(Ok(0) | Err(_))), "one too many");
    let first = timeout(Duration::from_secs(5), raw[0].read(&mut byte)).await;
    assert!(matches!(first, Ok(Ok(0) | Err(_))), "its time is over");
    tokio::time::sleep(Duration::from_millis(300)).await;

    let mut page = Page::connect(bridge.port, HAULING).await;
    assert_eq!(page.closed().await, 4408);
}

#[tokio::test]
async fn a_page_that_does_not_read_is_left() {
    let bridge = Running::start_with(NO_GAME, |config, _| {
        config.write = Duration::from_millis(300);
    })
    .await;
    let mut page = bridge.page(HAULING).await;
    for id in 0..40 {
        let data = json!({"d": "x".repeat(15_000)});
        page.put("replace", "a", &id.to_string(), data).await;
    }
    const READS: usize = 100;
    for id in 0..READS {
        let read = json!({"type": "store.read", "id": 1000 + id, "limit": 500});
        page.send(&read).await;
    }
    tokio::time::sleep(Duration::from_secs(2)).await;
    let mut answers = 0;
    while let Ok(Some(Ok(_))) = timeout(Duration::from_secs(5), page.socket.next()).await {
        answers += 1;
    }
    assert!(answers < READS, "{answers}");
    // Its place is free and the bridge goes on.
    bridge.page(HAULING).await;
}

#[tokio::test]
async fn a_bridge_that_stops_says_so_to_whoever_is_in_the_handshake() {
    let bridge = Running::start(NO_GAME).await;
    let page = bridge.page(HAULING).await;
    let mut waiting = Page::connect(bridge.port, BLUEPRINTS).await;
    let (code, ()) = tokio::join!(waiting.closed(), bridge.stop(page));
    assert_eq!(code, 4503);
}

#[tokio::test]
async fn a_bridge_that_says_goodbye_takes_no_link() {
    let bridge = Running::start(NO_GAME).await;
    let mut page = bridge.page(HAULING).await;
    // It does not read its close, so the goodbye lasts.
    let _silent = bridge.page(BLUEPRINTS).await;
    page.ask(json!({"type": "bridge.stop"})).await;
    assert_eq!(page.closed().await, 4503);
    let (arrival, taken) = Arrival::new(Link::Start);
    let refused = async { bridge.links.send(arrival).await.is_err() || taken.await.is_err() };
    let refused = timeout(Duration::from_secs(1), refused).await;
    assert!(!bridge.task.is_finished(), "it is still saying goodbye");
    assert_eq!(refused, Ok(true), "whoever brings a link knows at once");
}

/// Sends two requests at once and returns the numbers of the answers until the close.
async fn answers_to_both(page: &mut Page, first: Value, second: Value) -> Vec<Value> {
    for request in [first, second] {
        let text = Message::text(request.to_string());
        page.socket.feed(text).await.expect("the page sends");
    }
    page.socket.flush().await.expect("the page sends");
    let mut answers = Vec::new();
    while let Some(Ok(Message::Text(text))) = page.socket.next().await {
        let message: Value = serde_json::from_str(&text).expect("the bridge speaks JSON");
        answers.extend(message.get("id").cloned());
    }
    answers
}

#[tokio::test]
async fn a_page_that_must_go_gets_nothing_more() {
    // Without an order, what comes first would be chance: one time proves nothing.
    let mut bridge = Running::start(NO_GAME).await;
    for _ in 0..8 {
        let pairing = bridge.expect_pairing(HAULING).await;
        let mut page = bridge.page_with(HAULING, &pairing).await;
        let revoke = json!({"type": "pairing.revoke", "id": 1, "pairing_id": pairing.id});
        let list = json!({"type": "pairing.list", "id": 2});
        assert_eq!(answers_to_both(&mut page, revoke, list).await, [1]);
    }
    for _ in 0..4 {
        let mut page = bridge.page(HAULING).await;
        page.put("replace", "a", "1", json!({})).await;
        let stop = json!({"type": "bridge.stop", "id": 1});
        let delete = json!({"type": "store.delete_all", "id": 2});
        assert_eq!(answers_to_both(&mut page, stop, delete).await, [1]);
        bridge = bridge.relaunch().await;
        let mut page = bridge.page(HAULING).await;
        let read = page.ask(json!({"type": "store.read", "limit": 10})).await;
        assert_eq!(read["records"].as_array().unwrap().len(), 1);
    }
}

#[tokio::test]
async fn a_link_pairs_its_own_site_and_the_pairing_lasts() {
    let bridge = Running::start(NO_GAME).await;
    let pairing = bridge.expect_pairing(HAULING).await;

    let mut foreign = Page::connect(bridge.port, BLUEPRINTS).await;
    foreign.hello(&pairing, &[1]).await;
    assert_eq!(foreign.closed().await, 4404);

    let page = bridge.page_with(HAULING, &pairing).await;
    assert_eq!(page.welcome["passphrase"], "missing");
    assert_eq!(page.welcome["store_recovered"], false);
    assert!(page.welcome["signals"].as_array().unwrap().len() > 50);
    let recorded = page.proof.clone();

    let bridge = bridge.restart(page).await;
    bridge.page_with(HAULING, &pairing).await;

    // A recorded proof does not fit the new nonce.
    let mut replay = Page::connect(bridge.port, HAULING).await;
    replay.hello(&pairing, &[1]).await;
    replay.next().await;
    replay.send(&recorded).await;
    assert_eq!(replay.closed().await, 4401);
}

#[tokio::test]
async fn the_handshake_refuses_everything_else() {
    let bridge = Running::start(NO_GAME).await;
    let pairing = bridge.expect_pairing(HAULING).await;
    let connect = || Page::connect(bridge.port, HAULING);

    let mut page = connect().await;
    page.hello(&pairing, &[2, 3]).await;
    assert_eq!(page.closed().await, 4409);

    let mut page = connect().await;
    page.hello(&Pairing::from_secret(&Bytes([200; 32])), &[1])
        .await;
    assert_eq!(page.closed().await, 4404);

    for text in [
        "",
        "{",
        "[]",
        r#"{"type":"store.delete_all","id":1}"#,
        r#"{"type":"prove","proof":"x"}"#,
    ] {
        let mut page = connect().await;
        page.send_text(text).await;
        assert_eq!(page.closed().await, 4400, "{text}");
    }
    let mut page = connect().await;
    page.socket.send(Message::binary(vec![1])).await.unwrap();
    assert_eq!(page.closed().await, 4400);
}

#[tokio::test]
async fn too_many_connections_are_told_so() {
    let bridge = Running::start(NO_GAME).await;
    let mut open = Vec::new();
    for _ in 0..limits::CONNECTIONS_PER_ORIGIN {
        open.push(Page::connect(bridge.port, HAULING).await);
    }
    assert_eq!(
        Page::connect(bridge.port, HAULING).await.closed().await,
        4430
    );
    bridge.page(BLUEPRINTS).await;
    drop(open);
    tokio::time::sleep(Duration::from_millis(100)).await;
    bridge.page(HAULING).await;
}

#[tokio::test]
async fn bad_messages_are_answered_and_abuse_is_closed() {
    let bridge = Running::start(NO_GAME).await;
    let mut page = bridge.page(HAULING).await;
    for (request, code) in [
        (json!({"type": "game.trigger"}), "unknown_type"),
        (json!({"type": "subscribe"}), "invalid_request"),
        (
            json!({"type": "subscribe", "paths": ["actor"]}),
            "unknown_path",
        ),
        (
            json!({"type": "subscribe", "paths": ["actor.nothing"]}),
            "unknown_path",
        ),
        (
            json!({"type": "subscribe", "paths": ["actor.state"]}),
            "personal_field",
        ),
        (
            json!({"type": "subscribe", "paths": ["a.".repeat(200)]}),
            "limit_exceeded",
        ),
        (
            json!({"type": "subscribe", "paths": vec!["a.b"; 129]}),
            "limit_exceeded",
        ),
        (
            json!({"type": "passphrase.set", "passphrase": " ", "remember": false}),
            "invalid_passphrase",
        ),
        (
            json!({"type": "passphrase.set", "passphrase": "ñ", "remember": false}),
            "invalid_passphrase",
        ),
        (
            json!({"type": "store.delete", "kind": "a", "record_id": "b"}),
            "not_found",
        ),
        (
            json!({"type": "pairing.revoke", "pairing_id": Bytes([0; 16])}),
            "not_found",
        ),
    ] {
        let answer = page.ask(request.clone()).await;
        assert_eq!(
            (&answer["type"], &answer["code"]),
            (&json!("error"), &json!(code)),
            "{request}"
        );
    }
    let mut hello = page.proof.clone();
    hello["id"] = 77.into();
    page.send(&hello).await;
    let answer = page.wait_for(|m| m["type"] == "error").await;
    assert_eq!(answer["code"], "invalid_request");

    // The page knows why, also if most of the message was still on its way.
    for bytes in [limits::PAGE_MESSAGE_BYTES + 1, 4 * 1024 * 1024] {
        let mut page = bridge.page(HAULING).await;
        page.send_text(&"x".repeat(bytes)).await;
        assert_eq!(page.closed().await, 1009);
    }

    let mut page = bridge.page(HAULING).await;
    page.send_text("no json").await;
    assert_eq!(page.closed().await, 4400);

    let mut page = bridge.page(HAULING).await;
    for _ in 0..=limits::MESSAGE_BURST + 20 {
        if page
            .socket
            .send(Message::text(r#"{"type":"pairing.list","id":1}"#))
            .await
            .is_err()
        {
            break;
        }
    }
    assert_eq!(page.closed().await, 4429);
}

#[tokio::test]
async fn both_sites_share_one_store() {
    let bridge = Running::start(NO_GAME).await;
    let mut one = bridge.page(HAULING).await;
    let mut two = bridge.page(BLUEPRINTS).await;

    let put = one
        .put("if_absent", "contract.ended", "c", json!({"n": 1}))
        .await;
    assert_eq!(
        (&put["outcome"], &put["written_by"]),
        (&json!("written"), &json!(HAULING))
    );
    let changed = two.wait_for(|m| m["type"] == "store.changed").await;
    assert_eq!(changed["next"], put["next"]);
    let kept = two
        .put("if_absent", "contract.ended", "c", json!({"n": 2}))
        .await;
    assert_eq!(
        (&kept["outcome"], &kept["written_by"]),
        (&json!("kept_existing"), &json!(HAULING))
    );

    let page = two.ask(json!({"type": "store.read", "limit": 10})).await;
    assert_eq!(page["records"][0]["data"]["n"], 1);
    assert_eq!(page["records"][0]["written_by"], json!(HAULING));
    assert_eq!(page["epoch"], two.welcome["epoch"]);

    let bad = one
        .put("replace", "a", "b", json!({"playerName": "x"}))
        .await;
    assert_eq!(bad["code"], "forbidden_field");
    let large = "x".repeat(limits::RECORD_BYTES);
    assert_eq!(
        one.put("replace", "a", "b", json!({"d": large})).await["code"],
        "limit_exceeded"
    );
    assert_eq!(
        one.put("replace", "A", "b", json!({})).await["code"],
        "invalid_request"
    );

    assert_eq!(
        two.ask(json!({"type": "store.delete_all"})).await["type"],
        "ok"
    );
    let read = one
        .ask(json!({"type": "store.read", "epoch": page["epoch"], "after": 1, "limit": 10}))
        .await;
    assert_eq!(
        (&read["reset"], &read["records"]),
        (&json!(true), &json!([]))
    );

    one.put("replace", "a", "1", json!({})).await;
    assert_eq!(
        one.ask(json!({"type": "store.delete", "kind": "a", "record_id": "1"}))
            .await["type"],
        "ok"
    );
    assert_eq!(
        one.ask(json!({"type": "store.delete_kind", "kind": "a"}))
            .await["type"],
        "ok"
    );
}

#[tokio::test]
async fn a_replaced_store_is_said_once() {
    let bridge = Running::start_with(NO_GAME, |config, _| {
        std::fs::create_dir_all(&config.folder).unwrap();
        std::fs::write(config.folder.join("store.redb"), "damaged").unwrap();
    })
    .await;
    let mut page = bridge.page(HAULING).await;
    assert_eq!(page.welcome["store_recovered"], true);
    // Once this is answered, the bridge knows that the page was told.
    page.ask(json!({"type": "pairing.list"})).await;
    assert_eq!(bridge.page(HAULING).await.welcome["store_recovered"], false);
}

#[tokio::test]
async fn a_revoked_pairing_ends_its_connections_only() {
    let bridge = Running::start(NO_GAME).await;
    let pairing = bridge.expect_pairing(HAULING).await;
    let mut victim = bridge.page_with(HAULING, &pairing).await;
    let mut other = bridge.page(HAULING).await;
    let mut foreign = bridge.page(BLUEPRINTS).await;

    let revoke = json!({"type": "pairing.revoke", "pairing_id": pairing.id});
    assert_eq!(foreign.ask(revoke.clone()).await["code"], "not_found");
    let list = other.ask(json!({"type": "pairing.list"})).await;
    assert_eq!(list["pairings"].as_array().unwrap().len(), 2);
    assert_eq!(other.ask(revoke).await["type"], "ok");
    assert_eq!(victim.closed().await, 4410);
    assert_eq!(
        other.ask(json!({"type": "pairing.list"})).await["pairings"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    let mut again = Page::connect(bridge.port, HAULING).await;
    again.hello(&pairing, &[1]).await;
    assert_eq!(again.closed().await, 4404);
}

#[tokio::test]
async fn nobody_there_ends_the_bridge_and_a_link_delays_it() {
    let idle = Duration::from_millis(600);
    let bridge = Running::start_with(NO_GAME, |config, _| {
        config.idle = idle;
        config.idle_total = idle * 3;
    })
    .await;
    let page = bridge.page(HAULING).await;
    tokio::time::sleep(idle * 2).await;
    assert!(!bridge.task.is_finished(), "a page is there");
    drop(page);
    let alone = Instant::now();
    while !bridge.task.is_finished() && alone.elapsed() < idle * 6 {
        let _ = bridge.links.try_send(Arrival::new(Link::Start).0);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(alone.elapsed() > idle * 2, "links keep it");
    assert!(alone.elapsed() < idle * 5, "but not forever");
}

#[tokio::test]
async fn the_files_never_hold_a_passphrase_or_a_personal_field() {
    let bridge = Running::start(NO_GAME).await;
    let mut page = bridge.page(HAULING).await;
    page.set_passphrase(PASSPHRASE, false).await;
    page.put("replace", "a", "1", json!({"player_name": "canary name"}))
        .await;
    page.put("replace", "a", "2", json!({"marker": "is here"}))
        .await;
    bridge.stop(page).await;
    for (file, there) in [
        ("store.redb", "is here"),
        ("pairings.json", HAULING.as_str()),
    ] {
        let bytes = std::fs::read(bridge.config.folder.join(file)).unwrap();
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.contains(there), "{file} is readable");
        assert!(!text.contains("canary"), "{file}");
    }
}
