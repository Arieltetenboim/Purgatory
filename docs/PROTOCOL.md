# Protocol

Current protocol version is **40** (`PROTOCOL_VERSION` in `crates/protocol/src/version.rs`; see [Version](#version) below). This document is the single source for the current wire version; other docs link here. The historical phase summary below
retains its original version references.

Phase 5.2 adds **authoritative gameplay replication** (this summary runs through protocol v15; later versions are listed under Version). The client sends per-tick `InputCommand` values identified by `(input_epoch, sequence)`. Phase 5.3 is client-only remote interpolation. Phase 5.4 is client-only local prediction. Phase 5.5 adds acknowledgement, continuation debt, late-collapse compaction, and local restore+replay. Phase 5.6 adds a **development-only** network impairment lab (delay/stall/HOL on the existing reliable streams). Phase 5.7 adds off-protocol localhost load metrics and raises the mechanical entity decode bound to 256. Phase 6.0 adds runtime/replication **contracts**; 6A composition; **6B** adds reliable interaction control envelopes and optional `ReplicatedKind::Interactable`; **6C** adds observer `WorldAddress`, `ReplicatedKind::Portal`, and `PortalActivate`. **6D** replaces full `WorldSnapshot` on the gameplay uni stream with `ReplicationFrame` (Enter/Update/Leave) and server interest-policy AOI, then adds DEV-only `DevSetChannel` (tag 17) so a Channel change is an authoritative `WorldAddress` boundary. **6E** adds DEV `Hello.dev_login` (temporary lookup identity) and `DisconnectReasonCode::AlreadyConnected`. Phase **6F** adds server-side runtime services without a protocol bump. Phase **7.2** adds `ReplicatedKind::Npc` (kind `4`) so visible Generics/NPCs Enter AOI on the wire (ADR-0054). Protocol **v12** adds equipment request envelopes and an optional equipment domain on Enter/Update. Protocol **v13** adds DEV presentation Attack/Hurt oneshot control envelopes (tags 22/23); Enter/Update snapshot layout is unchanged. Historical v1–v12 Hello/Welcome and earlier snapshot goldens stay frozen. Health on v8+ frames proves multi-domain deltas; 7.2 uses Health as a workload mutation domain. Phase **9A** locks ability authority (client requests ability id + targeting; server applies `AbilityEffect`) without adding wire tags. Phase **9B** executes `skill.basic.strike` in simulation only. Protocol **v15** adds ability activation envelopes (tags 25–27).

## Trust boundary

**All client network input is untrusted.**

The server never assumes that:

- client values are valid
- client packet ordering is valid
- client packet frequency is reasonable
- client enum/discriminant values are safe
- client strings are a reasonable length
- client IDs refer to objects owned by that client

Client sends requests / intent. Server owns authoritative state.

Packet arrival must **not** directly modify authoritative game state.

```text
keyboard → InputCommand → decode → validate → session-owned input state
→ fixed simulation tick → existing World / FOOTNOTE
```

Permanent invariants:

- Remote peer input is untrusted.
- Network data never directly mutates `World`.
- The client does not authoritatively choose `ConnectionId`.
- The client cannot choose or control `EntityId`.
- One peer failure must remain isolated to that peer.
- Every peer-controlled variable is bounded before resource use.
- No network parser may panic on arbitrary bytes.
- Security enforcement is server-side.

## Version

`PROTOCOL_VERSION: u32 = 40` in `purgatory-protocol`. Independent from crate / game release version (`0.1.0`).

Protocol 40 adds `Hello` credential kind `4`, an admission ticket. The wire layout is the same as a session token: kind byte `4`, then a `u16` little-endian length, then ASCII bytes. Kind `4` is rejected in a Hello below version 40. The channel verifies `typ=admission_ticket` with the Director public keys and commits the lease when the client enters that character. Kinds `1` (session token), `2` (development login) and `3` (channel ticket) stay decodable. The playable client enters with kind `4`. A channel Hello accepts kind `4`, kind `3`, and the readiness probe (`dev.probe` with a `purgatory-probe` build). Kinds `1` and a player kind `2` are refused with `Unauthenticated` and detail `admission ticket required`. That refusal takes no occupancy and no slot. `PROTOCOL_VERSION` stays 40.

Protocol v37 (ADR-0081, ADR-0083) adds the player channel change. A channel is one server process (1-based id, 1..=99); the in-process `DevSetChannel` stays a development tool and the client no longer sends it. Client `ChangeChannel` (tag `50`, `u32` LE channel) asks the current channel to move the entered character. The server answers either `TransferTo` (tag `51`: `u32` LE channel, bounded string address `host:port`, bounded string TLS server name, `u16` LE ticket length 1..=1024, ASCII ticket) and then closes the connection, or `ChangeChannelRejected` (tag `52`, one byte: `1` cooldown, `2` same channel, `3` unknown channel, `4` channel down, `5` channel full, `6` busy (dead, in a dialogue, in a private instance, or a durable action still pending after 5 s), `7` Director unavailable, `8` storage failure, `9` unavailable); after a refusal the player stays where they are. `HelloCredential` kind `3` is a channel ticket (same length rules as a session token), accepted only in a v37 Hello: the client opens a new connection to the `TransferTo` address, sends the ticket, gets `FrontendSessionReady`, and enters the same character at once; the server admits the ticket only for its own channel and that character, once. New `DisconnectReasonCode` `TransferFailed` (10): the move could not finish (the lease was lost during the change, or the client could not enter on the target within 10 s); the player logs in again and finds the character at the snapshot saved before the move. `Debug` output never prints a ticket. The server refuses a change for 5 s after entering a channel and after each attempt (`cooldown`).

Protocol v36 (ADR-0079, ADR-0080) replaces `Hello.dev_login` with `Hello.credential`, a `HelloCredential`. On the wire it is one kind byte then the value: kind `1` is a session token (u16 little-endian length, 1..=1024 bytes, ASCII) issued by `apps/auth`; kind `2` is a development login (the bounded string used before). A token is rejected in a Hello below v36; older Hellos still decode as development logins so the version check can reject them. The server verifies the token's Ed25519 signature with `PURGATORY_AUTH_PUBLIC_KEYS` and that its `aud` claim is the server's deployment id (`PURGATORY_DEPLOYMENT_ID`), then admits its token id once (account and session live, no replay). The `aud` claim (added by the Phase 2 review fixes) is inside the token, which `Hello` carries as opaque bytes, so it did not change the wire format or the protocol version. A development login is accepted only by servers built with the `dev-login` feature, and never for a name that is an account. New `DisconnectReasonCode`s: `Unauthenticated` (8; detail is a short code such as `expired`, `replayed`, `bad_signature`, `wrong_audience`, `session_inactive`, `development login is disabled`) and `PreGameTimeout` (9; no character entered within 180 s of `FrontendSessionReady`). `Debug` output never prints a token.

Protocol v35 adds semantic `RespawnRecovery` to server `PresentationOneShot` kind (`4`). Post-respawn recovery duration remains simulation-owned via `until_tick`; no bones or clip timing on the wire.

Protocol v34 adds `DisconnectReasonCode::UnknownUser` (discriminant 7). The server sends it when a development username is not in `dev_users`, before `FrontendSessionReady`. `CharacterCreateRejection::Unregistered` (discriminant 5) is the same fence on character creation. The username is a development allowlist, not authentication. The reserved login `dev.probe` is a readiness probe (`client_build` prefix `purgatory-probe`) and is not a playable account.

The server and client accept exactly `PROTOCOL_VERSION`; every other `protocol_version` (older or newer) is rejected with `DisconnectReasonCode::VersionMismatch`. Mismatches are never accepted silently. Hello is decoded **version-first**: an older Hello still decodes, then fails version check.

Client Hello includes `protocol_version`. The server rejects mismatches with `DisconnectReasonCode::VersionMismatch`.

Protocol v11 adds snapshot/frame `ReplicatedKind::Npc` (kind `4`) for visible non-player actors. Payload layout reuses Enter transform + optional health and Update domain mask. N10b keeps that wire format: an NPC carrying the existing optional Equipment domain is a humanoid Social NPC and may be an advisory E-interact candidate; combat NPCs without that domain remain excluded. Npc remains excluded from Portal activation.

Protocol v12 adds client equipment request envelopes (`Equip` / `Unequip`) and an optional equipment domain on Enter/Update. Hello/Welcome layout is otherwise identical to v11.

Protocol v13 adds DEV presentation oneshot controls: client `DevPresentationOneShot` (tag 22, kind `1`=Attack / `2`=Hurt) and server `PresentationOneShot` (tag 23, entity + kind + `until_tick`). No bones, `sample_t`, or animation events. Enter/Update snapshot layout is unchanged (0 per-frame animation traffic).

Protocol v14 adds DEV-only `DevResetPlayer` (tag **24**, tag-only payload). The server resets the bound player to the current map's authored default spawn. The client must not apply a local spawn while connected.

Protocol v15 adds ability activation: client `AbilityActivate` (tag **25**) and server `Ability` Accepted/Rejected (tags **26**/**27**). The client sends ability id + optional selected entity. It never sends hits, damage, query dimensions, facing, or Health.

Protocol v16 adds client `Respawn` (tag **28**). The server accepts it only
for the bound player while authoritative Health is Dead, restores that player
without a fixture coordinate, and places them at the current map's authored
default spawn.

Protocol v17 adds `damage_immunity_active` to every replicated Health payload.
It is authoritative presentation state for the victim's current damage-immunity
window; clients do not create a gameplay immunity timer.
Protocol v18 adds DEV `DevSetSpeed` (tag 29), carrying an optional speed in
hundredths of world units per second. The server validates and applies it to
the bound player; `None` restores the canonical default. This is a debug
control, not a gameplay modifier or client-authoritative movement result.
Protocol v19 adds DEV `DevSetJump` (tag 30), carrying an optional jump speed
in hundredths of world units per second. The server validates and applies it
to the bound player; `None` restores the canonical default.
Protocol v21 removes the unused `jump_held` short-hop field from the existing
`InputCommand` intent. `jump_pressed` remains the edge-triggered admission
signal, and the existing optional `portal_held` trailer is unchanged.
Protocol v22 adds reliable client `Pickup` requests (tag 31) and owner-private
server `Item` pickup results (tags 32/33). The client identifies only the
visible world-drop entity; the server resolves the authoritative
`ItemInstanceId`, validates actor/state/address/range/capacity, and returns the
accepted item identity and inventory slot only to the requesting session.

Protocol v23 changes the existing `Equip` request to carry the exact owned
`ItemInstanceId` in its eight-byte identity field. The payload size is
unchanged, but the meaning is incompatible with v22: the server resolves the
item definition from canonical ownership and continues to replicate equipment
by `ContentId`.

Protocol v24 adds `ReplicatedKind::Item` for visible Item-backed world drops.
The existing Pickup request targets this replicated entity and the server
continues to resolve ownership through the authoritative Item runtime.

Protocol v25 adds reliable dialogue control without transporting authored
text. `DialogueAdvance` (tag 35) carries only the authoritative interaction
`session_id`. `DialogueLine` (tag 36) carries the session, target entity,
numeric NPC `ContentId`, beat index, and line index. The client resolves the
line through its validated presentation projection; selection and progression
remain server-owned.

Protocol v26 adds DEV-only `DevSpawnNpc` (tag 37). Its fixed payload is one
numeric NPC `ContentId`. The request never carries a position, address, or
runtime `EntityId`: the server resolves validated runtime content and copies
the bound player's current authoritative transform and `WorldAddress`. The
spawned entity has no `PersistentId` and exists only in server memory.

Protocol v27 adds `DialogueChoose` (tag 38) and
`DialogueChoiceAccepted` (tag 39). The client sends only the active session,
Beat index, and choice index. The server validates all three, records Beat
completion in transient dialogue state, and follows authored `choice.next`.
Text, actions, and next-Beat authority never come from the client. The v25
active-line envelope remains wire-compatible; N10 now uses its zero line index
as a Beat presentation anchor and composes all authored `lines[]` in that Beat.

Protocol v28 adds the inventory `Drop` request (tag 40), carrying only
`seq` and the owned `ItemInstanceId`. The server returns `DropAccepted` (tag 41)
or `DropRejected` (tag 42) with the request sequence and, for rejection, one of
the four defined reject reasons. Drop carries no coordinates, address,
quantity, slot, or entity id; `seq == 0` is invalid.

Protocol v29 adds DEV-only `DevSpawnMonster` (tag 43). The client sends one stable Monster `ContentId`; the server validates Monster-domain identity, resolves the authored Monster definition, chooses authoritative placement/address near the bound player, and creates only transient server-memory runtime identity. The request carries no position, address, runtime `EntityId`, health, collision, behavior or sprite data.

Protocol v30 adds an optional stable authored `ContentId` to replication Enter records. The server projects identity from each live authored runtime entity; the client retains it per replica and resolves presentation from the corresponding client-safe content projection. This is identity/presentation metadata only: clients still do not author spawn, Health, collision, behavior, placement, or runtime `EntityId`. Historical golden vectors remain frozen.

Protocol v31 makes Dash an input-anchored authoritative ability. `AbilityActivate` carries the owning input epoch/sequence, owner-private `AbilityGrants` publishes learned grants, and replication carries recipient-local Dash state needed for prediction restore/replay. Dash remains server-authoritative: the client does not author speed, direction, duration, collision results, cooldown truth, or grant state. v30 peers are rejected.

## Golden wire vectors

Protocol v1 vectors in `crates/protocol/tests/wire_golden.rs` are **frozen and unchanged**. They still encode `protocol_version = 1` so accidental v1 drift fails.

Protocol v2 vectors (`Hello` / `Welcome` / `InputCommand`) are **frozen and unchanged**.

Protocol v3 vectors (`Hello` / `Welcome` / v3 `WorldSnapshot`) are **frozen and unchanged**.

Protocol v4 vectors (`Hello` / `Welcome` / v4 `InputCommand` / `HeldCancel` / v4 `WorldSnapshot`) are **frozen and unchanged**.

Protocol v5 vectors (`Hello` / `Welcome` / interaction envelopes / v5 `WorldSnapshot` layout) are **frozen and unchanged**.

Protocol v6 adds observer `local_map` / `local_channel` / `local_instance` (`u32`×3) after `continuation_debt` on `WorldSnapshot`. A change is a client replication / interpolation / prediction baseline boundary. v6 `Hello` / `Welcome` / snapshot goldens live beside the frozen older vectors.

Protocol v7 adds snapshot `ReplicatedKind::Portal` (kind `3`) and client `PortalActivate` (tag 15). v6 Hello/Welcome/snapshot goldens remain frozen.

Protocol v8 Hello/Welcome goldens use `protocol_version = 8`. The gameplay uni payload is `ReplicationFrame` (tag **16**), not tag-7 `WorldSnapshot`. v1–v7 snapshot goldens remain frozen.

Protocol v9 Hello/Welcome goldens use `protocol_version = 9`. v9 adds DEV-only `DevSetChannel` (tag **17**, little-endian `u32` ChannelId). The client cannot mutate `WorldAddress`; the server validates Channel 0..=`DEV_CHANNEL_MAX` (currently 1), preserves MapId and InstanceId, relocates the live player, and bumps the observer replication epoch. v8 Hello/Welcome remain frozen.

Protocol v10 Hello goldens add `dev_login` after `client_build` (same `u8` length + UTF-8). Welcome layout is unchanged except `protocol_version = 10`. v9 Hello/Welcome remain frozen.

Protocol v11 Hello/Welcome goldens use `protocol_version = 11` (layout otherwise identical to v10). v10 Hello/Welcome remain frozen. Snapshot/frame adds `ReplicatedKind::Npc`.

Protocol v12 Hello/Welcome goldens use `protocol_version = 12` (layout otherwise identical to v11). v11 Hello/Welcome remain frozen. Enter/Update may carry an optional equipment domain.

Protocol v13 Hello/Welcome goldens use `protocol_version = 13`. v12 Hello/Welcome remain frozen. Oneshot control goldens freeze tags 22/23.

Protocol v14 Hello/Welcome goldens use `protocol_version = 14`. v13 Hello/Welcome remain frozen. `DevResetPlayer` golden freezes tag 24.

Protocol v15 Hello/Welcome goldens use `protocol_version = 15`. v14 Hello/Welcome remain frozen. Ability control goldens freeze tags 25–27.

Protocol v16 Hello/Welcome goldens use `protocol_version = 16`. v15
Hello/Welcome remain frozen. `Respawn` freezes tag 28.

Protocol v17 freezes the replicated Health immunity bit and rejects older peers.
Protocol v18 freezes DEV `DevSetSpeed` and rejects older peers.
Protocol v19 freezes DEV `DevSetJump` and rejects older peers.
Protocol v21 freezes the fixed-height jump intent contract and rejects older
peers.
Protocol v22 freezes the authoritative world-drop pickup contract and rejects
older peers.

**Version change policy.** A failing golden vector means the wire format moved. Do not regenerate the fixture to make the test pass. Instead:

1. review protocol compatibility for existing peers
2. update `PROTOCOL_VERSION` if the change is incompatible
3. update the affected vectors deliberately, as part of that review
   Never silently rewrite old golden vectors.

## Endpoints

Development defaults live in `NetworkConfig` (do not scatter literals):

- host: `127.0.0.1`
- UDP port: `5001`
- ALPN: `purgatory`

## Timeouts

These live in `purgatory-protocol` (`config.rs`) and are applied by both endpoints. They are not the same timer.

- `HANDSHAKE_TIMEOUT` = 5 s: QUIC is up but Hello/Welcome does not complete. Classified as `HandshakeTimeout`.
- `IDLE_TIMEOUT` = 15 s: explicit Quinn `max_idle_timeout` on client and server. Transport liveness only — ping cadence is 1 s, so 15 s is long enough that localhost jitter never trips it and short enough for development. Not an AFK / “player idle” timer. Classified as `IdleTimeout`.
- `PING_INTERVAL` = 1 s: datagram nonce ping while Connected. Not a gameplay timer.

## Connection identity

`ConnectionId(u64)` is assigned by the server (monotonic `AtomicU64`, starting at 1). The client cannot choose it. It is not an `EntityId`, not a player id, and not a pointer. IDs are not reused during the lifetime of the server process, excluding `u64` wraparound. Disconnect does not reassign an id still held by another session. Wraparound is not handled at this scope; the allocator asserts if the counter wraps to `0`.

A later **MapInstanceId** (not implemented) will also be distinct: a server-authoritative instance of a world. Two connections in the same instance share that authoritative world. Private maps/dungeons will be separate server-owned instances, not client-local worlds.

A network session (`ConnectionSession`) is not a gameplay player. Insert/remove is exactly once (`SessionLease`). Handshake failures never insert. The accept loop spawns a per-connection task and continues; it does not await Hello. Concurrent handshake+session tasks are capped at 32; further `Incoming` values are refused. One stalled or malformed client does not block others.

## Framing (reliable control stream)

One QUIC write is **not** one message.

Layout: little-endian `u32` payload length, then exactly that many bytes.

- `MAX_CONTROL_MESSAGE_BYTES = 4096`
- length `0` or `> MAX` is rejected **before** allocating the payload
- truncated frames fail without panic

The client opens one bidirectional stream, sends `Hello`, and reads `Welcome` / `DisconnectReason` on that stream.

After Welcome, the server opens **one unidirectional stream** for `ReplicationFrame` payloads. Control/lifecycle traffic stays on the bidirectional stream. Frames use `MAX_GAMEPLAY_SNAPSHOT_BYTES` (8192), not `MAX_CONTROL_MESSAGE_BYTES` (4096). The stream is long-lived and ordered. The server does **not** `open_uni` per frame and does **not** reopen a sibling uni after write failure (that session is torn down). Soft encode budget: `REPLICATION_FRAME_BUDGET_BYTES` (4096), always ≤ the protocol wall.

**Phase 5.6 impairment (dev-only, off by default).** QUIC packet loss on these reliable streams is represented as added delay, jitter, temporary stall, and HOL burst release — not as disappearing `InputCommand` values. Sequence holes remain protocol/corruption tests. Snapshot skip, if enabled, is an explicit **application-level** keep-every-N filter, not transport packet loss. Client snapshot impairment delays `push_snapshot` after a successful uni read; it does not stall the server's QUIC send buffer or flow control.

## Messages (Phase 5.0 + 5.1 + 5.2)

Explicit little-endian tagged binary. No serde on the wire. String fields are length-prefixed `u8` + UTF-8, max `MAX_LABEL_BYTES = 64`.

### Client → server (control)

`Hello { protocol_version: u32, client_build: String, dev_login: String }` — tag 1. `dev_login` is present from protocol v10 (`HELLO_DEV_LOGIN_SINCE`). Older goldens omit it. The field is a temporary DEV lookup identity, not an account and not a `CharacterId`. Server validation: length `2..=32`, charset `[a-z0-9_.]`, reject `..`, path separators, leading/trailing `.`. Exact input is the lookup key. The client cannot choose `ConnectionId` or `CharacterId`.

`InputCommand { input_epoch: u16, sequence: u32, move_axis, jump_pressed, down_held, optional portal_held }` — tag 6. Frozen v2/v4 goldens omit `portal_held` (decoder treats absence as false). When Up is held, encode appends one `u8` flag (`1`). The server uses a falling edge of `portal_held` to clear the portal reentry lock. This is not movement and not a client-authoritative travel decision.

Intent only. Identity is `(input_epoch, sequence)`. Wire layout after the tag: `u32` LE sequence, `u16` LE epoch, `u8` move axis (`0=Left`, `1=Neutral`, `2=Right`), `u8` jump (0/1), `u8` down (0/1). Invalid axis or non-0/1 flags are `CodecError::InvalidValue`.

**Never on the wire:** position, velocity, grounded, collision results, platform id, `EntityId`, `ConnectionId` as identity, or client-computed physics.

`sequence` starts at 1 and increases by 1 per predicted simulation step within an epoch. **No wrap within a session.** First Accept of an epoch must be sequence 1. Duplicate (equal to last received) is ignored. Gap/stale/old-epoch are rejected.

The client emits **one command per predicted tick**. There is no send-on-change and no client-side coalescing on the reliable stream.

During a server-recognized Map/Channel transition the session is **input-gated** (ADR-0042). New-epoch `InputCommand` values are still accepted for sequence/ack so the replay window stays aligned, but they are applied as idle and must not adopt held movement. `PortalActivate` / `InteractOpen` / `ChangeChannel` / `DevSetChannel` / `Equip` / `Unequip` / `AbilityActivate` are rejected while gated (`StateBlocked` for equipment and ability). No new wire tag; `input_epoch` bump already invalidates pre-transition commands.

`HeldCancel` — tag 8. Pathological focus-loss / full send-window barrier. No sequence. Rate-limited as gameplay input. Server handling is idempotent: idle held state, flush queue, cancel-ack `last_acknowledged := last_received`.

### Interaction control (Phase 6B)

Event/change-driven on the reliable control stream. Not per-tick snapshot spam. Client nearest-target is **advisory**; the server validates generation, address, range, and `Interactable` capability. The E candidate set is `ReplicatedKind::Interactable` plus humanoid Social NPCs (`ReplicatedKind::Npc` with an Equipment domain, including an all-empty state). Combat NPCs without that domain and all `ReplicatedKind::Portal` values are excluded. Portals use `PortalActivate` and the shared `in_portal_activation_zone` check.

Client:

- `InteractOpen { target: WireEntityId }` — tag 9
- `InteractClose { session_id: u32 }` — tag 10
- `DialogueAdvance { session_id: u32 }` — tag **35**. Advances/completes the
  active authoritative Beat only; it cannot name text, actions or a next Beat.
- `PortalActivate { target: WireEntityId }` — tag 15. Edge-triggered portal travel. Not `InteractOpen`. `E` must not use this path.
- `DevSetChannel { channel: u32 }` — tag 17. DEV overlay only. Server-authoritative Channel request. Not a Portal, not a reconnect, and not client WorldAddress mutation. Channel values above `DEV_CHANNEL_MAX` are ignored (not a disconnect).
- `DevResetPlayer` — tag **24**. DEV overlay only. Tag-only. Server-authoritative spawn reset of the bound player. Not a client teleport.
- `DevSetSpeed` — tag **29**. DEV overlay only. Optional speed is encoded in
  hundredths of world units per second; the server clamps it for the bound
  player. Omitted speed restores canonical movement speed.
- `DevSetJump` — tag **30**. DEV overlay only. Optional jump speed is encoded
  in hundredths of world units per second; the server clamps it for the bound
  player. Omitted speed restores canonical jump speed.
- `DevSpawnNpc { npc_content_id: ContentId }` — tag **37**. DEV overlay only.
  Server-authoritative transient NPC spawn at the bound player's current
  position and `WorldAddress`; the client cannot choose either value.
- `DialogueChoose { session_id, beat_index, choice_index }` — tag **38**.
  Semantic choice intent only; the server validates and owns continuation.
- `Equip { seq: u32, slot: u8, content_id: ContentId token }` — tag **18**. 14 bytes with tag (`1+4+1+8`). Slot is dense `0..=5` (Headwear…Weapon). No presentation fields.
- `Unequip { seq: u32, slot: u8 }` — tag **19**. 6 bytes with tag.

Equipment `seq` is **per-connection**, independent of `InputCommand` sequence. First Accept must be `1`. `seq == 0` is a codec error (not encoded or decoded). Duplicate (`seq == last`) resends the last Accept/Reject and does not mutate. Stale (`seq < last`, including a bypass `seq == 0` after last ≥ 1) is `StaleRequest` and does not advance. Gap (first seq ≠ 1, or `seq > last+1`) is `InvalidRequest` and does not advance. Reconnect starts a new binding at `seq = 1`.

Server (`ServerControl::Equipment`) — request lifecycle only; **not** persistent equipment truth:

- Accepted — tag **20** — `seq` (5 bytes with tag)
- Rejected — tag **21** — `seq` + reason `u8` (6 bytes with tag). Reasons: `UnknownContent=1`, `SlotMismatch=2`, `StaleRequest=3`, `InvalidRequest=4`, `StateBlocked=5`.

Persistent truth is replicated `EquipmentState` on Enter/Update. Remotes reconstruct from baseline, not by replaying Accepted events.

Ability `seq` is **per-connection**, independent of `InputCommand` and equipment sequence, with the same Accept/duplicate/stale/gap rules as equipment. First Accept must be `1`.

Client (`ClientControl::AbilityActivate`) — tag **25**:

- Independent: `seq u32` + ability token `u64` + flag `0` (13 bytes + tag)
- SelectedEntity: same + `WireEntityId` (21 bytes + tag)

The client must not send hits, damage, range, facing, or Health. Independent Basic Strike sends `selected = None`. Extra selected data on an Independent ability is `InvalidActivation`.

Server (`ServerControl::Ability`) — request lifecycle only; **not** hit results:

- Accepted — tag **26** — `seq` (5 bytes with tag)
- Rejected — tag **27** — `seq` + reason `u8` (6 bytes with tag). Reasons: `UnknownAbility=1`, `NotGranted=2`, `InvalidActivation=3`, `StaleRequest=4`, `InvalidRequest=5`, `ActorDead=6`, `Busy=7`, `OnCooldown=8`, `StateBlocked=9`.

Authoritative affected entities, damage, and Health come from `World::request_ability` + authored `AbilityDefinition`. An empty swing is a valid Accepted lifecycle.

Server (`ServerControl::Interact`):

- Opened — tag 11 — `session_id` + target
- Rejected — tag 12 — target + reason (`TargetMissing`, `StaleId`, `WrongAddress`, `OutOfRange`, `NotInteractable`, `Unavailable`, `InvalidSession`)
- Updated — tag 13 — `session_id` + target
- Closed — tag 14 — `session_id` + reason (`Requested`, `TargetGone`, `AddressChanged`, `OutOfRange`, `Disconnected`). `AddressChanged` closes this **world-bound** `InteractionSession` when actor/target is no longer WorldAddress-compatible. It is not a generic “close every player-related session” signal (ADR-0040: WorldAddress boundary ≠ social identity boundary).

Server dialogue control:

- `DialogueLine` — tag **36** — active session, target, NPC `ContentId`, Beat
  index and compatibility line index. The current Beat-based runtime sends
  line index zero and the client resolves text locally.
- `DialogueChoiceAccepted` — tag **39** — accepted session, Beat and choice
  indexes. Any following `DialogueLine` remains authoritative and ordered on
  the same reliable stream.

After a live dialogue closes, a per-player 15-tick server guard rejects early
Social NPC reopen attempts with the existing `Unavailable` interaction reason.
It creates no `InteractionSession`, does not block another player and does not
apply to non-dialogue interactables. This is server behavior, not a new wire
message or client-authoritative timer. See
[`NPC_DIALOGUE_RUNTIME.md`](NPC_DIALOGUE_RUNTIME.md).

Load bots only need the version bump; they do not send interact.

### Acknowledgement and late-collapse

`last_acknowledged_input_sequence` on each per-recipient snapshot is the **accounted replay boundary**: every command with `sequence <= ack` in that epoch must not be replayed. A sequence may be acknowledged by a single Consumed tick, by late-collapse of a prefix, or by HeldCancel cancel-ack. It is not highest-received, highest-queued, or one `tick_player` per sequence.

**Late-collapse is intentional authoritative input compaction.** After Continuation starvation (`unmatched_continuation_ticks` / continuation debt), a prefix of delayed commands is applied as one `tick_player` (latest held + `jump_pressed` OR). Intermediate historical held commands may be acknowledged without receiving individual physics steps. Continuation debt saturates (`saturating_add` / `saturating_sub`) and never integer-wraps. Remainder debt is `K - N`.

`jump_pressed` OR during late-collapse is not a generic future skill-action policy. Future actions require explicit late-arrival semantics (ADR-0031).

### Server → client (control)

`Welcome { protocol_version, connection_id, server_tick_rate, server_label }`

`DisconnectReason { code, detail }` — **wire codes only**:

- `VersionMismatch`
- `Malformed`
- `HandshakeTimeout`
- `UnexpectedMessage`
- `ServerShutdown`
- `AlreadyConnected` (v10; duplicate live Character)

Local client failures (`ConnectFailed`, `TransportLost`, `IdleTimeout`, `ClientRequestedDisconnect`, `LocalShutdown`, `InternalNetworkError`) are **not** wire codes. They live in `NetworkFailureKind` on the client. The Connection Frontend and Network debug tab share one human-readable mapping. Quinn/rustls types never appear in UI state.

Welcome is sent **after** successful authoritative entry (identity, restore, occupancy, spawn, bind, replication-ready), not merely after protocol authentication. Empty/default replica values such as `MapId` 0 remain uninitialized sentinels.

Wire `detail` strings are bounded (`MAX_LABEL_BYTES`) and controlled (`no hello`, `decode`, `frame`, …). They must not contain file paths, panic text, task names, or parser dumps.

### Datagrams

`ClientDatagramPing { nonce: u64 }`

`ServerDatagramPong { nonce: u64 }`

The server echoes the nonce only. The client records `Instant` per outstanding nonce and computes RTT locally. **No client wall-clock / unix timestamps on the wire.** Cadence ≈ 1 s while Connected. Not used for gameplay timing.

At most **4** outstanding ping nonces. When the set is full, the oldest entry is dropped (lost Pongs cannot grow a map). Unknown, duplicate, or stale-attempt Pongs are ignored. A Pong never changes connection lifecycle, `ConnectionId`, or screen.

### Server → client (gameplay replication)

Historical v1–v7 `WorldSnapshot` is tag 7. It is **not** sent on the v8 uni stream. Frozen goldens still decode it.

`ReplicationFrame` — tag **16**, **not** a `ServerControl` value. It must not be decoded on the control stream.

```text
snapshot_sequence: u32
server_tick: u64
local_player_entity: { index: u32, generation: u32 }
input_epoch: u16
last_acknowledged_input_sequence: u32
local_grounded: u8
local_grounded_on: u16
local_ignored_platform: u16
continuation_debt: u16
local_map: u32
local_channel: u32
local_instance: u32
observer_baseline_epoch: u32
record_count: u16
records[]: Enter | Update | Leave
optional aoi_debug trailer (8 bytes): candidates, known, want_enter, want_leave as u16 LE
```

Record tags: Enter `1`, Update `2`, Leave `3`. Enter carries a full `SnapshotEntity` plus optional health then optional equipment. Equipment presence `0` = no domain; `1` + occupied-mask (`u8`) + `u64` LE token per occupied slot (token `0` is a real ContentId). `Some(all-empty)` is presence `1` with mask `0`. Update domain mask: transform bit 0, health bit 1, equipment bit 2. An equipment Update is a **slot delta** (changed-mask + per dirty slot: `0` empty or `1`+token). Unchanged slots are omitted. Empty equipment delta is invalid. Protocol **v12** is the equipment-on-wire version.

The optional 8-byte `ObserverAoiDebug` trailer is **DEV overlay counts** from the observer mailbox at encode time. It is not an application ACK and does not change interest. Frozen v8 goldens omit it (`aoi_debug: None`). Decoder: 0 leftover bytes → None; 8 leftover bytes → Some; any other leftover length → `InvalidValue`. Frame layout is unchanged in v9.

Header acknowledgement and contact remain **recipient-specific**. `last_committed_rev` is a server observer field that advances when a record is **accepted by the writer queue**, not a client ACK. 6D has no application ACK.

Leaves are encoded before Enters in a frame. Updates are only emitted for entities already Known (Enter already queue-committed). A missing Update does not delete. Client: `frame.epoch < replica.epoch` → ignore; `frame.epoch > replica.epoch` → clear replica then apply.

`write_all` failure on the persistent uni tears down the session. Do not skip the failed frame and continue later deltas on a new stream.

Static map platforms are **not** included.

Bounds (decode before allocate):

- `MAX_CONTROL_MESSAGE_BYTES` = 4096 (lifecycle/input)
- `MAX_GAMEPLAY_SNAPSHOT_BYTES` = 8192
- `MAX_ENTITIES_PER_SNAPSHOT` = 256 (mechanical decode bound / packet safety, not capacity; raised in Phase 5.7; layout unchanged)

Non-finite floats (NaN, ±Inf) are `InvalidValue`. Sequence policy matches input: first any value, then strictly greater; equal is duplicate; lower is stale; `u32` does not wrap within a server process. No rewind.

The frame builder receives **spatial candidates** from `World::spatial_candidates(observer)` (leave-rect + class; no hysteresis). Per-observer `ObserverReplicationState` applies enter/leave hysteresis and domain revisions. Static map platforms are not included. Do not assume “send every entity on the server”.

Datagrams are enabled via Quinn `datagram_receive_buffer_size`. Payloads larger than `MAX_DATAGRAM_BYTES` (256) are codec-rejected. Malformed datagrams are ignored (unreliable path).

Peer disappearance without a close frame is detected via the explicit `IDLE_TIMEOUT` (15 s). Tests simulate ungraceful loss by dropping the `Connection`; they do not require zero-delay cleanup. True OS process-kill without a close frame waits for that idle timeout.

`HANDSHAKE_TIMEOUT` (5 s) is different: the QUIC connection exists but Hello/Welcome does not complete. Do not classify both as a generic timeout.

## Failure response policy

| Failure | Action |
| --- | --- |
| ConnectFailed | cleanup + frontend `Connection failed` (retryable) |
| HandshakeTimeout | close + frontend `Handshake timed out` |
| IdleTimeout | cleanup + frontend `Connection lost` |
| TransportLost | cleanup + frontend `Connection lost` |
| VersionMismatch | Rejected, retryable=false |
| MalformedMessage | reject/close; server stays up; healthy peers unaffected |
| UnexpectedMessage | reject/close (known message in illegal lifecycle state). A Dev* control message to a server built without its `dev-commands` feature is refused without an answer and does not close the connection (ADR-0085) |
| ServerShutdown | controlled close code when possible; frontend `Server shutting down` |
| AlreadyConnected | reject new session; existing Character session stays; frontend `Already connected`. Exception: a same-process reconnect that supersedes the old session sends `Disconnect(AlreadyConnected, "superseded")` to the old connection and lets the new one in (`PHASE_12B_LIFECYCLE.md`). Detail `account` is the same code: a second development Hello was refused because `account_occupancy` is already held. The client shows "This account is already logged in." for that detail. No new disconnect discriminant. |
| ClientRequestedDisconnect | clean close + frontend `Disconnected` (not a failure) |
| LocalShutdown | local teardown; not a failure; no "connection lost" |
| InternalNetworkError | log + local teardown + frontend `Connection lost` |

No undefined response. Local-only kinds are never serialized. Quinn/rustls types never appear in UI state.

## Abuse policy (Phase 5.0E)

Server-only `NetworkAbuseConfig` (not client-configurable).

QUIC already encrypts and integrity-protects the transport. PURGATORY still validates protocol, rate, ownership (later), and gameplay (later). Encryption is not trust.

| Class | Examples | Response |
| --- | --- | --- |
| Severe | oversized/zero control frame, invalid handshake, repeated Hello, forbidden direction | immediate reject/close; generic wire text |
| Tolerable | unknown/malformed datagram, unknown complete control tag, duplicate/stale ping | drop + per-connection counter; close that peer at budget/rate |

Control-message rate uses server `Instant` (8 / 1 s window, 16 drops then disconnect). **Gameplay `InputCommand` / `HeldCancel` has a separate policy** (development defaults: 128 / 1 s window covering 30 Hz plus catch-up, 256 drops then disconnect). The two limiters do not share counters. Invalid datagram budget 16. Malformed complete control budget 32. Handshake: one Hello, one bidi stream, no session until Welcome succeeds. Admission: 32 handshake/session tasks; excess `Incoming::refuse`. An input-rate offender is isolated; a healthy peer's movement continues.

Length prefix is checked against the stream's maximum (`MAX_CONTROL_MESSAGE_BYTES` or `MAX_GAMEPLAY_SNAPSHOT_BYTES`) before payload allocation. Strings: declared length, remaining bytes, UTF-8, `MAX_LABEL_BYTES`. Unknown discriminants return `CodecError`, never panic.

Wire details stay generic. Server logs may include sanitized (bounded, control-stripped) peer address text. Verbose traces must not dump raw payloads.

## Handshake

```text
QUIC connect
→ client opens bi stream, sends Hello
→ server validates type / size / version / string bounds (5 s timeout)
→ server assigns ConnectionId, sends Welcome, then inserts SessionTable
→ server opens one uni stream for ReplicationFrame
→ client enters Connected
```

Invalid Hello: `DisconnectReason` when a stream exists, then close. No Hello in time: close, no session entry. Repeated Hello after Welcome: `UnexpectedMessage` + close.

### Shutdown during Handshaking

A peer that shuts down after QUIC connect but before Welcome completes never becomes a session. Live-QUIC regression tests cover both sides: the client network owner shutting down while genuinely in `Handshaking` (real transport, Hello already sent, Welcome withheld) must join its network thread, and the server's partial handshake must release its admission permit and leave the session table empty, then accept a healthy client immediately afterwards.

The server currently counts an abandoned pre-Hello handshake as `malformed` (the control stream never arrives). That is a diagnostic-labelling nuance, not a resource leak; peer isolation, admission capacity, and session state are unaffected.

## Startup and bind failure

Bind happens before the server declares readiness: `network listening on <addr>` is printed only after `Endpoint::server` succeeds. A bind failure (for example the port already in use) is an expected startup failure, not a bug:

- `endpoint::bind` returns `Err("failed to bind <addr>: <io error>")`; the low-level Quinn/IO error stays inside the networking boundary
- the top level prints one concise line and exits with a failure status
- no panic backtrace, no half-started listener, no retry loop, no silent exit

## Loss and shutdown semantics (Phase 5.0F)

| Event | Wire | Server classification | Client classification |
| --- | --- | --- | --- |
| Client closes gracefully | QUIC application close | `clean_dc` (never transport loss) | `ClientRequestedDisconnect` / `LocalShutdown` |
| Client vanishes (no close frame) | none | `transport_loss` after `IDLE_TIMEOUT` | `IdleTimeout` / `TransportLost` |
| Server shuts down gracefully | `ServerShutdown` close code | sessions cleaned before exit | `ServerShutdown` |
| Server vanishes | none | n/a (process gone) | `IdleTimeout` / `TransportLost` — never a fabricated `ServerShutdown` |
| Zero-length control frame | close, generic text | `malformed` (severe) | `MalformedMessage` |

A `ConnectionId` is never reused within a server process and never resurrected across a restart: a restarted server allocates its own ids from `ConnectionId::FIRST`, and clients must reconnect explicitly with a fresh `ConnectionAttemptId`.

Cleanup latency: a graceful close is observed as soon as the peer's close frame arrives. A silent disappearance is bounded by the negotiated idle timeout (`IDLE_TIMEOUT` = 15 s in production; tests shorten it). Handshake stalls are bounded by `HANDSHAKE_TIMEOUT` and never create a session entry.

## Development certificates

The server generates an in-memory self-signed certificate at startup (`generate_dev_only_self_signed`). Keys stay in process memory. **DEV ONLY.**

The client uses `DevOnlySkipServerVerification`. **DEV ONLY.** No production flag maps to skip-verify.

## Production TODO (not implemented)

- real certificate / server identity verification
- accounts / authentication
- production DDoS / IP-ban infrastructure
- operational logging
- version compatibility policy beyond exact `PROTOCOL_VERSION` match
- combat, skills (later phases)
- production gameplay anti-cheat beyond input validation and rate policy

## Off-protocol load metrics (Phase 5.7)

Development-only. **Not** part of the QUIC control/gameplay codec.

- UDP localhost `127.0.0.1:5002` (override with `PURGATORY_METRICS_PORT`)
- Datagram: magic `PURGSTAT` + version `1` + bounded JSON (`LoadMetricsV1` in `purgatory-common`)
- Schema **3** adds scheduler/action/event gauges plus per-observer pending Enter/Update and cadence-deferred Updates. New fields use `serde(default)` so older polls still decode. There is no global “dirty pending” gauge: `domain_rev_advances` is World-side; `observer_pending_*` is summed from this tick’s observers.
- Missed poll must not be treated as zeros
- Admission: default 32; load mode `PURGATORY_ADMISSION_CAP=256`

See [`docs/PHASE_57_LOAD_TESTING.md`](PHASE_57_LOAD_TESTING.md).

## Authority rule (Phase 5.1)

The client sends intent only. The server owns movement. Each active gameplay session has one authoritative player:

```text
ConnectionId → EntityId
```

They remain different identities. The server assigns the entity. Disconnect / transport loss despawns the player, drops input state, and removes the binding. Reconnect starts Neutral, down=false, no pending jump, fresh sequence.

Packet arrival never ticks `World`. Network tasks `try_send` on bounded lifecycle/input channels. The simulation owner drains, then on each fixed tick: apply latest validated input → resolve `PlayerInput` → existing FOOTNOTE `tick_player` → consume the jump edge.

The desktop client may still run local FOOTNOTE for **LOCAL DEV / NON-AUTHORITATIVE** prediction groundwork. Phase 5.2 rendering uses the replica, not that local player body.

## Command versus Event (Phase 6F)

Client envelopes (`InputCommand`, `InteractOpen`, `PortalActivate`, `DevSetChannel`, `DevSetSpeed`, `DevResetPlayer`) are **commands**: untrusted requests. They are not runtime facts.

Phase **9A/9B** (not on the wire): a future player ability envelope is a command carrying **ability id + optional selected entity**. It must not carry damage, hit confirmation, or Health. Basic Attack (`skill.basic.strike`) activates with no selected target; the server resolves a forward query at Active. Server-only: live `ActionPhase`, cooldown table, definition lookup, hit/query, `execute_ability_effect`. Replicated vitality remains the existing Health domain. Semantic Attack/Hurt may later reuse `ServerPresentationOneShot` (v13). Cooldown and live Windup/Active/Recovery are not v1 snapshot fields. No protocol bump in 9A or 9B.

Authoritative occurrences are staged `RuntimeEvent` values inside simulation (spawn/despawn, action start/end/reject, effect apply/expire, scheduled fire, cadence). They are not a second wire codec. Phase 6G did not bump protocol or add Welcome `CharacterId` or test-only replica fields.

```text
invalid command → typed reject (existing Unavailable where a wire response already exists)
stale runtime target → controlled no-op/cancel
```

“Arrived ⇒ valid” is not a contract. Parse and validate before session insert or gameplay handoff.

## Authoritative snapshots (Phase 5.2 / 6D / 6F)

```text
InputCommand → server tick → World → ObserverReplicationState → ReplicationFrame
→ bounded epoch-tagged writer queue → persistent uni write_all
→ uni-stream → client ReplicatedWorld → renderer
```

The client never sends snapshot or transform state back as input. Seeing another `EntityId` does not authorize controlling it.

**Dirty/delta (ADR-0049).** AOI answers **who** may need state. `DomainRevs` are World change versions. Per-observer `CommittedRevs` answer whether **that** observer still needs data.

- Enter = baseline when the entity becomes relevant (AOI entry or epoch reset)
- Update = observer lags World revs **and** cadence allows
- Unchanged Known entities produce no Update
- Leave = AOI exit; re-enter is a new Enter baseline
- One observer’s writer-queue commit must not drop another observer’s required Update/Enter
- `DirtyFlags` / `consume_dirty` are not the multi-client replication contract
- Visible ≠ full replicate every tick. Cadence Normal/Low is staggered by entity index, not a global `tick % n == 0`


## Protocol v30 — replicated authored content identity

Replication Enter records carry an optional stable `ContentId` after the entity transform payload. The authoritative server sources it from the runtime entity. The client retains it as immutable presentation identity; transform, health and equipment Updates do not resend it.


## R5B / protocol v32: pre-game session and character creation

Hello validates version and DevLogin, then returns `FrontendSessionReady`, not Welcome. The reliable QUIC control stream remains open for creation. Welcome retains its gameplay-ready meaning; production R5B has no gameplay entry or replication startup. Historical golden byte vectors are unchanged; only the current-version assertion advances.

All integers below are little-endian. Strings use the existing u8 byte-length prefix and MAX_LABEL_BYTES bound. A roster starts with u8 count (0–3); each entry is the existing CharacterId as u64 plus a validated CharacterName display string. IDs must be nonzero and distinct, and vector order is persistent slot order. No runtime entity, world or gameplay state appears in selection metadata.

| Direction | Tag | Payload |
|---|---|---|
| Server | 45 | FrontendSessionReady: ConnectionId u64, roster |
| Client | 46 | CreateCharacter: bounded name string only |
| Server | 47 | CreateCharacterResult: outcome u8; 0 = success followed by full roster; 1 = InvalidName; 2 = NameTaken; 3 = RosterFull; 4 = StorageFailure |

Bounded invalid request names reach server CharacterName validation and return InvalidName; oversized/malformed encodings fail decoding. Domain rejections keep the session open and never become Malformed. Owner is always the connection's validated DevLogin, never a request field. Requests are processed serially by the persistence worker; its commit determines visibility and ID allocation. Abusive control traffic retains the existing rate boundary.

The client tags control events with local ConnectionAttemptId and reliably delivers them independently of droppable RTT telemetry. Connected means session active, not Game. Disconnect retires local authority. Creation has no retry/idempotency token: after uncertain transport loss the client refetches the roster on a new login rather than retrying an old pending request automatically.

`purgatory-load --probe` now checks pre-game readiness. Gameplay scenarios explicitly report that selected-character entry is deferred; they must not be used as gameplay load gates in R5B.


## Integrated protocol v38: explicit selected-character entry and production channel transfer

The same reliable control stream accepts `EnterCharacter { character_id, channel }`
(tag 48, 64-bit little-endian CharacterId plus little-endian `u32` runtime
channel). The session's validated DevLogin owns the lookup: entry verifies the
existing roster and loads/defaults exactly that character; it never allocates an
identity or implicitly selects slot zero. The requested channel is validated
against `0..=DEV_CHANNEL_MAX` on standalone servers. Director-managed servers admit their own channel ID or zero (current endpoint). Restore
intent remains authored map/point data; runtime channel stays a placement choice
for the live session and is not written back as durable restore identity.

`EnterCharacterRejected` (tag 49, one-byte reason) distinguishes NotOwned (1),
Occupied (2), StorageFailure (3), GameplayEnterFailure (4), and InvalidSelection (5).
Expected rejections preserve the pre-game session. Successful `GameplayTx::enter`
uses the existing Welcome and enables normal replication on that connection.
Occupancy teardown is owned only after successful entry and is disarmed after
normal detach, with the existing Drop fallback for interrupted tasks.

In v38, tag 50 requests a channel. Standalone servers use in-process relocation including channel zero. Director-managed servers require one-based destinations and send a transfer ticket (51) after committing the source snapshot and moving the lease. Both modes send ChangeChannelRejected (52) on refusal. Phase 13 preview tag 51 must never be interpreted as a refusal here. Earlier clients must reconnect using a matching build.

The client sends entry once after its 0.30-second FadeOut. Welcome emits the existing
GameplayReady, but the overlay stays black until applied local-player replication,
map/prediction/camera alignment and Character Presentation are ready. A 0.40-second
FadeIn then reveals gameplay. Normal input is paused before FadeIn. Preview Idle
state is independent of gameplay presentation. No readiness wire message is added.

Gameplay bots explicitly enter the first authoritative roster character, creating
one deterministic valid name when their roster is empty. The readiness probe stays
pre-game-only. Historical golden vectors remain unchanged.
