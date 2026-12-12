# PURGATORY: MMORPG overhaul plan (one world, many zones)

> **Status on this branch (2026-12-12, `feat/mmo-overhaul`).** Phases 0–3 are implemented, with their review fixes, as recorded in [`MMO_OVERHAUL_PROGRESS.md`](MMO_OVERHAUL_PROGRESS.md) (local commits; not pushed or merged). Phases 4–9 and the parallel content track have not been started; the owner stopped the overhaul after Phase 3. Phase 3's one-hour soak was not run (a 12-minute soak and a chaos kill were).
>
> **Owner decision (2026-12-11): MapleStory-style channels.** A channel is a full parallel copy of the world (every open map) with its own player cap, shown with its load in a channel list. One channel server process hosts every open map of its channel, so portals are in-process map changes. The cross-process lease move and ticket are used for a player-initiated channel change (with a cooldown) and for login placement, not for ordinary portals. Chat, party, friends, guild, economy and characters are shared across channels; private dungeon instances stay inside a channel process (or a dedicated instance process later). This supersedes the zone-per-process portal model of §4.2 and §4.3 below; the §4.3 lease and ticket mechanics apply to channel changes instead. See ADR-0081, ADR-0082 and ADR-0083 in [`DECISIONS.md`](DECISIONS.md).
>
> The text below is the plan as written on 2026-12-11, unchanged. The review it builds on is [`PURGATORY_REVIEW_2026-12-11.md`](PURGATORY_REVIEW_2026-12-11.md).

**Baseline:** `DEV` @ `9d97763` (VERSION 12.1.15, protocol v35). This plan builds on the 2026-12-11 multi-aspect review (`PURGATORY_REVIEW_2026-12-11.md`).
**Status:** proposal. Every architectural choice below should become an ADR in `docs/DECISIONS.md` before it is built, as the project requires.
**Not verified:** capacity targets and estimates are planning assumptions. No load test has been run against this design.

---

## 1. Goal

One persistent world, split into many **zones** that run on many server processes. To the player it is one world: shared chat, party, friends, economy and character, and moving between zones through portals.

### Target numbers (first public scale; revisit after Phase 9)

| Metric | Target |
|---|---|
| Concurrent players per world | 5,000 |
| Players per zone instance | 300 (hard cap 500) |
| Zone transfer (portal to playable) | ≤ 2 s p95, no item or state loss |
| Tick | 30 Hz, p99 ≤ 25 ms per zone process under target load |
| Durable commits | ≥ 2,000 per second per world |
| Zone process crash | Players in that zone reconnect with at most 1 s of non-durable progress lost; durable items are never lost |

### Non-goals (this plan)
- Seamless open world with no transfer moment. The game is a side-scroller with portals between maps, so a short transfer at portals is acceptable and much simpler.
- Cross-world (multi-shard) play.
- Changing the engine, simulation model or client renderer beyond what scaling needs.

---

## 2. What already exists and is reused

- **Server-authoritative simulation in its own crate** (`crates/simulation`, with no network or GPU dependencies). It can run any subset of maps in any process.
- **Map addresses and "channels"** already exist in the world model (`address`, channel hop, `DevSetChannel`). That is the seed of zone instances.
- **The character lease in PostgreSQL** (`admit`, renew, `release_lease`, 60 s expiry, `Held`/`Occupied`). That is the seed of a cross-process ownership handoff.
- **Atomic durable commands** for items, facts and grants (Phase 12A–C), and `ItemInstanceId`.
- **QUIC transport, a versioned protocol, golden tests, the bot client and the capacity harness** (`scripts/*.ps1`, `tools/bot_client`).

## 3. What blocks scale today (from the review)

| # | Blocker | Fixed in phase |
|---|---|---|
| B1 | Control-stream framing is not cancel-safe (`handshake.rs:812`, client `runtime.rs:1379/1509`) | 0 |
| B2 | One process owns the whole world, through a single-threaded `GameplayOwner` | 3 |
| B3 | O(P²) replication per map: maps are smaller than the 57×35 wu AOI box | 1 |
| B4 | Per-pair `env::var` read, records encoded 2–3 times, no cap on records per frame | 0–1 |
| B5 | One persistence thread, no prepared statements, global `durable_meta FOR UPDATE` row lock | 4 |
| B6 | No authentication; the dev allowlist lets a known username take over a character | 2 |
| B7 | Dev cert and skip-verify in every build; DEV_ADMIN has no authentication | 2 |
| B8 | `Dev*` commands from any player | 0 |
| B9 | No cross-player systems (chat, party, trade); no XP or currency | 5–7 |
| B10 | Measurements are localhost only and the harness skews them; no client budgets | 1, 9 |
| B11 | CI does not run on `DEV`; Linux-only CI | 0 |

---

## 4. Target architecture

```
                         ┌──────────────────────┐
  Client ──HTTPS──────▶  │  Auth / Login Service │──▶ accounts DB
     │   (credentials,   └──────────┬───────────┘
     │    receives a                │ signed session token
     │    session token)            ▼
     │                    ┌──────────────────────┐   registry, health,
     │──QUIC(token)────▶  │  World Director      │◀─ load, zone placement
     │  "where is my      │  (1 active + standby)│
     │   character?"      └──────────┬───────────┘
     │                               │ zone ticket (signed: account, char, zone, instance, exp)
     ▼                               ▼
  ┌────────────┐  ┌────────────┐  ┌────────────┐
  │ Zone proc A│  │ Zone proc B│  │ Zone proc C│   each hosts 1..n zone instances
  │ map1#1,#2  │  │ map2#1     │  │ dungeon#17 │   (today's server, scoped to its zones)
  └─────┬──────┘  └─────┬──────┘  └─────┬──────┘
        │  async-nats (or similar) message bus: presence, chat, party, transfer, GM
        ├────────────────┼────────────────┤
  ┌─────▼────────────────▼────────────────▼──────┐
  │ Social services: Chat · Party · Friends ·      │
  │ Guild · Mail · Trade/Market                    │
  └─────────────────────┬─────────────────────────┘
                        ▼
              PostgreSQL (world DB) + read replica, PITR backups
```

### 4.1 Components

| Component | Responsibility | Built from |
|---|---|---|
| **Auth service** | Accounts, password hashing (argon2id), rate limiting, session tokens (short-lived, signed with Ed25519). Later: 2FA and an email flow. | New crate `apps/auth` (HTTP, axum) |
| **World Director** | Zone registry (which process hosts which zone instance), health and load, chooses an instance (channel) for each arrival, issues zone tickets, coordinates transfers, owns presence (who is online where). | New `apps/world_director`; reuses `crates/protocol` and `persistence` |
| **Zone server** | Today's `apps/server`, scoped to a set of zone instances given by the Director. Runs the simulation, replication and combat, and holds the character lease while the player is there. | `apps/server`, refactored |
| **Message bus** | Fire-and-forget and request/reply between processes. No gameplay state lives on the bus. | async-nats (decide in an ADR; Redis Streams or plain gRPC are the alternatives) |
| **Social services** | Chat channels (world, zone, party, whisper, guild), party, friends, guild, mail, trade or market. | New `apps/social`, one process to start with |
| **World DB** | Characters, items, facts and grants, accounts (separate schema), guilds, mail, market. | `crates/persistence`, extended |
| **Ops** | Container images, deployment, metrics (Prometheus/OTel), logs, alerts, backups, GM console. | New `deploy/`, existing metrics export |

### 4.2 Zone model

- **Zone** = an authored map plus its placements (today: `map.map1`, `map.map2`, `map.map3`).
- **Zone instance** = one running copy of a zone with its own player cap. Kinds:
  - **Open** (shared, overflow creates `#2`, `#3`; players can switch, like today's channels).
  - **Private** (party dungeon, created on demand, destroyed when empty).
- **Zone process** hosts several instances, each with its own `World` address space. It is still one `GameplayOwner` per process, because the simulation is single-threaded. Scale by adding processes rather than threads inside one owner. An optional later step is one owner per instance on separate threads.
- Entity IDs stay **local to an instance**. Durable IDs (`CharacterId`, `ItemInstanceId`, `AccountId`) are **global**.

### 4.3 Zone transfer (the core new protocol)

The character lease becomes the transfer token. At any moment exactly one process may hold a character's lease.

```
Player steps into a portal on zone A
1. Zone A freezes the character (no inputs), finishes in-flight durable commands, and runs save_leased (a full snapshot).
2. Zone A → Director: TransferRequest{char, from A, to zone B, portal}
3. Director picks the target instance and asks zone B to reserve a slot (fails if full → pick or create another instance).
4. Director changes the lease holder A → B in one DB transaction (compare-and-set on lease_epoch).
5. Director → Zone A: TransferApproved{ticket for B}. Zone A sends the client TransferTo{addr, ticket} and removes the character.
6. Client opens QUIC to B with the ticket. B checks the signature, expiry, char and epoch, loads the snapshot, and spawns the character at the arrival point.
7. Timeouts: if the client does not reach B within 10 s, B releases the slot. The character stays saved at the B arrival point and is admitted wherever it next logs in.
```

- **Rules:** durable state is saved before the lease moves, and the lease moves before the old process drops the character, so a crash at any step loses at most the frozen snapshot that was already saved. The bug the review found (F4/F5: the lease is held after logout with a pending command, and live state is dropped before the save) must be fixed first, because transfer reuses that path.
- **Client UX:** a loading or fade screen, with the camera and HUD kept between zones.

### 4.4 Global IDs and the durable lock

- Replace the single `durable_meta` row lock (B5) with **ID block leasing**. Each zone process reserves blocks of, say, 10,000 `ItemInstanceId`s from a sequence or `id_blocks` table, then allocates locally. Commands that don't create IDs take no global lock.
- Remove the wall-clock and pid mint epoch from the simulation (review F8). The block owner supplies it.

### 4.5 Cross-zone gameplay rules

| Feature | Owner | Notes |
|---|---|---|
| Chat | Social | Zone chat travels through the zone process, so it stays local. World, party, guild and whisper go over the bus. Add profanity and rate limits. |
| Party | Social | Members can be in different zones. When all members are in the same instance, their HP shows locally. A private dungeon instance is created for the party. |
| Trade (player to player) | Zone, when both are in one instance | One DB transaction moves both item sets. Trade is refused across zones. |
| Mail and market | Social plus DB | An escrow table. Items leave the inventory inside the same transaction that creates the listing or mail. |
| Presence and friends | Director | Online/offline and the zone name. |
| Global events | Director, which broadcasts over the bus | For example a world boss announcement. |

---

## 5. Phased roadmap

Each phase ends with a **gate** that uses the project's existing style: automated tests plus recorded manual evidence. The durations are rough guesses for one developer working with AI agents.

### Phase 0: stabilise the foundation (1–2 weeks)
The fixes the review found, which every later phase depends on.
- Make framing cancel-safe on server and client: one reader task per stream feeding an mpsc channel. Add a test that drips a partial frame while other `select!` branches fire. (B1)
- Server-side gate on `Dev*` commands (cargo feature `dev-commands` plus a per-account `gm` role later). DEV_ADMIN behind a feature flag and a per-launch token, with a capped line length. (B8)
- Durable edge cases: release the lease on deferred detach (F4), save before unlink on supersede (F5), ground expiry starvation (F3), loot id leak (F6), prune the spawn caps.
- Replication: read the env value once at startup, cap records per frame at 256, use `break` rather than `continue` for Enter records that don't fit, compute record sizes arithmetically, and encode once. (B4)
- CI: run on `DEV` and `master`; add macOS and Windows jobs and `--locked`. Add the npc_lab, analyzer and JS tests plus a `--no-default-features` client build to the gate. Fix the macOS `smooth_capture` test cfg. (B11)
- Docs: the protocol version in one place, ARCHITECTURE "current state", branch facts.
- **Gate:** all checks green on 3 OSes; a new desync test; a durable edge-case test for each of F3–F6.

### Phase 1: make one zone scale (2–4 weeks)
- **AOI that actually culls:** larger maps, or per-observer *known-set caps* with priority (party, nearby, hostile first). Clamp the influence box to the map bounds. Classify relationships per subject rather than per pair. (B3)
- Stop allocating per moving entity in influence queries (scratch reuse, FxHash). Keep a per-address platform list, replacing the per-tick slot scan and the silent cap of 64. (perf M1, M2, M3)
- Input path: per-connection mailboxes so input backpressure stops blocking outbound replication. (M6)
- Measurement: move artifact writing off the tick thread, use an HDR histogram for real p99, run bots on **separate machines over a real network**, and set the first client frame-time budget. (B10)
- **Gate:** 300 bots on one zone instance from two remote machines, tick p99 ≤ 25 ms, no observer starved (`publish_attempt − encoded == 0`).

### Phase 2: accounts, authentication, transport security (2–3 weeks)
- `apps/auth`: register and login, argon2id, account lockout and IP rate limits, Ed25519-signed session tokens (5–15 min) with refresh.
- Replace `Hello.dev_login` with `Hello.session_token`. The protocol goes to v36, with a new golden test. Keep the dev allowlist behind a dev-only feature for local work.
- A real TLS certificate for the zone and director endpoints, with the client verifying it (webpki roots or a pinned key). DevOnly skip-verify is compiled out of release builds, and CI checks that. (B7)
- Admission: QUIC Retry, a handshake timeout that covers `incoming.await`, an idle deadline before entering the game, and `dev.probe` restricted to dev builds.
- Account to character binding in the DB, plus a character select screen that reads from the account.
- **Gate:** an auth fuzz and abuse test suite; a release build without dev certs; a penetration checklist (credential stuffing, token replay, session supersede).

### Phase 3: split the process — World Director and multi-zone (4–6 weeks)
This is the core of the overhaul.
1. **Zone scoping in `apps/server`:** start-up config or a Director assignment lists the zone instances to host. Portals to non-local zones go through transfer instead of a local teleport.
2. **`apps/world_director`:** zone registry (heartbeats, load), instance allocation (open with overflow, private on demand), ticket issuing, presence.
3. **Transfer protocol** (§4.3): new messages `TransferTo`, `TransferTicket`, `ZoneHello`, lease `epoch` compare-and-set, and timeouts.
4. **Client:** handle `TransferTo`, reconnect, a loading screen, and keep the UI state.
5. **Failure handling:**
   - A zone process crash leaves its leases to expire. The Director then reassigns the zone, and affected players reconnect to the last saved position.
   - A Director restart rebuilds from zone heartbeats plus the DB.
6. **Dev Hub:** start N zone processes plus the Director plus Auth locally, with one command and a POSIX script.
- **Gate:**
  - Bots continuously cross portals between 3 zone processes for an hour, with 0 item duplication or loss (compare `ItemInstanceId` counts before and after).
  - A chaos test kills a zone process mid-transfer.
  - Transfer p95 ≤ 2 s.

### Phase 4: persistence at world scale (2–3 weeks, can overlap Phase 3)
- ID block leasing instead of the global row lock (§4.4).
- A pool of persistence workers with prepared statements, and a dedicated lane for lease renewal so saves can't starve it.
- Write-behind for non-durable state (position, HP) at a fixed cadence, while item, currency and quest changes stay synchronous durable commands.
- Schema: `accounts`, `characters(account_id, zone, lease_holder, lease_epoch)`, `id_blocks`, indexes reviewed with `EXPLAIN`.
- Backups: PITR, a rehearsed restore (an open Phase 12 exit item), and a migration tool with versioned migrations.
- **Gate:** at least 2,000 durable commits per second sustained against Release Postgres; a restore drill recorded.

### Phase 5: social layer (3–4 weeks)
- `apps/social` plus the bus: chat channels, whisper, party (invite, leave, kick, leader), friends, presence, guild (basic).
- Client UI: chat window, party frames, friends list, built on the design tokens (see Phase 8 UI).
- Moderation: mute, report, rate limits, a word filter.
- **Gate:** a 2,000-bot chat load test; party members in different zones see each other's status; a party enters a private dungeon instance together.

### Phase 6: instances and channels (2 weeks)
- Private dungeon instances: party-owned, created on demand, destroyed when empty, with instance lockouts.
- Overflow open instances with a channel switcher UI (generalise today's `DevSetChannel` into an authorised player action).
- The Director load-balances instances across zone processes.
- **Gate:** 20 simultaneous private instances on one process within the tick budget.

### Phase 7: progression and economy (4–6 weeks, together with content)
- XP, levels, stats, currency. These are owned by the simulation, with server-authoritative rewards.
- Quest V1 (the existing `QUEST_DOMAIN_READINESS.md` proposal) on top of facts and actions.
- NPC shops, player trade within the same instance, mail with attachments, and later an auction or market with escrow.
- Economy telemetry: currency sources and sinks, item creation and destruction per day; anti-duplication audits.
- **Gate:** a duplication audit job (sum of item instances is consistent with the ledger) passes after a 24 h bot soak that includes trades and transfers.

### Phase 8: operations, GM tools, anti-cheat, client polish (3–4 weeks)
- Deployment:
  - container images for auth, director, zone, social and migrations;
  - one `docker compose` for local "full world";
  - a production deploy on VMs or Kubernetes (decide in an ADR);
  - UDP/QUIC port planning.
- Observability: Prometheus or OTel metrics per zone (tick, players, bytes, DB latency), centralised logs, alerts, a status page.
- **GM console:** replace `Dev*` and DEV_ADMIN with authenticated, audited GM commands (spawn, teleport, mute, ban, item restore).
- Anti-cheat on the server:
  - movement validation, which already exists in FOOTNOTE (extend it);
  - action rate checks;
  - anomaly logs for gold, item and XP spikes.
- Client:
  - release build without diagnostics, an installer or package for Windows and macOS, auto-update, and a crash reporter;
  - from the design review: a design-token module, focus and controller navigation, contrast fixes.
- **Gate:** deploy a full world from scratch in under 30 minutes from scripts; a GM action audit trail.

### Phase 9: scale proof and closed beta (3+ weeks)
- A distributed bot farm (3–5 machines) runs the 5,000-player world: mixed behaviour, transfers, chat, trades, dungeons.
- A soak test at target load for 24 h.
- A closed beta with real players (50 → 500), with a feedback loop and a data-driven tuning pass.
- **Gate:** the target table in §1 is met, or deliberately revised with evidence.

### Parallel content track (from the product review), starting now
"Slice Zero". Content work blocks nothing above, and the architecture work needs something worth playing:
- Place all 4 Welcome NPCs, give real monsters real drops, wire the Watchman chain (set the fact on kill count), add one reward, and remove the dev drop mob from map1.
- Then design zones for multi-zone: hub town (open, high cap), field zones (open plus overflow), first dungeon (private instance).

---

## 6. Protocol and data changes (summary)

| Change | Version |
|---|---|
| Cancel-safe framing (no wire change) | v35 |
| `Hello.session_token` replaces `dev_login` (dev login behind a dev-only feature) | v36 |
| `TransferTo`, `ZoneHello{ticket}`, transfer error codes | v37 |
| Chat, party, friends and presence messages (client ↔ zone, relayed to social) | v38 |
| Instance and channel selection, party dungeon entry | v39 |
| Trade, mail, shop, currency, XP | v40+ |

Each version gets frozen golden bytes, as the project's protocol rules require.

New or changed tables: `accounts`, `sessions`/`refresh_tokens`, `characters.account_id`, `characters.lease_epoch`, `id_blocks`, `parties` (optional; this can stay in memory in social), `guilds`, `guild_members`, `mail`, `mail_items`, `market_listings`, `currency_ledger`, `gm_audit_log`.

---

## 7. ADRs to write before the matching phase

1. Process model: one process per zone versus many instances per process (recommended: many instances per process, Director-assigned).
2. Transfer model: reconnect with a ticket, versus a gateway proxy, versus QUIC connection migration (recommended: reconnect with a ticket).
3. Message bus choice: NATS, Redis, or direct gRPC.
4. Auth: token format and signing, and where the key lives.
5. ID allocation: blocks versus UUID/ULID.
6. Hosting and deployment target.
7. Chat moderation and data retention.
8. Economy authority: what is durable and synchronous versus write-behind.

## 8. Risks

| Risk | Mitigation |
|---|---|
| Item duplication or loss during transfer or crash | Lease epoch compare-and-set; save before the lease moves; the duplication audit job is a gate in Phases 3 and 7 |
| The Director as a single point of failure | Stateless rebuild from the DB and heartbeats; a standby; players already in zones keep playing while it is down (only transfers and logins pause) |
| The scope swallows the game (the product review's warning) | The content track runs in parallel; Phase 9 is not the first playtest, because a closed alpha can run after Phase 2 on one zone process |
| Solo developer bandwidth | Phases 0–2 are worth doing even without the full MMO; stop and reassess after Phase 3's gate |
| The single-threaded `GameplayOwner` | Scale by adding processes; keep the authority model; consider per-instance owners only if profiling demands it |
| Windows-first tooling | Phase 0 CI on 3 OSes; POSIX scripts for every new service; containers for servers |

## 9. Suggested milestone order and checkpoints

1. **M1 "Solid ground":** Phase 0 plus Slice Zero content. Good enough for a closed friends test on one server.
2. **M2 "Real accounts":** Phases 1 and 2. A closed alpha over the internet on one zone process.
3. **M3 "One world, many zones":** Phases 3 and 4. The architectural milestone. **Reassess here.**
4. **M4 "Living world":** Phases 5, 6 and 7.
5. **M5 "Launchable":** Phases 8 and 9.

## 10. Open questions for the owner

1. What is the target scale for the first public test (100, 1,000 or 5,000 players)? It changes how much of Phases 3–4 is needed before launch.
2. Is a short transfer at portals acceptable, or is a seamless world a design requirement?
3. Hosting budget and provider preference?
4. Is free-to-play with an economy in scope, which drives how heavy the anti-duplication and market work in Phase 7 is?
5. Who will run operations after launch, which decides how much of Phase 8 to automate?
