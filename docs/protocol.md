# Bridge protocol, version 1

How a Hexadian web page and the bridge talk to each other on the player's own computer.
The requirements are in [`SPEC.md`](SPEC.md); this document holds the messages, the limits, the
state machines and the threat table. The Rust types in `crates/protocol` are the same catalogue
in code, and a test compares the examples of this document with them.

## Terms

- **Bridge**: this program. **Page**: a Hexadian web application open in a browser on the same
  computer. **Game service**: the telemetry service of the game, on `127.0.0.1:2942`.
- **Origin**: the `Origin` header a browser sends with every WebSocket request. A page cannot
  forge it; a program that is not a browser can.

## Transport

- One WebSocket endpoint: `ws://127.0.0.1:42942/v1`. The bridge binds `127.0.0.1` only and never
  another address, with exclusive use of the port. If the port is taken, it exits; it never tries
  another one. So one bridge runs per computer at a time, even with several Windows users logged in.
- The other end of an accepted connection must belong to a process of the same Windows user as the
  bridge, looked up in the TCP table. Otherwise the socket is closed before anything is read.
- A request is accepted only when ALL of these hold; otherwise the answer is a plain HTTP error with
  no body detail and no CORS header:
  - the method and path are a WebSocket upgrade of `/v1`;
  - `Host` is exactly `127.0.0.1:42942` (this stops DNS rebinding);
  - there is exactly one `Origin` header and it is, byte for byte, an allowed origin.
- Allowed origins: `https://hauling.hexadian.com` and `https://blueprints.hexadian.com`. There is no
  wildcard and no setting. Development origins exist only in a build with the `dev-origins` Cargo
  feature, which release builds do not enable.
- There is no HTTP endpoint, so no CORS or preflight answer is ever given. Browsers do not send a
  preflight for a WebSocket; they ask the player for permission instead (see "What the page must do").
- Messages are JSON text frames, one object each, with a `type`. Binary frames are refused.
- Compression is not negotiated.

### Limits

| Limit | Value | When exceeded |
|---|---|---|
| Message from the page | 64 KiB | close 1009 |
| Message from the bridge | 1 MiB | the bridge splits the answer in pages |
| Open connections | 16, at most 8 per origin | the upgrade completes and closes 4430, so that the page can tell |
| Raw sockets not upgraded yet | 16, for 10 s each | the socket is closed |
| Time to finish the handshake | 10 s | close 4408 |
| Messages from the page | 50 per second, bursts of 200 | close 4429 |
| Subscribed paths | 128 per connection, 200 characters each | error `limit_exceeded` |
| Frames waiting for a slow page | 64 | the oldest is dropped and counted; its events move to the next (at most 256) |
| Time a write may be blocked | 10 s | the connection is dropped |
| Record | 16 KiB of `data` (1 KiB for consent), depth 16; `kind` 64 and `id` 128 characters | error `limit_exceeded`, or `invalid_request` for the names |
| Records written by one origin | 50 000 and 32 MiB of data | error `store_full`; nothing is evicted |
| Pairings kept | 8 per origin | the one unused for longest is removed |
| Pending pairings | 4, each for 120 s | the oldest is removed |

## What the page must do

- **Permission.** Current Chromium browsers and Firefox ask the player before a public site may connect
  to the player's own computer. The page is a top-level secure context, explains the prompt before
  its first connection, asks for the permission state (`loopback-network`, or the older
  `local-network-access`) and shows "blocked by the browser" as a state of its own.
- **Content-Security-Policy.** `connect-src` of the site must list `ws://127.0.0.1:42942`.
- **Link.** It opens the pairing link directly in the click on "Connect". The browser asks for
  confirmation and tells the page nothing, so the page retries the connection for the 120 s the link
  lives, without opening it again. A page cannot know whether the bridge is installed: after ten seconds
  without an answer it says that the bridge does not answer, not that it is missing, and offers the
  installation while it keeps trying. After the 120 s it offers to retry. The bridge may be installed and
  not answer: the player is still reading the question of the browser or refused it, the computer is slow
  to start the program, the browser blocks the connection to this computer, or the program could not
  start, which it says in a window of its own.
- **Wrong proof.** It sends nothing more on that socket and says that another program or another
  Windows user of this computer is using the bridge's port.

## Unknown content

Both sides ignore members they do not know. The page ignores a message type it does not know. The
bridge answers `unknown_type` to a message type it does not know and keeps the connection. A new
member or type is therefore not a new protocol version; a change of meaning is.

## Pairing and authentication

An unpaired connection gets nothing except the handshake. Both sides prove that they hold the same
key, so the page never gives the passphrase to a program that merely took the port.

### Pairing link

The player presses "Connect" on the site. The page creates `S`, 32 random bytes, and opens:

```text
hexadian-telemetry://pair?v=1&origin=https%3A%2F%2Fhauling.hexadian.com&s=<S in base64url>
```

The operating system starts the bridge with that text as its only argument. With
`hexadian-telemetry://start?v=1` it starts without pairing. With no argument, which is what happens when the
player opens it by hand, it does not start: it says what it is and offers to open the site.

If a bridge is already running for this user, the new process hands it the text over a named pipe and
exits. The pipe name contains the user's SID; it is created with `FILE_FLAG_FIRST_PIPE_INSTANCE`,
`PIPE_REJECT_REMOTE_CLIENTS` and an access list for that SID only. Before writing, the new process
checks that the owner of the pipe is its own user, and discards the link if it is not: pipe names are
shared by the whole computer, and another user could have taken this one. The text ends in a line feed,
and the running bridge answers one byte once it has taken the link. A bridge that is stopping gives no
answer; the new process then waits, at most 10 s, until the other is gone, and becomes the bridge.

The link is untrusted input: at most 512 bytes, exactly these parameters once each, an allowed
origin, 32 bytes of `s`. Anything else is discarded without effect. A pending pairing holds
`(origin, S)`, expires after 120 s and is consumed by its first successful use; the same link opened
again while it waits, or once it is a pairing, changes nothing. It can be used only by a
connection whose browser-sent `Origin` is that same origin, so a hostile page that opens the link
with its own `s` gains nothing.

### Handshake

`HMAC` is HMAC-SHA-256. Every input is a list of elements, and each element, literals included, is
written as its length in 4 bytes, big endian, followed by its bytes. `offered` is one element: the
versions in the order sent, 4 bytes big endian each. `chosen` is one element of 4 bytes.

```text
pairing_id   = first 16 bytes of HMAC(S, ["id"])
K            = HMAC(S, ["key"])
transcript   = ["hexadian-telemetry", chosen, offered, origin, pairing_id, np, nb]
bridge proof = HMAC(K, ["bridge", ...transcript])
page proof   = HMAC(K, ["page", ...transcript])
```

1. Page: `hello` with the versions it speaks, `pairing_id` and `np` (32 random bytes).
2. Bridge: looks `pairing_id` up among the kept and the pending pairings of that origin. If it is not
   there, closes 4404. Otherwise answers `challenge` with the chosen version, `nb` (32 random bytes)
   and `proof`.
3. Page: checks `proof`; if it is wrong, closes and sends nothing more. Otherwise sends `prove`.
4. Bridge: checks it in constant time and answers `welcome`, or closes 4401. If the pairing was pending,
   it is now kept, and the pending one is gone.

Both sides compute `K` and `pairing_id` from `S`, so neither is chosen or announced by the other, and
a page that lost the `welcome` simply starts again with the same pair. `S` is then forgotten; `K`
is never sent. The version is the highest both sides speak; if there is none, the bridge closes 4409.
`pairing_id` is not a secret.

The page keeps `K` and `pairing_id` in the browser storage of its own origin. The bridge keeps them
in a small file apart from the store, so damage to the records does not unpair the sites. Pairing one
origin grants nothing to the other.

Test vectors, in hexadecimal. `S` is the bytes `00` to `1f`, `np` is 32 bytes `a1`, `nb` is 32 bytes
`b2`, the origin is `https://hauling.hexadian.com`, `offered` is `[1]` and `chosen` is 1:

```text
pairing_id   = f7304139a3210c25e09d07e959814002
K            = 5dc624887406320f4575c81fb842575acc0bd42d1c23cb597f9fdc8de00b20f3
bridge proof = 080e13b32fe634daff0327491d662d34ceb49a740ea3298d9e82b715d085b91b
page proof   = 49b0dc2eea6490d6ae74a1996315cc2112958d6ad126213448c1f28ea3e07440
```

## Messages

Requests from the page carry `id`, an integer the page chooses. The answer carries the same `id`.
An error is `{"type":"error","id":7,"code":"unknown_path","message":"…"}`; `message` is for
developers, in English, and never repeats received values.

### From the page

```json
{"type":"hello","versions":[1],"pairing_id":"<base64url>","np":"<base64url>"}
{"type":"prove","proof":"<base64url>"}
{"type":"passphrase.set","id":1,"passphrase":"<text>","remember":false}
{"type":"passphrase.forget","id":2}
{"type":"subscribe","id":3,"paths":["actor.state.tracked_contract","vehicle.state.class_name"]}
{"type":"store.put","id":4,"mode":"if_absent","record":{"kind":"contract.ended","id":"c-91","version":1,"provenance":"tracked_contract","data":{}}}
{"type":"store.read","id":5,"kinds":["contract.ended"],"epoch":"e_7a","after":120,"limit":200}
{"type":"store.delete","id":6,"kind":"contract.ended","record_id":"c-91"}
{"type":"store.delete_kind","id":7,"kind":"contract.ended"}
{"type":"store.delete_all","id":8}
{"type":"pairing.list","id":9}
{"type":"pairing.revoke","id":10,"pairing_id":"<base64url>"}
{"type":"bridge.stop","id":11}
```

### From the bridge

```json
{"type":"challenge","version":1,"nb":"<base64url>","proof":"<base64url>"}
{"type":"welcome","bridge_version":"0.1.0","sdk_tag":"sc-5.0.4","schema":"sc.game.telemetry.v1","signals":["actor.state.tracked_contract"],"passphrase":"missing","epoch":"e_7a","store_recovered":false}
{"type":"status","state":"streaming","game_build":"5.0.205.33738","sdk_tag":"sc-5.0.4","remembered":false}
{"type":"frame","n":41,"received_at_ms":1798051200000,"dropped":0,"fields":{"vehicle.state.class_name":"ANVL_Asgard"}}
{"type":"ok","id":1}
{"type":"store.put.done","id":4,"outcome":"kept_existing","version":1,"written_by":"https://blueprints.hexadian.com","next":121}
{"type":"store.page","id":5,"epoch":"e_7a","reset":false,"records":[],"next":120,"more":false}
{"type":"store.changed","epoch":"e_7a","next":121}
{"type":"pairing.page","id":9,"pairings":[{"pairing_id":"<base64url>","created_at_ms":1798051200000,"last_used_at_ms":1798051200000}]}
{"type":"error","id":3,"code":"unknown_path","message":"path 2 is not in the schema"}
```

There is no message, in either direction, that names a game action.

## Subscription and frames

- `subscribe` replaces the whole subscription of that connection; an empty list stops frames. Until
  the first one, no frame is sent. If any path is refused, the previous subscription stays.
- A path is a dotted list of field names of `TelemetryStreamResponse`. It must exist in the schema and
  have at least two names, so a whole section (`actor`) cannot be asked for. A path may end in a
  message or a repeated field; it cannot go through a repeated field.
- Personal fields are `player_name`, `uec_balance`, `crime_stat`, `shard_id` and `shard_name`. A path
  that ends in a message containing one, at any depth, is refused with `personal_field`: such a field
  is relayed only when its own path is named.
- The bridge reads one game stream and sends each connection only the paths that connection asked for,
  never those of another. Each site therefore subscribes to the whole merged list of the shared SDK, so
  that either one alone collects what both need.
- What a page may ask for is decided by the manifests inside the SDK, not by the bridge, which does not
  know them. The bridge guarantees that nothing unnamed is sent.
- `fields` maps each subscribed path to its value. A path is missing when the game did not send it:
  the field, or a message on the way to it, is absent. A plain scalar of a message that is present is always given, with its default if that is what it holds.
- Values follow the protobuf JSON mapping with the original field names: 64-bit integers are
  strings, enums are their names (or the number when unknown), bytes are base64, and `NaN` and the
  infinities are strings. The bridge changes nothing else, with one exception:
- The game sends `actor.state.tracked_contract.details` once per `revision` to each of its clients, and
  the bridge is one client for all pages. The bridge keeps the last details of the current revision and
  puts them in every frame of that revision, so a page that connects later, or loses a frame, has them.
- When a frame is dropped for a slow page, the entries of its `events.events` are put before those of
  the next frame, so no discrete event is lost until 256 are waiting.
- `n` increases by one per frame prepared for the connection. `dropped` counts the frames discarded
  since the previous one because the page was slow. `header.sequence` is relayed only if subscribed.

## Status

`status` is sent after `welcome` and at every change. `remembered` says whether a passphrase is kept on
this computer, so a page that asked for it can tell when Windows refused.

| `state` | Meaning | What the bridge does |
|---|---|---|
| `passphrase_missing` | No passphrase has been given | Does not dial |
| `game_unreachable` | Nothing listens on the port: the game is closed, or Game Telemetry is off. The two cannot be told apart | Retries with backoff |
| `unsupported_build` | The build is not in the table, or cannot be determined | Does not dial; checks again with backoff |
| `connecting` | Dialling | |
| `game_passphrase_unset` | The game answers `UNAVAILABLE`: it has no passphrase yet | Retries with backoff |
| `passphrase_rejected` | The game answers `UNAUTHENTICATED` | Forgets the passphrase and stops dialling until a new one arrives |
| `streaming` | The stream is open. Frames may still not arrive in the menus | Relays |

The bridge dials only while at least one connection is authenticated; with none, it closes the stream
and shows no state to anyone. It starts in `connecting` with a remembered passphrase and in
`passphrase_missing` without one.

| Event, in any state | New state | Then |
|---|---|---|
| `passphrase.set` | `connecting` | Replaces the passphrase and dials at once |
| `passphrase.forget` | `passphrase_missing` | Closes the stream |
| Nothing listens on the port | `game_unreachable` | Backoff, then `connecting` |
| The listener belongs to another Windows user | `game_unreachable` | The same; nothing is sent to it |
| Its build is not in the table or cannot be read | `unsupported_build` | The same; nothing is sent to it |
| `UNAUTHENTICATED`, from the probe or from an open stream | `passphrase_rejected` | Waits for `passphrase.set` |
| `UNAVAILABLE` sent by the game | `game_passphrase_unset` | Backoff, then `connecting` |
| `RESOURCE_EXHAUSTED` | `connecting` | Waits at least 1 s; the passphrase is not rejected |
| Probe accepted and stream open | `streaming` | |
| Timeout, transport error, a frame that does not decode, end of the stream, any other answer | `game_unreachable` | Backoff, then `connecting` |

Backoff doubles from 1 s to 30 s with jitter and starts again after a session of at least 1 s. A
transport error that the gRPC client reports as `UNAVAILABLE` is told apart by its source and counts as
a transport error.

The owner of the port and its build are checked before each dial, and the owner again on the open
connection before the first byte; a session has that one connection and never dials another by itself, so the passphrase never goes to another user's program and no frame
is decoded with the schema of another build. The build is the file version of the executable that
owns the listening port, read from its version resource (the numeric product version says only `5.0.0.0`). Nothing else of the game's folder is opened.

Connection of a page:

```text
open --hello--> challenged --prove--> authenticated --subscribe--> receiving
open | challenged --10 s, wrong proof or any other message--> closed
authenticated | receiving --revoked, stop, limit--> closed
```

## Passphrase

- The page sends it with `passphrase.set`, after the handshake only.
- It lives in memory. With `remember: false` it is gone when the bridge exits, and the player pastes it
  again next time; a passphrase remembered before is deleted.
- With `remember: true`, which the player must choose, the bridge also writes it to the Windows
  Credential Manager of that user, once the game has accepted it: a generic credential named
  `hexadian-telemetry-bridge`, for this computer only (`CRED_PERSIST_LOCAL_MACHINE`). Until then the
  one remembered before stays, so a bad paste does not destroy it.
- `passphrase.forget` deletes it from both places. When the game rejects a passphrase, that value is
  deleted from both.
- It is never in a file of the bridge, a log, an error, a status or any message to a page. `welcome`
  says only `missing` or `present`.
- Uninstalling may leave the credential behind, so the site offers "forget passphrase" where it
  explains how to uninstall.

## Store

One file per Windows user, in the application's local data folder, written only by the bridge. The
pairings are in a second file beside it. A development build uses another folder.

- A record is `kind`, `id`, `version`, optional `provenance` and `data` (an object). The bridge adds
  `written_by` (the origin that wrote it), `updated_at_ms` and `cursor`. Records of any kind are kept
  as received, unknown ones included.
- `store.put` with `mode: "if_absent"` keeps an existing record; with `mode: "replace"` it overwrites
  it. Writing the same content again changes nothing, not even the cursor. `store.put.done` comes when
  the record is on disk, and its `outcome` is `written`, `unchanged` or `kept_existing`, with the
  version and writer of the record that is now there.
- `store.read` returns the records with a cursor above `after`, in order. Any removal gives the store a
  new `epoch`, and within an epoch a cursor is never used twice, even after a restart. A reader with another `epoch` gets `reset: true` and the records from the beginning,
  and discards what it had.
- The requests of one connection are carried out one at a time, in the order they arrive: a `store.read`
  sent after a `store.put` sees it.
- After a write or a removal every authenticated connection gets `store.changed`.
- **Guard against mistakes.** A record is refused with `forbidden_field` if a member name anywhere in
  `data`, or its `kind`, `id` or `provenance`, contains a personal field or `passphrase` as one of its
  dotted parts, ignoring case and underscores: `playerName` and `actor.state.player_name` are both
  refused. This cannot recognise a personal value under another name; the SDK must not write one.
- Either site reads the whole store, and either may delete: it belongs to the player.
- Consent is a record like the others, of kind `consent.signal`, so both sites see the same choice. There
  are at most 128 new ones of each origin, of 1 KiB, and they are accepted even when that origin is full.
  A choice already there can always be changed or withdrawn, by either site. An origin that is full may also replace its own records if they do not grow.
- `store.delete_all` removes every record, consent included. Pairings are removed with
  `pairing.revoke`. The removed content is not kept anywhere.
- The file is checked when it is opened. One whose content is damaged is deleted and a new one starts;
  one that is busy, or that the disk refuses, is never touched, and the bridge does not start. `welcome`
  carries `"store_recovered": true` until a page has been told, also after a restart.
- A revocation is on disk before `ok`; if it cannot be written the answer is `store_failed` and the
  pairing stays, so the page can ask again.
- `pairing.list` and `pairing.revoke` act only on the pairings of the calling origin; the id of another
  answers `not_found`.

## Life of the process

It exits on `bridge.stop`, or after 120 s with no authenticated connection. A valid link starts those
120 s again, at most until 10 minutes have passed without an authenticated connection.
Before exiting it closes its connections with 4503. Logs go to standard error and contain event names,
states and counts, never values, passphrases, keys, links or record content.

## Close codes

| Code | Meaning | The page should |
|---|---|---|
| 1009 | Message too large | report a defect |
| 4400 | Not a valid message | report a defect |
| 4401 | Proof refused | offer to connect again |
| 4404 | The bridge does not know this pairing | offer to connect again |
| 4408 | The handshake took too long | retry with backoff |
| 4409 | No common protocol version | ask for an update |
| 4410 | This pairing was revoked | offer to connect again |
| 4429 | Too many messages | retry with backoff |
| 4430 | Too many connections | say that too many tabs are open |
| 4503 | The bridge is stopping | show it as stopped |

Error codes: `unknown_type`, `invalid_request`, `unknown_path`, `personal_field`, `limit_exceeded`,
`invalid_passphrase`, `forbidden_field`, `store_full`, `store_failed`, `not_found`,
`credential_failed`.

## Threats

The boundary is the Windows user. A program already running as the player can read the player's
files, start the bridge and imitate a browser; the bridge does not claim to stop it. It does stop programs of other users.

| # | Threat | Answer | Proven by |
|---|---|---|---|
| T1 | A hostile web page opens the WebSocket | Exact `Origin` list, before the upgrade | upgrade refused for foreign, `null`, missing, doubled and look-alike origins |
| T2 | DNS rebinding | Exact `Host` | upgrade refused for any other host |
| T3 | A hostile page opens the pairing link with its own secret | A pending pairing works only for its own origin | foreign origin cannot consume it |
| T4 | Flooding with links or connections | Caps on pending pairings and connections, handshake timeout, idle exit | caps and timeouts reached in tests |
| T5 | A link that injects arguments | One argument, strict parser, nothing executed | malformed-link table and randomly altered links |
| T6 | Replay of a pairing secret or a proof | Single use, 120 s, fresh nonces of both sides | second use refused; recorded proof refused |
| T7 | Another Windows user takes the port, the pipe or the game's port to obtain the link or the passphrase, or relays a handshake | Same-user check of the pipe, of each accepted connection and of the game; the bridge proves the key first | foreign pipe, peer and game listener get nothing; a false bridge receives no message after `hello` |
| T8 | Downgrade of the version | The offer is part of the proof | altered offer refused |
| T9 | A program of the same user reads the store or pairs by itself | Accepted, see the boundary. The store holds no personal field, frame or passphrase | canary test on the file |
| T10 | A page asks for everything, or for a personal field by accident | Every path checked against the schema and named; no sections; personal fields only by their own path | refused subscriptions |
| T11 | One site writes records that mislead the other | `written_by` is set by the bridge | a page cannot choose it |
| T12 | Oversized, malformed or deep input | Limits checked before parsing further; no panic | hostile-input tests and randomly altered messages |
| T13 | A slow or stuck page | Bounded queue, write timeout | slow-reader test, other page unaffected |
| T14 | Filling the disk, or one site leaving no room for the other or for a withdrawn consent | Limits per origin, no eviction, room kept for consent | full-store tests |
| T15 | Secrets in logs or errors | Types that do not print; fixed messages | canary test on output |
| T16 | A message that makes the game act | No such message; the action call is not linked into the program | mock records zero calls; symbol check |
| T17 | A script injected in a site takes `K` | Accepted: that script already is the site. The player can revoke | revocation test |
| T20 | The browser blocks the connection, or the site is loaded insecurely | "What the page must do" | checked in real browsers before a release |
| T21 | A second page hijacks a connection | One key per pairing, fresh nonces, no shared session | a second connection must prove by itself |
| T18 | Traffic leaves the computer | Only `127.0.0.1` is bound or dialled | socket test |
| T19 | Wrong values from another game build | Build checked before each dial | unknown and undeterminable builds relay only status |
