# Phase 13.2 — World entry and channel separation

**Status: L0–L4 are implemented on `phase13/continue-from-dev`. L4 admission tickets are on the server: the Lobby requests one, the Director signs it, and the channel verifies and admits it. L5 connects Enter World on the Lobby frontend (`PURGATORY_LOBBY_URL`) to that ticket and retires the Lobby session after Welcome. L6C makes every playable client and player-standing load bot enter that way. A missing Lobby is a recoverable notice, not a channel login. L6D refuses a player development or session-token Hello on the channel. The channel admits an admission ticket, a transfer ticket, and the readiness probe. L7 is not started. Root `VERSION` is `13.1.9`. `PHASE` stays `13`. Gameplay `PROTOCOL_VERSION` is 40. Lobby `LOBBY_API_VERSION` stays 2. Migration `0011_credential_kind.sql` stores whether an occupancy credential is `development` or `password_session`. Migration `0012_gameplay_authority.sql` stores the World Session that admitted a character. Those migrations are not the admission ticket.**

This document is the Phase 13.2 design. ADR-0089 is the decision. L5–L7 are not authorization to continue.

## Proposed milestone label

When the owner accepts the full migration (L3 roster, L4 admission tickets, L5 client cutover, L6 legacy frontend removal, L7 acceptance), the human-facing label for that milestone is **`13.2.0`**. Root `VERSION` stays below `13.2.0` until that acceptance.

## Current ownership

Playable entry is Client to Lobby, then one admission ticket, then one channel connection. The channel refuses a player development or session-token Hello. The World Director owns the channel registry, heartbeats, population, transfer compare-and-set, and Director-signed tickets (ADR-0081..0083). Auth owns accounts and session tokens (ADR-0079). PostgreSQL owns durable identity, leases, and settlement (ADR-0073, ADR-0075, ADR-0086, ADR-0087). One account has one live gameplay character.

The client does not hold two permanent gameplay sockets. The Lobby browsing session is retired after Welcome.

## Target

```text
Before gameplay:  Client → Lobby
During gameplay:  Client → one Channel Server
Internal:         Lobby → World Director (public channel list only)
                  Channel Servers ↔ World Director (heartbeat, transfer, presence)
```

The client has one primary service connection during normal gameplay: the channel that holds the character. A short overlap is allowed only while admission is in flight, so a lost acknowledgement can be retried. After the destination channel has admitted the character, the client retires the Lobby connection. The Lobby socket is not the owner of a gameplay character lease.

Logical world identity (account, character, which channel holds the lease) can outlive the physical socket that currently carries gameplay. A later social message does not need a second client socket to "the world". The channel the player is on forwards it.

```mermaid
sequenceDiagram
    participant A as Player A client
    participant C1 as Channel 1
    participant W as World coordination
    participant C7 as Channel 7
    participant B as Player B client
    A->>C1: gameplay connection (only client socket)
    C1->>W: internal forward (presence lookup)
    W->>C7: deliver to the channel that holds B
    C7->>B: gameplay connection (only client socket)
```

That path is a routing contract for later cross-channel messages. This pass does not implement chat, friends, parties, guilds, or a social bus.

There is no central gateway that proxies gameplay replication. Channel servers still simulate and replicate to their own clients.

## Service boundaries

| Service | Owns now | Does not own |
|---|---|---|
| Auth | Registration, passwords, session credentials, production account trust | Simulation, channel registry, character leases |
| Lobby | Pre-gameplay frontend sessions, DEV or account identity check, channel directory presentation, destination intent | Simulation, character leases, admission tickets, roster (until L3) |
| World Director | Channel registry, heartbeats, population, transfer coordination, transfer tickets, presence lookup | A second social process; gameplay simulation |
| Channel server | Gameplay QUIC, simulation, maps, combat, movement, leases, transfer and settlement | The permanent pre-gameplay browsing session |
| PostgreSQL | Durable accounts, characters, leases, fencing, settlement | A second copy of those facts |

The Director can carry future world-coordination routes (presence is already `GET /v1/presence/{login}`) without a new empty process. Friends, parties, guilds, and cross-channel delivery stay extension points on that logical world boundary. Durable social facts, when they exist, belong in PostgreSQL. Ephemeral routing can sit beside the in-memory registry. Extract a separate social process only when a measured load or trust boundary requires it. Do not add that process in this pass.

## Connection lifecycle

```text
Launch
→ Lobby
→ Authentication or DEV identity
→ Channel directory
→ Selected destination (intent only)
→ Character selection or creation   (L3, not this pass)
→ Enter World
→ Admission authorization           (L4, not this pass)
→ Destination channel connection
→ Gameplay admission
→ Retire Lobby connection
```

A player may sit in the Lobby with zero gameplay connections and zero gameplay slots. Choosing a channel records intent on the Lobby session. It does not reserve a slot. Capacity is checked again at admission. A full or down channel leaves the Lobby session usable. Directory failure is not an empty world: an empty registered list and an unreachable Director are different answers.

Frontend silence and the 12-hour browsing cap are separate from gameplay authority. A liveness note extends only the 45-second recovery deadline (`OCCUPANCY_DISCONNECT_RECOVERY`). It does not refresh the 15-minute activity idle. Gameplay renewal does not apply the 12-hour cap. Returning to the frontend starts a new browsing window and a new occupancy generation. A crashed channel process is not the only release path. The successor that claims the channel, and later renewals of that generation, settle an expired orphan (ADR-0087) and release only the World Session recorded on that lease. A null binding is not released. The occupancy then ages out on its own deadline or ends by explicit logout. Detail: [ADR-0089](DECISIONS.md) and [`MULTIPLAYER_ENGINEERING_STANDARDS.md`](MULTIPLAYER_ENGINEERING_STANDARDS.md).

Returning to character selection settles or releases the gameplay character and keeps a Lobby-held account occupancy. It does not grant a second authenticated login. A same-attempt retry resumes that occupancy and does not replace its holder. A different login attempt is refused while the row is live. The Lobby creates the occupancy row. An admission ticket adopts that row when enter commits. A channel ticket adopts the existing row. The destination connection owns the new generation and releases it on logout. The source generation cannot release the account after that adoption. A refused player development or session-token Hello creates no row.

Keep these identities distinct:

- Account identity
- Logical world identity (account + character + lease holder)
- Lobby connection / frontend session
- Gameplay connection
- Gameplay character lease
- Channel generation
- Transfer or admission authorization

One active gameplay character per account stays mandatory. The Lobby must not acquire a lease merely so it can hand that lease to a channel.

## Tickets

Two tickets, one signing envelope (`pgt1`, Ed25519, ADR-0079 / ADR-0083). Different `typ` values. Channels verify with the Director's public keys. The Lobby never holds the Director signing key.

**Admission ticket** (`typ` = `admission_ticket`, L4). The Director mints it when the Lobby presents a signed admission request. Enter World requests one. A client without a Lobby address shows a notice and does not open a channel. Initial entry. The character has no live gameplay holder. Claims bind destination channel, character id, account id (0 for a development login), login, expiry, `jti`, and the target channel generation observed when the ticket was signed. Replay is one use (`jti` stored on the destination, same idea as `consumed_session_tokens`). A generation change on the destination invalidates the ticket. Failure before the destination commits admission leaves no lease. Failure after the destination has committed is the existing lease expiry / ADR-0087 settlement path, not a Lobby rollback. Lost acknowledgements retry the same ticket until expiry. A second concurrent admission for the same character loses the compare-and-set.

**Transfer ticket** (`typ` = `channel_ticket`, already shipped). Moves an existing live lease (ADR-0083, ADR-0086). The source already holds gameplay authority. The Director advances the generation and the destination admits that generation. This is not an admission ticket and must not be minted by the Lobby.

The Lobby never takes a character lease in order to transfer it.

### L4 sequence

The server path below is implemented. A playable client calls Enter World, connects with the ticket, and closes the Lobby session after Welcome. Without a Lobby address it shows a notice and does not open a channel.

The Lobby does not mint the ticket and does not hold the Director signing key or the Director service token. The destination channel is the verifier. Gameplay authority stays on that channel. This sequence is the initial-admission design. It is not a transfer.

```mermaid
sequenceDiagram
    participant Client
    participant Lobby
    participant Director
    participant Channel
    Client->>Lobby: Enter World (session, generation, character, intent channel)
    Lobby->>Lobby: Live session, generation, auth expiry, ownership
    Lobby->>Director: Admission request (no service token, no lease)
    Director->>Director: No live holder, destination generation, capacity
    Director-->>Client: admission_ticket (via Lobby or direct body)
    Client->>Channel: Gameplay connect + admission_ticket
    Channel->>Channel: Verify signature, destination, generation, expiry, unused jti
    Channel->>Channel: Short reservation, then lease compare-and-set
    Channel-->>Client: Welcome
    Client->>Lobby: Retire the Lobby connection
```

Ownership is the account's character, checked before a ticket exists. Destination binding is the channel id, registered address, and channel generation inside the ticket. A ticket for channel A is refused by channel B. Replay protection is one `jti` consumed by the destination when the lease commits, not when the ticket is parsed. Expiry is inside the ticket. A capacity race after the ticket is signed is resolved at the channel: the reservation is temporary, and a failed compare-and-set admits nobody. The Lobby does not reserve a gameplay slot. This pass does not add a reservation table. The destination checks capacity and commits the lease in one transaction. The Lobby's one in-flight admission is the outstanding ticket, and a second Enter World during that window is refused.

Lost Welcome: the client retries the same ticket until it expires. If the channel already committed, it returns the existing admission for that `jti` and does not create a second lease. Unknown outcome (timeout with no Welcome and no refusal) is the same retry. It is not a new ticket and not a second gameplay connection. After Welcome, the Lobby connection closes. A Lobby restart drops in-memory sessions and does not drop a channel lease. A channel restart invalidates tickets bound to the old generation; a committed lease follows the existing channel recovery, not a Lobby rollback.

Bounded overlap: the client may hold the Lobby HTTP session and one gameplay connection only while Welcome is outstanding. That overlap is one account occupancy, not two logins. After Welcome, one gameplay connection remains and the occupancy stays held. Return to character selection is an explicit leave of the channel lease. The account occupancy stays until logout, when the lease is settled and the current generation is released. It is not a second world socket.

## Account occupancy

```text
Authentication
→ ExclusiveAccountSession
→ Lobby
→ Character selection
→ Admission pending          (L4 server path; the ordinary client does not enter this state yet)
→ Gameplay
→ Channel transfer           (preserves the occupancy; changes gameplay authority)
→ Character selection
→ Logout
→ Released
```

Canonical identity is `dev_users.login`. The account session is one `account_occupancy` row: credential, attempt, generation, holder process, phase, and expiry. Acquisition is one database transaction and does not span a network call. A live row plus a different attempt returns already-logged-in. The same attempt resumes. Logout expires that generation only. A newer generation is kept. Idle expiry is 15 minutes and the absolute cap is 12 hours, the same bounds as a Lobby frontend session. An unresolved or unexpired character lease blocks both a new grant and release of the occupancy. Account expiry does not settle or bypass that lease.

The ordinary Windows client takes one process-lifetime lock in the global mutex namespace (`Global\Purgatory.GameClient`). It covers every desktop session on the machine, every executable path, and both the debug and shipping binaries. A second launch does not become a second playable client. The operating system releases the lock when the process exits. That lock is not account enforcement. There is no Hub bypass. Concurrent login tests use protocol or HTTP clients, not two ordinary game windows.

The Lobby acquires `account_occupancy`. An admission ticket adopts that row when enter commits. A channel ticket adopts that row and becomes its release owner; it does not insert a second row. The previous generation cannot release the account after the destination adopts it. If the destination never arrives, release succeeds when the transfer reservation expires, not after the 15-minute idle deadline. The connection retries a blocked release until it is released or stale. The readiness probe does not take a row. A refused player development or session-token Hello does not take a row. `AlreadyConnected` with detail `account` is the existing wire code; the client shows "This account is already logged in." L4 admission still must not create a second occupancy or release-and-reacquire across a channel move.

Auth to Lobby is a continuation of the same session credential. The Lobby replaces an `auth:` holder with its own process incarnation and increases the generation. It does not release and acquire again. A lost Lobby response retries that same token and resumes the same session. Closing the Lobby releases the generation and revokes the password session. Leaving the character-creation screen does not cancel a submitted create and does not leave the control pending. A late success still appears on the roster. A late failure restores the draft only while that account is still in the creation UI. An unknown outcome stays unknown. `GET /health` means the process is up. `GET /ready` stays ready so a storage outage does not restart the process. `GET /v1/status` reports `character_storage` as `unknown`, `ready`, or `unavailable`. Roster and creation return `storage_unavailable` rather than an empty account. Hub shows that storage outage as degraded detail and does not restart the Lobby for it.

### L4 failure matrix

| Case | Result | What is not done |
|---|---|---|
| Stale Lobby generation | Refusal, newer session kept | No ticket |
| Auth expired | Session refused | No ticket |
| Character not owned | Refusal | No ticket, no population change |
| Director cannot mint | Lobby session stays, directory unchanged | No lease |
| Ticket expired or replayed | Channel refuses | No second lease |
| Wrong channel or old generation | Channel refuses | Client stays in the Lobby |
| Capacity lost before commit | Reservation expires, no lease | Population unchanged |
| Welcome lost after commit | Same `jti` returns the existing admission | No duplicate character |
| Timeout, outcome unknown | Retry the same ticket until expiry | No new ticket, no second socket |
| Lobby process restarts | In-memory presentation is gone; the occupancy row remains until logout or its deadline | Channel leases unchanged; a second login is refused |
| Channel process restarts | Old-generation tickets die | Committed lease uses channel recovery |
| Player returns to character selection | Channel lease released by the channel | Lobby does not keep gameplay authority |

### L4 admission authorization

The server checks below are implemented. The ordinary client is unchanged.

The Lobby authenticates the frontend session and checks account and character ownership in PostgreSQL. The Director remains the only process that mints `admission_ticket`. The destination channel validates that ticket and admits the character. The Lobby never receives the Director signing key and never receives the general Director administrative service token.

Scoped authentication is a separate enrolled Lobby key. The operator gives the Director that public key and gives the Lobby the matching private key. The Lobby signs one admission-request statement: account id, login, character id, destination channel id, the destination generation it observed on the public directory, a nonce, and an expiry. The Director verifies that statement with the enrolled public key, checks that the destination is still on that generation, and then signs `admission_ticket` with the Director key. The public channel list is not this verifier. The administrative service token is not this verifier.

The ticket stays distinct from `channel_ticket`. It names the destination channel and generation, expires quickly (the same 15 s order as a transfer ticket), and is single use by `jti` on the destination. A generation change on the destination invalidates it. The destination owns the admission reservation and its expiry. The Lobby does not hold a reservation.

One Lobby session has one admission in flight. A second Enter World while the first ticket is outstanding is refused. The existing rule of one live gameplay character per account is enforced by the destination when it admits, not by a lease in the Lobby. A concurrent attempt for another character of the same account loses there.

Failure before the Director signs leaves no ticket and leaves the Lobby session in place. Failure after the ticket is signed and before the destination commits leaves no lease; the ticket expires and the player can request another. Failure after the destination has committed is the existing lease expiry path. A lost Welcome retries the same `jti` until expiry. After a successful admission the client retires the Lobby session. If the destination then rejects the character, the Lobby session is still there unless the client already closed it, and no lease was taken.

In-game channel transfers keep `channel_ticket` and the source lease. They are not admission requests and do not use the Lobby key.

This section does not implement tickets, keys, or the Enter World call.

#### Admission states

```text
LobbySession
  -> RequestAdmission (ownership check, one in flight)
  -> DirectorReview (Lobby statement verified, no ticket yet)
  -> TicketIssued (Director signed, destination has not committed)
  -> Reserved (destination holds the slot until expiry or commit)
  -> Admitted (lease committed, Lobby session retired)
  -> LobbySession (refusal, expiry, or unknown outcome reconciled by directory and roster)
```

A Lobby session is not a gameplay lease. Population is the channel heartbeat `players` count. A reservation is a short destination hold and is not population until commit. Health probes are neither.

#### Failure matrix

| Case | Result | What is not done |
|---|---|---|
| Second character of the same account | Destination refuses. One live gameplay character per account. | No second lease |
| Same account, two channels at once | The second admission loses. Exclusivity is account-wide, not per channel. | No concurrent gameplay sockets |
| Two accounts, two channels | Each may hold one lease. Reservations are per destination. | Lobby sessions are not those leases |
| Reservation expires | Destination drops the hold. Population is unchanged. | No lease, ticket cannot be replayed |
| Ticket replay after redeem | Destination rejects the used `jti`. | No second character |
| Destination generation moves | Ticket for the old generation is refused. | No admission on the new process |
| Destination crash before commit | Reservation dies with the process. Player stays on the Lobby session. | No lease to recover |
| Destination crash after commit | Existing channel recovery and ADR-0087. Lobby session is already retired on success. | Lobby does not repair the lease |
| Director restart before sign | No ticket. Lobby session stays. A new request uses a new nonce. | No replay of an unsigned request |
| Director restart after sign | The ticket remains valid until its own expiry if the destination still has that generation. The Lobby does not re-sign it. | No second ticket for the same attempt |
| Welcome lost | Client retries the same `jti` until expiry. | No new ticket |
| Outcome unknown | Client does not open a second socket. It retries the same ticket, then reads authoritative channel state. | No automatic second admission |
| Lobby session expires or disconnects during admission | Outstanding ticket expires. A committed lease stays with the channel. | Lobby does not release a lease |
| In-game transfer | Stays on `channel_ticket` and the source lease. | Not an admission and not the Lobby key |
| One world, 1–9 channels | Same ticket rules. The Hub always runs Auth, the Lobby, and the Director. Channel count is configuration, not a second launch mode. | No second gameplay connection |
| Gameplay protocol | Hello credential kind `4` is the admission ticket. `PROTOCOL_VERSION` is 40. The ordinary client sends an admission ticket or a transfer ticket. Kinds `1` and a player kind `2` stay decodable and are refused. | Kind `4` is refused before version 40 |

The Lobby still does not receive the Director signing key or the administrative service token. The enrolled Lobby key signs only the admission-request statement.

#### Development login and account login

The Hub **Lobby** button is development login. The Lobby API already accepts an account session token on `POST /v1/sessions` with `kind: account` and does not consume that token's `jti`. The Lobby screen does not collect an account password or call the account service. Account players stay on the ordinary client, which is the path that already obtains the token. Wiring that token into this screen is possible later without a second authentication stack. It is not part of this pass.

Character storage reconnects with a bounded backoff after a failed open or a lost PostgreSQL connection. A create that may have committed is not replayed. The client reads the roster before another create. `GET /v1/status` reports `character_storage` as `unknown`, `ready`, or `unavailable`. Roster routes still return `storage_unavailable` rather than an empty account.

### Rollback

| When | What is true | Recovery |
|---|---|---|
| Before any gameplay lease exists | Lobby session only | Stay on the Lobby session. Discard the attempt. Directory and intent remain. |
| Ticket signed, destination has not committed | No new holder, or a short arrival window that expires | Client keeps or reopens the Lobby session. Expired ticket cannot admit. No lease is released by the Lobby because it never held one. |
| Destination committed gameplay authority | Lease holder is the channel | Lobby disconnect is safe. Further failure uses channel transfer, logout settlement, or ADR-0087. The client does not keep a second gameplay socket to repair it. |
| Acknowledgement lost after success | Channel already entered the character | Client reconnects to that channel with the existing session credential or transfer path. It does not open a second world socket. |
| Two admission attempts | One compare-and-set wins | The loser gets a refusal and remains on the Lobby session. |

## Capacity

Gameplay population is the channel heartbeat `players` count. Lobby sessions are a separate counter with their own cap. Browsing does not increment `players`. A full channel still accepts Lobby sessions. All channels full still accepts Lobby sessions. Restarting a channel process does not drop Lobby sessions. The next directory read shows that channel down, then up, which is not a Lobby disconnect.

## World runtime

The Hub has one world lifecycle. Start, Stop, Restart, Kill All, monitoring, recovery, and process reattachment all go through `WorldRuntime`. Auth, the Lobby, and the Director always run. The operator chooses 1–9 gameplay channels. One channel is one directory row and the same ticket rules. A channel is Ready only after the Director lists it, its metrics answer, and `purgatory-load --probe` completes a handshake against that channel's game port. Each channel the Hub starts gets its own DEV admin token and loopback admin port (game port + 2). Server Commands uses that plane. A reattached process does not receive a token the Hub did not mint. The Director stays on 7790 and does not serve DEV admin. Lobby logs are `lobby.log`. The Lobby may stay up while every channel is full or restarting. The ordinary playable client enters through the Lobby. Hub +1 sets `PURGATORY_LOBBY_URL` and `PURGATORY_AUTH_URL`. The readiness probe does not.

## Deployment endpoints

Phase 13 runs on one development machine. Loopback-only listen is the current **development deployment policy**, not a property of a frontend session, a channel id, or a character. Phase 15 may place the Lobby, the Director, and channel processes on different machines and accept external players. That phase is not started here. Services stay on loopback until then.

Four addresses stay distinct and come from the environment. Changing them does not require a source edit or a rebuilt binary:

| Role | Lobby variable | What it is |
|---|---|---|
| Bind / listen | `PURGATORY_LOBBY_BIND` | Where this process accepts connections. Development policy: loopback only. Default `127.0.0.1:7770`. |
| Public client endpoint | `PURGATORY_LOBBY_PUBLIC_ADDR` | What a client is told to dial. Development policy: loopback only. Default: the bind address. |
| Internal service endpoint | `PURGATORY_DIRECTOR_URL` | Lobby to Director. The current service link is loopback HTTP (ADR-0082). Unset means the directory is unavailable, not empty. |
| TLS server name | `PURGATORY_LOBBY_TLS_NAME` | Name a future client verifies. No TLS listener is opened in this pass. Default: the host of the public endpoint. |

The Developer Hub's `127.0.0.1` port map is the development profile it passes in the child environment. Channel rows keep the `address` and `server_name` the channel registered with the Director. The Lobby does not rewrite those to its own bind address, and it does not put its bind address into session ids.

## Lobby wire

`LOBBY_API_VERSION = 2` is an HTTP/JSON contract on the Lobby process. It is not `PROTOCOL_VERSION`. Version 2 adds `GET /v1/sessions/{id}/roster` and `POST /v1/sessions/{id}/characters`. Gameplay Hello accepts an admission ticket at protocol 40. Welcome, replication, and transfer messages are unchanged. Clients speak to the Lobby only on the pre-gameplay path. They do not receive the Director service token. The Lobby reads `GET /v1/channels`, which is already public on the Director (ADR-0082).

L2 routes on that contract: `POST /v1/sessions` (development login or an existing session token), `GET /v1/sessions/{id}/directory`, `POST /v1/sessions/{id}/intent`, `POST /v1/sessions/{id}/reconnect`, and `DELETE /v1/sessions/{id}`. A directory row copies the channel `address` and `server_name`. Intent stores a channel id and does not reserve a slot or mint a ticket. A mismatched generation returns `stale_session` and leaves the current session unchanged. Verifying an account token does not consume its `jti`; channel admission still owns that. `DELETE` retires the browsing session. If gameplay already holds that occupancy, the row stays until logout. A later Lobby login can then continue after the lease settles.

## Migration order

| Step | Scope | This pass |
|---|---|---|
| L0 | This design and ADR-0089 | Yes |
| L1 | `purgatory-lobby` process, health, Hub supervision | Yes |
| L2 | Frontend session and directory, no lease and no roster | Yes |
| S5 | Shared official character presentation | Yes |
| L3 | Character roster and creation move to the Lobby | Implemented through the restricted character frontend. Admission is not. |
| L4 | Admission tickets | Server path only. The ordinary client is unchanged. |
| L5 | Client cutover to Lobby-then-channel | No |
| L6 | Remove the channel-hosted frontend | No |
| L7 | Final acceptance | No |

L3 uses the ADR-0089 amendment: the Lobby may call `purgatory-persistence` only through the character frontend worker. That worker reads `roster_cards` and calls the existing `create_character`. Equipped appearance is the content id and slot of committed `item_instances` rows, not a second table and not an item instance id. The Lobby does not take a lease. A Hub world launch gives the Lobby `PURGATORY_LOBBY_SIGNING_KEY_FILE` (`target/world/lobby-admission-key.pem`, key id `l1`) and gives the Director `PURGATORY_LOBBY_PUBLIC_KEYS` for that key. Enter World requests one admission ticket. Ordinary **+1** sets `PURGATORY_LOBBY_URL` and `PURGATORY_AUTH_URL` and waits until the world is Ready.

## Horizontal scale

More channel processes, each with its own simulation, remain the scale unit (ADR-0081). The Lobby can run as one frontend process while channels scale out. A later Lobby replica must share no gameplay lease. The Director remains the registry; if its heartbeat fan-in outgrows one process, that is a later extraction, not a gateway in front of replication.

## Failure and cancellation

- Stale Lobby generation: reject the response and do not write the newer session.
- Client cancel or timeout: the session stays until explicit disconnect, reconnect, or expiry of the idle bound.
- Director down: directory status `unavailable`. Sessions stay. Gameplay already in a channel is unchanged (ADR-0082).
- Lobby down: channel gameplay continues. New browsing waits until the Lobby is back. The channel does not admit a player development or session-token Hello.
- Channel restart: Lobby sessions remain. Players on that channel follow existing lease and ADR-0087 rules. An abandoned gameplay authority is released only when its stored World Session still matches. A null binding is not a match.

## Gameplay authority binding

Migration `0012_gameplay_authority.sql` adds `authority_credential_id`, `authority_occupancy_generation`, and `authority_holder` to `character_leases`. Migration `0013_admission_capacity.sql` adds `channel_generations.capacity` (default 200, the `PURGATORY_CHANNEL_CAPACITY` backfill) plus nullable `character_leases.pending_transfer_id` and `admission_jti`. A claim writes the running server's cap. There is no reservation table.

The binding is the occupancy credential, occupancy generation, and occupancy holder copied under a row lock at gameplay admission. `holder_process_id` stays the gameplay writer. The two strings are not compared. Lease generation and occupancy generation are not required to be equal.

Current admission paths write it in the same transaction as the lease change: development and password Hello admission, destination transfer admission, and reconnect supersede. A password credential must be a live session of that account. A mismatch refuses the transition. An admission with no World Session clears the columns so a stale binding cannot survive.

Lock order for recovery is the character lease, then that login's occupancy. The channel generation lock is already held by the claim or renewal. The character row is not locked. Acquire and continuation already lock the lease before the occupancy. `move_lease` locks the destination channel generation first, then the lease, and updates the row only while `pending_transfer_id` still equals the request. It does not lock the source channel row. Admission onto a channel also requires this process's claimed generation to be the live one, and refuses when the locked live-or-settled count is already at capacity.

Settlement of an ADR-0087 orphan and release of the matching occupancy commit together. A failure before commit leaves both as they were. The binding is cleared only after that release. A binding that does not match is left until the next admission overwrites it. Repeating recovery after a successful release finds null columns and changes nothing.

A null binding, including every row from before this migration, never authorizes an account release. Those occupancies end by their idle, absolute, or liveness deadline, or by an explicit logout of that generation. They are not swept.

Clean logout still releases that generation and revokes only that account's password session. Return to character selection bumps the occupancy generation and keeps the session. A channel transfer keeps the session; the destination admission replaces the binding. Connection loss with an unresolved lease waits. An expired live or recovering lease held by another process can be settled and, when the binding still matches, that occupancy ends.

## Compatibility still in place

| Source | Consumer | Why it remains | Replacement | Remove when | Milestone | Check |
|---|---|---|---|---|---|---|
| `adopt_account` before character admission | channel ticket | Hello moves the holder onto the channel and leaves `phase = authenticated` until the lease commits | gameplay phase is written in the admission transaction with the authority binding | a transfer no longer needs that Hello adoption | keep | failed admit does not revoke; uninstalled admission returns `authenticated` |
| null `authority_*` columns | leases written before `0012`, and admissions with no World Session | a missing binding is not proof of which session to release | occupancy deadline or explicit logout; the next admission overwrites it | no remaining null gameplay bindings need automatic release | until those rows age out | B18 |
| unsigned Hub multiplayer grant | development client feature | it is not server authorization and L3R-B is separate | signed Hub grant | L3R-B | L3R-B | unchanged |
| `PURGATORY_AUTH_CHANNELS` | local auth when no Director list is configured | the documented fallback | keep | not scheduled | keep | existing auth tests |
| `cfg(test)` lease and recovery hooks | persistence tests | they do not ship | keep | not scheduled | keep | postgres tests |
| `consumed_session_tokens` | one-use channel tickets | a password ticket is still recorded once before gameplay admission | the same `admission_jti` may return the stored result; a different jti cannot take the lease | not removed | keep | `the_same_ticket_does_not_create_a_second_lease` |
| `auto_settle_orphaned_channel_leases` | channel claim and renewal | ADR-0087 settlement is still required | the occupancy sweep that followed it is gone; binding release follows settlement | settlement stays | keep | B4, B8, B10 |

## Admission and transfer (Wave 2)

Hello may adopt the World Session holder before character enter. That adoption does not set `phase = gameplay`. The admission transaction writes the lease, the authority binding, and gameplay phase together. A full channel writes no lease and does not revoke the password session. If runtime install fails, `abandon_uninstalled` settles that exact generation and returns `authenticated` when the binding still matches. It does not revoke the credential or bump the occupancy generation. `Enter` that finds the character already installed on this process does not abandon the lease.

A source stores `pending_transfer_id` only while it still holds that live generation, then calls the Director without a database lock. `move_lease` commits only when that id is still stored, then clears it. A Director rejection, including `lease_lost` and `wrong_holder`, does not thaw by itself. The source then clears that exact id. The clear authorizes a thaw only when it still matches this process's live generation. If the clear matches nothing, source gameplay stops. A database error during that proof retries and does not thaw. Renewing the lease is not proof.

`admit_transfer` stores `admission_jti`. The same id, on a lease this process already made live for that character and generation, returns the same restore and does not take another slot. A different id does not replace that result. A restarted destination can consume a still-valid reservation when its claimed generation is the live row. The process that still names the old generation cannot. The reservation is already in the slot count, so consuming it does not require a free extra slot.

Displayed population stays the runtime player count. Heartbeat `reserved` is the database slot count minus that displayed count. The Director marks `full` when players plus reserved reach capacity. The gameplay directory row did not gain a field. `TransferRequest.transfer_id` is required on the Director JSON of this revision; a channel and Director from different revisions fail that request closed. `PROTOCOL_VERSION` and `LOBBY_API_VERSION` are unchanged.

## Director recovery (Wave 3)

Membership lives in the Director's existing heartbeat registry. It is not a table and not a second service. `GET /v1/presence/{login}` still answers from the lease. `GET /v1/routable/{login}` answers only from a published member that is online on a channel the heartbeat does not show as down. Transferring is socially present and not routable. A live lease with no publish is absent from that route. The channel directory and `POST /v1/transfer` do not read membership and do not grant a slot from it.

A channel publishes one event after runtime install, on leave, and when a transfer starts or returns. The roster is not attached to the 2-second heartbeat. `POST /v1/channels/heartbeat` answers `200` with `{"reconcile": true}` when the Director has just registered that channel or its generation advanced, and `{"reconcile": false}` on a same-generation refresh. `true` means the registry has no membership for that generation, including a Director process that restarted between two successful heartbeats and observed no failed call. The channel then sends one snapshot. A same-generation refresh does not. An empty heartbeat body is treated as `reconcile: true`, so a Director that still answers with no content cannot keep an empty roster. A body that is not this ack is an unreachable Director, not a reason to skip the roster. A channel and Director of different revisions fail closed: `epoch` is required on events and snapshots, and unknown fields are rejected.

Each publication for the current channel generation carries an epoch. The channel starts at 0 for a generation and adds one on each local membership change. A snapshot carries the epoch it was captured at and does not add one. The Director stores the highest epoch it has accepted for that generation and resets it to 0 when the channel is new or the generation advances. An event at the next epoch is applied. The same epoch with the same payload is a duplicate and changes nothing. An older epoch is rejected and does not erase a newer install, restore a player who left, or make a transferring player routable. An epoch that skips ahead is a gap: the event is rejected and the channel reconciles, without starting a Director incident. A snapshot at an equal or newer epoch replaces that channel's members and can remove someone the channel no longer has. A snapshot at an older epoch changes nothing. A snapshot may jump forward, which is how a restarted Director accepts the channel's current roster. An older channel generation cannot publish. An older membership generation cannot replace a newer owner.

Each channel process has one Director incident clock. The first timed-out or unreachable Director call starts it. Another failure does not move the start. One or two accepted heartbeats do not clear it, and they do not move the start. It clears only when this generation has three consecutive accepted heartbeats whose occupancy count succeeded, and an accepted snapshot for that same generation. A heartbeat that reports `reconcile: true` drops the previous snapshot before that count is judged. The count is not restarted: the call succeeded, so it is not a flicker. The incident stays open until the snapshot from that request is accepted. A failed or delayed snapshot does not clear it and does not move the start. A second such request drops the snapshot again. Unknown occupancy still resets the count and cannot clear the incident. A same-generation refresh does not send a snapshot. A heartbeat whose slot count failed still reports the channel as full, and it still may carry a snapshot, but it does not count toward the three and it does not start or move the incident. A known count counts whether the channel is empty or full. The bands default to 10, 30, and 120 seconds (`PURGATORY_DIRECTOR_GRACE_BANDS`). At 120 seconds players stay connected, local simulation continues, and direct lease renewal continues. Channel changes fail closed until the incident clears. Heartbeats and the snapshot continue during the incident. A PostgreSQL error does not start the clock. A lost channel generation or lost character authority skips the grace and fences immediately.

Lease renewal and occupancy renewal stay separate transactions. `CHARACTER_LEASE_RENEWAL` stays 10 seconds. The ignored PostgreSQL test `renewal_cost_is_measured_without_combining_transactions` prints those costs. It does not change the interval.

## Wave 4 (H1)

H1 is a real-process check, not a new service. `scripts/h1.ps1` starts one disposable PostgreSQL cluster, bootstraps one `p12a_` schema through `bootstrap_disposable_schema_for_channel_soak`, and runs `scripts/channel_soak.sh` for `valid`, `spam`, `full`, `orphan`, `director`, a nine-channel `gate`, `ambiguous`, `cooldown`, `slot`, `bands`, and `password`. `-From` resumes at one of those names. It refuses `Purgatory_dev`. `ambiguous`, `cooldown`, `slot`, `bands`, and `password` use a `p12a_` runtime role that is not a superuser and cannot create a table. `password` and `ambiguous` log in through the account service. Development users are not inserted for those two.

`valid` holds for 6–9 seconds, outside the 5-second channel-change cooldown. The run fails when fewer than 10 transfers complete, when any request is refused, or when a completed transfer has no evidence line. `spam` holds for 2–4 seconds and must record at least one cooldown refusal. Those refusals are the point of that scenario. A login failure, a `TransferFailed`, or any other refusal still fails it. The default `gate` scenario is unchanged: one completed transfer, and a cooldown refusal is a failed transfer.

A normal stop creates each process's `PURGATORY_SHUTDOWN_FILE` and waits until that process exits. The server then releases its channel generation. `--kill-channel` force-kills one channel and does not create the file, then waits past the 60-second generation fence before restart. If a shutdown file does not stop a process, the script contains that process and the run fails.

The channel reads the lease row when it records the transfer id and again when the move or the proof finishes. Each read is one line in the channel log: transfer id, lease generation, continuity, holder channel, occupancy generation and phase, this process's channel generation, and the count of unexpired live or settled leases on the holder. `h1_evidence.txt` copies those lines, the Windows process ids, and the rows left at the end. A clean final row is not the proof that two writers never overlapped.

Measured evidence counts only lines appended after warm-up. `scripts/h1_evidence_rules.py` requires one armed row and one moved row for each completed transfer in `valid`, `spam`, `full`, and `director`. An extra moved row cannot stand in for a transfer that has none. The self-test fails that case. Before the soak, each character of the prefix is stored at health 12.5, revision 1. The run fails if that value or the cooldown rows change. An empty cooldown snapshot only proves that no cooldown row appeared or disappeared. Only the `cooldown` scenario passes `--probe-strike`, so each login asks for the basic strike. Other scenarios leave that probe off. Soak characters share a spawn, and a strike there would change the health snapshot.

On schema `p12a_h1_20261217113520`, with the server binaries at `b4f2b122`, `valid` completed 23 of 23 transfers, accepted 133 equips, and recorded 46 measured rows of which 23 were moved. Refusals, login failures, errors, and `TransferFailed` were zero. Health stayed 12.5. The ledger stayed 3 live items. Shutdown was graceful. `spam` completed 5 of 9 transfers, recorded 4 cooldown refusals and 10 measured rows of which 5 were moved, and had no other failure. Its ledger did not change.

On schema `p12a_h1_20261217114220`, `full` used capacity 1 and two bots. It completed 0 transfers and recorded 10 `channel full` refusals. Equips continued on the source. The ledger did not change. On schema `p12a_h1_20261217114633`, `orphan` force-killed channel 1 at 5 seconds while it held two characters, restarted it at 72 seconds, and the restarted process auto-settled those same two character ids. The ledger stayed 12 live items. Reconnects during the kill window were `quic_timeout` or `already connected`; that occupancy refusal is the fence left by a process that did not release, and it is allowed only inside the window. `director` stopped the Director at 15 seconds and brought it back at 27 seconds. Both channels logged `band=notice`. The run completed 6 of 8 transfers and recorded 2 `director unavailable` refusals inside that window. The nine-channel `gate` completed 5 of 5 transfers across ports 5001–5081. Shutdown was graceful in each of these runs.

`scripts/check.ps1 postgres` then passed on a disposable cluster: 77 persistence tests, 50 server command tests, 3 startup tests, and 1 account-login test. That profile includes the last-slot races, the restricted runtime role, and a lost commit reply. It is not a substitute for the real-process scenarios below. The same profile passed again after the harness changes in this section: 77, 50, 3, and 1, on cluster port 55432. The stop helper then reported `state=stop-timeout` with the postmaster already dead. `pg_ctl stop` exits 1 when the PID file is already gone, and the helper treated that exit status as a failed shutdown. It now waits until the recorded `postgres.exe` is gone, the PID file does not name a live `postgres.exe`, and the port is not accepting. A closed port with that process still alive remains a timeout. After that change, `scripts/check.ps1 postgres` passed again: 77, 50, 3, and 1. The helper then reported `state=removed` and exited 0.

On schema `p12a_h1_20261217130810`, above `b1819877`, `ambiguous` dropped one Director `POST /v1/transfer` reply after the upstream response. The source logged one `lost` row for transfer `d13e9bb5b10b2458b461494f1efc915b`: one lease row, zero live rows, continuity `settled`, holder channel equal to the target, pending id cleared, generation 4 to 5. The bot recorded one `TransferFailed`, then one recovery and six later transfers whose six `moved` rows were distinct from that lost id. Before that recovery the bot recorded one `hello_unauthenticated` and seven `auth_409` (`account_already_logged_in`). No second move was recorded for the lost id. Shutdown was graceful and the ledger stayed 3 live items.

On schema `p12a_h1_20261217131352`, the same harness used a `p12a_` runtime role that is not a superuser and cannot create a table. Development users were not inserted for the password run. `cooldown` seeded ability `40001` at a deadline 120 seconds ahead. After five transfers the row was still ability `40001`, the deadline had changed from `1797506183519` to `1797506183657`, and it was still in the future. The bot received `OnCooldown` six times, with no accept and no other ability result. `slot` seated three bots on two capacity-1 channels: the third login was `enter_Occupied`, six transfer attempts were `channel full`, and zero transfers completed. `bands` held the Director down from +15 seconds to +145 seconds. Both channels logged `band=notice`, `band=degraded`, and `band=sustained`. Fourteen lease samples showed the same generation with expiry moving forward by at least five seconds eleven times. The run completed 5 of 22 transfers and recorded 17 `director unavailable` refusals. `password` logged in through the auth service and the Lobby, completed 5 of 5 transfers, and a second account's Lobby directory read `full_channels=1 players=1 still_open=ok` while that session stayed open. Shutdown was graceful in each of these runs. The earlier `valid` through nine-channel runs were not repeated; they still used the cluster superuser.

A channel hello does not accept a password session until the Lobby holds that occupancy. After Welcome the client retires the Lobby session even while gameplay holds occupancy. Logout revokes the password session, so the next hello needs a new login. After warm-up the harness logs in again before the measured password run. While a settled transfer row is unexpired, `lease_blocks` refuses login and Lobby continuation, and ordinary admit returns held. After that row expires, one new login and one admit recover the committed destination. The same transfer id is not settled again.

There is no channel-change cancel message. A source whose `clear_transfer` returns `StillHeld` thaws, publishes the player online, and rejects the change, so the character stays in play. The connection task awaits `change_channel` through the Director call. Closing the client during that wait does not cancel the call. If the call then commits, the source stops and the next login recovers the destination, which is the same recovery as the lost reply above. That disconnect path is the connection loop. This pass did not run a separate soak that closed the client in the middle of the call.

The automated H1 scenarios above are complete. Native visual acceptance was the remaining mandatory blocker. Owner Ariel confirmed on 2026-12-17 that the seven native rows below passed on revision `ff0e00d6`, before admission tickets changed the wire. H1 is accepted for that revision. Headless results alone were not that acceptance.

Launch, from the repository root, on revision `ff0e00d6` or a descendant that has not changed login, Lobby entry, or channel change. The accepted run used `ff0e00d6`. Do not use port 5432 or the database `purgatory_dev`. Do not print the database URL, the runtime role URL, the signing key, or the Director token.

1. Start a disposable cluster with `scripts/isolated_postgres.ps1 -Action start`. Put its URL, unread, into `PURGATORY_DATABASE_URL` and `PURGATORY_TEST_DATABASE_URL`. Set `PURGATORY_DATABASE_SCHEMA` and `PURGATORY_DEPLOYMENT_ID` to the same new `p12a_` name.
2. Bootstrap that schema with `cargo test --offline -p purgatory-server --test postgres_startup bootstrap_disposable_schema_for_channel_soak -- --ignored --exact`. Grant a `p12a_rt_` runtime role with `cargo test --offline -p purgatory-persistence --lib soak_role::grant_soak_runtime_role_on_an_existing_schema -- --ignored --exact`, using `PURGATORY_SOAK_RUNTIME_ROLE` and `PURGATORY_SOAK_RUNTIME_URL_FILE` as `scripts/h1.ps1` does. Point `PURGATORY_DATABASE_URL` at that role file. The role is not a superuser.
3. Generate an auth key with `purgatory-auth --generate-key` into an untracked file. Export `PURGATORY_AUTH_SIGNING_KEY_FILE` and the printed `PURGATORY_AUTH_PUBLIC_KEYS`. Set `PURGATORY_CHANNEL_CAPACITY=1` and `PURGATORY_DIRECTOR_URL=http://127.0.0.1:7790`.
4. From that environment, run `scripts/start_world.sh --channels 2`. It starts the Director on `127.0.0.1:7790`, channel 1 on `127.0.0.1:5001`, channel 2 on `127.0.0.1:5011`, and auth on `127.0.0.1:7780`. In another terminal with the same variables, run `cargo run -p purgatory-lobby`. The Lobby listens on `127.0.0.1:7770`.

Play from the Developer Hub. Ordinary launch keeps one client on `Global\Purgatory.GameClient`, so a second ordinary client is refused. Turn on **Test Mode** and launch two dev clients, each with its own account. Test Mode changes only the local mutex. It does not authorize a second session for the same account. The seated client has `PURGATORY_AUTH_URL=http://127.0.0.1:7780`, `PURGATORY_LOBBY_URL=http://127.0.0.1:7770`, and `PURGATORY_CLIENT_CHANNELS=2`. Escape opens Settings. Change Channel is the channel window. `J` is Basic Strike. Authored Basic Strike lasts 15 ticks, so it can expire during a move. On a dev build, an empty password field submits a development login when the name is a development user. It does not submit that empty string as an account password. An account password that is empty or wrong is rejected by Auth.

| Step | Do | Pass | Fail |
|---|---|---|---|
| Password entry | Register a new account with a password of at least 10 characters and enter a channel. Leave the password empty on a second attempt. | One character appears. The account login is the one that enters. | An empty password enters the world. Two characters appear. |
| Full channel | Seat that account on a channel. Open the Lobby directory from the second account. | That channel is shown full and the Lobby session stays open. | The directory shows the channel open, or the Lobby session drops. Enter World from the Lobby joining a channel is not a pass; that path is not connected. |
| Move | Note health and worn equipment. Press `J`, then Settings → Change Channel, and move to the other channel before Basic Strike's indicator expires. | One character is on the destination, with the same health and worn equipment. The source is not still drawing it. If the strike indicator is still showing, `J` does not start a new strike. | A second character appears, health or worn equipment differs, or `J` starts a strike while the indicator is still showing. An indicator that expired during the move is inconclusive, not a failure. |
| Close during a move | Start Change Channel and close the client before the result is shown. Log in again with the same password. | One character. It is on the destination if the move committed, and on the source if the source still holds the lease. | Two characters, or the character on both channels. |
| Record | Write the revision, what each step showed, and any inconclusive strike. | The four rows above are passes, or a row is explicitly inconclusive only where this table allows it. | A fail row, or a skipped row recorded as a pass. |

Stop the world with Ctrl-C in `start_world.sh`, then `scripts/isolated_postgres.ps1 -Action stop`.

Owner acceptance, 2026-12-17, revision `ff0e00d6`:

| Row | Result |
|---|---|
| Full channel on the Lobby screen | Pass |
| Escape opens Settings | Pass |
| Move, with the same health, worn equipment, and cooldown | Pass |
| Close during a move | Pass |
| Disconnect and reconnect | Pass |
| Return to character selection | Pass |
| Test Mode slots: four clients, close one, launch again | Pass |

Wave 5 was not started with this acceptance. L4 is the server admission ticket and does not replace the client path these rows exercised.

Owner confirmation on 2026-12-18: the remaining manual checks appear correct, and issue #162 is resolved. Code on this branch agrees. `C` opens Attributes (the 13A contract) and does not send a channel id. Settings → Change Channel opens the channel window. That window lists `ChannelDirectory` rows and selects `row.id`. The same `ChangeChannel` message is what a directory row click sends. Current, full, and down rows are not selectable. The picker that invented destination ids was removed in `c7b4e911`. The seven native rows above remain the recorded visual evidence; they were not re-run for this confirmation. No separate visual observation was added.

## Recorded for later waves

These are not implemented here.

L4.1 automatic failover: "settled or expired" is not sufficient. Expiry alone does not authorize gameplay recovery. Require the previous authority to be fenced, settlement to be finished, no unresolved character lease, a valid World Session continuation, and destination capacity. Failover must not depend on a World Session that an earlier recovery step already revoked. Abandoned-session retirement and recoverable continuation have to be designed before L4.1. The Wave 1 release of a matching abandoned binding is the retirement path that later failover must not treat as a live session.
