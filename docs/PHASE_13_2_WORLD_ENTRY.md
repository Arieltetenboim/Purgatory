# Phase 13.2 — World entry and channel separation

**Status: design accepted for this pass (ADR-0089). Implementation of L0–L2 and S5 is in progress on `phase13/continue-from-dev`. L3–L7 are not authorized. Root `VERSION` stays `13.1.0`. `PHASE` stays `13`. Gameplay `PROTOCOL_VERSION` stays 39.**

This document is the Phase 13.2 design. ADR-0089 is the decision. Do not treat this file as authorization to start L3 or later.

## Proposed milestone label

When the owner accepts the full migration (L3 roster, L4 admission tickets, L5 client cutover, L6 legacy frontend removal, L7 acceptance), the human-facing label for that milestone is **`13.2.0`**. This pass does not bump `VERSION`. `13.1.0` remains the label until that acceptance.

## Current ownership

Today the pre-gameplay frontend lives on the gameplay channel connection. After Hello the same QUIC session carries login, channel presentation, character roster, character creation, and then authoritative gameplay. The World Director already owns the channel registry, heartbeats, population, transfer compare-and-set, and Director-signed transfer tickets (ADR-0081..0083). Auth owns accounts and session tokens (ADR-0079). PostgreSQL owns durable identity, leases, and settlement (ADR-0073, ADR-0075, ADR-0086, ADR-0087). One account has one live gameplay character.

That channel-hosted frontend is preserved until a later cutover. This pass adds a Lobby beside it. It does not remove the channel frontend and it does not make the client hold two permanent gameplay sockets.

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

Returning to character selection opens a Lobby session again. A transport reconnect reuses a still-valid session credential. It does not ask for the password again while that credential verifies.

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

**Admission ticket** (`typ` = `admission_ticket`, L4, not minted in this pass). Initial entry. The character has no live gameplay holder. Claims bind destination channel, character id, account id (0 for a development login), login, expiry, `jti`, and the target channel generation observed when the ticket was signed. Replay is one use (`jti` stored on the destination, same idea as `consumed_session_tokens`). A generation change on the destination invalidates the ticket. Failure before the destination commits admission leaves no lease. Failure after the destination has committed is the existing lease expiry / ADR-0087 settlement path, not a Lobby rollback. Lost acknowledgements retry the same ticket until expiry. A second concurrent admission for the same character loses the compare-and-set.

**Transfer ticket** (`typ` = `channel_ticket`, already shipped). Moves an existing live lease (ADR-0083, ADR-0086). The source already holds gameplay authority. The Director advances the generation and the destination admits that generation. This is not an admission ticket and must not be minted by the Lobby.

The Lobby never takes a character lease in order to transfer it.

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

## Topologies

**Single Server.** One channel process. The same Lobby API returns a directory of that one channel when a Director is present. Hub Single Server mode keeps today's channel-hosted frontend until L5. It does not grow a second gameplay connection.

**Multi-Channel.** Hub supervises Director, Lobby, each channel, and Auth as separate processes. Lobby logs are `lobby.log`. Lobby may stay up while every channel is full or restarting.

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

`LOBBY_API_VERSION = 1` is an HTTP/JSON contract on the Lobby process. It is not `PROTOCOL_VERSION`. Gameplay Hello, Welcome, replication, and transfer messages stay at protocol 39 until a gameplay change requires otherwise. Clients speak to the Lobby only on the pre-gameplay path. They do not receive the Director service token. The Lobby reads `GET /v1/channels`, which is already public on the Director (ADR-0082).

L2 routes on that contract: `POST /v1/sessions` (development login or an existing session token), `GET /v1/sessions/{id}/directory`, `POST /v1/sessions/{id}/intent`, `POST /v1/sessions/{id}/reconnect`, and `DELETE /v1/sessions/{id}`. A directory row copies the channel `address` and `server_name`. Intent stores a channel id and does not reserve a slot or mint a ticket. A mismatched generation returns `stale_session` and leaves the current session unchanged. Verifying an account token does not consume its `jti`; channel admission still owns that.

## Migration order

| Step | Scope | This pass |
|---|---|---|
| L0 | This design and ADR-0089 | Yes |
| L1 | `purgatory-lobby` process, health, Hub supervision | Yes |
| L2 | Frontend session and directory, no lease and no roster | Yes |
| S5 | Shared official character presentation | Yes |
| L3 | Character roster and creation move to the Lobby | No |
| L4 | Admission tickets | No |
| L5 | Client cutover to Lobby-then-channel | No |
| L6 | Remove the channel-hosted frontend | No |
| L7 | Final acceptance | No |

## Horizontal scale

More channel processes, each with its own simulation, remain the scale unit (ADR-0081). The Lobby can run as one frontend process while channels scale out. A later Lobby replica must share no gameplay lease. The Director remains the registry; if its heartbeat fan-in outgrows one process, that is a later extraction, not a gateway in front of replication.

## Failure and cancellation

- Stale Lobby generation: reject the response and do not write the newer session.
- Client cancel or timeout: the session stays until explicit disconnect, reconnect, or expiry of the idle bound.
- Director down: directory status `unavailable`. Sessions stay. Gameplay already in a channel is unchanged (ADR-0082).
- Lobby down: channel gameplay continues. New browsing waits until the Lobby is back. The legacy channel frontend still admits until L6.
- Channel restart: Lobby sessions remain. Players on that channel follow existing lease and ADR-0087 rules.
