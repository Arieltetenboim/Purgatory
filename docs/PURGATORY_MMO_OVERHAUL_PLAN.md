# PURGATORY MMO overhaul: handoff plan

## Integration prerequisite before L-20

Track [#158](https://github.com/Arieltetenboim/Purgatory/issues/158) on `integration/unified-mmo-foundation`. Verify the combined protocol v38, both lease paths (ADR-0086), fresh and upgraded scratch databases, full gates and a sustained channel soak before promotion. Phase 13 remains pending acceptance (#145). The table and results below describe the historical MMO branch only. The former network ADR-0075 is now ADR-0085.

| | |
|---|---|
| Branch | `feat/mmo-overhaul` (published, source tip `bfe2662`) |
| Written at | `3add486` (merge of `fix/review-2026-12-11`), 2026-12-13 |
| Cut from | `DEV` at `9d97763` (VERSION 12.1.15, protocol v35) |
| Now | VERSION `12.4.2`, protocol **v37**, migrations through `0008_channel_leases`, ADRs through **ADR-0084** |
| Done | Phases 0, 1, 2, 3 with review fixes; merge of the review-fix branch |
| Not started | Phases 4–9 and the content track. The owner stopped the overhaul after Phase 3. |
| Owner design decision | **MapleStory-style channels** (2026-12-11; ADR-0081..0083). See §2. |
| Review it builds on | [`PURGATORY_REVIEW_2026-12-11.md`](PURGATORY_REVIEW_2026-12-11.md) (B = blocker, F = bug finding, M = performance item) |

## Contents

0. [How to use this plan](#0-how-to-use-this-plan)
1. [Goal and targets](#1-goal-and-targets)
2. [Architecture: the channel model](#2-architecture-the-channel-model)
3. [How to work on this branch](#3-how-to-work-on-this-branch)
4. [Status by phase](#4-status-by-phase)
5. [The Phase 3 channel soak](#5-the-phase-3-channel-soak)
6. [Remaining work as tasks](#6-remaining-work-as-tasks)
   - [6.L Leftovers from Phases 0–3](#6l-leftovers-from-phases-03)
   - [6.4 Phase 4: persistence at world scale](#64-phase-4-persistence-at-world-scale)
   - [6.5 Phase 5: social layer](#65-phase-5-social-layer)
   - [6.6 Phase 6: instances, channel selection, lobby](#66-phase-6-instances-channel-selection-lobby)
   - [6.7 Phase 7: progression and economy](#67-phase-7-progression-and-economy)
   - [6.8 Phase 8: operations, GM tools, anti-cheat, client polish](#68-phase-8-operations-gm-tools-anti-cheat-client-polish)
   - [6.9 Phase 9: scale proof and closed beta](#69-phase-9-scale-proof-and-closed-beta)
   - [6.C Content track ("Slice Zero")](#6c-content-track-slice-zero)
7. [Open owner questions (with recommended defaults)](#7-open-owner-questions-with-recommended-defaults)
8. [Protocol and data roadmap](#8-protocol-and-data-roadmap)
9. [ADRs: written and still to write](#9-adrs-written-and-still-to-write)
10. [Risks](#10-risks)
11. [Milestones](#11-milestones)
12. [How this document was checked](#12-how-this-document-was-checked)

---

## 0. How to use this plan

1. Read §3 once. It is the setup, the rules of this codebase and the review loop.
2. Pick the **lowest-numbered open task** in §6 whose prerequisites are done. **The L tasks (§6.L) may be taken freely, without further instruction.** **Starting any task in §6.4–6.9 or §6.C needs an explicit instruction from the owner** for that phase or task: the repository rule `.cursor/rules/50-phase-boundaries.mdc` says not to start the next phase until instructed, and the plan listing a task is not that instruction. Do the L tasks before Phase 4 unless the owner says otherwise.
3. Do **one task at a time**. A task written out in full lists what to read, what to touch, the steps, the tests, the gate and what to write in the progress doc. **Tasks marked "Placeholder" (see §6) are short stubs: write a full task spec, and the ADR or owner input it names, before starting them.** 36 tasks are placeholders (counted 2026-12-13); the list is in §6.
4. If a task says **"ADR first"**, write the ADR in [`DECISIONS.md`](DECISIONS.md) and get it accepted by the owner before writing code (§3.9).
5. If you hit a **stop-and-ask trigger** (§3.10), stop and ask the owner. Do not guess.
6. After each task: run its gate, record the result in [`MMO_OVERHAUL_PROGRESS.md`](MMO_OVERHAUL_PROGRESS.md), commit. After each phase: independent review, fixes, re-run the gate, bump `VERSION`.

Size estimates are for one developer with an AI agent: **S** ≤ half a day, **M** 1–2 days, **L** 3–5 days, **XL** more than a week (split it before starting).

---

## 1. Goal and targets

**Goal (unchanged in intent).** One persistent world that many players share. To a player it is one world: shared characters, items, chat, party, friends and economy. Under the owner's decision the world is served as **channels**: each channel is a full parallel copy of every open map with its own player cap, and a player can switch channels. Portals inside a channel are ordinary in-process map changes.

### Target numbers (first public scale; revisit after Phase 9)

These are the original planning targets, restated for channels. None is proven at scale; the "evidence so far" column is local, loopback-only measurement.

| Metric | Target | Evidence so far |
|---|---|---|
| Concurrent players per world | 5,000 (owner question Q9 may lower this for the first test) | Not measured. 300 bots on one channel, one machine (Phase 1). |
| Players per channel process | Director soft cap `PURGATORY_CHANNEL_CAPACITY` (default 200); one map must hold 300 within budget | 300 bots on one map: tick p99 9.1–12.5 ms (Phase 1, loopback) |
| Channel change (request to playable on the target) | ≤ 2 s p95, no item or state loss | p95 25–30 ms over 1831 changes, 0 items lost (Phase 3, loopback). p95 113–140 ms in the two post-merge runs on a loaded machine (§5). |
| Tick | 30 Hz, p99 ≤ 25 ms per channel process under target load | See above; remote-machine run not done |
| Durable commits | ≥ 2,000 per second per world | Not measured (Phase 4) |
| Channel process crash | Players reconnect; durable items never lost; at most the unsaved non-durable state is lost | Chaos `kill -9`: 0 items lost; players locked out up to 60 s (lease expiry) |

### Non-goals

- A seamless open world with no transfer moment (answered by the channel model: only a channel change has a loading screen).
- Cross-world (multi-shard) play.
- Changing the engine, the simulation model or the client renderer beyond what scaling needs.

---

## 2. Architecture: the channel model

### 2.1 Owner decision (2026-12-11)

- A **channel** is a full parallel copy of the world (every open map) with its own player cap, shown with its load in a channel list.
- **One channel server process hosts every open map of its channel.** Portals stay in-process map changes.
- The cross-process lease move and ticket are used for a **player-initiated channel change** (with a cooldown) and, later, for login placement. Not for portals.
- Chat, party, friends, guild, economy and characters are **shared across channels**. Private dungeon instances stay inside a channel process (or a dedicated instance process later).

This replaced the original zone-per-process model (a process per subset of maps, where every portal to another process was a transfer). The lease and ticket mechanics that model needed are the ones Phase 3 built, applied to channel changes. ADR-0081 records the rejected options.

### 2.2 What runs today

```
                    ┌──────────────────────────┐
 Client ──HTTPS──▶  │ apps/auth (purgatory-auth)│──▶ PostgreSQL: accounts, sessions, refresh tokens
   │  login/refresh │ 127.0.0.1:7780 by default │
   │  channel list  └────────────┬─────────────┘
   │                             │ GET /v1/channels (1 s cache; falls back to PURGATORY_AUTH_CHANNELS)
   │                             ▼
   │               ┌───────────────────────────────────┐
   │               │ apps/world_director               │  loopback HTTP only, shared service token
   │               │ (purgatory-world-director) :7790  │  registry from heartbeats (2 s; down after 6 s)
   │               │ POST /v1/transfer = lease CAS +   │  signs 15 s channel tickets (own Ed25519 key)
   │               │ ticket; GET /v1/presence/{login}  │
   │               └──────▲──────────────▲─────────────┘
   │     heartbeat/transfer│              │
   │ QUIC (session token   │              │
   │  or channel ticket)   │              │
   ▼                       │              │
 ┌─────────────────┐ ┌─────┴───────────┐ ┌┴────────────────┐
 │ channel 1        │ │ channel 2        │ │ channel N        │   apps/server (purgatory-server)
 │ 127.0.0.1:5001   │ │ 127.0.0.1:5011   │ │ 5001+10*(N-1)    │   one GameplayOwner, one World,
 │ all open maps    │ │ all open maps    │ │ all open maps    │   one persistence worker thread
 └────────┬─────────┘ └────────┬─────────┘ └────────┬─────────┘
          └────────────────────┴────────────────────┘
                               ▼
     PostgreSQL 18 (one database per deployment; the only durable store and the only durable "bus")
```

| Component | State | Where |
|---|---|---|
| Auth service | Built (Phase 2): argon2id, two-layer lockout, per-client limits, Ed25519 session tokens (`aud` = deployment id), refresh rotation | `apps/auth`, `crates/auth_token`, migration `0007_accounts` |
| World Director | Built (Phase 3): registry, channel list, lease move + ticket, presence. Single process, no standby, loopback only | `apps/world_director`, `crates/world_link`, migration `0008_channel_leases` |
| Channel server | Built (Phases 0–3): today's server run as channel N | `apps/server` (`PURGATORY_CHANNEL_ID`) |
| Social services (chat, party, friends, guild, mail, trade) | **Not built** (Phase 5, 7) | — |
| Message bus beyond the Director link | **Not chosen** (Phase 5 ADR) | — |
| Ops (containers, metrics pipeline, alerts, backups, GM console) | **Not built** (Phase 4, 8) | Metrics export exists per process: `apps/server/src/network/metrics_export.rs` |

### 2.3 Channel change as built (ADR-0081, ADR-0083)

1. Client sends `ChangeChannel { channel }` (protocol v37, tag 50). 5 s cooldown per connection (`CHANNEL_CHANGE_COOLDOWN`, `apps/server/src/network/channel.rs`).
2. Source channel freezes the character (`freeze_for_transfer` in `gameplay.rs`). Refused as `busy` if dead, in a dialogue, in a private instance, or a durable command is still pending after 5 s.
3. Source saves the snapshot under its lease (revision r+1 commits here).
4. Source asks the Director `POST /v1/transfer` (3 s timeout). Director runs `move_lease` in PostgreSQL: compare-and-set on `character_leases.generation` g → g+1, `holder_channel` = target, 10 s arrival window (`TRANSFER_ARRIVAL_WINDOW`), target generation must be live. Director signs a channel ticket.
5. Source sends `TransferTo { channel, address, server_name, ticket }` (tag 51), removes the character **without a second save**, closes.
6. Client reconnects to the target with `HelloCredential::TransferTicket` (kind 3). Target verifies the ticket and runs `admit_transfer` (g+1 → g+2, normal 60 s expiry). The ticket is single use.
7. If the Director refuses, or its answer is unclear and one lease renewal succeeds, the character thaws **at the saved revision** (`complete_transfer_stop`). If the renewal returns `LeaseLost`, the move happened: the client is closed with `TransferFailed` and logs in again.

The rule that protects items: **durable state is saved before the lease moves, and the lease moves before the old process drops the character.** Every later write from the source fails with `LeaseLost`.

### 2.4 Rationale kept from the original plan

- The simulation (`crates/simulation`) has no network or GPU dependency and runs any set of maps in one process, so a channel is just "every map".
- Scale by adding processes, not threads: each process is still one single-threaded `GameplayOwner` (ADR-0056). Per-instance owners on threads are an option only if profiling demands it.
- PostgreSQL is the only durable authority (ADR-0073). No database per channel; channels share one deployment database and are fenced by channel generations and character leases.
- Entity ids are local to a process. `CharacterId`, `ItemInstanceId` and account ids are global.

---

## 3. How to work on this branch

### 3.1 Environment (macOS, as used for Phases 0–3)

Verified on the machine that did Phases 0–3: Homebrew `rustup` is keg-only, so `cargo` is **not** on `PATH` by default; `psql` is PostgreSQL 18.7 from Homebrew.

```sh
# Every new shell:
export PATH="/opt/homebrew/opt/rustup/bin:/opt/homebrew/opt/postgresql@18/bin:$PATH"

# Once:
brew install rustup postgresql@18
rustup show                     # installs the toolchain and components from rust-toolchain.toml
brew services start postgresql@18   # listens on 127.0.0.1:5432; the superuser is your macOS user name
```

Linux and Windows have not been used for this overhaul. Windows is the project's primary host (`scripts/check.ps1`, Developer Hub, `.BAT` launchers); none of the overhaul's gates were run there.

### 3.2 Databases: throwaway only

- **Never use `Purgatory_dev`** (the developer's local game database) for tests, soaks or load runs. The test harnesses refuse it; do not work around that.
- Use one throwaway database per task, named `purgatory_<task>_<yyyymmdd>`, and drop it at the end.
- Write database URLs into the environment only. Never print them in logs, commit them, or paste them into docs (`PURGATORY_*_URL` values may hold passwords).

Every recipe below sets URLs in the environment and then **checks them**. After exporting any `PURGATORY_*_URL`, prove that it points at the throwaway database and not at `Purgatory_dev` (the harnesses refuse `Purgatory_dev` for tests, but a game-database URL is not checked until the server connects):

```sh
check_scratch() {   # usage: check_scratch "$URL" [more URLs]; fails on an empty URL or Purgatory_dev
  local url db
  for url in "$@"; do
    [ -n "$url" ] || { echo "empty database URL" >&2; return 1; }
    db="$(psql "$url" -qAt -c 'SELECT current_database()')" || return 1
    case "$(printf '%s' "$db" | tr '[:upper:]' '[:lower:]')" in
      ""|purgatory_dev) echo "refusing database $db" >&2; return 1 ;;
    esac
  done
}
```

**PostgreSQL test suites** (they create and drop their own `p12a_*` schemas inside an empty database):

```sh
DB=purgatory_<task>_$(date +%Y%m%d)
createdb "$DB"
export PURGATORY_TEST_DATABASE_URL="postgres://$USER@localhost:5432/$DB"
check_scratch "$PURGATORY_TEST_DATABASE_URL" || { echo "refused"; exit 1; }   # in an interactive shell, chain the next command with && instead
cargo test --locked -p purgatory-persistence --lib postgres_tests -- --ignored --test-threads=1
cargo test --locked -p purgatory-server --bin purgatory-server postgres_12c -- --ignored --test-threads=1
cargo test --locked -p purgatory-server --test postgres_startup -- --ignored --test-threads=1
cargo test --locked -p purgatory-auth postgres -- --ignored --test-threads=1
dropdb "$DB"
```

Expected at `3add486` (merge gate, 2026-12-13): **46, 22, 1 and 1 passed**, 0 failed. Any new PostgreSQL test raises these counts; record the new numbers. `--test-threads=1` is required (the suites share one database).

**A bootstrapped game database** (needed by `scripts/channel_soak.sh`, `scripts/start_world.sh` and load runs). There is no in-repo command that bootstraps a database whose name is not `Purgatory_dev`: `purgatory-server --database-create` only accepts `Purgatory_dev` (`apps/server/src/main.rs`, `LOCAL_DEV_DATABASE`). Task **L-01** adds one. Until then, use the workaround the merge gate used: a scratch crate **outside the repository** that calls `PersistenceService::bootstrap_from_env()`.

Run it **from the repository root**: the configuration code locates the workspace by the `PHASE` file next to `Cargo.toml`, searching from the current directory and then from the executable's directory, and the recipe uses `$PWD` as the repository path.

```sh
cd <repository root>                       # the directory that holds PHASE and Cargo.toml
# A stale value from an earlier shell would still be used by the bootstrap (it prefers
# a migration URL over the runtime URL), so clear both first:
unset PURGATORY_DATABASE_MIGRATION_URL PURGATORY_DATABASE_ADMIN_URL
SOAK_DB=purgatory_soak_$(date +%Y%m%d)
createdb "$SOAK_DB"
export PURGATORY_DATABASE_URL="postgres://$USER@localhost:5432/$SOAK_DB"
export PURGATORY_DATABASE_SCHEMA=purgatory_game
export PURGATORY_DEPLOYMENT_ID=p-soak          # 1-64 of A-Z a-z 0-9 . _ -
# Verify every URL the run will use (runtime, and the owner/SQL URL if you export one):
check_scratch "$PURGATORY_DATABASE_URL" || { echo "refused"; exit 1; }   # in an interactive shell, chain the next command with && instead
REPO="$PWD"; BOOT="$(mktemp -d)/pg-bootstrap"; mkdir -p "$BOOT/src"
cat >"$BOOT/Cargo.toml" <<EOF
[package]
name = "pg-bootstrap"
version = "0.0.0"
edition = "2024"
[dependencies]
purgatory-persistence = { path = "$REPO/crates/persistence" }
[workspace]
EOF
echo 'fn main() { purgatory_persistence::PersistenceService::bootstrap_from_env().expect("bootstrap"); println!("bootstrapped"); }' >"$BOOT/src/main.rs"
cargo run --manifest-path "$BOOT/Cargo.toml" --release
```

**This recipe was run on 2026-12-13** (macOS, PostgreSQL 18.7, scratch database `purgatory_soak_20261213`, since dropped): the scratch crate built in about 17 s and printed `bootstrapped`, and the game tables (`dev_users`, `characters`, `character_leases`, `channel_generations`, ...) existed afterwards. It worked as written. Two things to know:

- **A second run on the same database fails**: `bootstrap_empty` returns `Conflict { reason: "database is already bootstrapped" }` and the scratch crate panics on `expect`. By then the run has already applied any pending migrations and grants (`connect_prepared` with `create = true` runs those first), so the panic is not a failure of the database. Run it once per database; for a database that exists, see task **L-19** (operator migrate command).
- If `PURGATORY_DATABASE_URL` is unset the configuration falls back to `config/local/database.env`, which names `Purgatory_dev` (deployment id `purgatory-dev`). That is why `check_scratch` comes before the bootstrap, and why nothing in this plan may rely on that file.
- The scratch crate resolves its own `Cargo.lock`, so dependency versions can differ from the repository's.

### 3.3 Long runs, load runs and leases

- **Keep the machine awake** for any run over a few minutes: `caffeinate -dims <command>`. A Phase 3 chaos run was invalidated because the Mac slept for 16 minutes: every channel lost its generation and its leases.
- **Leases outlive a stopped server by up to 60 s** (`CHARACTER_LEASE_EXPIRY`). A killed channel's generation also lives 60 s (`CHANNEL_GENERATION_EXPIRY`) and a restart before that is refused by design. Wait **75 s** between load runs on the same database (the soak script waits for leases itself).
- **Reset bot health between `purgatory-load` runs.** Bots reuse characters; NPCs kill many of them, and dead characters do not move, which makes a run look faster than it is. Reset **only the bot logins, and only on a throwaway database**: the statement below refuses `Purgatory_dev` itself and touches only characters whose owner login starts with the run's prefix (`r<run-id>.`). Phase 1 discarded four runs for this reason.

  ```sh
  psql "$PURGATORY_DATABASE_URL" -v ON_ERROR_STOP=1 -v run=p1g -v schema=purgatory_game <<'SQL'
  SELECT lower(current_database()) = 'purgatory_dev' AS is_dev \gset
  \if :is_dev
    DO $$ BEGIN RAISE EXCEPTION 'refusing Purgatory_dev'; END $$;
  \endif
  SET search_path TO :"schema";
  UPDATE characters SET current_health = NULL WHERE starts_with(owner_login, 'r' || :'run' || '.');
  SQL
  ```

  The guard was tested on 2026-12-13: with the guard's database name set to the scratch database the statement exits 3 with `refusing Purgatory_dev`; a normal run exits 0. (`purgatory-channel-soak` uses `<prefix>.NNNN` logins instead of `r<run-id>.NNNN`; use its prefix in `starts_with` instead.)
- **Provision load logins into `dev_users` on a scratch database.** `purgatory-server --database-add-user` works on **`Purgatory_dev` only** (it checks `LOCAL_DEV_DATABASE`), and the runtime database role cannot insert into `dev_users`, so use the owner/superuser connection, as `scripts/channel_soak.sh` does with its `PROVISION_SQL`. `purgatory-load` logins are `r<run-id>.<NNNN>`; the run id is lowercased, at most 8 characters of `[a-z0-9_]`. Run id and count must match the `--run-id` and `--count` you pass to `purgatory-load`:

  ```sh
  psql "$PURGATORY_DATABASE_URL" -v ON_ERROR_STOP=1 -v run=p1g -v count=300 -v schema=purgatory_game <<'SQL'
  SELECT lower(current_database()) = 'purgatory_dev' AS is_dev \gset
  \if :is_dev
    DO $$ BEGIN RAISE EXCEPTION 'refusing Purgatory_dev'; END $$;
  \endif
  SET search_path TO :"schema";
  INSERT INTO dev_users (login)
  SELECT 'r' || :'run' || '.' || lpad(n::text, 4, '0') FROM generate_series(1, :count) AS n
  ON CONFLICT DO NOTHING;
  SQL
  ```

  Tested on 2026-12-13 on a scratch database (inserts `rp1g.0000`...; the guard refuses `Purgatory_dev`). For a multi-machine run, give **each machine its own `--run-id`** (for example `m1`, `m2`) with its own `--count` slice (for example 150 each), so two machines never log in as the same character, and point each at the server with `--server <addr:port>`.
- Read the "Notes on these runs" list under Phase 1 in the progress doc before trusting any load number.
- Load bots (`purgatory-load`, `purgatory-channel-soak`) use **development logins**, so they need a server built with default features (`dev-login`). A token mode for bots is task P9-01.

### 3.4 The quality gate

```sh
./scripts/check.sh 2>&1 | tee /tmp/check.log
grep -E "^test result:" /tmp/check.log | awk '{p+=$4; f+=$6; i+=$8} END {print p" passed, "f" failed, "i" ignored"}'
```

- 15 steps (read `scripts/check.sh`; do not copy the list). It stops at the first failure. Success ends with `HUB_GATE|DONE|quality|Quality Gate` and `PURGATORY quality gate OK`.
- At `3add486`: 3362 passed, 0 failed, 119 ignored; shipping markers clean.
- `scripts/check.ps1` and the Developer Hub gate list (`apps/dev_hub/src/ui/gate_pipeline.rs`) must keep the **same step ids and order**. If you add a step, change all three.
- The PostgreSQL suites (§3.2) are **not** in `check.sh`. Run them for every task that touches `crates/persistence`, a SQL string, a lease, a durable command or the auth store.
- If `cargo fmt --check` fails, run `cargo fmt --all` and re-run the gate (Phase 3 hit this).

### 3.5 Codebase rules that bite

**Authority and threads.**
- `World` is the live authority; PostgreSQL is the only durable authority. The simulation tick never calls the database or the filesystem. Connection tasks never lock or tick `World`.
- `GameplayOwner` (`apps/server/src/network/gameplay.rs`, about 12,000 lines) is **single-threaded**. Never block it: no awaiting, no database calls, no sleeping. Talk to it with messages (`GameplayTx`, `LifecycleCmd`, per-connection mailboxes).
- The **persistence worker** (`apps/server/src/network/persist.rs`, `run_worker`, thread `purgatory-persist`) owns the only synchronous PostgreSQL client in a channel process. Every database call goes through `PersistenceHandle` (async methods that send a `PersistCmd` and await a oneshot reply). Saves are coalesced latest-per-character in `SharedSaveState`. Lease renewal, channel generation renewal, saves, durable commands and admission all share this one thread today (task P4-02 changes that).

**Leases, generations and fencing.**
- A character lease (`character_leases`: `generation`, `holder_channel`, `expires_at`) is the fence for every durable write about that character. Every lease-checked write (save, durable command, renew, release) compares the generation; a stale holder gets `LeaseLost`.
- A **channel generation** (`channel_generations` row per channel id) fences a channel process. Item id reservations are stamped with channel and generation; a later generation cannot spend an earlier range.
- Never write behind a lease move. Never add a second save after a transfer. A thaw after a committed save must adopt the saved revision (ADR-0081 amendment); the next durable command sends that revision.
- `WorldAddress.channel` (`crates/common/src/world_address.rs`) is the **in-process** channel used by `DevSetChannel` (`DEV_CHANNEL_MAX` = 1). It is **not** the process channel id `PURGATORY_CHANNEL_ID`. Do not mix them.

**Migrations.**
- Migrations are the `MIGRATIONS` list in `crates/persistence/src/postgres.rs`, files in `crates/persistence/migrations/`. Applied migration **bodies are compared byte for byte** with the build: never edit an existing migration file; add `0007_*.sql` and a new list entry.
- Migrations run in the bootstrap path (`PersistenceService::bootstrap_postgresql`), not at ordinary server start. Runtime grants are re-applied in `grant_runtime`; extend it for every new table, column-level where the auth tables show the pattern.
- Every migration needs a PostgreSQL test that existing rows survive it (pattern: `install_pre_health_schema` and the migration-4 test).

**Protocol.**
- `PROTOCOL_VERSION` lives in `crates/protocol/src/version.rs` (37). Client, server and bots accept exactly one version.
- An incompatible wire change: bump `PROTOCOL_VERSION`, add new golden bytes in `crates/protocol/tests/wire_golden.rs`, rename `current_protocol_version_is_37`, update the "Version" section of [`PROTOCOL.md`](PROTOCOL.md). **Never regenerate or edit an old golden vector.**
- Message tags are spread over several modules (`message.rs`, `character.rs`, `channel.rs`, …). The highest used tag is **52**; grep `TAG_` across `crates/protocol/src` before picking one. The highest `DisconnectReasonCode` is **10** (`TransferFailed`).
- Every decoder enforces bounds and never panics on arbitrary bytes. Add a bounds test next to the golden test (pattern: `channel_change_v37_bounds_are_enforced`).
- Tokens and tickets must not appear in `Debug` output (pattern: `grants_do_not_print_tickets_and_messages_round_trip`).
- After a protocol bump, rebuild the bot binaries too; an old soak bot is rejected with `VersionMismatch`.

**Cargo features and shipping markers.**
- Server defaults: `dev-commands`, `dev-admin`, `dev-login`, `dev-tls` (`apps/server/Cargo.toml`). Client defaults: `dev-diagnostics`, `dev-login`, `dev-insecure-tls` (`apps/client/Cargo.toml`). A shipping build is `--no-default-features`.
- New development-only behaviour goes behind one of these features (or a new one with an ADR). The gate lints and tests the shipping server and lints the shipping client.
- `scripts/check_shipping_markers.py` fails the gate if development marker strings or symbols appear in a shipping binary. If you add development code with a recognisable string, add it to the marker list.
- `abuse.rs` has a compile-time assert that a non-test server without `dev-login` admits no development login. Keep it.

**VERSION.** Root `VERSION` is human-facing. In this overhaul: **MINOR per phase** (12.2.0, 12.3.0, 12.4.0), **PATCH per review-fix round** (12.3.1, 12.4.1) and for the merge (12.4.2). Phase 4 should be `12.5.0`. No bump for docs-only commits (`docs/VERSIONING.md`).

**Persistence Impact note.** Any change that writes durable state or authored content needs the note from [`PERSISTENCE_AND_AUTHORING_CONTRACT.md`](PERSISTENCE_AND_AUTHORING_CONTRACT.md) in the progress doc: data class, owner and commit boundary, what is pending, stale state and retries, disconnect and restart, migration needed or not, which tests prove it.

**Content.** Monster drops and items are written through Mob Lab and Item Lab (the authoring journal and catalog lock). Hand-editing those JSON files bypasses the journal; if you do it, run `cargo run --locked -p purgatory-content-validator -q` and say so in the commit.

**Ports.** Auth `127.0.0.1:7780`, Director `127.0.0.1:7790`, channel N `127.0.0.1:5001 + 10*(N-1)`, metrics on the channel port + 1. **Those channel ports are not the defaults of the server binary**: `purgatory-server` binds `127.0.0.1:5001` and metrics port `5002` unless `PURGATORY_BIND_ADDR` (`ip:port`) and `PURGATORY_METRICS_PORT` are set, so **every channel process on one host needs its own `PURGATORY_BIND_ADDR` and `PURGATORY_METRICS_PORT`**; the defaults collide. `scripts/start_world.sh` and `scripts/channel_soak.sh` set them per channel; a hand-started second channel must too. **DEV_ADMIN's default port is also 7790** (`DEFAULT_DEV_ADMIN_PORT`, `crates/common/src/dev_admin.rs`, overridden by `PURGATORY_DEV_ADMIN_PORT`); it opens only in builds with the `dev-admin` feature and only when `PURGATORY_DEV_ADMIN_TOKEN` is a valid token (at least 32 bytes), so a channel without the token does not bind it. See task L-03.

**New workspace members change `Cargo.lock`.** Adding a crate to the workspace (`tools/persist_bench`, `apps/social`, ...) or a dependency changes `Cargo.lock`. The gate runs every cargo step with `--locked` and fails instead of rewriting it. After adding a member or dependency, run `cargo check --workspace` (without `--locked`) once, **review the `Cargo.lock` diff, and commit it with the change** that caused it.

### 3.6 Review loop (used for every phase so far)

1. Write the ADR(s) first, in a docs commit (`Docs: ADR-00NN ...`).
2. Implement in small commits, one concern each, each passing `cargo clippy -p <crate> --all-targets --all-features -- -D warnings` and that crate's tests.
3. Self-review the whole phase diff (`git diff <phase-start>..HEAD`).
4. Run the full gate (§3.4), the PostgreSQL suites (§3.2) and the phase's live gate (soak or load).
5. Write the phase section in the progress doc and bump `VERSION` in a docs commit.
6. **Independent review** of the phase range by a different agent or model, using `.cursor/skills/purgatory-review/SKILL.md`. Give it the commit range, the ADRs, the progress section and the gate output; ask it to verify claims against the code.
7. Fix every real finding in a "review fixes" round: one commit per area, a progress-doc table "review item → fix → where", ADR amendments where a decision changed, a PATCH bump.
8. Re-review the fix delta once. Re-run the gate. Anything still open goes to the progress doc's open questions.

Claims in the progress doc must say whether a test **failed before the fix** (run against the old code) or not. Do not claim "failed before" unless you ran it.

### 3.7 Commits and branches

- Message style: `<Area>: <what changed>` with areas `Server`, `Client`, `Auth`, `Director`, `Persistence`, `Protocol vNN`, `Replication`, `Simulation`, `Scripts`, `Quality gate`, `Docs`. Body explains why. End with the attribution trailer your team uses (the last commits used `Co-Authored-By: ...`).
- Commit on `feat/mmo-overhaul` (or a branch cut from it). **Do not push, merge into `DEV`, or open a pull request unless the owner asks** (owner question Q2).
- Do not use bare `git stash`; the stash stack is shared with other worktrees. Use a WIP commit.
- Work only inside your own worktree. Do not touch other checkouts of the repository on the same machine.

### 3.8 What to record in the progress doc

For each task, append to the current phase's section in [`MMO_OVERHAUL_PROGRESS.md`](MMO_OVERHAUL_PROGRESS.md), using the headings the existing phases use: **Done** (item, change, where), **Tests added** (names; "failed before the fix" only if run), **Gate result** (exact commands, machine, date, exact counts), **Persistence Impact** (if durable state), **Unverified**, **Deviations**, **For later phases** (new env vars, stats, APIs). Update the summary table at the top of the progress doc and the task's status in §6 of this plan.

### 3.9 ADRs

ADRs are in [`DECISIONS.md`](DECISIONS.md). The next free number is **ADR-0085**. Format: Status, Decision, Reason, Rejected (each rejected option with its reason), Consequences; later changes are dated Amendments, never silent edits. Write the ADR **before** the code for anything that touches authority, protocol, identity, persistence schema or roles, concurrency, crate boundaries, a new dependency or a new service.

### 3.10 Stop and ask the owner when

- a task's "ADR first" decision is not yet accepted, or the recommended option in this plan does not survive contact with the code;
- a change would alter protocol semantics beyond the task, the persistence or identity model, lease or generation fencing, or the trust boundary;
- a new dependency or a new long-running service is needed that no accepted ADR names;
- a gate fails and the root cause is not established (do not weaken tests, skip them or regenerate goldens to get green);
- an item ledger differs, or any duplication or loss is observed, even once;
- a product or game-design choice is needed (screen order, UI, economy numbers, content);
- anything would touch `Purgatory_dev`, push to a remote, or delete data that is not a throwaway database you created;
- an open owner question in §7 blocks the task;
- you are about to start a task in §6.4–6.9 or §6.C and the owner has not told you, in this session, to start that phase or task (L tasks need no such instruction; `.cursor/rules/50-phase-boundaries.mdc`).

---

## 4. Status by phase

Legend: **Done** (built and gated, with known unverified items), **Partial**, **Not started**.

### Phase 0: stabilise the foundation — **Done**

- **Built.** Cancel-safe stream reads (one reader task per stream) on server, client and bot (B1); `Dev*` commands gated by feature `dev-commands`, refusals counted (B8); DEV_ADMIN behind feature `dev-admin` and a per-launch token (`PURGATORY_DEV_ADMIN_TOKEN`); logout waits for a pending durable command then saves and releases (F4); reconnect freezes, saves, then removes (F5); fair ground expiry (F3); loot ids returned to the pool (F6); DEV spawn caps per connection; replication caps (256 records per frame, env read once, encode once) (B4); macOS test fixes; CI matrix on Linux/macOS/Windows with `--locked` (not run).
- **Commits.** `5fe6713`, `29e9ae8`, `768df94`, `4d6a49b`, `5fdb1c8`, `06f0adf`, `3cdb694`; review fixes `9ef16bb`. VERSION 12.1.16. Protocol v35 (no wire change).
- **ADRs.** ADR-0085 (cancel-safe edges, developer features), ADR-0076 (save before letting go). ADR-0084 is the review branch's version of 0075, superseded at the merge.
- **Tested.** `./scripts/check.sh` green on macOS (2692 passed at `06f0adf`); PostgreSQL suites 39 / 21 / 1 passed. Drip tests for framing (the server one failed before the fix); F3 and F6 tests failed before their fixes; F4 proven against PostgreSQL.
- **Not verified.** Windows, Linux, GitHub Actions, `scripts/check.ps1`; the Hub-launched DEV_ADMIN token by hand; the full F5 reconnect path through `activate_owned_character` against PostgreSQL (owner-level tests only); a dedicated bot framing test; the macOS smooth-capture ignored test; review-branch commit `2344504` (reconnect-hold drop guard) was not ported by the merge; it was ported afterwards on 2026-12-13 (L-05, code and unit test only, not run against PostgreSQL).
- **Remaining.** L-02, L-04, L-05, L-06, L-07.

### Phase 1: make one map scale — **Done** (plan gate not met: remote machines)

- **Built.** Per-observer known-set cap (`PURGATORY_AOI_KNOWN_CAP`, default 64, 8..=192) with priority tiers (B3); per-pair cost cut; no influence query on maps inside every view; allocation-free influence queries and FxHash (M1); per-address platform list (M2); per-connection input mailboxes for every control update (M6); artifact writer thread and whole-run tick histogram (M5, B10); client frame budget written down (not measured). Review fixes: one-shots only to observers that know the actor (fixed the "too many gaps" disconnects), latched shutdown, input depth stats, artifact flush.
- **Commits.** `9a4e816`, `23f17b0`, `8b399fe`, `0a57197`, `5a91266`, `21df178`, `b0d9a76` (12.2.0); Phase 0/1 review fixes `baff8dc`, `a8d0df2`, `925ebe5`, `4e0bfdf`, `bd31768`; replication review fixes `fb98ba4`.
- **ADRs.** ADR-0077 (capped ranked known set), ADR-0078 (one-shot scope, coalesced writes; amended for the interact-channel budget).
- **Tested.** 300 bots on one map, one machine, loopback, release builds: tick p99 **12.5 ms and 9.1 ms** (baseline about 36 ms windowed), 0 observers starved. Five fixed runs: **0 unexpected disconnects** (was 60 over five runs). Command: see the progress doc, Phase 1 "Gate result". `check.sh` 3139 then 3173 passed.
- **Not verified.** The plan's gate (300 bots **from two remote machines over a real network**); the client frame budget; the input-mailbox stash through a real QUIC connection; why Phase 1 disconnected more than the baseline before the fix.
- **Remaining.** L-08 (remote-machine gate, can move to Phase 9), L-09 (bot drains every ready control frame). Open costs listed under P4-10.

### Phase 2: accounts, authentication, transport security — **Done**

- **Built.** `crates/auth_token` (Ed25519 tokens `pgt1.<kid>.<claims>.<sig>`, 600 s, `aud`); migration `0007_accounts`; `apps/auth` (`/v1/register`, `/v1/login`, `/v1/refresh`, `/v1/logout`, `/v1/channels`, `/healthz`), argon2id, two-layer lockout, per-client limits and connection caps; protocol v36 `HelloCredential`; server token admission (single use per `jti`); features `dev-login`, `dev-tls` (server) and `dev-login`, `dev-insecure-tls` (client); QUIC Retry, 180 s pre-game deadline; client login screen with password; shipping-marker gate.
- **Commits.** `3becafb`, `a71f1bc`, `227a41a`, `1a92228`, `5b14ca1`, `38ad4d2`, `339d37a` (12.3.0), `be138c5`; review fixes `a738244`, `512bce1`, `5c3f714`, `30fe1ba`, `d410b18` (12.3.1); re-review fixes `fe0e926`.
- **ADRs.** ADR-0079 (accounts, tokens; two amendments), ADR-0080 (verified TLS, admission; two amendments).
- **Tested.** `check.sh` 3283 passed after review fixes; PostgreSQL 42 / 21 / 1 / 1; local pentest checklist ([`SECURITY_PENTEST_CHECKLIST.md`](SECURITY_PENTEST_CHECKLIST.md)) passed including a 12-row rerun; release shipping builds contain none of the development markers.
- **Not verified.** The login screen in a real window; shipping start-up refusals by starting a process; token admission against PostgreSQL through real QUIC; a TLS handshake stalled mid-way; the argon2 busy (503) path; many real source addresses; Windows, Linux, CI; a channel started with `PURGATORY_AUTH_PUBLIC_KEYS` and no PostgreSQL.
- **Deviations still open.** Screen order (login → channel → character instead of the owner's account → character → channel); no `webpki-roots`; client signs in with the password for each connection (refresh token unused); rate limits per auth process; one database connection in `apps/auth`; the runtime role is shared by auth and game server.
- **Remaining.** P4-08 (auth role), P4-09 (auth pool), P6-03/P6-04 (screen order, channel select), P8-06 (public roots), L-10 (client refresh token).

### Phase 3: channel processes and the World Director — **Done** (1 h soak not run)

- **Built.** ADR-0081..0083; channel tickets in `crates/auth_token`; migration `0008_channel_leases` (`holder_channel`), `move_lease`, `admit_transfer`; protocol v37 (`ChangeChannel` 50, `TransferTo` 51, `ChangeChannelRejected` 52, ticket credential kind 3, `TransferFailed` 10); `apps/world_director` and `crates/world_link`; server runs as channel N with heartbeats and channel change; auth lists Director channels least loaded first; client channel change with reconnect, loading dialog and a minimal `C` picker; `purgatory-channel-soak` bot; `scripts/start_world.sh`; `scripts/channel_soak.sh`.
- **Commits.** `78f5651`, `45d2a07`, `5f6aacb`, `a3217e5`, `cd6b720`, `467fc01`, `0d2fd90`, `9c6aeea`, `b607855`, `132f941`, `04081b7` (12.4.0); review fixes `116e26c`, `c8af043`, `f4fb59a`, `1cbec5c`, `50431ba` (12.4.1); `27142ba`, `b376626`. Merge `3add486` (12.4.2).
- **Tested.** See §5 for every soak run. `check.sh` 3332 → 3333 → 3362 passed (merge). PostgreSQL 46 / 22 / 1 / 1; `postgres_12c_refused_channel_change_thaws_at_the_saved_revision` was run against the code with the fix removed and failed.
- **Not verified.** The **1 h soak**; `channel_soak.sh --kill-channel` with the new result checks; the post-merge p95 tail (§5); the client channel change, loading dialog and picker in a real window; a channel change after an **account** login (soak uses development logins); the auth service's Director list against a live Director; a Director restart during a soak; the heartbeat stop against a live expired generation (fake Director only); the private-instance `busy` check (no test puts a player in a non-default instance); Windows, Linux, CI. (The soak script's warm-up and seeding steps did run once from an empty database, in the script follow-up check of 2026-12-12.)
- **Deviations.** Channels instead of zones; no `characters.lease_epoch` column (the generation is the epoch); Director is plain HTTP on loopback; no automatic channel restart; no Dev Hub support for a multi-channel world; existing databases need migration 6.
- **Remaining.** L-11..L-17, then Phase 4.

### Merge of `fix/review-2026-12-11` — **Done**

34 review-branch commits merged with `--no-ff` at `3add486`; per-commit outcome in the progress doc. Kept: client and bot `stream_reader.rs`, item mint epoch injected by the server (`f0fc57a`, review F8), TLS for non-loopback PostgreSQL (`cfa938b`), shipping client clippy in the gate, CI `workflow_dispatch`, Dev Hub on macOS, lab localhost guards. Not ported by the merge: `2344504`; ported on 2026-12-13 (L-05). Also found on 2026-12-13: the merged `fb96a3e` `replication_closed` exit in `handshake.rs` never fired (the connection held a clone of the replication wake sender, so the channel never closed); fixed with a drain handle that holds no sender, and tests (progress doc). Gate: `check.sh` 15/15, 3362 passed; PostgreSQL 46/22/1/1; two 120 s soaks passed with a higher tail (§5).

### Phase 4: persistence at world scale — **Partial** (one item done by the merge)

- **Built.** Only the item mint epoch moved out of the simulation (`World::with_item_mint_epoch`, `network::item_mint_epoch()` in `apps/server/src/network/mod.rs`), from review commit `f0fc57a`. Item id **range reservation** per channel generation already existed before the overhaul (`reserve_item_ids`, migration `0003_item_id_reservations`, up to 256 ids per call).
- **Not built.** ID blocks without the global lock, a renewal lane, a worker pool, prepared statements, write-behind policy, PITR and restore drill, an operator migration command (L-19), the auth role split.
- **Tasks.** P4-01..P4-11.

### Phase 5: social layer — **Not started**. Tasks P5-01..P5-09.

### Phase 6: instances and channels — **Partial**

- **Built by Phase 3.** Player channels (a fixed set of channel processes), player-initiated channel change with cooldown, Director load in the list, a minimal in-game picker.
- **Not built.** Private party instances (verified: no production code creates a non-default `InstanceId`; only tests do), instance lockouts, a designed channel picker, a channel select screen, the owner's screen order, any automatic channel start.
- **Tasks.** P6-01..P6-07.

### Phase 7: progression and economy — **Not started**. Tasks P7-01..P7-09.

### Phase 8: operations, GM tools, anti-cheat, client polish — **Partial** (foundations only)

- **Built earlier.** Shipping builds without development features, the shipping-marker gate, CI workflow with an OS matrix and a PostgreSQL job (never run on this branch), per-process metrics export, movement validation in FOOTNOTE (pre-existing).
- **Tasks.** P8-01..P8-09.

### Phase 9: scale proof and closed beta — **Not started**. Tasks P9-01..P9-05.

### Content track ("Slice Zero") — **Not started**. Tasks C-01..C-07.

---

## 5. The Phase 3 channel soak

### What it is

`scripts/channel_soak.sh` is the reproducible Phase 3 gate. It:

1. refuses to run without `--scratch-database`, and refuses `Purgatory_dev` in any letter case (it asks the server `SELECT current_database()` on both the server URL and the psql URL);
2. builds release binaries (`purgatory-server`, `purgatory-world-director`, then `purgatory-channel-soak` in a separate command);
3. generates a Director key and service token in the run directory (mode 600, never printed);
4. waits until no character lease is live (up to 75 s), adds development logins `<prefix>.0000..` to `dev_users`;
5. starts the **World Director** (`127.0.0.1:7790`) and **N channel servers** (default 3; channel N on `127.0.0.1:5001 + 10*(N-1)`), and waits until the Director lists them all as up;
6. creates the soak characters with a 12 s warm-up if they do not exist, and gives each character without items **three live items** (5 iron scrap, 3 small potions, 1 red bandana, the item the bots equip);
7. records the **item ledger** before: every live `item_instances` row (id, owner, definition, quantity) plus counts (live, owned by soak characters, ground, retired, owned quantity sum, soak characters);
8. runs `purgatory-channel-soak`: each bot holds for a random 5–9 s, toggles its item on and off, then asks for a random other channel; on a lost channel it logs in again with a development login on another channel;
9. with `--kill-channel N --kill-at S`, sends `kill -9` to channel N at S seconds and restarts it 67 s later (a killed generation stays live 60 s);
10. stops the world with SIGINT, waits up to 90 s for leases to clear, records the ledger again;
11. **fails** (exit 1) if `soak.json` is missing or unreadable, `transfers` is 0, `login_failures` or `errors` is non-zero, `transfer_failed_disconnects` is non-zero outside `--kill-channel` runs, `equip_accepted` is 0, the ledger before is empty, the ledger or counts differ, leases remain, or the soak binary exited non-zero. Success prints `PURGATORY channel soak OK: 0 items duplicated or lost, 0 leases left (<run dir>)`.

Run it:

```sh
# PURGATORY_DATABASE_URL (owner role of a bootstrapped scratch database), PURGATORY_DATABASE_SCHEMA,
# PURGATORY_DEPLOYMENT_ID set as in §3.2
caffeinate -dims scripts/channel_soak.sh --scratch-database --duration 180s
```

Run directory (default `target/channel-soak/<UTC time>`): `soak.json`, `soak.stdout`, `director.log`, `channel-N.log`, `ledger_{before,after}.txt`, `counts_{before,after}.txt`, `ledger.diff`, `counts.diff`, `chaos.txt`.

### Runs done

All on one Mac (Apple M5, 10 cores), loopback, release builds, PostgreSQL 18 scratch cluster, 18 bots, 3 channels, 54 live items.

| When | How | Duration | Changes | Transfer p50 / p95 / p99 / max (ms) | Ledger | Notes |
|---|---|---|---|---|---|---|
| 2026-12-12, Phase 3 smoke | `start_world.sh` + bot | 30 s, 6 bots | 17/17 | — / 25 / — / — | not taken | |
| 2026-12-12, Phase 3 smoke | `start_world.sh` + bot | 45 s | 80 | — / 25.2 / — / — | identical | 608 equips |
| 2026-12-12, **Phase 3 gate** | scratch harness (the script did not exist yet) | **12 min** | **1831 / 1831** | 21.3 / **29.8** / 48.1 / 122.9 | **identical, 0 duplicated, 0 lost, 0 leases left** | 0 errors, 0 refusals, 9849 equips; Director CAS p95 2.0 ms |
| 2026-12-12, **chaos** | scratch harness, `kill -9` channel 2 at +30 s, restart at +97 s | 200 s | 454 | — / 29.3 / — / — | **identical** | Director marked ch 2 down after 9 s; 84 moves refused (`channel down`); 8 tickets unusable; recoveries p50 9.0 s, max 41.1 s |
| 2026-12-12, chaos (first try) | as above, restart at +40 s | — | — | — | identical | restart refused (`generation 2 is still live`), as designed |
| 2026-12-12, chaos (invalid) | as above | — | — | — | identical | Mac slept 16 min; not counted |
| 2026-12-12, review fixes | `channel_soak.sh` | 180 s | 453 / 453 | 21.2 / 25.3 / 55.2 / 90.5 | identical | 2470 equips |
| 2026-12-12, script follow-ups | `channel_soak.sh`, fresh database | 120 s | 298 / 298 | — | identical | negative test: holds of 60 s for 15 s exit 1 ("no channel change completed"); `?dbname=Purgatory_dev` refused; SIGTERM exits 130 |
| 2026-12-13, merge | `channel_soak.sh` | 120 s | 298 / 298 | 24.8 / **112.8** / 228.8 / 358 | identical | machine loaded by other processes |
| 2026-12-13, merge | `channel_soak.sh` | 120 s | 298 / 298 | 23.2 / **139.6** / 655.1 / 1002 | identical | load average 19.8 on 10 cores |

### What is still open about the soak

1. **The 1-hour soak has not been run.** The plan's gate asks for one hour. The owner decided not to run it now. Task **L-11** (about 70 minutes with set-up and lease waits).
2. **`--kill-channel` with the new result checks is untested** and, by reading the code, will fail: after a kill, bots get `Occupied` and ticket timeouts, which the bot counts as `login_failures` and `errors` (`tools/bot_client/src/channel_soak.rs`), and the script fails any run with either. Task **L-12** changes the checks for chaos runs, then runs it.
3. **The p95 tail after the merge** (113 and 140 ms against 25–30 ms before) is not attributed. The machine was loaded (load average 19.8 on 10 cores in the second run). **The merged bot stream reader is not a suspect**: `tools/bot_client/src/channel_soak.rs` reads and writes control frames with `read_server_control` and `write_client_control` directly and does not use `stream_reader.rs`. Two things are unchecked: whether a quiet machine reproduces the tail, and whether the database host was non-loopback (then TLS is forced since `cfa938b` and every database round trip costs more). Task **L-13** (A/B on an idle machine, with the database host recorded).

---

## 6. Remaining work as tasks

Task template: **Goal · Prerequisites · Read · Touch · Decided / ADR · Steps · Pitfalls · Tests · Gate · Record · Size.** Tasks written out in full follow it. **36 tasks are only short stubs and are marked "Placeholder"**: P4-07, P5-06..09, P6-05..07, P7-02..09, P8-01..09, P9-01..05, C-01, C-06, C-07 and L-15..17. A placeholder says what to do, not how: before starting one, write a full task spec in the template above (and the ADR or the owner input it names), and put it in this file. "Gate: standard" means `./scripts/check.sh` green (§3.4); "+PG" means also the four PostgreSQL suites (§3.2); "+soak" means `scripts/channel_soak.sh --scratch-database --duration 180s` ends with `PURGATORY channel soak OK`.

### 6.L Leftovers from Phases 0–3

Do these before Phase 4. They are ordered so the tooling ones come first.

#### L-01 Scratch database bootstrap and migrate command — S

- **Goal.** One in-repo command that bootstraps or migrates a database whose name is not `Purgatory_dev`, so soaks and load runs need no scratch crate.
- **Prerequisites.** None.
- **Read.** `apps/server/src/main.rs` (`database_admin_command`), `crates/persistence/src/admin.rs` (`LOCAL_DEV_DATABASE`, `DatabaseAdminRequest`), `crates/persistence/src/service.rs` (`bootstrap_from_env`), `crates/persistence/src/postgres.rs` (`bootstrap`, `connect_prepared`, `refuse_reserved_database`).
- **Touch.** `apps/server/src/main.rs` (new flag), or a new bin in `tools/` if the server should not grow; docs `POSTGRESQL_LOCAL_RUN.md`, this plan §3.2.
- **Decided.** It must refuse `Purgatory_dev` (any case), it reads the same env vars as the server (`PURGATORY_DATABASE_URL`, optional `PURGATORY_DATABASE_MIGRATION_URL`, `PURGATORY_DATABASE_SCHEMA`, `PURGATORY_DEPLOYMENT_ID`), it never prints URLs (`redact_connection_text`). Recommended flag: `purgatory-server --database-bootstrap-scratch`. No ADR needed (tooling).
- **Steps.** Add the flag in `database_admin_command`; call `PersistenceService::bootstrap_from_env()`; ask the server `SELECT current_database()` and refuse `purgatory_dev` case-insensitively before writing; print `PURGATORY database bootstrapped schema=<schema> deployment=<id>`.
- **Second run (verified 2026-12-13).** `bootstrap_from_env()` on an already bootstrapped database first applies pending migrations and grants, then fails with `Conflict { reason: "database is already bootstrapped" }` (that is what made the scratch crate panic on a second run). The new command must treat exactly that conflict as success, as the existing `--database-create` does (`crates/persistence/src/admin.rs` maps it to `AdminOutcome::AlreadyInitialized`): print `PURGATORY database already bootstrapped; migrations and grants are current`, exit 0. Any other error stays an error. Do not make a bootstrapped database a silent no-op for the migration step: the command is also how an operator brings an existing database forward, until L-19 splits that out.
- **Pitfalls.** `bootstrap` with a migration URL requires distinct runtime and migration roles. Do not let the Hub's dev-runtime process list (`crates/dev_runtime/src/process.rs` lists the `--database-*` flags) treat the new flag as a Hub flag unless intended.
- **Tests.** Unit test that the name guard refuses `Purgatory_dev` / `PURGATORY_DEV`; PostgreSQL test (`--ignored`) that it bootstraps an empty database, and that a **second run exits success with the "already bootstrapped" notice after applying any pending migration** (test it on a database whose `schema_migrations` lacks the newest migration), not that it is a no-op.
- **Gate.** Standard +PG; then bootstrap a fresh database with the new flag and run the soak once (+soak).
- **Record.** Phase 3 leftovers section in the progress doc; replace the scratch-crate recipe in §3.2.

#### L-02 CI: validate the workflow and add the auth PostgreSQL test — S (owner needed to run CI)

- **Goal.** The merged `.github/workflows/quality.yml` is valid and its PostgreSQL job runs all four suites.
- **When CI runs (checked in the file).** The workflow triggers only on a **push to `master` or `DEV`**, a **pull request into `master` or `DEV`**, or `workflow_dispatch`. Pushing `feat/mmo-overhaul` on its own does **not** start it. To get a run before the merge: open a pull request from the branch into `DEV` (CI runs on the PR), or start it by hand with `workflow_dispatch` on the branch (GitHub offers manual runs only for a workflow file that exists on the default branch). Both need a push and an owner decision (Q2).
- **Read.** `.github/workflows/quality.yml`.
- **Touch.** Same file.
- **Steps.** Add a step `cargo test --locked -p purgatory-auth postgres -- --ignored --nocapture --test-threads=1` to job `postgres_12a` (verified missing at `3add486`). Validate the YAML locally (`python3 -c "import yaml,sys; yaml.safe_load(open(sys.argv[1]))" .github/workflows/quality.yml` if PyYAML is installed, or `actionlint`). Running CI needs a push and a pull request or a manual dispatch (see "When CI runs"): **ask the owner** (Q2).
- **Tests / Gate.** YAML parses; standard gate unaffected.
- **Record.** Phase 0 "Unverified" follow-up.

#### L-03 Port clash: Director and DEV_ADMIN both default to 7790 — S

- **Goal.** A Hub-started channel with a DEV_ADMIN token and a World Director can run on one machine; several channels with DEV_ADMIN do not fight for one port.
- **Read.** `crates/common/src/dev_admin.rs` (`DEFAULT_DEV_ADMIN_PORT` = 7790), `apps/world_director/src/config.rs` (`DEFAULT_BIND` = `127.0.0.1:7790`), `apps/server/src/network/dev_admin.rs`, `crates/dev_runtime/src/session.rs`, `scripts/start_world.sh`, `scripts/channel_soak.sh`.
- **Decided / ADR.** Changing a default port is an operator-visible change; record it as an amendment to ADR-0082 (or ADR-0085). Recommended: keep DEV_ADMIN at 7790 (the Hub already uses it) and move the Director default to **7791**, updating both scripts, `world_link` callers, tests and README.
- **Steps.** Change the constant, grep every `7790` (`grep -rn 7790 apps crates tools scripts docs README.md`), update. Optionally derive DEV_ADMIN port from the channel id when `PURGATORY_CHANNEL_ID` > 1.
- **What binds when.** DEV_ADMIN's port is read from `PURGATORY_DEV_ADMIN_PORT` (default 7790) and the listener opens **only** in a `dev-admin` build **and** when `PURGATORY_DEV_ADMIN_TOKEN` holds a valid token (at least 32 bytes); without the token it prints `DEV_ADMIN disabled` and binds nothing. So the clash needs a token, and `scripts/start_world.sh` and `scripts/channel_soak.sh` (no token) do not trigger it today. A Hub-launched channel with a token does. Any fix must keep the token gate. Several channels with a token on one host each need their own `PURGATORY_DEV_ADMIN_PORT` (and, as for every channel, their own `PURGATORY_BIND_ADDR` and `PURGATORY_METRICS_PORT`, §3.5).
- **Pitfalls.** Tests in `apps/auth/src/config.rs` and `apps/server/src/network/channel.rs` use `7790` literally.
- **Tests.** Existing config tests updated; a test that the Director default differs from `DEFAULT_DEV_ADMIN_PORT`.
- **Gate.** Standard +soak.
- **Size.** S.

#### L-04 Shipping client tests — S/M

- **Goal.** Run the shipping client's tests in the gate.
- **Read.** `scripts/check.sh` comment on `client-shipping`; `apps/client/src/ui_panel.rs` test `settings_v2_assets_resolve_by_logical_name`.
- **Steps.** Run `cargo test --locked -p purgatory-client --no-default-features` and see what fails today (not re-checked after the merge). Find the root cause of each failure (likely an asset lookup that only exists with `dev-diagnostics`). Fix the code or gate the test with `#[cfg(feature = ...)]` only if the behaviour really is development-only. Add a gate step `client-shipping-tests` to `check.sh`, `check.ps1` and `apps/dev_hub/src/ui/gate_pipeline.rs` with the same id.
- **Pitfalls.** Do not weaken the test to get green. The three gate lists must match.
- **Gate.** Standard (now 16 steps). `.cursor/rules/30-testing-and-quality.mdc` said "16 steps" while `check.sh` had 15; it was corrected to 15 on 2026-12-13. When this task adds the step, change the rules file to **16** in the same commit.
- **Size.** S if the failure is one test, M otherwise.

#### L-05 Reconnect-hold drop guard (review commit `2344504`) — S (code done 2026-12-13; one limit open)

- **Status.** The guard is ported: `ReconnectThaw` in `apps/server/src/network/handshake.rs` (a drop guard in `activate_owned_character` that sends `CompleteReconnectStop { saved: false }` if the task dies after the freeze reply), `GameplayTx::try_thaw_reconnect` in `gameplay.rs`, test `a_reconnect_task_dropped_after_the_freeze_reply_thaws_the_old_session`. **What is still open:** if the drop comes after the save committed, the thawed binding does not adopt the saved revision (the guard cannot know the outcome); its next durable command hits a revision conflict and the character relogs in. The bounded loss is documented in `PHASE_12B_LIFECYCLE.md`. Closing it means carrying the save outcome into the guard (below). The text that follows is the original task.
- **Goal.** If the reconnecting task is dropped after reading the freeze answer and before `CompleteReconnectStop`, the old binding must not stay frozen until its connection ends.
- **Read.** Progress doc, merge table row `2344504`; `apps/server/src/network/handshake.rs` (`activate_owned_character`), `gameplay.rs` (`freeze_for_reconnect`, `complete_reconnect_stop`), test `a_dropped_freeze_reply_thaws_the_old_session`.
- **Decided.** A drop guard that sends `CompleteReconnectStop { saved: false }` when dropped un-defused. **Pitfall from the merge notes:** a thaw after a committed save must adopt the saved revision, so the guard must carry the save outcome once the save has committed (or send `saved: true` with the revision).
- **Tests.** Paused-time test that drops the task between the two steps and asserts the binding thaws (and adopts the revision when the save committed).
- **Gate.** Standard +PG.

#### L-06 F5 reconnect against PostgreSQL — S

- **Goal.** Prove the full same-process reconnect path (freeze, save under the old lease, remove, supersede) through `activate_owned_character` against PostgreSQL.
- **Read.** `apps/server/src/network/durable_12c_tests.rs` (pattern of `postgres_12c_*` tests), ADR-0076.
- **Tests.** `postgres_12c_reconnect_saves_under_the_old_lease_before_superseding`: live character with a changed state, second login of the same account, assert the snapshot committed under generation g, the new session runs at g+1, no item moved.
- **Gate.** Standard +PG (`postgres_12c` count goes to 23).

#### L-07 Manual smokes on Windows and in a window — M (owner's machine)

- **Goal.** Close the "not run in a window" items: Hub-launched DEV_ADMIN token and Server Commands; login screen with an account; channel change, loading dialog and `C` picker; `scripts/check.ps1`.
- **Steps.** Windows: run `./scripts/check.ps1`; start the server from the Hub and use Server Commands. macOS: set up the environment below, run `scripts/start_world.sh --channels 3`, register an account through the client, log in, press `C`, change channel twice, log out.
- **Environment for the macOS world (verified by reading `scripts/start_world.sh` and `apps/auth/src/main.rs`; the script itself was not run).**
  1. Use a **§3.2 scratch database**, bootstrapped: export `PURGATORY_DATABASE_URL`, `PURGATORY_DATABASE_SCHEMA=purgatory_game`, `PURGATORY_DEPLOYMENT_ID` and run `check_scratch`. **Never rely on `config/local/database.env`**: it points at `Purgatory_dev` (deployment `purgatory-dev`), and the server and auth service fall back to it when `PURGATORY_DATABASE_URL` is unset.
  2. Create the auth signing key once, then export both halves. `start_world.sh` builds `purgatory-auth` and starts it **only if `PURGATORY_AUTH_SIGNING_KEY_FILE` is set**, and it **never generates the key and never exports `PURGATORY_AUTH_PUBLIC_KEYS`**:

     ```sh
     cargo build --locked -p purgatory-auth
     target/debug/purgatory-auth --generate-key "$HOME/.purgatory-auth-test.pem"    # prints PURGATORY_AUTH_PUBLIC_KEYS=<key id>:<key>; mode 0600, not in the repository
     export PURGATORY_AUTH_SIGNING_KEY_FILE="$HOME/.purgatory-auth-test.pem"
     export "$(target/debug/purgatory-auth --public-key | grep '^PURGATORY_AUTH_PUBLIC_KEYS=')"
     ```

     `--public-key` needs `PURGATORY_AUTH_SIGNING_KEY_FILE` in the environment. Without `PURGATORY_AUTH_PUBLIC_KEYS` a channel cannot verify session tokens, so account logins fail even though the script starts everything. Use the same deployment id for the channels and the auth service: the token's audience is the deployment id.
  3. `PURGATORY_DEPLOYMENT_ID` must be exported to the channels as well (the same value as in step 1). The script exports the Director variables and a per-channel `PURGATORY_BIND_ADDR` and `PURGATORY_METRICS_PORT` itself.
  The key generation and `--public-key` calls were run on 2026-12-13 (the key is written with mode 0600 and the public key is 46 characters); the world start was not.
- **Record.** A dated smoke table in the progress doc (what was clicked, what was seen). Screenshots stay out of Git unless the owner wants them.
- **Stop and ask** if any step shows a different behaviour than the progress doc describes.

#### L-08 Phase 1 gate from two remote machines — M (needs hardware)

- **Goal.** 300 bots from two other machines over a real network against one channel; tick p99 ≤ 25 ms; no observer starved.
- **Prerequisites.** Two machines; the server reachable on UDP 5001; TLS: bots skip verification (test tool), but the server must listen on a non-loopback address (`PURGATORY_BIND_ADDR=0.0.0.0:5001`).
- **Steps.** Use the Phase 1 run commands (progress doc) on a **§3.2 scratch database**. (1) Provision the logins with the **psql recipe in §3.3**: `purgatory-server --database-add-user` works on `Purgatory_dev` only, so it is not an option here. (2) Give **each machine its own `--run-id`** (for example `m1` and `m2`; at most 8 characters of `[a-z0-9_]`) and `--count 150`, so the two machines log in as different characters (`r<run-id>.NNNN`), and provision both run ids. (3) Point each bot machine at the channel with `--server <address>:5001`. (4) Before each run, reset health with the guarded §3.3 statement for each run id, then wait 75 s; collect `tick_histogram.json` and use `python3 tools/tick_histogram_window.py <artifacts> --from 20 --to 120`.
- **Decided.** Can be folded into P9-02 if the owner prefers (Q19).

#### L-09 Bot drains every ready control frame — S

- **Goal.** The load bot reads all ready control frames per tick, not one, so a control burst cannot rebuild the receive-buffer backlog that caused the Phase 1 disconnects.
- **Read.** `tools/bot_client/src/session.rs` (`poll_control`), `tools/bot_client/src/stream_reader.rs`, ADR-0078.
- **Pitfalls.** This changes what the load gate measures; run the 300-bot comparison before and after and record both.
- **Tests.** Unit test with several queued frames.
- **Gate.** Standard; one 300-bot run.

#### L-10 Client keeps the refresh token — S/M

- **Goal.** The client signs in once and uses `/v1/refresh` for later connections instead of asking for the password again.
- **Read.** `apps/client/src/network/auth_client.rs`, ADR-0079 amendment; `apps/auth/src/api.rs` refresh handler.
- **Decided.** Keep the refresh token in memory only (no disk) unless the owner wants "remember me" (Q20).
- **Pitfalls.** A refresh token is rotated on each use; reuse revokes the session. Never log it (`signed_in_debug_hides_the_token` pattern).
- **Tests.** Client unit tests for rotation and for a revoked session falling back to the login screen.

#### L-11 Run the 1-hour channel soak — S (70 min wall time)

- **Goal.** Meet the Phase 3 gate's duration.
- **Prerequisites.** L-01 (or the §3.2 workaround); an idle machine; the owner's go-ahead (it was deferred).
- **Command.** `caffeinate -dims scripts/channel_soak.sh --scratch-database --duration 60m`
- **Expected.** `PURGATORY channel soak OK: 0 items duplicated or lost, 0 leases left`. About 9,000 changes at 18 bots (scaled from the 12 min run; an estimate). p95 ≤ 2 s (target); compare with 29.8 ms.
- **Record.** A row in §5 and in the progress doc; tick p99 of each channel from the `PURGATORY channel stats` and histogram lines.

#### L-12 Chaos run through the script — S

- **Goal.** `--kill-channel` passes when the world recovers without item loss.
- **Read.** `scripts/channel_soak.sh` (the Python result check), `tools/bot_client/src/channel_soak.rs` (where `login_failures`, `ticket_failures`, `errors` are counted).
- **Decided.** Under `--kill-channel`: allow `login_failures`, `ticket_failures` and `errors` whose keys are expected after a kill (Occupied, connection timeout to the killed channel; read the keys from a real run's `soak.json` before writing the list), and **require** `recoveries > 0` and `transfers > 0` after the restart. Everything else stays strict.
- **Steps.** Run `scripts/channel_soak.sh --scratch-database --duration 200s --kill-channel 2 --kill-at 30` once **before** changing the check to capture the error keys; change the check; run again.
- **Tests.** The two runs above; plus a run without `--kill-channel` to show the strict path is unchanged.
- **Stop and ask** if any unexpected error key appears or the ledger differs.

#### L-13 Attribute the post-merge p95 tail — S

- **Goal.** Find whether the merge made channel changes slower.
- **Steps.** On an idle machine (load average under 2), run the 180 s soak three times on `3add486` and three times on `b376626` (the last pre-merge commit; build it in a separate worktree). Compare p50/p95/p99. If the merged build is slower, bisect by commit between `b376626` and `3add486` on the server side (the soak bot does not use `stream_reader.rs`, so swapping the bot reader is not a variable). Record the database host: a non-loopback host forces TLS (`cfa938b`) and costs every database round trip more, which the two post-merge runs may have had.
- **Record.** The six runs in §5 and the progress doc. **Stop and ask** if the merged server (not the bot) is slower.

#### L-14 Account login channel change, live — S

- **Goal.** Prove a channel change after an account (session token) login, end to end, against PostgreSQL.
- **Read.** `apps/server/src/network/auth.rs`, `persist.rs` (`admit_session_token`), ADR-0083.
- **Steps.** Either extend the soak bot with a token mode (shares work with P9-01) or write an `#[ignore]` PostgreSQL test that registers an account, logs in, admits a session token, changes channel through a fake Director and admits the ticket on a second owner.
- **Tests.** `postgres_12c_account_channel_change_admits_the_ticket_once`.

#### L-15 Director restart during a soak — S

- **Placeholder — write a full task spec (and ADR/owner input) before starting.**
- **Goal.** Show channels keep running and changes resume after a Director restart.
- **Steps.** Add `--kill-director-at S` to `scripts/channel_soak.sh` (kill -9, restart after 3 s); expected: refusals during the gap, ledger identical.
- **`TransferFailed` is allowed, bounded.** A request that is in flight when the Director dies can leave the move done and the answer lost; the source then renews, gets `LeaseLost`, closes the client with `TransferFailed`, and the bot logs in again (that is a **recovery**). So accept `transfer_failed_disconnects` **up to the `recoveries` count** (each one is matched by a recovery), with an **identical ledger**; more `TransferFailed` than recoveries, or any ledger difference, fails. **The script's check must be relaxed for this mode:** today it fails any run with `transfer_failed_disconnects != 0` unless `--kill-channel` is given (the `kill_channel == 0` condition in the Python result check in `scripts/channel_soak.sh`), so a `--kill-director-at` run would fail as written.

#### L-16 Heartbeat stop against a live expired generation — S

- **Placeholder — write a full task spec (and ADR/owner input) before starting.**
- **Goal.** Prove `heartbeat_loop` stops and the Director marks the channel down when a real generation is lost (e.g. by stopping the channel's PostgreSQL connection or advancing time past `CHANNEL_GENERATION_EXPIRY`).
- **Read.** `apps/server/src/network/channel.rs` (`heartbeat_loop`), test `heartbeats_stop_once_the_channel_generation_is_lost`.

#### L-17 Private-instance `busy` test — S

- **Placeholder — write a full task spec (and ADR/owner input) before starting.**
- **Goal.** Test that `freeze_for_transfer` refuses a player at a non-default `InstanceId`.
- **Read.** `gameplay.rs` `freeze_for_transfer`; tests that already build an address with `InstanceId::from_raw(2)` (`gameplay.rs`, `snapshot.rs`).
- **Tests.** `a_player_in_a_private_instance_cannot_change_channel`.

#### L-18 Merge to `DEV` — owner decision

- **Goal.** Land the overhaul on `DEV`.
- **Prerequisites.** Owner decision (Q2); L-02 run on CI; L-07 smokes; L-11 if the owner wants the 1 h gate first.
- **Pitfalls.** Existing databases need migration 6 before a Phase 3 server starts, and nothing applies it at server start (migrations run only in the bootstrap path): use the operator migrate command of **L-19** (until then, a bootstrap run on the existing database applies pending migrations before it reports "already bootstrapped"; do that on a copy first). Development databases created before Phase 2 have characters without `account_id` (development logins still work). Write the migration note in the merge commit.

#### L-19 Operator migrate command for an existing database — S

- **Goal.** One in-repo command that brings an **existing** game database forward (apply pending migrations and re-apply runtime grants) without touching its data and without the "already bootstrapped" conflict. Needed by P4-03 and P4-08 (new migrations on a database that is already in use) and by L-18 (existing databases need migration 6).
- **Prerequisites.** L-01 (shares the connection and refuse-`Purgatory_dev` code; do both in one place).
- **Read.** `crates/persistence/src/postgres.rs` (`MIGRATIONS`, `connect_prepared`, `grant_runtime`), `crates/persistence/src/service.rs`, ADR-0073 (roles: owner/migration role versus runtime role).
- **Decided.** Recommended flag `purgatory-server --database-migrate`: connects with the migration URL if set (otherwise the runtime URL), applies pending migrations in order, re-applies grants, prints `PURGATORY database migrated schema=<schema> applied=<n> current=<version>`; refuses a database that is not bootstrapped (nothing to migrate) and never creates one. Unlike L-01's bootstrap flag it **may be used on a real database**, so it must print what it will apply and stop on a body mismatch with the build (the byte-for-byte rule, §3.5). Whether it may run on `Purgatory_dev` is an owner decision; the default is to refuse it like the other scratch tools. No ADR needed for the command itself; the migrations it applies carry their own.
- **Tests.** PostgreSQL (`--ignored`): a database at migration N-1 is migrated to N with its rows intact; a second run applies nothing and exits 0; an un-bootstrapped database is refused; a tampered migration body is refused.
- **Gate.** Standard +PG.

#### L-20 Final-review leftovers in the reconnect exit path — S

Found by the last review on 2026-12-13 (fix commit `751e8a2`). None is a data-loss bug; each needs a test before and after.
1. **Supersede with a full old queue reports `ServerShutdown`.** In `apps/server/src/network/handshake.rs`, the `replication_closed` arm closes the old connection with `ServerShutdown` when the 16-slot interact queue was full at supersede time, because the `AlreadyConnected` notice is still waiting in `supervise_supersede`. Fix: when the arm finds no queued notice, keep reading the interact channel (bounded by `SUPERSEDE_DELIVERY_TIMEOUT`) until a `Disconnect` arrives or the channel ends. Test with a real replication pipe and a full queue (the existing `held_reconnect_with_a_full_old_queue_delivers_the_close_last` enters with `replication: None` and cannot see this).
2. **`ReconnectThaw` does not adopt a committed save.** If the reconnecting task is dropped after `save_leased` returned `Ok`, the thawed binding keeps the old revision, and equip, pickup and drop are refused as `StateBlocked` until the player logs in again. Fix: record the saved revision in the guard and thaw with it, as `complete_transfer_stop(.., Some(saved_revision))` does. Correct `docs/PHASE_12B_LIFECYCLE.md` and the progress doc, which understate this.
3. **The thaw carries no freeze token.** `reconnect_frozen` is shared with `freeze_for_transfer`, so in a microsecond window a stale guard thaw could clear a newer freeze. Fix: give each freeze a token and only thaw on a matching token.
4. **Bot `session.rs` doc** says the server sends `Malformed` with detail `identity`; only the `#[cfg(test)]` legacy path does. Fix the comment and test.

Gate: `./scripts/check.sh`, the server PostgreSQL suite (§3.2), and a 180 s `scripts/channel_soak.sh --scratch-database` run (none has run since `751e8a2` changed the connection exit path).

### 6.4 Phase 4: persistence at world scale

Goal of the phase: the durable layer stops being a single-threaded, single-lock bottleneck for N channel processes. **Gate:** ≥ 2,000 durable commits per second sustained against a release-configured PostgreSQL with N channels' worth of load; a restore drill recorded; soak green.

Start with P4-01 (measure) and P4-02 (ADR); the rest depends on them.

#### P4-01 Durable commit benchmark — M

- **Goal.** A repeatable number for durable commits per second before changing anything.
- **Read.** `crates/persistence/src/service.rs` (`commit_durable` and friends), `postgres.rs` (`apply_command`), `apps/server/src/network/persist.rs`.
- **Touch.** New `#[ignore]` benchmark test in `crates/persistence/src/postgres_tests.rs` **or** a new bin `tools/persist_bench` **(new)** (workspace member). Recommended: a bin, so it can run with N threads, each with its own `PersistenceService` and its own channel claim, mixing commands like the game (equip/move 70 %, `place_new` 10 %, saves 20 %).
- **Decided.** Measure on a scratch database only. Report commits/s, p50/p95/p99 latency per command kind, and lock waits (`pg_stat_activity` sampling or `log_lock_waits`).
- **Pitfalls.** Each thread needs its own character lease and channel generation, or the fencing will (correctly) refuse its writes. `fsync` and `synchronous_commit` settings change the number by an order of magnitude; record them (`warn_durability` prints a warning when durability is off).
- **Gate.** Standard +PG; one recorded benchmark at 1, 3 and 8 threads.
- **Record.** New "Phase 4" section, "Baseline" table.

#### P4-02 ADR-0085: item id allocation and the durable lock — M (ADR first)

- **Goal.** Decide how ids are allocated so durable commands that do not create items take no global lock.
- **Facts (verified at `3add486`).** `apply_command` in `crates/persistence/src/postgres.rs` takes `SELECT ... FROM durable_meta WHERE key = 'next_item_instance_id' FOR UPDATE` **for every durable command**, whether or not it creates items. `place_new` then advances the same counter. `reserve_item_ids` advances it too and records the range in `item_id_reservations` with channel and generation. So all durable commands of all channels serialize on one row.
- **Options.** (a) **Recommended:** id blocks recorded in `item_id_reservations` (already exists), allocated from a PostgreSQL sequence of block numbers; `place_new` spends ids from the process's open block held by the persistence worker; commands without `place_new` stop locking `durable_meta`. (b) A plain PostgreSQL sequence for every id (`nextval` per item): simplest, but reserved-range fencing per generation needs rework. (c) UUID/ULID: rejected, `ItemInstanceId` is a `u64` on the wire (8 bytes in v23 `Equip`) and in the schema (`int8send`).
- **First step before choosing.** Find out **why** every command locks the row. It may be the lock-ordering that prevents deadlocks between commands touching the same characters and items. If it is, the ADR must name the new lock order (for example: characters by id ascending, then items by id ascending). **Stop and ask** if the reason cannot be established.
- **Record.** ADR-0085 with Decision, Reason, Rejected, Consequences.

#### P4-03 Implement id blocks (after ADR-0085) — L

- **Read.** ADR-0085, `postgres.rs` (`reserve_item_ids`, `apply_command`, the `place_new` writer, `read_next_item_id`), `lifecycle.rs` (`lock_live_channel`), `apps/server/src/network/mod.rs` (`spawn_id_replenish`), `durable_owner_methods.rs` (`manifest_reserved_drop`).
- **Touch.** New migration `crates/persistence/migrations/0007_item_id_blocks.sql` **(new)** (sequence, its start above the current `next_item_instance_id`), `MIGRATIONS` list, `grant_runtime` (`USAGE` on the sequence), `postgres.rs`, `service.rs`.
- **Pitfalls.** Issued or retired ids are never reused; gaps are valid. A crash wastes the rest of a block (fine). A later channel generation must not spend an earlier generation's block. The soak script's `SEED_SQL` advances `durable_meta.next_item_instance_id` directly: update it to the new allocator in the same change, or the soak will mint colliding ids. The migration must keep existing rows and the existing counter.
- **Tests.** PostgreSQL: two channels mint concurrently without collisions; a stale generation cannot spend a block; a command without `place_new` does not block on another channel's open transaction (use two connections and `lock_timeout`); migration 7 keeps existing items and starts above the old counter.
- **Gate.** Standard +PG +soak; P4-01 benchmark rerun and compared.
- **Persistence Impact note** required.

#### P4-04 Renewal lane — M

- **Goal.** Lease renewal and channel generation renewal cannot be starved by saves or slow commands. (A starved renewal stops a whole channel.)
- **Read.** `persist.rs` (`run_worker`, `renew_lease`, `renew_channel` handle methods), `handshake.rs` (renewal timer using `CHARACTER_LEASE_RENEWAL`), `mod.rs` (channel renewal timer using `CHANNEL_GENERATION_RENEWAL`), `crates/persistence/src/lifecycle.rs` (`renew`, `renew_channel`).
- **Decided / ADR.** ADR-0086 (worker topology, shared with P4-05). Recommended: a second thread with its **own** PostgreSQL connection that serves only `renew_lease` and `renew_channel`; everything else stays on the main worker. Renewals are compare-and-sets on the generation, so running them on another connection is safe.
- **Amendments this needs.** **ADR-0070** (the PostgreSQL client stays on the persistence worker: a second thread and connection per channel changes that topology and the connection count per process) and **ADR-0071** (lease expiry 60 s and renewal every 10 s, and the rule that a same-process reconnect takes the next generation only after the old save commits: renewal moving to its own connection must keep both true; state the deadline the lane promises). List both in the ADR-0086 text.
- **What the lane does not fix.** It removes **queueing behind saves** in the worker's single command queue. It does **not** remove **row-lock waits inside PostgreSQL**: `renew` first takes `FOR UPDATE` on the character's lease row (`lock_lease`), and `renew_channel` updates the `channel_generations` row, which every ground-drop write holds `FOR UPDATE` through `lock_live_channel`. A renewal on the lane connection still waits behind a transaction on the main connection that holds that row. Give the lane statements a `lock_timeout` (shorter than the renewal margin) and test the blocked case; do not claim "cannot be starved" without it.
- **Pitfalls.** `release` must stay ordered after the final save, so keep release on the main worker. The unclear-Director path in `change_channel` uses one renewal to learn whether the lease moved; it must still go through the lane and get a definite answer. Opening a second connection doubles connections per channel; check `max_connections` for N channels.
- **Tests.** A test that a stalled main worker (blocked command) does not delay renewal past its deadline (paused time + scripted persistence, pattern in `channel.rs` tests); PostgreSQL test that renewals on the lane connection fence correctly after `move_lease`.
- **Gate.** Standard +PG +soak.

#### P4-05 Persistence worker pool — L (after P4-04, ADR-0086)

- **Goal.** Saves and durable commands for different characters run in parallel.
- **Amendments this needs.** **ADR-0070** (one persistence worker and its connection per channel process becomes K workers) and **ADR-0071** (with K workers the ordering "a reconnect takes the next generation only after the old save commits" must hold **across** workers: the save goes to the character's worker, admission to worker 0, so admission has to wait for that worker's save to commit; say how). List both in ADR-0086.
- **Decided (recommended in ADR-0086).** K workers (start with 4), each with its own connection; commands for one character always go to the same worker (hash of `CharacterId`), so per-character order and revision checks are unchanged; channel-scope operations (claim, id reservation, admission, roster) stay on worker 0.
- **Pitfalls.** `SharedSaveState` coalescing is per worker today; keep "latest per character" correct across the shard function. A durable command that touches **two** characters (trade, mail in Phase 7) breaks the "one character, one worker" rule: route it to the worker of the lower `CharacterId` and lock both rows in id order inside one transaction. Shutdown must drain every worker before releasing leases (`PURGATORY_PERSISTENCE_SHUTDOWN_TIMEOUT_MS`).
- **Tests.** Order preserved per character under interleaving; shutdown drains all; PostgreSQL concurrency test.
- **Gate.** Standard +PG +soak; benchmark rerun.

#### P4-06 Prepared statements — M

- **Goal.** Hot SQL is prepared once per connection.
- **Read.** `postgres.rs` (every `client.query` / `tx.execute` with a literal string in the save and command paths).
- **Steps.** A small per-connection statement cache keyed by a `&'static str` (the sync `postgres` crate has `Client::prepare`; there is no built-in cache). Reconnect (`ensure_connection`) must clear the cache.
- **Tests.** Existing PostgreSQL suites; a reconnect test that the cache is rebuilt.
- **Gate.** Standard +PG; benchmark rerun (record the difference, even if small).

#### P4-07 Write-behind policy — S (ADR first; may need the owner)

- **Placeholder — write a full task spec (and ADR/owner input) before starting.**
- **Goal.** Decide what is saved on a cadence versus synchronously.
- **Facts.** Positions are not durable (ADR-0044; a channel change lands at the map's restore point). `current_health` is durable (migration 4). Items, facts and grants are synchronous durable commands.
- **Recommended.** Keep ADR-0044; keep items, currency, quests synchronous; save health and other non-economic state on the existing snapshot path at a fixed cadence only if P4-01 shows saves dominate. Write an ADR only if something changes. **Ask the owner** if positions should become durable (Q21).

#### P4-08 Dedicated auth database role — M (ADR first)

- **Goal.** Close the ADR-0079 residual risk: today a compromised game server can insert sessions and refresh tokens and read password hashes.
- **Read.** ADR-0079 amendments, `crates/persistence/src/postgres.rs` (`grant_runtime`), `crates/persistence/src/accounts.rs`, `apps/auth/src/main.rs` and `config.rs`.
- **Decided (recommended; amend ADR-0079).** A third role: auth role writes `accounts`, `account_sessions`, `refresh_tokens`; the game runtime role keeps `SELECT` on what admission reads and `INSERT, DELETE` on `consumed_session_tokens`, and loses `SELECT` on password hashes (column-level grant). Auth reads a new variable, for example `PURGATORY_AUTH_DATABASE_URL` **(new; name to confirm in the ADR)**.
- **Pitfalls.** Grants are revoked and re-granted at each bootstrap; existing deployments narrow on the next bootstrap. `register_account` is `SECURITY DEFINER`; check its owner. Tests `runtime_role_registers_accounts_and_characters_name_their_account` will change: split into runtime-role and auth-role tests.
- **Gate.** Standard +PG; rerun the pentest rows about the runtime role.

#### P4-09 Auth service connection pool — S

- **Goal.** `apps/auth` stops using one database connection behind a mutex.
- **Read.** `apps/auth/src/api.rs` (state and store access), `apps/auth/src/main.rs`.
- **Steps.** A fixed pool of N synchronous connections served by blocking tasks (`tokio::task::spawn_blocking`), N from config. No new dependency unless an ADR allows one.
- **Pitfalls.** The login attempt runs as its own task to completion (re-review fix); keep that. The argon2 concurrency cap (4) stays independent of the pool.
- **Tests.** Concurrent logins do not serialize on one connection (timing-tolerant); existing auth suite.

#### P4-10 Recovery after a channel crash and open Phase 1 costs — M

- **Goal.** Players of a killed channel are not locked out for up to 60 s.
- **Options (ADR first, amend ADR-0083).** (a) **Recommended:** an operator command `purgatory-server --release-channel N` (or a Director endpoint) that, after confirming channel N's generation is not renewed, expires its generation and every lease with `holder_channel = N`. (b) Shorter lease expiry (more renewal traffic; less margin for a slow worker).
- **Amendments this needs.** **ADR-0083** (operator release) and **ADR-0071** (the lease expiry that makes a dead channel's leases usable after 60 s is the contract this command shortens; record what the command may skip and what it may not). Option (b) amends **ADR-0071** directly (expiry and renewal values).
- **Pitfalls.** Releasing a live channel's leases would let two processes write one character; the command must first prove the generation is dead (not renewed for longer than the renewal interval) and fence it.
- **The proof of "dead" is weaker than it sounds.** "Not renewed for longer than the interval" is a statement about time, not about the process: a channel that is paused (stopped, a frozen VM, a long stall) or cut off from PostgreSQL stops renewing but is **alive** and can resume. The command can only fence its **durable** writes (the generation compare-and-set makes every later write fail with `LeaseLost`); it cannot stop the live process from continuing to simulate, accept players and hold unsaved state until it notices. So a false "dead" costs that channel's unsaved non-durable state and gives the players a double-play window, not item loss, **provided** the fencing holds. Record this in the ADR, require an operator confirmation that the process is really gone (or stopped by the operator) before the command runs, and keep the risk row in §10.
- **Also in this task (separate commits, measure first):** `InterestFanoutIndex::clear_observer` is O(subjects); NPC contact damage checks every player in the world; one known-set budget is shared by NPCs and players. Change only with a 300-bot before/after run.

#### P4-11 Backups, PITR and a restore drill — M (owner input: Q10)

- **Goal.** A rehearsed restore (an open Phase 12 exit item).
- **Touch.** New `docs/POSTGRESQL_BACKUP_RESTORE.md` **(new)**; a script `scripts/pg_restore_drill.sh` **(new)** for a scratch cluster (`initdb` on a temp dir and port, WAL archiving, `pg_basebackup`, write rows, restore to a point in time, compare the item ledger with the §5 queries).
- **Gate.** The drill's ledger matches; timings recorded.
- **Stop and ask** before applying any of this to a real deployment.

### 6.5 Phase 5: social layer

Goal: chat, whisper, party, friends, presence and a basic guild shared across channels. **Gate:** a 2,000-bot chat load test across 3+ channels; party members on different channels see each other's status; moderation tools work.

#### P5-01 ADR: social service and the cross-channel bus — M (ADR first; owner may weigh in)

- **Context.** ADR-0082 chose HTTP for the Director link and rejected NATS "for a few messages per second", saying to revisit for the Phase 5 social fan-out. Chat is many-to-many and needs push from a social service to every channel, which polling HTTP does not do well.
- **Options.** (a) **Recommended for the first version:** `apps/social` (axum, like `apps/auth` and the Director), loopback-first, service token, with channels holding one long-lived HTTP/1.1 streaming response each for pushes (no new infrastructure). (b) NATS via `async-nats` (a new service and dependency; best for many hosts). (c) PostgreSQL `LISTEN/NOTIFY` (rejected in ADR-0082 for request/reply; payloads are not durable and capped).
- **Also decide.** Where presence lives (the Director already answers `GET /v1/presence/{login}` from lease rows); what is durable (friends, guild, mutes: yes; chat lines: no, or a retention window — owner Q22); rate limits.
- **Pitfalls.** Off-loopback links need TLS (same open item as the Director, P8-05).

#### P5-02 Protocol v38: chat and presence messages — M

- **Goal.** Client ↔ channel messages for chat (say, world, party, guild, whisper), system notices and presence changes.
- **Read.** `crates/protocol/src/channel.rs` (a recent, small module to copy), `message.rs`, `version.rs`, `wire_golden.rs`, [`PROTOCOL.md`](PROTOCOL.md).
- **Decided.** New module `crates/protocol/src/chat.rs` **(new)**; tags from 53 up; text is UTF-8 with a byte cap (recommend 256) and a channel kind byte; the server fills sender identity (never the client).
- **Steps.** Types, encode/decode with bounds, `PROTOCOL_VERSION` 38, goldens `chat_messages_v38_match_golden_bytes`, bounds test, rename `current_protocol_version_is_37` → `_38`, PROTOCOL.md "Version" paragraph.
- **Pitfalls.** All §3.5 protocol rules; client, server and both bot binaries must build at v38.
- **Gate.** Standard. VERSION stays until the phase docs commit.

#### P5-03 `apps/social`: chat routing and whisper — L

- **Touch.** New `apps/social` **(new)** (crate `purgatory-social`), workspace `Cargo.toml` members, `crates/world_link` (or a new `crates/social_link` **(new)**) for shared types and client, `.cursor/rules/00-purgatory-core.mdc` crate table, README project map, ARCHITECTURE.
- **Steps.** Config pattern from `apps/world_director/src/config.rs` (loopback bind, service token ≥ 32 bytes, constant-time compare); endpoints: channel registers its stream, channel posts a chat message, social fans out by scope; whisper resolves the target's channel through presence.
- **Server side.** In `apps/server`, a social link task (Tokio, not the tick) that forwards client chat after validation and rate limiting (`abuse.rs` pattern) and delivers incoming messages to connections. Map ("say") chat stays in-process and never leaves the channel.
- **Pitfalls.** Never let the social link block the `GameplayOwner`. Chat delivery to a connection uses the existing owner-to-client channel budget (ADR-0078 amendment): chat must not displace results; give it its own bounded queue or a budget.
- **Tests.** Unit tests for routing; a server test with a fake social service (pattern: the fake Director in `channel.rs` tests).
- **Gate.** Standard; a 3-channel local world with two clients exchanging whispers (manual, recorded).

#### P5-04 Client chat window — M

- **Read.** [`UI_DESIGN_LANGUAGE.md`](UI_DESIGN_LANGUAGE.md), `apps/client/src/ui_panel.rs`, `ui_dialog.rs`, `channel_ui.rs`.
- **Pitfalls.** The design review found the UI tokens are not used in Rust; if P8-08 (tokens) is not done, use the existing panel styles and do not add new colour literals beyond what the panel already has. Keyboard focus: typing in chat must not move the character (input routing in `apps/client/src/input.rs`).
- **Tests.** Unit tests for input capture and message list bounds.

#### P5-05 Party — L (ADR first for durability)

- **Decided.** Party state in `apps/social` memory (the original plan allowed this) unless the owner wants parties to survive a social restart. Invite, accept, leave, kick, leader. Party ids are global.
- **Server.** Party membership feeds replication tier 0 through `RelationOverrides` (`apps/server/src/network/replication_policy.rs`), today only a test overlay (ADR-0077). Members on the same channel and map see each other's HP through normal replication; members elsewhere get a periodic status message (protocol v38 or v39).
- **Tests.** Tier-0 ranking with a real party provider; party across channels shows status.

#### P5-06 Friends and presence — M

- **Placeholder — write a full task spec (and ADR/owner input) before starting.**
- **Decided.** Friends are durable (new migration, `friends` table with both character ids, created through social or a durable command); presence from the Director (`/v1/presence/{login}`) or pushed by channels to social on enter/leave.
- **Pitfalls.** Presence must not reveal a character's channel to non-friends (privacy).

#### P5-07 Guild (basic) — M/L

- **Placeholder — write a full task spec (and ADR/owner input) before starting.**
- Tables `guilds`, `guild_members` (migration), create, invite, leave, guild chat scope. Durable writes through the persistence crate.

#### P5-08 Moderation — M (owner Q22)

- **Placeholder — write a full task spec (and ADR/owner input) before starting.**
- Mute, report, per-sender rate limits, a word filter list in content; reports stored durably with retention. GM actions wait for P8-04 (audited GM console).

#### P5-09 Chat load test — M

- **Placeholder — write a full task spec (and ADR/owner input) before starting.**
- **Goal.** The phase gate: 2,000 bots chatting across 3+ channels.
- **Touch.** A chat mode in `tools/bot_client` (new scenario), a script like `scripts/channel_soak.sh` that checks delivery counts.
- **Pitfalls.** 2,000 bots on one machine is beyond what Phase 1 measured; split across machines or accept a smaller local number and record it as such.

### 6.6 Phase 6: instances, channel selection, lobby

Goal: party-owned private instances inside a channel process, lockouts, the owner's screen order and a proper channel select. **Gate:** 20 simultaneous private instances on one channel process within the tick budget; a party enters a dungeon together.

#### P6-01 ADR: private instances in a channel process — M (ADR first)

- **Facts.** `WorldAddress { map, channel, instance }` already keys AOI, spatial queries and replication. No production code creates a non-default `InstanceId` today. `freeze_for_transfer` refuses a channel change from an instance.
- **Decide.** Instance id allocation (per process, never reused while live); entering (portal kind or NPC action); who may enter (party members); destroy when empty after a grace period; what happens to ground loot and monsters on destroy; what a crash or logout inside an instance does (recommended: the character restores at the map's restore point outside, ADR-0044 style); whether instances can live in a dedicated process later.

#### P6-02 Instance lifecycle in the server — L

- **Read.** `gameplay.rs` (address changes, transitions), `crates/simulation/src/world.rs`, placements loading (`content/server/placements/*.json` and the loader in `crates/content`), `durable_owner_methods.rs` (`close_world_address` is test-only today; production stop uses `lose_all_authority`).
- **Pitfalls.** Spawning an instance's placements must not run on the network task; the owner does it in the tick. Ground loot of a destroyed instance follows the existing rule (unclaimed loot disappears). Lease and durable paths do not change: the character is the same character.
- **Tests.** Create, enter, leave, destroy; 20 instances tick within budget (histogram).

#### P6-03 Lobby: roster and creation outside the channel — L (ADR first; owner Q3/Q4)

- **Goal.** The owner's order: account → character select → channel select.
- **Options.** (a) **Recommended:** `apps/auth` serves the roster (read) and character creation; creation needs content for the default spawn, which ADR-0079 named as the reason not to do it in Phase 2, so the ADR must say how auth gets that content (shared `crates/content` loader, read-only). (b) The Director as lobby (it is loopback-only and not client-facing today, so it would need a public TLS endpoint).
- **Conflict with ADR-0079 to resolve in the ADR.** ADR-0079's **Rejected** list says moving the roster and character creation into the auth service "now" was rejected, and names the Director ("Phase 3's Director is the natural lobby") as the place it belongs. Option (a) therefore **reverses that note**; the ADR must say so and amend ADR-0079, not ignore it. **Why (a) is still recommended:** the Director holds the channel-ticket signing key and the service token and is loopback-only by ADR-0082; making it client-facing would put the key that signs every channel ticket behind a public endpoint and mix the player-facing and service trust domains, whereas `apps/auth` is already the client-facing HTTPS service with its own limits and lockout. If the owner prefers to follow ADR-0079 as written, take (b) and add the public TLS endpoint and a split of the signing key (client-facing lobby process versus ticket signer) to this task. Q4 asks the owner to choose.
- **Pitfalls.** The pre-game session on the channel (ADR-0066) stays valid for development logins.

#### P6-04 Channel select screen and a designed picker — M

- **Read.** `apps/client/src/channel_ui.rs`, `frontend_ui.rs`, the auth `/v1/channels` reply (load, status).
- **Steps.** A select screen after character select (owner order) listing channels with load and status; the in-game `C` picker reuses it. Full and down channels are shown, not hidden.
- **Tests.** Dialog layout tests (pattern `transfer_and_refusal_dialogs_fit_the_dialog_rules`).

#### P6-05 Instance lockouts — M (owner Q16)

- **Placeholder — write a full task spec (and ADR/owner input) before starting.**
- Durable lockouts per character and dungeon (migration), checked on entry; reset rule from content.

#### P6-06 Channel count and start-up — S (owner Q15)

- **Placeholder — write a full task spec (and ADR/owner input) before starting.**
- **Recommended default.** A fixed, configured number of channels started by the operator (`scripts/start_world.sh`, later containers). Dynamic channels are out of scope unless the owner asks.

#### P6-07 Party dungeon entry — M

- **Placeholder — write a full task spec (and ADR/owner input) before starting.**
- Depends on P5-05 and P6-02. A party leader opens an instance; members on the same channel enter; members on another channel must change channel first (no cross-channel instance join).

### 6.7 Phase 7: progression and economy

Goal: XP, levels, currency, quests, shops, trade, mail, and audits that prove no duplication. **Gate:** a duplication audit passes after a 24 h bot soak that includes trades and channel changes.

#### P7-01 ADR: economy authority — M (ADR first; owner Q11)

- Decide what is a synchronous durable command (currency, item creation and destruction, trade, mail, quest rewards) and what is snapshot state (XP between levels may be snapshot; recommended: XP and level are durable commands too, because they are rewards).
- Currency representation: a column on the character or a ledger table (`currency_ledger`) with a balance; recommended: ledger plus balance updated in the same transaction, so audits can sum the ledger.

#### P7-02 XP and levels — L

- **Placeholder — write a full task spec (and ADR/owner input) before starting.**
- Simulation-owned rewards (server-authoritative; clients never send XP). Durable through `DurableCommand`. Protocol: owner-private progression message (v40+).

#### P7-03 Currency — L

- **Placeholder — write a full task spec (and ADR/owner input) before starting.**
- Migration (`currency_ledger`, balance), durable command variants, protocol messages, client display.

#### P7-04 Quest V1 — L

- **Placeholder — write a full task spec (and ADR/owner input) before starting.**
- Build on [`QUEST_DOMAIN_READINESS.md`](QUEST_DOMAIN_READINESS.md) and the existing narrative facts and actions (`set_fact`, `give_item`, `remove_item` in `crates/content/src/dialogue.rs`; server `narrative.rs`). Shares work with C-05.

#### P7-05 NPC shops — M

- **Placeholder — write a full task spec (and ADR/owner input) before starting.**
- Buy and sell as one durable command (currency and item in one transaction). Prices in content.

#### P7-06 Player trade (same channel and map) — L

- **Placeholder — write a full task spec (and ADR/owner input) before starting.**
- Both item sets and currency move in **one transaction** that locks both characters in id order (see P4-05 pitfall). Refused across channels. Both players must confirm the final state; any change resets confirmations.

#### P7-07 Mail with attachments — L

- **Placeholder — write a full task spec (and ADR/owner input) before starting.**
- Escrow table; items leave the sender's inventory in the same transaction that creates the mail; the recipient's claim moves them in. Mail works across channels (it is in the database).

#### P7-08 Market or auction — XL (later; owner Q11)

- **Placeholder — write a full task spec (and ADR/owner input) before starting.**
- Escrow listings; split into tasks after P7-07.

#### P7-09 Economy telemetry and the duplication audit — M

- **Placeholder — write a full task spec (and ADR/owner input) before starting.**
- A job (script or bin) that checks: every live item has one owner location; per-day created and destroyed counts; currency ledger sums equal balances. Extend the §5 ledger to currency. The phase gate runs it after a 24 h soak.

### 6.8 Phase 8: operations, GM tools, anti-cheat, client polish

Goal: a world can be deployed from scratch by scripts, observed and administered. **Gate:** deploy a full world from scratch in under 30 minutes; a GM action audit trail.

#### P8-01 ADR: hosting and deployment target — M (owner Q10, Q12)

- **Placeholder — write a full task spec (and ADR/owner input) before starting.**
- Recommended default: one Linux VM for auth, Director, social and channels, and a managed PostgreSQL 18 with PITR; containers for every service; UDP/QUIC port plan (one port per channel).

#### P8-02 Container images and compose — L

- **Placeholder — write a full task spec (and ADR/owner input) before starting.**
- Images for auth, Director, channel server, social and a migration/bootstrap job; one `docker compose` for a local full world. **Shipping builds** (`--no-default-features`) in images.

#### P8-03 Observability — L

- **Placeholder — write a full task spec (and ADR/owner input) before starting.**
- Metrics per process (the server already exports metrics on `PURGATORY_METRICS_PORT`; see `metrics_export.rs`): tick, players, bytes, database latency, renewal lag, Director move latency; logs centralised; alerts on renewal lag and channel down.

#### P8-04 Audited GM console — L (ADR first)

- **Placeholder — write a full task spec (and ADR/owner input) before starting.**
- Replace player `Dev*` messages and DEV_ADMIN for production with authenticated GM commands (account role `gm`), every action written to `gm_audit_log`. Development features stay for development builds.

#### P8-05 TLS for service links — M

- **Placeholder — write a full task spec (and ADR/owner input) before starting.**
- The Director link (and social) on another host need TLS or mTLS (ADR-0082 consequence). `crates/world_link` refuses non-loopback `http://` today; keep that and add `https://` with a private CA.

#### P8-06 Public TLS roots for the client — S (owner Q6)

- **Placeholder — write a full task spec (and ADR/owner input) before starting.**
- Add `webpki-roots` (a new dependency: amend ADR-0080) when a public certificate is used.

#### P8-07 Server-side anti-cheat — L

- **Placeholder — write a full task spec (and ADR/owner input) before starting.**
- Extend FOOTNOTE movement validation; action rate checks; anomaly logs for gold, item and XP spikes (feeds P7-09).

#### P8-08 Client release and design tokens — L

- **Placeholder — write a full task spec (and ADR/owner input) before starting.**
- Release build without diagnostics (already the shipping feature set), Windows and macOS packages, auto-update, crash reporter; from the design review: a `ui_tokens` module used by Rust UI, focus and controller navigation, contrast fixes.

#### P8-09 Dev Hub: multi-channel world — M

- **Placeholder — write a full task spec (and ADR/owner input) before starting.**
- Start auth, Director and N channels from the Hub (Windows and macOS), so the Phase 3 deviation "Dev Hub not extended" closes.

### 6.9 Phase 9: scale proof and closed beta

Goal: the §1 targets are met, or revised with evidence. **Gate:** the target table in §1 is met or deliberately revised.

#### P9-01 Token-based bots — M

- **Placeholder — write a full task spec (and ADR/owner input) before starting.**
- Bots register and log in through `apps/auth` and use session tokens, so load runs work on shipping-feature servers. Needed by L-14 too.

#### P9-02 Distributed bot farm — L

- **Placeholder — write a full task spec (and ADR/owner input) before starting.**
- 3–5 machines; a coordinator script; results merged per run (includes L-08).

#### P9-03 Mixed-behaviour scenarios — L

- **Placeholder — write a full task spec (and ADR/owner input) before starting.**
- Channel changes, chat, trades, dungeons and combat at target ratios.

#### P9-04 24 h soak at target load — M (+24 h wall time)

- **Placeholder — write a full task spec (and ADR/owner input) before starting.**
- Ledger and economy audit before and after (P7-09).

#### P9-05 Closed beta — owner-run

- **Placeholder — write a full task spec (and ADR/owner input) before starting.**
- 50 → 500 players, feedback loop, tuning pass.

### 6.C Content track ("Slice Zero")

Goal (from the product review): a stranger can play 15–30 minutes. It blocks nothing above and can run in parallel. **Gate:** a recorded playthrough by someone who did not build it.

#### C-01 Canonical Welcome design — owner (Q17)

- **Placeholder — write a full task spec (and ADR/owner input) before starting.**
- `docs/FIRST_PLAYABLE_SLICE.md` and `docs/WELCOME_AREA_ARC.md` disagree. Recommended: `WELCOME_AREA_ARC.md` is canonical and the other gets a banner pointing to it. Do not start C-02 before this is answered.

#### C-02 Place the four Welcome NPCs — S

- **Read.** `content/server/placements/map.map1.json` (only `npc.welcome.gate_watchman` is placed, at `placement.npc_001`), `content/authoring/npcs/welcome/*.json` (gate_watchman, shopkeeper, traveler_stayed, workshop_craftsperson), [`NPC_AUTHORING_CONTRACT.md`](NPC_AUTHORING_CONTRACT.md).
- **Steps.** Place the other three with NPC Lab (or by hand following the contract), validate with `cargo run --locked -p purgatory-content-validator -q`.
- **Stop and ask** for positions if the canonical design does not give them.

#### C-03 Real drops on real monsters — S

- **Read.** [`MONSTER_DROP_CONTRACT.md`](MONSTER_DROP_CONTRACT.md); `content/definitions/monsters/monster.moss_crab.json`, `monster.shroom.json`.
- **Steps.** Add drop rows with Mob Lab (it writes through the authoring journal). Which items and rates is a design choice: ask the owner or take them from the canonical Welcome design.

#### C-04 Remove the development drop monster from map1 — S

- `content/server/placements/map.map1.json` places `monster.dev.guaranteed_drop` (`placement.mob_003`). Remove the placement (keep the definition; tests may use it: grep before deleting anything).

#### C-05 Watchman chain: a kill-count fact setter — M (ADR first if it adds a gameplay owner)

- **Facts.** The Watchman's facts (e.g. `welcome.watch.road_pests.cleared`) have no setter; the NPC file says gameplay owners should set them. Narrative facts are durable (Phase 12C) and set through `narrative.rs` (`set_fact`).
- **Steps.** A small server-side rule: on a monster kill of an authored kind, count per character, and at the authored threshold set the fact (durable write through the existing narrative path). Thresholds and monster ids come from content, not code.
- **Tests.** Owner-level test; PostgreSQL test that the fact survives a restart.

#### C-06 One visible reward — S

- **Placeholder — write a full task spec (and ADR/owner input) before starting.**
- A `give_item` action at the end of the Watchman chain with a non-`debug.*` item (Item Lab).

#### C-07 The three open manual smokes in one sitting — M (owner)

- **Placeholder — write a full task spec (and ADR/owner input) before starting.**
- FORGE M4 #75 two-monster visual smoke, the Item Lab end-to-end smoke, the death and respawn two-client acceptance. Record in their own docs.

---

## 7. Open owner questions (with recommended defaults)

Nothing below is decided. The default is what this plan recommends if the owner says "use your judgement".

| # | Question | Recommended default | Blocks |
|---|---|---|---|
| Q1 | Run the 1 h channel soak, or accept 12 min + chaos as the Phase 3 gate? (Owner chose not to run it now.) | Run it once before merging to `DEV` (L-11, about 70 min). | L-18 |
| Q2 | When to push `feat/mmo-overhaul`, run CI, and merge into `DEV`? | After L-01..L-07 and L-12; open a pull request into `DEV` (or dispatch the workflow by hand) to run CI first: **a push of the branch alone does not run CI** (§6.L L-02), merge after a green CI. | L-02, L-18 |
| Q3 | Channel picker UI: keep the minimal `C` dialog or a designed window? | Designed window that shares the select-screen component (P6-04). | P6-04 |
| Q4 | Screen order: account → character → channel. Where does the roster live? | Auth service serves roster and creation (P6-03), with an ADR that amends ADR-0079's "Director is the natural lobby" note. | P6-03 |
| Q5 | Dedicated auth database role? | Yes (P4-08). | P4-08 |
| Q6 | Public TLS roots (`webpki-roots`) in the client? | Only when a public certificate is used (P8-06). | P8-06 |
| Q7 | Character part lab JS test: is the data or the test right (`humanoid_v0` `lower_arm_back.r` 0 vs 0.5)? | No default: the rig owner decides. Test stays out of the gate. | gate completeness |
| Q8 | Shipping client tests: fix and gate them? | Yes (L-04). | L-04 |
| Q9 | Target scale of the first public test: 100, 1,000 or 5,000? | 1,000 (for example 5 channels × 200). | Phase 4/9 sizing |
| Q10 | Hosting budget and provider? | One Linux VM + managed PostgreSQL 18 with PITR to start. | P4-11, P8-01 |
| Q11 | Free-to-play economy scope (currency, shops, trade, market)? | Currency, NPC shops, same-channel trade, mail; market later. | P7-01, P7-08 |
| Q12 | Who runs operations after launch? | The owner alone; automate deploy and alerts in Phase 8. | P8 |
| Q13 | Seamless world or transfers? | Answered by channels: portals in-process; only channel changes load. Close it. | — |
| Q14 | Social bus: HTTP streams, NATS, or other? | HTTP streams from `apps/social` first; NATS when more than one host (P5-01). | P5 |
| Q15 | Fixed channel count or channels started on demand? | Fixed, configured count. | P6-06 |
| Q16 | Instance lockouts: what reset rule, durable? | Durable, daily reset, per dungeon in content. | P6-05 |
| Q17 | Canonical Welcome design: `FIRST_PLAYABLE_SLICE.md` or `WELCOME_AREA_ARC.md`? | `WELCOME_AREA_ARC.md`; banner on the other. | C-01..C-06 |
| Q18 | Repository visibility and licences (repo public, `Cargo.toml` says `UNLICENSED`; `Graphic/` asset licences)? | Private until licences are decided (from the review). | release |
| Q19 | Phase 1 remote-machine gate now, or as part of the Phase 9 farm? | Fold into P9-02 unless a second machine is free now. | L-08 |
| Q20 | Client "remember me" (refresh token on disk)? | Memory only. | L-10 |
| Q21 | Should positions become durable (ADR-0044)? | No. | P4-07 |
| Q22 | Chat moderation and retention (plan ADR topic 7)? | No stored chat except reports; reports kept 90 days. | P5-08 |
| Q23 | Shorter recovery after a channel crash: operator release command or shorter leases? | Operator release command (P4-10). | P4-10 |
| Q24 | Director default port change (clash with DEV_ADMIN at 7790)? | Move the Director to 7791 (L-03). | L-03 |

---

## 8. Protocol and data roadmap

| Change | Version | State |
|---|---|---|
| Cancel-safe framing (no wire change) | v35 | Done (Phase 0) |
| `Hello.credential` (session token, development login) | v36 | Done (Phase 2) |
| `ChangeChannel`, `TransferTo`, `ChangeChannelRejected`, ticket credential, `TransferFailed` | v37 | Done (Phase 3) |
| Chat and presence (client ↔ channel) | v38 | P5-02 |
| Party status, party invites, channel select data if needed | v39 | P5-05, P6 |
| Instance entry, lockout notices | v39/v40 | P6 |
| XP, currency, shop, trade, mail | v40+ | P7 |

Each version gets frozen golden bytes (§3.5).

**Tables.** Done: `accounts`, `account_sessions`, `refresh_tokens`, `consumed_session_tokens`, `characters.account_id` (migration 5); `character_leases.holder_channel` (migration 6; the lease generation is the epoch, no `lease_epoch` column). Planned: id blocks (P4-03, migration 7), auth role grants (P4-08), `friends` (P5-06), `guilds`, `guild_members` (P5-07), reports (P5-08), instance lockouts (P6-05), `currency_ledger` (P7-03), `mail`, `mail_items` (P7-07), `market_listings` (P7-08), `gm_audit_log` (P8-04). Parties stay in memory in `apps/social` unless an ADR says otherwise.

---

## 9. ADRs: written and still to write

Written for this overhaul (all in [`DECISIONS.md`](DECISIONS.md)):

| ADR | Topic |
|---|---|
| ADR-0085 | Cancel-safe network edges; developer surfaces are cargo features |
| ADR-0076 | Logout and same-process reconnect save before they let go |
| ADR-0077 | Capped, ranked known set per observer |
| ADR-0078 | One-shots only to entities that know the actor; coalesced control writes |
| ADR-0079 | Accounts, auth service, signed session tokens |
| ADR-0080 | Verified TLS on shipped endpoints; admission hardening |
| ADR-0081 | One channel process per channel; channel change reconnects with a ticket |
| ADR-0082 | Director over HTTP; PostgreSQL is the only durable bus |
| ADR-0083 | Lease generation is the transfer epoch; Director-signed channel tickets |
| ADR-0084 | Review branch's `dev-commands` ADR, superseded by ADR-0085 at the merge |

Still to write (numbers are suggestions; take the next free one):

| Proposed | Topic | Task |
|---|---|---|
| ADR-0085 | Item id allocation and the scope of the durable lock | P4-02 |
| ADR-0086 | Persistence worker topology: renewal lane and worker pool. Lists the two amendments below. | P4-04, P4-05 |
| ADR-0070 amendment | The PostgreSQL client stays on the persistence worker: a renewal-lane thread and connection (P4-04), then K workers (P4-05), and the connection count per process | P4-04, P4-05 |
| ADR-0071 amendment | Lease timing (60 s expiry, 10 s renewal) and "a same-process reconnect takes the next generation only after the old save commits": the renewal lane's deadline, ordering across K workers, and (if option b of P4-10 is taken) new expiry values | P4-04, P4-05, P4-10 |
| ADR-0083 amendment | Operator release of a dead channel's leases, including the weaker proof of "dead" | P4-10 |
| ADR-0079 amendment | Dedicated auth database role (P4-08); and the roster and creation placement versus the "Director is the natural lobby" note (P6-03) | P4-08, P6-03 |
| ADR-0082 amendment | Director default port | L-03 |
| new | Social service and cross-channel bus; chat retention | P5-01, P5-08 |
| new | Private instances in a channel process | P6-01 |
| new | Lobby: roster and creation outside the channel | P6-03 |
| new | Economy authority | P7-01 |
| new | Hosting and deployment | P8-01 |
| new | Audited GM console | P8-04 |
| ADR-0080 amendment | Public TLS roots | P8-06 |

---

## 10. Risks

| Risk | Mitigation |
|---|---|
| Item duplication or loss in a channel change or crash | Lease generation compare-and-set, save before the move, no second save; item ledger in every soak; the economy audit gate (P7-09). Any ledger difference is a stop-and-ask. |
| One durable row lock serializes every channel (`durable_meta`) | P4-01 measures it; P4-02/03 remove it. |
| A starved lease renewal stops a whole channel | Renewal lane (P4-04): removes queueing behind saves, not row-lock waits (see the next rows). |
| The Director is a single process | It rebuilds from heartbeats and the database within one interval; players keep playing while it is down (only changes and the live list pause). A standby is not built. |
| A killed channel locks its players out for up to 60 s | P4-10. |
| Operator release treats a paused or partitioned channel as dead (the proof is "not renewed for the interval", a time-based inference) | Durable writes are fenced by the generation, so the cost is that channel's unsaved state and a double-play window, not item loss, if fencing holds. P4-10 requires operator confirmation that the process is gone before the command runs, and a test that a resumed old process's writes fail with `LeaseLost`. |
| The renewal lane (P4-04) still waits on PostgreSQL row locks held by saves or ground writes | `lock_timeout` on lane statements, a test of the blocked case; do not describe the lane as starvation-proof. |
| Scope swallows the game | Content track runs in parallel; a closed alpha is possible on one channel after Phase 2. |
| Solo developer bandwidth | Stop and reassess after each phase gate; tasks are small on purpose. |
| Single-threaded `GameplayOwner` | Scale by channels; per-instance owners only if profiling demands it. |
| Windows-first project, macOS-only overhaul evidence | L-02, L-07: run CI and the Windows gate before merging. |
| Lesser models changing protocol or persistence by accident | §3.5 rules; ADR first; stop-and-ask list; independent review per phase. |

---

## 11. Milestones

1. **M1 "Solid ground":** Phase 0 + Slice Zero content. Phase 0 done; content not started.
2. **M2 "Real accounts":** Phases 1 and 2. Done locally; remote-machine gate and Windows open.
3. **M3 "One world, many channels":** Phases 3 and 4. Phase 3 done (1 h soak open); Phase 4 not started. **Reassess here** (the owner did).
4. **M4 "Living world":** Phases 5, 6, 7.
5. **M5 "Launchable":** Phases 8, 9.

---

## 12. How this document was checked

Checked on 2026-12-13 at `3add486`, by reading files and running `git` and `grep`. A second pass the same day (after the merge review) re-checked the items below marked "re-checked", ran the §3.2 bootstrap recipe and the `purgatory-auth` key commands, and edited the text.

- Every commit hash cited in backticks resolves with `git cat-file -e` (**59** distinct hashes in this file, recounted after the second pass by extracting every backticked 7 to 40 digit hex token and de-duplicating; 51 in the progress doc, all of which resolve).
- Every repository path cited in backticks exists, except the ones marked **(new)**, which a task creates. Markdown links resolve.
- Environment variable names match string literals in the code (`grep` over `apps`, `crates`, `tools`).
- ADR-0085..ADR-0084 exist; migrations `0001`..`0006` exist; `PROTOCOL_VERSION` is 37; `VERSION` is 12.4.2; highest message tag 52; highest disconnect reason 10; `current_protocol_version_is_37` exists.
- Found while checking: the Director and DEV_ADMIN both default to port 7790 (L-03); the CI PostgreSQL job does not run the auth PostgreSQL test (L-02); `.cursor/rules/30-testing-and-quality.mdc` said the gate has 16 steps while `scripts/check.sh` has 15 (L-04; the rules file was corrected to 15); `apply_command` locks `durable_meta` for every durable command (P4-02); no production code creates a non-default `InstanceId` (Phase 6).
- Re-checked on the second pass (read from the code): the CI triggers in `.github/workflows/quality.yml` (push or pull request to `master` or `DEV`, and `workflow_dispatch`); `start_world.sh` does not export `PURGATORY_AUTH_PUBLIC_KEYS` and does not generate the auth key; the defaults of `PURGATORY_BIND_ADDR`, `PURGATORY_METRICS_PORT` and `PURGATORY_DEV_ADMIN_PORT`, and the token gate on DEV_ADMIN; the second-run `Conflict` of the bootstrap; `channel_soak.rs` does not use `stream_reader.rs`; the row locks taken by `renew`, `renew_channel` and `lock_live_channel`.
- **Run on the second pass:** the §3.2 bootstrap recipe on a scratch database (it worked; a second run panics with the "already bootstrapped" conflict, now documented); the psql provision, reset and `Purgatory_dev` guard statements of §3.3 (guard exit code 3, normal exit 0); `check_scratch` against a scratch URL, an empty URL, and a missing database; `purgatory-auth --generate-key` and `--public-key`; the full gate (`./scripts/check.sh`, see the progress doc for the result).

**Not verified:**

- `brew services start postgresql@18` and Homebrew's default local trust authentication are assumed, not checked on a fresh machine.
- `scripts/start_world.sh` itself was not run with the L-07 environment; only its source and the key commands were checked.
- The prediction in §5 that `--kill-channel` will fail the new checks comes from reading the bot and script code; it was not run. The L-15 description of when `TransferFailed` occurs is read from the code, not observed.
- GitHub's rule that manual `workflow_dispatch` runs need the workflow on the default branch is from GitHub's documentation, not tried here.
- The number of changes expected in a 1 h soak is an extrapolation.
- All size estimates are guesses.
- Gate numbers quoted from the progress doc that this pass did not re-run (the PostgreSQL suites, soaks) are as recorded there.
