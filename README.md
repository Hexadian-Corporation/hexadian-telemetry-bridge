# hexadian-telemetry-bridge

**An unofficial project, made by fans. It is independent of Roberts Space Industries and Cloud
Imperium Games, which neither endorse nor support it.**

A small Windows program that lets the Hexadian web applications, open in a browser on your computer,
read the telemetry that Star Citizen offers on that same computer. A browser cannot read it by itself.

This repository is public so that anyone can read the code that runs on their computer.

## What it does

- Connects to the telemetry service of the game on your computer, with the passphrase you give it.
- Passes to the Hexadian page only the fields that the page names. A field about you as a person
  (player name, balance, crime stat, shard) is passed only if the page names that very field.
- Keeps **one store on your computer** with the records that the two Hexadian sites write, such as a
  contract you finished, so that either site can show them. You can delete one, a kind or all of them
  from the site.
- Starts when you press "Connect" on the site, and stops when you tell it to or after two minutes with
  no Hexadian page open.

## What it does not do

- It uploads nothing. It only opens connections inside your computer.
- It does not calculate or decide anything with the game's data, and never stores the game's frames.
- It sends no action to the game: it only reads.
- It does not read the files or logs of the game. It looks only at the version number of the running
  game program, to know whether it understands its data.
- It has no accounts, analytics, advertising or updates of its own.

## Limits

- Windows only, and one Windows user at a time.
- Each version works with the game builds listed in `crates/schema/sdk.toml`. With any other build it
  says so and passes nothing, because the data could be read wrong.
- The game must be open with Game Telemetry on. The bridge cannot tell a closed game from one with
  telemetry off.

## Your data

| What | Where | Until |
|---|---|---|
| Records of the two sites | A file in your local application data folder | You delete them, or uninstall |
| The sites you connected | A second file beside it | You revoke them, or uninstall |
| The game's passphrase | In memory; in the Windows Credential Manager only if you choose to be remembered | The bridge stops, or you press "forget" |

What a Hexadian site does with the fields it receives is explained on that site.

Privacy and support: through the Hexadian site you use it from. Security problems: `SECURITY.md`.

## Status

In development. There is no released version yet.

## How it works

- [`docs/SPEC.md`](docs/SPEC.md): what it must do.
- [`docs/protocol.md`](docs/protocol.md): messages, limits and threats.
- [`docs/telemetry-contract.md`](docs/telemetry-contract.md): how the telemetry of the game behaves.

| Crate | What it is |
|---|---|
| `crates/protocol` | Messages, limits, pairing link and handshake. Also builds for WebAssembly |
| `crates/schema` | The official telemetry schema, its supported builds and field paths |
| `crates/bridge` | The program |

### Build and test

It needs Rust (the version in `rust-toolchain.toml`) with the MSVC tools, and `protoc`, with its path in
the `PROTOC` variable.

```text
cargo test
cargo clippy --all-targets -- -D warnings
cargo test --test program -- --ignored    # the real program: uses its real folder, port and pipe
python scripts/schema_guard.py
```

### Update to a new SDK tag

The official SDK has one tag for each release of the game, and a wrong schema can read wrong values
without any error. So:

1. Set the tag in `crates/schema/sdk.toml` and in `Cargo.toml`.
2. Copy the two `.proto` files, `LICENSE` and `NOTICE` of that tag to `crates/schema/proto` and
   `licenses/starcitizen-sdk`, without changes.
3. Set the first three numbers of the file version of `StarCitizen.exe` in `builds`.
4. Run the program with that build of the game and compare what it relays with what the game shows.
5. Run `python scripts/schema_guard.py --accept`. The continuous integration fails without it.

### Dependencies

Few, and checked by `cargo deny` (advisories, licences and origin). The direct ones of the program are
the official SDK, `tokio`, `tokio-tungstenite` (WebSocket), `tonic`, `tower` and `hyper-util` (connection
with the game), `prost` (protobuf), `redb` (store), `serde` and `serde_json`, `windows-sys` (Windows),
`getrandom`, `hmac`, `sha2` and `base64` (pairing), `futures-util` and `thiserror`.

## Contributions

This repository is read-only for the public. Issues and outside pull requests are not accepted. Only the
code owners listed in `CODEOWNERS` can change it.

## License

The code of this repository: PolyForm Noncommercial License 1.0.0 (Modified), see `LICENSE`.

That licence does not cover the material of the Star Citizen SDK, which keeps its own terms: see
[`NOTICE`](NOTICE).

Star Citizen® is a registered trademark of Cloud Imperium Rights LLC and Cloud Imperium Rights Ltd.
