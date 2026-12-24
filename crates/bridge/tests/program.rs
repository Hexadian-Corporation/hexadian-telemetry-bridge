//! The real program with the real Windows. It uses the player's own folder, port and pipe, so it runs
//! only when asked: `cargo test --test program -- --ignored`.
#![cfg(windows)]
#![allow(clippy::unwrap_used)]

#[path = "common/mod.rs"]
mod common;

use std::{
    fs::OpenOptions,
    os::windows::fs::OpenOptionsExt,
    process::{Child, Command, Stdio},
    time::Duration,
};

use common::{BLUEPRINTS, HAULING, Page};
use hexadian_telemetry_bridge::{
    welcome,
    windows::{bind_exclusive, local_data, tcp_ends},
};
use hexadian_telemetry_protocol::{Bytes, Link, Origin, PORT, handshake::Pairing};
use serde_json::json;

fn program() -> Command {
    // Where it is now: the tests may run on another computer than the one that compiled them.
    let name = "CARGO_BIN_EXE_hexadian-telemetry-bridge"; // pragma: allowlist secret
    let here = std::env::var_os(name);
    Command::new(here.unwrap_or_else(|| env!("CARGO_BIN_EXE_hexadian-telemetry-bridge").into()))
}

fn link(origin: Origin, secret: u8) -> String {
    let secret = Bytes([secret; 32]);
    Link::Pair { origin, secret }.to_text()
}

/// Ends the program even if the test fails.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[tokio::test]
#[ignore = "uses the folder, port and pipe of the player"]
async fn one_program_serves_both_sites_on_loopback_only() {
    drop(bind_exclusive(PORT).expect("no bridge is running"));
    let mut first = Running(
        program()
            .arg(link(HAULING, 41))
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    tokio::time::sleep(Duration::from_secs(2)).await;

    let pairing = |secret| Pairing::from_secret(&Bytes([secret; 32]));
    let mut page = Page::connect(PORT, HAULING).await;
    page.authenticate(HAULING, &pairing(41)).await;

    let second = program().arg(link(BLUEPRINTS, 42)).status().unwrap();
    assert!(second.success(), "it hands the link over and exits");
    tokio::time::sleep(Duration::from_millis(300)).await;
    let mut other = Page::connect(PORT, BLUEPRINTS).await;
    other.authenticate(BLUEPRINTS, &pairing(42)).await;

    let ends = tcp_ends(first.0.id());
    assert!(ends.len() >= 3, "a listener and two pages: {ends:?}");
    assert!(ends.iter().all(|end| end.ip().is_loopback()), "{ends:?}");

    for (page, secret) in [(&mut other, 42), (&mut page, 41)] {
        let id = pairing(secret).id;
        page.send(&json!({"type": "pairing.revoke", "id": 1, "pairing_id": id}))
            .await;
        page.wait_for(|m| m["type"] == "ok").await;
        assert_eq!(page.closed().await, 4410);
    }

    let third = program().arg(link(HAULING, 43)).status().unwrap();
    assert!(third.success());
    tokio::time::sleep(Duration::from_millis(300)).await;
    let mut page = Page::connect(PORT, HAULING).await;
    page.authenticate(HAULING, &pairing(43)).await;
    page.send(&json!({"type": "bridge.stop", "id": 2})).await;
    page.wait_for(|m| m["type"] == "ok").await;
    assert_eq!(page.closed().await, 4503);
    assert!(first.0.wait().unwrap().success());
    let mut said = String::new();
    let mut stderr = first.0.stderr.take().unwrap();
    std::io::Read::read_to_string(&mut stderr, &mut said).unwrap();
    assert!(said.contains("pairing_expected"), "{said}");
    for secret in [41, 42, 43] {
        let link = link(HAULING, secret);
        let secret = link.rsplit('=').next().unwrap();
        assert!(!said.contains(secret), "{said}");
    }
}

/// Reads the window of the program and presses a button. Its text, in either language, must be one of
/// `texts`, and the program must end as `success` says.
fn read_and_press(program: &mut Command, button: i32, texts: [&str; 2], success: bool) {
    let mut running = Running(program.spawn().unwrap());
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/common/window.ps1");
    let output = Command::new("powershell")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", script])
        .args(["-Process", &running.0.id().to_string()])
        .args(["-Button", &button.to_string()])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let words = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
    let said = words(&String::from_utf8(output.stdout).unwrap());
    assert!(texts.iter().any(|text| said == words(text)), "{said}");
    assert_eq!(running.0.wait().unwrap().success(), success);
}

const LANGUAGES: [u16; 2] = [0x0c0a, 0x0409];
const ONLY_BUTTON: i32 = 2;
const NO: i32 = 7;

#[test]
#[ignore = "opens a window"]
fn opened_by_hand_it_says_what_it_is() {
    read_and_press(&mut program(), NO, LANGUAGES.map(welcome::text), true);
}

#[test]
#[ignore = "uses the real port and opens a window"]
fn it_says_that_its_port_is_taken() {
    let _listener = std::net::TcpListener::bind(("127.0.0.1", PORT)).unwrap();
    let texts = LANGUAGES.map(|language| welcome::failure(language, true));
    let mut program = program();
    read_and_press(
        program.arg(Link::Start.to_text()),
        ONLY_BUTTON,
        texts,
        false,
    );
}

#[test]
#[ignore = "uses the real folder and opens a window"]
fn it_says_that_it_cannot_open_its_data() {
    let name = if cfg!(feature = "dev-origins") {
        "hexadian-telemetry-bridge-dev"
    } else {
        "hexadian-telemetry-bridge"
    };
    let folder = local_data().unwrap().join(name);
    std::fs::create_dir_all(&folder).unwrap();
    let _held = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .open(folder.join("store.redb"))
        .unwrap();
    let texts = LANGUAGES.map(|language| welcome::failure(language, false));
    let mut program = program();
    read_and_press(
        program.arg(Link::Start.to_text()),
        ONLY_BUTTON,
        texts,
        false,
    );
}

#[test]
fn a_bad_link_does_not_start_it() {
    for arguments in [
        vec!["--help".to_owned()],
        vec!["hexadian-telemetry://pair?v=1".to_owned()],
        vec![link(HAULING, 1), "more".to_owned()],
    ] {
        assert!(!program().args(&arguments).status().unwrap().success());
    }
}

#[test]
fn a_refused_link_is_not_written_anywhere() {
    let output = program()
        .arg("hexadian-telemetry://pair?v=1&origin=https%3A%2F%2Fcanary.example&s=canary")
        .stderr(Stdio::piped())
        .stdout(Stdio::piped())
        .output()
        .unwrap();
    let said = String::from_utf8([output.stderr, output.stdout].concat()).unwrap();
    assert!(said.contains("not_started"), "{said}");
    assert!(!said.contains("canary"), "{said}");
}
