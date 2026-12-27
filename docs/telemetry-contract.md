# Telemetry contract

What the bridge relies on from the official Star Citizen SDK, and the records derived from it. Every
citation is a file and line of <https://github.com/cig-oss/starcitizen-sdk> at the pinned tag.
`api` is `crates/sc-telemetry-proto/proto/sc/game/telemetry/v1/api.proto` and `types` is `types.proto`,
in the same folder.

## Pinned version

| Item | Value | Source |
|---|---|---|
| SDK tag | `sc-5.0.4`, for game release Alpha 5.0.0 | `SDK_VERSION.md:5` |
| Schema package | `sc.game.telemetry.v1` | `api:3` |
| Compatibility | Each SDK release matches one game version; schemas may change between patches without notice | `SCHEMAS.md:3`, `SCHEMAS.md:16` |

## Service

| Fact | Source |
|---|---|
| `GameTelemetryService`, on `127.0.0.1:2942` by default, native gRPC over plaintext HTTP/2 | `api:77`, `crates/sc-telemetry-client/src/lib.rs:7`, `crates/sc-telemetry-client/src/conn.rs:18` |
| `TelemetryStream` sends a frame about every 50 ms | `api:9`, `api:78` |
| `TelemetryStreamRequest` is empty: a client cannot choose fields or rate | `api:7` |
| Every call carries `authorization: Bearer <passphrase>` | `api:72` |
| The passphrase is at most 128 printable ASCII characters | `crates/sc-telemetry-client/src/auth.rs:17` |
| `UNAUTHENTICATED`: missing or wrong passphrase; open streams also end with it when the player makes a new one | `api:73`, `api:76` |
| `RESOURCE_EXHAUSTED`: a burst of wrong passphrases, for up to one second | `api:74` |
| `UNAVAILABLE`: the game has no passphrase yet | `api:75` |

The bridge uses `TelemetryStream`, and `ListTriggerableActions` (`api:80`) only as the read-only probe that
a connection works; it discards the answer. It never calls `TriggerGameAction` (`api:79`).

## Fields

The schema decides which paths can be subscribed to; [`protocol.md`](protocol.md) has the rules. The
ones the applications use today:

| Path | Meaning | Source |
|---|---|---|
| `header.sequence`, `header.game_time_unix_ms` | Frame number and game clock | `types:625`, `types:629` |
| `actor.state.tracked_contract` | The tracked contract: `revision`, and `details` once per revision | `types:590`, `types:568`, `types:571` |
| `…details.contract_id`, `.title`, `.giver_name`, `.current_objective`, `.objectives_completed`, `.objectives_total`, `.ends_at_unix_ms` | What the contract shows | `types:550` |
| `actor.state.location` | From the system down to the place, as `id` and `display_name` | `types:588`, `types:486`, `types:478` |
| `actor.state.locomotion`, `actor.state.seat_name` | On foot, seated | `types:578`, `types:582` |
| `actor.state.uec_balance` | Balance; a personal field | `types:584` |
| `vehicle.state.class_name` | Ship | `types:269` |
| `vehicle.state.quantum_travel` | State, destination and time left | `types:291`, `types:496` |
| `vehicle.state.flight.state` | `is_landed`, `gear` | `types:281`, `types:132` |
| `events` | Discrete events since the previous frame | `types:382`, `types:362` |
| `game.menu_open` | A menu is open; it does not say which | `types:695` |

## What the schema does not have

No inventory, items, crafting, fabricator screen, recipes, rewards, purchases, blueprints, cargo, list of
accepted contracts, coordinates, or other players. No event or state says that a contract was completed,
failed or expired. No field gives the game build: the bridge reads it from the program that owns the port.

## Derived records

The web applications derive these from the fields above, through one shared SDK, and the bridge keeps
them in its store. The bridge derives nothing.

| Record | Version | Provenance | Certainty |
|---|---|---|---|
| Contract lifecycle: seen, objectives advanced, no longer tracked | 1 | `tracked_contract` | Certain: a direct change of the stream |
| Contract ended as completed | 1 | `tracked_contract` | Deduced: nothing tracked and the balance rises right after. It is shown to the player as a question |
| Blueprint obtained | 1 | `contract_reward` | Deduced from a completed contract and the blueprints it can give. The player confirms it |

`game_event` and `recipe_list` are reserved provenances, for the day the game reports a blueprint
directly. Such a record enters with its own provenance and the same version.

## Seen with the game running, and not yet seen

Seen on build 5.0 with two ships and the English language:

- `contract_id` does not match the contract identifiers of the game data; title and giver do.
- `LocationName.id` is a record name, not a GUID; `display_name` matches the localised name.
- `class_name` matches the ship's class name.
- Abandoning a contract and ceasing to track it look the same.
- An event can be missing (a seat was left without one), and quantum travel can skip `ALIGNING` or the
  destination. Consumers read the state, not only the events.
- A death sends `ACTOR_DOWNED` and `ACTOR_DEAD`. `ACTOR_RESPAWN` was never sent: the character has no data for
  about a second and is then somewhere else. A respawn that the player asks for sends no event.
- In open space the location is only the system and its star.
- A new passphrase ends the open stream.

**Unverified:** what is sent when a contract fails or expires; whether accepting the same contract twice keeps
`contract_id`; a death by a weapon or a fall; other languages; the rule for a completed contract beyond a single case.
