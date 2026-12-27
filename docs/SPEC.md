# hexadian-telemetry-bridge

<!-- hex-spec/2 -->

## Requirements

### Capability: Game connection

#### Requirement: REQ-GAME-READ-ONLY The game is only read
The program MUST NOT call `TriggerGameAction`, MUST NOT have a message that names an action and MUST NOT contain that call once linked. The only call to the action service is `ListTriggerableActions`, which tests the passphrase and whose answer is discarded. Why: telemetry must never make the game act.

Status: implemented

##### Scenario: No message makes the game act
- GIVEN a page connected and streaming
- WHEN it sends every message of the protocol and an unknown one
- THEN the game records zero action calls

#### Requirement: REQ-GAME-LOOPBACK Only this computer
The program MUST listen and dial only on `127.0.0.1`. It MUST have no updates of its own, analytics or any other connection.

Status: implemented

##### Scenario: Sockets of the running program
- GIVEN the program with two pages connected
- WHEN its TCP addresses are listed
- THEN all are loopback

#### Requirement: REQ-GAME-BUILD Only known builds are read
Before each dial the file version of the program that listens on the port of the game MUST be read, and its first three numbers MUST be in `crates/schema/sdk.toml`. Otherwise the state MUST be `unsupported_build` and nothing else is relayed. Why: a wrong schema can decode wrong values without an error.

Status: implemented

##### Scenario: Unknown build
- GIVEN a game with a build that is not in the table
- WHEN a page gives the passphrase
- THEN the state is unsupported_build and the game receives no call

##### Scenario: Unreadable build
- GIVEN a listener whose version cannot be read
- WHEN a page gives the passphrase
- THEN the state is unsupported_build

#### Requirement: REQ-GAME-SAME-USER The passphrase goes only to the player's game
The program at the other end MUST belong to the same Windows user, checked on the open connection before its first byte, and a session MUST have one connection that never dials again by itself. If Windows does not say, it counts as another user.

Status: implemented

##### Scenario: Another user has the port
- GIVEN a listener of another Windows user
- WHEN the bridge would dial
- THEN the state is game_unreachable and that program receives nothing

#### Requirement: REQ-GAME-STATES States and retries
The states, their causes and the backoff MUST be those of `docs/protocol.md`, section Status. After `UNAUTHENTICATED` nothing is dialled until a new passphrase arrives. The game is dialled only while a page is authenticated.

Status: implemented

##### Scenario: Wrong passphrase
- GIVEN the game refuses the passphrase
- WHEN time passes
- THEN the state is passphrase_rejected and there are no more calls

##### Scenario: Nobody is there
- GIVEN the last page leaves
- WHEN time passes
- THEN the stream is closed

#### Requirement: REQ-GAME-PASSPHRASE Life of the passphrase
The passphrase MUST live only in memory unless the player chose to be remembered; then it is kept in the Windows Credential Manager of that user, only after the game accepted it. It MUST NOT appear in a file, a log, an error or a message to a page. Forgetting or a refusal by the game deletes it.

Status: implemented

##### Scenario: A bad paste
- GIVEN an accepted passphrase is remembered
- WHEN the player pastes a wrong one to be remembered
- THEN the good one is still in the Credential Manager

### Capability: Schema

#### Requirement: REQ-SCHEMA-OFFICIAL The schema is the official one
The vendored protocol files MUST be those of the official SDK at the tag of `crates/schema/sdk.toml`, unchanged and with its licence and notice, and the crates of the SDK MUST be at the same tag. A change of the tag or of the builds MUST be recorded as reviewed. `scripts/schema_guard.py` fails otherwise, in every pull request.

Status: implemented

##### Scenario: An altered file
- GIVEN a vendored file with one number changed
- WHEN the guard runs
- THEN it fails and names the file

#### Requirement: REQ-SCHEMA-PATHS Fields are named one by one
A page MUST name the fields it wants by their path. A path that is not in the schema or names a whole section is refused with its position. A path to a message that contains a personal field is refused: such a field is relayed only by its own path.

Status: implemented

##### Scenario: A section
- GIVEN a page asks for actor
- WHEN it subscribes
- THEN the answer is the error unknown_path and the previous subscription stays

##### Scenario: A personal field inside
- GIVEN a page asks for actor.state
- WHEN it subscribes
- THEN the answer is the error personal_field

#### Requirement: REQ-SCHEMA-RELAY Values pass unchanged
Each connection MUST receive only the fields it named, with the values of the protobuf JSON mapping. A field that the game did not send is missing. The details of the tracked contract, which the game sends once per revision, MUST be in every frame of that revision. Unknown fields are ignored without failing. How the fields behave in the game, with the source of each fact, is in `docs/telemetry-contract.md`; a change of the SDK tag MUST review it.

Status: implemented

##### Scenario: A page that comes late
- GIVEN the game sent the details of a contract before
- WHEN another page connects and subscribes to the tracked contract
- THEN its frames have the details

### Capability: Pages

#### Requirement: REQ-PAGE-ORIGIN Only the two sites
A connection MUST be upgraded only with the exact path, the exact `Host` and exactly one allowed `Origin`, and only from a program of the same Windows user. There is no setting for it; development origins exist only in builds with `dev-origins`.

Status: implemented

##### Scenario: A hostile page
- GIVEN a request with the origin https://evil.example
- WHEN it asks for the upgrade
- THEN the answer is 403 without any CORS header

#### Requirement: REQ-PAGE-PAIRING Pairing by both sides
Before anything else both sides MUST prove the key of a pairing, the bridge first, as `docs/protocol.md` says. A link works once, for 120 seconds and only for its own origin.

Status: implemented

##### Scenario: A link of another site
- GIVEN a pending link for one site
- WHEN the other site uses its pairing
- THEN the connection closes with 4404

##### Scenario: A recorded proof
- GIVEN the proof of an earlier connection
- WHEN it is sent again
- THEN the connection closes with 4401

#### Requirement: REQ-PAGE-REVOKE Revoking
A page MUST be able to list and revoke the pairings of its own origin only. A revoked pairing closes its connections. `ok` means that it is on disk.

Status: implemented

##### Scenario: Revoked while connected
- GIVEN two pages of one site with their own pairings
- WHEN one revokes the other
- THEN the other closes with 4410 and cannot come back

#### Requirement: REQ-PAGE-LIMITS Limits
Every limit of `docs/protocol.md` MUST hold, and a slow page MUST NOT delay another. When its queue is full the oldest frame is dropped and counted, and its discrete events move to the next one.

Status: implemented

##### Scenario: A slow page
- GIVEN one page does not read
- WHEN the other keeps reading
- THEN the other receives every frame

### Capability: Store

#### Requirement: REQ-STORE-SHARED One store for both sites
There MUST be one store for each Windows user, read and written by both sites, which survives closing the sites and the program. The bridge records who wrote each record and tells every page of each change. Kinds and members it does not know are kept.

Status: implemented

##### Scenario: One writes and the other reads
- GIVEN a record written by one site
- WHEN the other site connects after a restart
- THEN it reads the record and who wrote it

#### Requirement: REQ-STORE-DERIVED Never frames or personal fields
The bridge MUST NOT write frames. It MUST refuse a record that names a personal field or a passphrase. This guards against mistakes: it cannot recognise a personal value under another name.

Status: implemented

##### Scenario: A personal field
- GIVEN a record with a member playerName
- WHEN it is written
- THEN the answer is forbidden_field

#### Requirement: REQ-STORE-DELETE The player deletes
One record, a kind or everything MUST be deletable. Deleting everything MUST leave no trace of it in the file. After any removal the readers start again from the beginning.

Status: implemented

##### Scenario: Everything
- GIVEN a store with records
- WHEN delete_all is sent
- THEN the file no longer has their content

#### Requirement: REQ-STORE-DAMAGE Damage and disk
The content of the file MUST be checked when it is opened. A damaged file MUST be replaced and the next page told, also after a restart. A file that is busy or that the disk refuses MUST NOT be replaced. The content of the records MUST be read one record at a time when the file is opened, and the space that an origin uses MUST be the same before and after closing it, whatever numbers the records hold (no test measures the memory). A cursor MUST NOT be used twice in one epoch. A full origin keeps room for the other and for consent records, which are at most 128 of 1 KiB for each origin.

Status: implemented

##### Scenario: A busy file
- GIVEN another program has the store open
- WHEN the bridge starts
- THEN it does not start and the file is untouched

### Capability: Program

#### Requirement: REQ-PROGRAM-LIFE Start and stop
The program MUST start with one valid link, run once for each user, and hand its link to the one that is running, over a pipe of that same user only. A link that a stopping bridge does not take MUST start the next one. It MUST exit on `bridge.stop` or after 120 seconds without an authenticated page. If a valid link cannot start it, a window MUST say why and what to do. A bad link, which any page can open, MUST show nothing.

Status: implemented

##### Scenario: Second start
- GIVEN the program is running
- WHEN it is started with a link of the other site
- THEN the second one exits and the first accepts that site

#### Requirement: REQ-PROGRAM-LOGS Logs
Logs MUST go to standard error with event names, states and counts, never with received values, passphrases, keys, links or records.

Status: implemented

##### Scenario: A bad link
- GIVEN an argument that is not a link
- WHEN the program starts
- THEN it says only that the link is not valid

#### Requirement: REQ-PROGRAM-PROTOCOL The document is the contract
`docs/protocol.md` and `crates/protocol` MUST describe the same messages, codes and test vectors. `crates/protocol` MUST build for WebAssembly, so that the pages use the same code.

Status: implemented

##### Scenario: A new message
- GIVEN a message without an example in the document
- WHEN the tests run
- THEN they fail

#### Requirement: REQ-PROGRAM-WELCOME Opened by hand
With no argument the program MUST NOT listen. It MUST say, in Spanish or English as Windows does, what it does, its limits, how it uses data, how to have a remembered passphrase forgotten, whom to ask, and that it is unofficial, and offer to open the site.

Status: implemented

##### Scenario: From the Start menu
- GIVEN the program is installed
- WHEN the player opens it from the Start menu
- THEN a window explains it and nothing listens

### Capability: Distribution

#### Requirement: REQ-DIST-PACKAGE Installation
The program MUST be an MSIX package, which Windows installs for one user without administrator rights. The package MUST register only the `hexadian-telemetry` scheme, pass the link as one quoted argument, hold the licences and notices of everything linked, the standard library of Rust included, and touch no file of the game. An update MUST keep the store. Removing it MUST remove the program, the scheme, the store and the pairings.

Status: implemented

##### Scenario: A whole life
- GIVEN a computer without the program
- WHEN the package is installed, started by a link, updated and removed
- THEN the update keeps the store and nothing is left at the end

#### Requirement: REQ-DIST-SIMPLE A simple download
The player MUST be able to install it from the button of a Hexadian page, without a step in between and without signing in anywhere (decision of the owner, 2026-12-23). That is why it is distributed by the Microsoft Store, which signs it: a program signed by nobody makes Windows warn against it. That the Store installs it without an account is still to be checked with version 1.0.0; until then nothing may promise it.

Status: planned

##### Scenario: A Windows user without a Microsoft account
- GIVEN a local user of Windows who has not signed in to the Store
- WHEN they press the button of the page and accept
- THEN the program is installed and nothing asks them to sign in

#### Requirement: REQ-DIST-REPRODUCIBLE The same bytes
Two builds of the same commit with the same tools MUST give the same program, whatever the folders of the code and of cargo. The build MUST write the versions of its tools beside the program, the linker and the Windows SDK included, and fail if it cannot know them. It MUST hold no path of the computer that built it, need no library beside it and load libraries only from the folder of the system.

Status: implemented

##### Scenario: Two computers
- GIVEN two computers that build the same commit in different folders
- WHEN the two programs are compared
- THEN they are equal

#### Requirement: REQ-DIST-RELEASE Release
A tag `v1.2.3` in `main`, equal to the version of the workspace, MUST publish the unsigned package, the program, the versions of the tools, their SHA-256 sums and a proof of where they were built. Only the owner of the repository may make, move or delete such a tag. It MUST be refused while `packaging/identity.toml` has the values for tests. The Microsoft Store signs and serves the package; no credential of the Store may be in this repository.

Status: implemented

##### Scenario: A tag that is not the version
- GIVEN a tag that differs from the version of the workspace
- WHEN the workflow runs
- THEN nothing is published

### Capability: Tests

#### Requirement: REQ-TEST-PLAN Tests run as planned shards
The continuous integration MUST make its shards from the tests that exist, with each test in one shard for each build, and `.github/test-plan.toml` as the only configuration. The class of a shard MUST depend only on what its tests need. The check `Test` MUST fail if any job failed or did not run, if a planned test did not run or pass, or if the coverage of all lines or of the changed ones is low. No test may run outside the plan, except those of the scripts and the one that installs the package, which `Test` also needs. The report MUST be written also when a test fails.

Status: implemented

##### Scenario: A test that nobody runs
- GIVEN a new test marked `#[ignore]` that no class runs and no reason skips
- WHEN the plan is made
- THEN it fails and names the test
