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
- Starts when you press "Connect" on the site (opened by hand it only says what it is), and stops when you tell it to or after two minutes with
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

Privacy: `PRIVACY.md`. Support: arkaivos@hexadian.com. Security problems: `SECURITY.md`.

## Status

Version 1.0.0 is in the [Microsoft Store](https://apps.microsoft.com/detail/9NBS7XT77TK6), which signs it,
as "Hexadian Telemetry Bridge", published by Naldwax.

## Install, update and remove

Windows installs it for your user, without administrator rights. It adds the program and the link
`hexadian-telemetry://`, which lets the site start it. No service, no scheduled task, nothing in the
folder of the game.

How many clicks it takes (the ones of the Store, to be confirmed with its first version):

| Step | Clicks | Why |
|---|---|---|
| Install, from the Hexadian page | 2 | The button of the page, and "Install" in the window of Windows |
| Turn on Game Telemetry in the game: Options > Comms, FOIP, VR & Head Tracking | In the game | Only you may change the options of the game |
| Copy the passphrase of the game to the page | In the game and the page | The bridge does not read the files of the game |
| "Connect" on the page, and "Open" in the question of the browser | 2 | A browser asks before it starts a program |
| "Allow" in the other question of the browser, the first time on each site | 1 | A browser asks before a site connects to your computer |

The Store updates it, and an update keeps your data. Removing it from Windows deletes the program, the
link, the records and the connected sites. If you asked it to remember the passphrase, press "Forget" on
the page before: Windows does not delete that one.

## Check what you run

The same code gives the same program, byte by byte. With the tools of "Build and test", on Windows:

1. Take the code of the version: `git checkout v1.2.3`.
2. `python scripts/build_release.py --out check` builds the program and writes its SHA-256 sum.
3. Compare it with `SHA256SUMS` of that release, and with the program that the Store installed:

   ```powershell
   Get-FileHash "$((Get-AppxPackage *TelemetryBridge*).InstallLocation)\hexadian-telemetry-bridge.exe"
   ```

The tools also have to be the same, the linker of Visual Studio and the Windows SDK included: `BUILT-WITH.txt` of the release
says their versions, and step 2 writes the ones that you have used in a file with that name. Without
building anything, `gh attestation verify` says which commit and workflow made the file.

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
cargo test -- --ignored                   # the real program: uses its real folder, port, pipe and screen
python scripts/schema_guard.py
python -m unittest discover -s scripts
```

### How the tests run in the continuous integration

`scripts/test_plan.py` makes the plan on each run from the tests that exist. A new test enters it by
itself: no workflow and no list has to change.

- `.github/test-plan.toml` is the only configuration: how the tests are compiled, how long a shard takes,
  the lowest coverage, and the classes.
- A class says what its tests need and on which computer that is. A test that needs something special goes
  to its class by its name, with `tests`. One marked `#[ignore]` needs a class that runs it, or a reason in
  `[skips]`; without either, there is no plan.
- No test is added as a step of a workflow. `scripts/test_test_plan.py` fails if one is. Two are outside
  the plan: the tests of the scripts, and `scripts/test_install.ps1`, which installs the real package and
  trusts a certificate, so it has a computer of its own.
- The examples of the documentation of Rust are not tests here: the plan does not see them, so each crate
  turns them off.
- A merge needs two checks: `Policy` and `Test`. `Test` fails if any other job failed or did not run, if a
  planned test did not run or pass, or if the coverage is low. No shard is a required check.

The tests are compiled once, with `cargo nextest archive`, and each shard runs its part.

### Release

1. The version, in `Cargo.toml`, and the values of the Store, in `packaging/identity.toml`, enter with a
   pull request.
2. A tag `v` and that version, in `main`, which only the owner of the repository can make, runs `.github/workflows/release.yml`. It builds the program
   twice, compares both, makes the package and publishes everything in a release of this repository.
3. The package is given to the Microsoft Store from outside this repository.
4. The web applications can refuse a version that is too old and ask for an update. Their minimum goes up only when an older
   version is wrong or unsafe, and only once the new one can be installed from the Microsoft Store.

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
