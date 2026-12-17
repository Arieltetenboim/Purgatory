# Multiplayer engineering standards

Engineering expectations learned from Phase 12 continuity and Phase 13 account occupancy. This document does not replace the ADRs or the persistence contract. It says which rules are mandatory, which figures are measured, and which improvements are still proposals.

Related decisions: [ADR-0073](DECISIONS.md) (PostgreSQL is the only durable writer), [ADR-0075](DECISIONS.md) and [ADR-0087](DECISIONS.md) (lease continuity and fenced crash settlement), [ADR-0076](DECISIONS.md) (save before release), [ADR-0081](DECISIONS.md) through [ADR-0083](DECISIONS.md) (channels, Director, tickets), [ADR-0086](DECISIONS.md) (transfer fencing), [ADR-0089](DECISIONS.md) (Lobby and one account occupancy). Design context: [PHASE_13_2_WORLD_ENTRY.md](PHASE_13_2_WORLD_ENTRY.md). Budgets: [PERFORMANCE_BUDGETS.md](PERFORMANCE_BUDGETS.md).

## Mandatory invariants

**Authoritative ownership.** The server simulates. Clients send intents. PostgreSQL is the durable record of accounts, character leases, items, and settlement. A channel process holds at most the generation it claimed. A second process that still names the old generation cannot renew or release the newer one.

**Credential kind.** `account_occupancy.credential_kind` is `development` or `password_session`. An `accounts` row is a password identity even when its session is missing, expired, or revoked. A development allowlist login has no `accounts` row. Kind is stored. It is not inferred from credential length, hexadecimal text, or a missing session. A password renewal must match that account's own live session. A development logout does not revoke a password session, including one that happens to use the same credential text.

**One account session, one gameplay character.** `account_occupancy` is the authenticated session. `account_sessions` is the password credential. `character_leases` is gameplay authority. These are not interchangeable. A second login is refused while the occupancy row still blocks and while a character lease is unresolved or unexpired. Developer Hub Multiplayer Test Mode may start four local clients. Each client still needs a distinct account. The server rules do not change.

**Generation fencing.** Account generation and character-lease generation only move forward. A release, renewal, or liveness note names the generation and the holder captured when that process became the owner. A stale generation is a no-op. It does not expire the newer row and it does not revoke a newer credential.

**Failure isolation.** A dead channel process must not permanently strand an account whose character lease can be settled. Settlement uses the ADR-0087 claim fence: the previous channel generation has expired, and each character row moves with a generation compare-and-set. Expired occupancy does not settle a live or recovering lease. Expiry of a lease by itself does not release the account. The connection-local release retry is best-effort. Claim and later renewal of that claimed generation are the path that still runs after the process is gone. That path releases an account only when the lease's stored World Session still matches the occupancy row (`authority_credential_id`, `authority_occupancy_generation`, `authority_holder`). A null binding does not match. The gameplay `holder_process_id` is not the occupancy holder.

**Gameplay authority binding.** Admission, destination transfer admission, and reconnect supersede store the locked occupancy's credential, generation, and holder on the character lease in the same transaction. A password credential must still be live for that account. Settlement of an abandoned lease and release of that matching occupancy commit together. A newer login, a Lobby or Auth holder, or a different credential stays in place. An in-progress transfer is settled but unexpired, so this recovery does not select it and does not drop the World Session.

**Ambiguous commits.** A channel transfer stores `pending_transfer_id` before the Director call and does not hold a database lock across that call. `move_lease` updates the lease only while that id is still stored. A Director rejection, including `lease_lost` and `wrong_holder`, does not thaw by itself. The source clears that exact `pending_transfer_id`. The clear thaws only when it still matches this process's live generation. If the clear matches nothing, the move or another writer won and source gameplay stops. A storage error while proving the result is retried and does not thaw. A successful renew is not proof: renew does not change the generation, so a late move could still match an id that was left set. Callers do not invent a second lease to paper over an unknown result.

**Director membership and recovery.** Routable presence is a published member in the Director's heartbeat registry, not the lease row and not a new table. Online on a channel that is not down is routable. Transferring is not. A lease with no publish is not. The directory does not grant a slot from that registry. A heartbeat answer says whether that registry needs a snapshot: a new registration and a generation advance do, and a same-generation refresh does not. An empty answer asks for the snapshot. Publications for one channel generation are ordered by a single epoch on that channel. An older snapshot or event cannot replace a newer one. A gap asks for a snapshot and is not an outage. One channel process has one incident clock. The first unreachable Director call starts it. A later failure or a single accepted heartbeat does not move the start. The incident ends only after three consecutive accepted heartbeats for the current channel generation whose occupancy count succeeded, and one accepted membership snapshot for that generation whose capacity matches the heartbeat. A heartbeat that asks for a new snapshot drops the previous snapshot before the count is judged. The count stays, because that heartbeat succeeded. Recovery waits for the new snapshot. A failed count reports the channel full and does not count toward recovery. The 120-second band keeps players connected. Local simulation and lease renewal continue. Channel changes fail closed while the incident is open. PostgreSQL errors do not use this clock. A lost channel generation fences immediately.

**Cancellation and shutdown.** Network reads that sit in `select` are owned by a reader task (ADR-0085). Logout waits a bounded time for a pending durable command, then saves under the lease before release (ADR-0076). Shutdown drains saves that were already admitted. It does not grant a new generation.

**Simulation thread.** Gameplay rules and `World::tick` do not run on Tokio and do not block on PostgreSQL. Account liveness, lease renewal, and settlement run on the persistence worker or the Lobby worker. The client heartbeat is a Lobby HTTP request on the Lobby worker thread, at most once per 15 seconds, not once per frame.

**Replication and presentation.** Interest, replication, and presentation one-shots are not authority. A client drawing a character does not mean the lease is held. The Hub shows an account or a channel only when it has authoritative membership data.

**Idempotent recovery.** Auto-settlement of an orphan is exactly once per generation fence. Releasing an already-expired matching generation revokes the matching credential again and does not mint a new login. A late frontend request after the recovery deadline does not resurrect the old generation.

## Measured targets

These are the current development numbers. They are not promises about a future production deployment.

| Target | Value | Where it lives |
|---|---|---|
| Frontend disconnect recovery | 45 seconds | `OCCUPANCY_DISCONNECT_RECOVERY` |
| Frontend activity idle | 15 minutes | `OCCUPANCY_IDLE`, Lobby `IDLE_TIMEOUT_MS` |
| Frontend browsing cap | 12 hours from the browsing grant | `OCCUPANCY_ABSOLUTE` |
| Gameplay occupancy | renewed with the character lease, not capped at 12 hours | gameplay phase of `account_occupancy` |
| Character lease | existing expiry and renewal | `CHARACTER_LEASE_EXPIRY`, `CHARACTER_LEASE_RENEWAL` |
| Director incident bands | 10, 30, and 120 seconds | `PURGATORY_DIRECTOR_GRACE_BANDS` |
| Director incident clear | 3 consecutive heartbeats plus one current snapshot | `DIRECTOR_RECOVERY_HEARTBEATS` |
| Occupancy storage failures before gameplay stops | 3 consecutive renewal attempts | `ACCOUNT_STORAGE_RENEW_LIMIT` |
| Lobby liveness writes | one authenticated request per 15 seconds per session | `POST /v1/sessions/{id}/liveness` |
| Local test clients | 4 slots in Hub test mode, 1 otherwise | `accepted_client_launches` |

A single database error does not disconnect a healthy player. Three consecutive occupancy storage failures on lease renewal do. A stale generation, the wrong holder, a revoked credential, or an occupancy that cannot be extended does.

## What this repository has already shown

Phase 12 showed that logout-time fencing is not enough when PostgreSQL is down at staging, and that expiry alone must not clear an unresolved lease (ADR-0075). ADR-0087 showed that a restarted channel can settle expired orphans for its own `holder_channel` with a generation compare-and-set, and that a channel which never returns still needs the operator path.

Phase 13 showed that one login needs one occupancy row across Auth, Lobby, and channels, and that a connection-owned release task stops after about 85 seconds if the character lease is still unresolved. That task dies with the process. The claim path above is the durable continuation.

Database-level adoption of an occupancy row is not evidence that a player moved on a QUIC connection. Channel transfer acceptance has to use the real ticket and the real channel processes. The named check is `scripts/h1.ps1`. It runs `valid`, `spam`, `full`, `orphan`, `director`, a nine-channel `gate`, `ambiguous`, `cooldown`, `slot`, `bands`, and `password`. Those runs record the Windows process ids, one lease read while the transfer id is armed and one when the move finishes, and the final lease. A final row alone does not prove the transfer. Headless success is not native visual acceptance.

## Native visual acceptance

Automated tests do not prove what a player sees. Movement, combat presentation, channel-change loading, and the Lobby screens need a person looking at a native client. That is a separate pass from these lifecycle rules.

## Proposed later work

These are not implemented by this document and are not authorization to start them.

- L4 admission tickets and the client cutover that retires the channel-hosted frontend.
- Operator recovery when a channel never restarts, still the ADR-0087 operator token path.
- A production deployment of the 45-second recovery value. The development default is 45 seconds. Changing it is a configuration decision, not a silent edit in a second copy of the constant.
- Cross-channel social delivery. The Director presence route is the extension point. It is not a second gameplay socket.
