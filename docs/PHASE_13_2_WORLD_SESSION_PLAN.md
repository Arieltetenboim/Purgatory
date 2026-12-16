# Phase 13.2 — World Session and channel reliability

**Design and verification plan · 2026-12-16**

Reviewed [`phase13/continue-from-dev` at 8d1379e5](https://github.com/Arieltetenboim/Purgatory/tree/8d1379e5ecc0c42478df207b2965860295b5fe36). Phase 13, version 13.1.1, gameplay protocol 39, Lobby API 2. L3 has code and remains open for acceptance. Wave 1 is the first implementation scope. Later waves require review. This document records no test passes, database upgrades or release approvals.

Start with [world entry](PHASE_13_2_WORLD_ENTRY.md) for the current client paths, [engineering standards](MULTIPLAYER_ENGINEERING_STANDARDS.md) for invariants and [decisions](DECISIONS.md) for the historical contracts. Amend ADR-0089 alongside the relevant ownership changes and ADR-0082/0083/0086 alongside transfer and outage changes. Preserve ADR-0075 and ADR-0087 settlement rules.

## Who owns what

| Owner | Responsibility | Boundary |
|---|---|---|
| Auth | Verify password, issue and revoke credentials, grant exclusive login after successful authentication | A new login cannot evict a live one |
| Lobby | Authenticate the frontend session, list channels, accept preference, read roster and create characters through the restricted worker | Browsing and probes use zero gameplay slots |
| World Director | Coordinate channel health, transfer and admission decisions, sign tickets and rebuild routing information | Local gameplay and its periodic renewals run independently |
| Channel | Simulate maps, admit and install characters, enforce capacity, renew authority and settle departures | Only the current writer can publish gameplay |
| PostgreSQL | Persist identity, session ownership, leases, generations, inventory and settlement | No database access on the simulation thread |

A World Session starts at successful authentication, before channel or character selection. Its logical identity is the login, credential kind and credential ID. The holder may change. Keep the occupancy generation, character lease generation, channel incarnation, connection ID, transfer attempt ID and ticket ID distinct. Never infer one from another. A World Session survives a normal transfer. During gameplay the client uses one channel connection. No second permanent socket or additional service is planned.

## Player lifecycle

```mermaid
stateDiagram-v2
    [*] --> SignedOut
    SignedOut --> Browsing: Authenticated and exclusive
    Browsing --> Entering: Enter World
    Entering --> Browsing: Refused before commit
    Entering --> Playing: Admission committed and installed
    Entering --> Resolving: Result uncertain
    Playing --> Transferring: Freeze and save
    Transferring --> Playing: Source cancellation proven
    Transferring --> Playing: Destination admitted and installed
    Transferring --> Resolving: Arrival uncertain
    Playing --> Resolving: Channel lost
    Resolving --> Playing: Confirm existing admission
    Resolving --> Browsing: Safely settled and session valid
    Resolving --> SignedOut: Safely retired
    Playing --> Browsing: Settle and keep account
    Playing --> SignedOut: Settle and log out
    Browsing --> SignedOut: Logout or valid expiry
```

- **Full channel.** Keep the roster and authenticated session, explain the refusal and return to Channel Select. Never substitute channel 1.
- **Character selection.** Settle the character and release gameplay membership. Keep the previous channel as preference only. A valid session needs no new password.
- **Client crash.** Permit a new login as soon as the previous authority is gone and safe settlement and release finish. The 45-second frontend silence deadline covers ambiguous loss. It is independent of the 15-minute activity idle and 12-hour browsing cap. Directory refresh is not activity. Active gameplay can continue beyond 12 hours while authority and credentials remain valid.
- **Channel crash.** Show loss of connection. L4.1 targets automatic admission to an eligible channel at the authored Safe Point. First fence the old writer, complete authorized settlement, prove authenticated continuation and secure capacity. Expiry alone never suffices. Fall back to Channel Select when the session remains valid, or sign in again if continuation cannot be proven. If the channel never returns, preserve the authorized recovery path until a safe alternative is proven.

## Wave 1 — identity and recovery

### A. Credential classification

At the baseline, [occupancy checks](../crates/persistence/src/occupancy.rs) infer password credentials from 32 hexadecimal characters. DEV generators can emit the same shape. Reproduce with the actual generators. Use explicit kind on acquisition, continuation, renewal, release, revocation and recovery.

| Registration at migration | Kind | Required behavior |
|---|---|---|
| Matching `accounts` row | `password_session` | Require a live session owned by this account. Missing, expired, mismatched or revoked credentials cannot renew |
| Registered `dev_users` entry without an account | `development` | Enforce DEV eligibility. Never revoke a password session based on matching text |
| Inconsistent or unclassifiable identity | None | Abort ambiguous backfill and refuse conflicting continuation |

Preserve published migrations. Proposed sequence after 0010 is 0011 for kind, 0012 for binding, then a separate migration for Wave 2 fields. Verify numbering at implementation. Rehearse upgrade and failure rollback on a disposable cluster, with separate migration and restricted runtime roles. Verify equipped items, ownership, existing live and settled leases and grants. No owner database migration follows from this plan.

### B. Bind the login to the writer

Write the exact occupancy credential, generation and holder from the locked session onto the live character lease in the admission transaction. Check login, kind and authority before binding. Keep the gameplay process ID separate. Cover ordinary admission, transfer, reconnect and supersede wherever they establish or replace a writer. **Wave 1 must populate the binding before removing the old sweep.** Wave 2 changes the broader timing of adoption.

| Departure | Durable outcome |
|---|---|
| Clean logout | Settle first and retire only the matching occupancy |
| Character select | Settle and retain authenticated continuation |
| Normal transfer | Preserve World Session identity and rebind the destination when admitted |
| Abandoned writer | Authorized recovery validates the captured binding and retires only the matching abandoned session in the settlement transaction |
| Missing historical binding or newer holder | Never release by login, channel or process-name pattern. Retain normal expiry or explicit authorized recovery |

An expired live or recovering lease still blocks normal login. A crash before commit rolls back settlement and retirement together. Repeated recovery cannot revoke a newer credential. Define the recoverable continuation path before enabling L4.1 so cleanup cannot revoke the session it needs.

**Evidence.** Reproduce DEV roster, creation and three gameplay renewals. Test identical credential text across kinds, wrong-account credentials, revoked and missing sessions. Race login against renewal, change the holder during cleanup, use unequal generations, interrupt storage before commit, repeat recovery and prove that an old settled CH1 row cannot release a newer CH1, CH2, Auth or Lobby session. Assert final durable state and show the recovery query avoids unrelated settled accounts.

## Wave 2 — admission and transfer

The following is the target. At the baseline [Hello](../apps/server/src/network/auth.rs) adopts occupancy before character admission. [Transfer processing](../apps/server/src/network/channel.rs) can thaw after a refusal without proving authority. [The registry](../apps/world_director/src/registry.rs) mixes pending grants into population and clears them on heartbeat.

1. Validate the session, ownership, current channel generation and destination capacity. Under a consistent lock order commit the character lease, account continuation and binding together. Never wait on the network with a database transaction open.
2. Install runtime state before publishing membership. On failed installation, compensate only the exact uninstalled generation, restore authenticated control to a valid holder and preserve its credential. A later connection may already have installed the character.
3. For a transfer, freeze and save the source under proven authority. Arm one transfer ID before contacting the Director. Secure the destination slot in the same serialized operation as the lease move. A committed move fences the source.
4. On a refusal or uncertain response, atomically cancel that exact pending ID and verify the still-live source authority before resuming. If the move won, the source stays stopped. If storage is unavailable, remain fenced. A renewal alone cannot exclude a delayed move.
5. Consume the reservation once. A retry after lost `Welcome` may retrieve a verified result for the same authenticated attempt. Reconcile the early password-token replay check with the durable admission result. A ticket ID alone cannot replace a client, spawn another entity or renew authority. Expired or unrelated requests fail closed.

**Capacity.** Serialize direct entry and transfers on the same channel capacity decision. Count each unexpired live hold or arrival reservation once. Converting an existing hold into an admission requires no additional free slot. Display runtime members and capacity. A channel at 1/2 with one reservation is Full. Report unknown counts explicitly. Verify lock order across existing authentication, character ownership, lease, occupancy and channel operations before adoption.

**Compatibility.** Existing transfer tickets carry the target ID and lease generation. Verify the current channel incarnation inside admission. A replacement process may consume an outstanding hold only if the same session, character, reservation and capacity are proven and the old process is fenced. Test both incarnations. A future L4 admission ticket binds its target generation explicitly. Coordinate the Director and channel rollout of the internal transfer ID. Verify mixed-version refusal before promising client wire compatibility.

## Wave 3 — presence, cost and service loss

Publish installed membership, departure and transfer events. Rebuild a bounded snapshot on Director restart or channel generation change. Reject delayed reports by channel and membership generation. Lobby users are absent. Transferring characters remain socially online but cannot receive messages at an unready destination. An aggregate heartbeat or lease alone cannot prove routability. Presence never grants gameplay or item authority.

Measure renewal transactions, SQL statements, queue delay, lock contention, orphan cleanup, presence reconciliation and Lobby liveness on isolated data. Compare alternatives against the same workload and failure semantics. The baseline renews leases every 10 seconds with a 60-second expiry. Two transactions per active character per interval would average 40, 200, 1,000 and 2,000 transactions per second at 200, 1,000, 5,000 and 10,000 characters respectively. These are projections excluding other traffic. They establish no player limit.

| Director incident elapsed | Proposed configurable behavior |
|---|---|
| 0–10 s | Retry silently. Block operations requiring unavailable coordination immediately |
| 10–30 s | Mark the affected service degraded |
| 30–120 s | Warn affected players and continue verified local gameplay |
| 120 s and above | Begin one controlled settlement and disconnection sequence |

Use a monotonic clock per affected channel. Loss of character or channel authority fences gameplay immediately. Distinguish PostgreSQL failure and a single broken link from a world-wide outage. Clear the incident after registration, current generation, membership and capacity reconcile and communication stabilizes. Three consecutive successful heartbeats are a proposed starting point. A single success must not restart the grace period.

## Acceptance gates

| Gate | Required evidence | Boundary |
|---|---|---|
| Wave 4 · H1 | Isolated PostgreSQL with restricted runtime role, real Director, two channel processes, real QUIC clients and production tickets | Mandatory before L4 |
| Wave 5 · I1 / I2 | Remove proven replacements, then independently retrace callers, configuration, tests and shipping paths | Record every remaining consumer and removal condition |
| Wave 6 · L3R-B | Native Hub and client evidence on the tested revision | Separate from H1 |
| Wave 7 · L4 / L4.1 / H2 | Initial admission and safe automatic failover, interrupted arrival and full alternate destination | Separate approval. H2 extends H1 |
| L5 / L6 / L7 | Make Lobby entry the normal path, prove it natively, retire legacy entry, then review integrated acceptance | No release or merge implied |

**H1.** Verify DEV and password users, three renewals, duplicate refusal, ten bidirectional transfers, cooldowns, HP, equipment, inventory, Safe Point, lost replies and cancellation. Race two transfers, two logins and a mixed pair for the last slot. Include opposite transfers, reservation expiry and restart during arrival. Run capacity one with extra Lobby browsers, nine-channel startup, process kill and orphan recovery, Director outage and recovery, storage interruption, clean shutdown and immediate safe relogin. Record revision, process IDs, redacted attempt references, generations, membership, holds and final durable state. Database-only adoption loops cannot establish network acceptance.

**L3R-B.** Check one ordinary machine-wide client and the explicit four-slot development exception with distinct accounts. Verify Hub-controlled launch, ordinary launch alongside test slots, crash, adoption, per-client logs and shipping isolation. At 1280×720 and 1920×1080 capture both rosters, equal body scale, equipment clipping, creation on disposable data, five navigation cycles, Back, X and Alt+F4. Use the playable route for two-player visibility, isolation, combat, loot, reconnect, portal and channel fades. Keep old screenshots labeled historical.

Use [focused profiles](../scripts/quality-gates.json) for the affected packages. Report wrapper failures separately from direct runs. Record blocked, skipped and passed cases separately. Use no owner database for destructive or failure tests.

## Retirement register

All dispositions below are pending verification at the reviewed baseline. Remove a superseded path in the first change that proves its replacement. Preserve published migrations. Review earlier experiments in these same paths, including flags, launch scripts, workers, timers, diagnostics, dependencies and obsolete tests. Record findings here before declaring the replacement complete.

| Existing owner and consumer | Disposition and replacement | Exit evidence |
|---|---|---|
| Persistence credential shape checks during renew, continue and revoke | Wave 1 · replace with explicit kind | Cross-kind collision and revoked password tests |
| `release_abandoned_channel_accounts` during claim and renew | Wave 1 · retire broad sweep after binding works | Old settled row cannot retire a new owner. Recovery survives rollback |
| `auto_settle_orphaned_channel_leases` in channel recovery | Keep ADR-0087 fencing and extend matching settlement | Expired and recovering cases, no stale release |
| `adopt_account` during channel Hello | Wave 2 · move gameplay adoption to admission | Failed entry preserves the authenticated session |
| `Registry.granted` in directory and admission | Wave 2 · replace with authoritative holds | Last-slot tests, stable counts across heartbeats |
| Source thaw on rejected transfer | Wave 2 · cancel and verify exact attempt | Late move cannot commit after cancellation |
| `consumed_session_tokens` in Auth | Keep replay protection and coordinate result lookup | Lost Welcome for password and DEV clients |
| `live_holder` used for social routing | Wave 3 · use installed membership events | Restart snapshot and delayed event tests |
| Unsigned development launch grant | L3R-B · replace with verifiable Hub authorization | Four distinct slots and shipping checks |
| `PURGATORY_AUTH_CHANNELS` static discovery | I1 · trace remaining deployments before removal | Retain only documented consumers, no fabricated picker destinations |
| Channel frontend and legacy DEV Hello | Temporary through L5 for playable entry and Single Server | L6 after native Lobby entry parity and fallback search |
| Historical migrations and test-only fixtures | Keep migration history. Check fixture reachability in I2 | Upgrade rehearsal and shipping build checks |

**I2 exit.** Record the final disposition, revision and evidence for each row. Review remaining deferrals with the owner. Once I2 passes, add the replacement rule to the repository and Cursor instructions. Each replacement identifies the old owner, new owner, active consumers, proof and removal milestone. No dormant production fallback, commented implementation or warning suppression may stand in for retirement.
