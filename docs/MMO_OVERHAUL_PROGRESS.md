# MMO Overhaul Progress

Tracks the phases of the MMO overhaul plan
([`PURGATORY_MMO_OVERHAUL_PLAN.md`](PURGATORY_MMO_OVERHAUL_PLAN.md)) on the branch `feat/mmo-overhaul`, cut from
`DEV` at `9d97763`. Review findings are cited by their number in the
2026-12-11 review (B = blocker, F = Bugbot finding, M = performance item).

## Summary (2026-12-13)

**Handoff.** The authoritative plan for continuing the overhaul is [`PURGATORY_MMO_OVERHAUL_PLAN.md`](PURGATORY_MMO_OVERHAUL_PLAN.md) (rewritten 2026-12-13): status per phase, the remaining work as numbered tasks (§6), the owner questions with recommended defaults (§7), and how to work on this branch (§3). This file stays the evidence log: every gate run, review item and deviation. Record new work here under the task id from the plan.

The owner stopped the overhaul after Phase 3. Phases 0–3 are committed locally on this branch (not pushed, not merged). The review the plan builds on is [`PURGATORY_REVIEW_2026-12-11.md`](PURGATORY_REVIEW_2026-12-11.md). On 2026-12-13 the review-fix branch `fix/review-2026-12-11` was merged in (`VERSION` 12.4.2); see "Merge of fix/review-2026-12-11".

| Phase | Status | Gate result | Key unverified | Remaining (plan §6) |
| --- | --- | --- | --- | --- |
| 0 Hardening | Done, plus review fixes | `check.sh` green; PostgreSQL suites green | Windows, Linux and CI; Hub-launched DEV_ADMIN token by hand; full F5 reconnect against PostgreSQL; review commit `2344504` not ported | L-02, L-04..L-07 |
| 1 Make one zone scale (one map in a channel) | Done, plus review fixes | 300 bots on one map, one machine, loopback: tick p99 12.5 / 9.1 ms (target ≤ 25 ms), no observer starved; 0 unexpected disconnects after the fixes | The plan's gate needs bots on two remote machines over a real network; not run | L-08, L-09 |
| 2 Accounts, auth, transport security | Done, plus review fixes | `check.sh` green; PostgreSQL suites green; local pentest checklist passed | Login screen not run in a window; shipping start-up refusals only read; Windows and CI | L-10; P4-08, P4-09; P6-03, P6-04; P8-06 |
| 3 Channel processes and World Director | Done, plus review fixes | 12 min soak: 1831 changes, p95 29.8 ms, 0 items duplicated or lost; chaos kill: 0 duplicated or lost; scripted soaks 180 s and 3 × 120 s passed (plan §5) | **1 h soak not run** (owner deferred it); `--kill-channel` through the script not run (expected to fail its new checks); post-merge p95 tail (113 / 140 ms) not attributed; client channel change not run in a window; account-login channel change not run live | L-11..L-17 |
| Merge of `fix/review-2026-12-11` | Done | `check.sh` 15/15 (3362 passed); PostgreSQL 46 / 22 / 1 / 1; 2 × 120 s soak, ledger identical | merged CI workflow not run or parsed | L-02, L-13 |
| 4 Persistence at world scale | Partial: item mint epoch moved out of the simulation by the merge (`f0fc57a`); everything else not started | — | — | P4-01..P4-11 |
| 5 Social layer | Not started | — | — | P5-01..P5-09 |
| 6 Instances and channels | Partial: Phase 3 delivered player channels and a minimal picker; private instances, lockouts, channel select and screen order remain | — | — | P6-01..P6-07 |
| 7 Progression and economy | Not started | — | — | P7-01..P7-09 |
| 8 Operations, GM tools, anti-cheat, client polish | Partial: foundations only (shipping builds and marker gate, CI workflow, per-process metrics) | — | — | P8-01..P8-09 |
| 9 Scale proof and closed beta | Not started | — | — | P9-01..P9-05 |
| Parallel content track ("Slice Zero") | Not started | — | — | C-01..C-07 |

## Phase 0: Hardening

Status: implemented locally on `feat/mmo-overhaul`, not pushed, not merged.
Version `12.1.16` (PATCH). Protocol stays **v35**; Phase 0 has no wire change.

### Done

| Item | Change | Where |
| --- | --- | --- |
| B1 cancel-safe framing | One reader task per QUIC stream feeds a bounded `mpsc` channel; `select!` loops wait on `recv()`. Server control stream, client control and replication streams, bot client streams. | `apps/server/src/network/handshake.rs`, `apps/client/src/network/runtime.rs`, `tools/bot_client/src/session.rs` |
| B8 Dev command gate | Server refuses `Dev*` control messages unless `NetworkAbuseConfig.allow_dev_commands`; DEV takes it from cargo feature `dev-commands`. Refusals are counted and rate limited. | `apps/server/src/network/{handshake,abuse,stats}.rs`, `apps/server/Cargo.toml` |
| #9 DEV_ADMIN | Cargo feature `dev-admin`; listener opens only with a valid `PURGATORY_DEV_ADMIN_TOKEN`; first line must authenticate; 16 KiB line cap without over-buffering; refusals drain before close. The Hub generates a token per server launch, passes it, redacts it, and sends it. | `apps/server/src/network/dev_admin.rs`, `crates/common/src/dev_admin.rs`, `crates/dev_runtime/src/{session,backend}.rs`, `apps/dev_hub/src/ui/server_commands.rs` |
| F4 logout with a pending command | Logout waits (max 20 s) for the command to settle, then saves and releases the lease. | `handshake.rs` `finish_logout_within`, `gameplay.rs` `prepare_logout` |
| F5 reconnect supersede | Old session is frozen, its snapshot saved under the old lease, then it leaves `World` and its connection is closed with `AlreadyConnected`. A failed save thaws it. | `gameplay.rs` `freeze_for_reconnect` / `complete_reconnect_stop`, `handshake.rs` `activate_owned_character` |
| F3 ground expiry starvation | Deferred items are visited once per wake and get at most half the batch. | `durable_owner_methods.rs` `promote_due_ground` |
| F6 loot manifest | Unused reserved ids return to the pool; a drop that cannot succeed is abandoned instead of blocking the queue. | `durable_owner_methods.rs` `manifest_reserved_drop`, `flush_pending_monster_loot` |
| #11 DEV spawn caps | Caps forget entities that left `World`; one connection may hold at most 16 of each 64-entry cap. | `gameplay.rs` |
| B4 / #5 / #6 / M4 replication | Env values read once; 256-record cap per frame; `break` on a non-fitting Enter; arithmetic record sizes (`replication_record_encoded_len`); frame encoded once; budget counts the AOI debug trailer. | `replication.rs`, `replication_policy.rs`, `crates/protocol/src/{frame,equipment,lib}.rs` |
| #7 / #7b macOS test fixes | `with_any_thread` split by OS; character-density test writes to the temp dir. | `apps/client/src/character_presentation/{smooth_capture,smooth_arm}.rs` |
| #14 / CI | Triggers on `DEV` and `master`; Linux, macOS and Windows gate jobs; `--locked`; gate adds NPC Lab, load analyzer, asset slicer JS, shipping client build, shipping server clippy. Hub gate pipeline lists the new steps. | `.github/workflows/quality.yml`, `scripts/check.{sh,ps1}`, `apps/dev_hub/src/ui/gate_pipeline.rs` |
| #13 docs | Protocol version stated once (`docs/PROTOCOL.md`), others link to it; test renamed `current_protocol_version_is_35`; stale ARCHITECTURE lines; branch facts (`master` trails `DEV`); persistence crate description. | `docs/*`, `README.md`, `AGENTS.md`, `crates/protocol/tests/wire_golden.rs`, `crates/persistence/Cargo.toml` |
| Decisions | ADR-0075 (cancel-safe edges, developer features, DEV_ADMIN token); ADR-0076 (logout and reconnect save before they let go). | `docs/DECISIONS.md` |

### Tests added

- Server: `control_frame_dripped_between_datagrams_stays_framed` (failed before the fix), `dev_commands_are_refused_when_not_allowed`, `dev_command_gate_follows_the_cargo_feature`, six `dev_admin::tests` (no token, wrong token, valid token, auth timeout, oversized line, bounded reader; the auth-timeout test came with the Phase 0 review fixes).
- Common: `generated_tokens_are_long_distinct_and_redacted`, `token_match_rejects_prefixes_and_short_configuration`.
- Client: `dripped_frames_survive_datagrams_between_pieces`. Its first version failed before the fix. The Phase 0 review rewrote it (fewer sleeps), and the rewritten version was not run against the old code.
- Durable: `logout_with_pending_durable_hands_back_the_snapshot_after_settle` (F4), `reconnect_freeze_keeps_the_character_until_the_save_settles` and `logout_during_a_failed_reconnect_save_still_detaches` (F5), `one_reserved_deferred_item_does_not_starve_other_ground_expiry` (F3, failed before the fix), `a_failed_loot_drop_returns_its_id_and_does_not_block_the_queue` (F6, failed before the fix), `postgres_12c_logout_after_a_pending_drop_releases_the_lease` (F4 against PostgreSQL, `--ignored`).
- DEV caps: `dev_spawn_cap_is_per_connection_and_prunes_departed_entities`.
- Replication: `a_frame_never_carries_more_records_than_the_codec_accepts` (failed without the cap); protocol `arithmetic_record_len_matches_the_encoder`.

### Gate result

Run on macOS (Darwin 27, cargo 1.100.1, PostgreSQL 18 from Homebrew), 2026-12-11:

- `./scripts/check.sh` runs `cargo fmt --all -- --check`, `cargo check --locked --workspace`, `cargo clippy --locked --workspace --all-targets --all-features -- -D warnings`, `cargo test --locked --workspace`, the shipping client build, shipping server clippy, the shipping server tests (`cargo test --locked -p purgatory-server --no-default-features`, added by the Phase 0 review fixes), the Python and Node tests, and the content validator.
- PostgreSQL (`PURGATORY_TEST_DATABASE_URL` pointing at a local disposable database, `--ignored --test-threads=1`): persistence `postgres_tests`, server `postgres_12c`, server `--test postgres_startup`.

The exact outcomes are recorded in the "Final gate" section at the end of this file.

### Persistence Impact

- Data class: durable character state (leases, restore snapshots) and ground items in PostgreSQL. No authored content.
- Owner and commit boundary: unchanged. The persistence worker commits; `World` stays the live authority. F4 adds an awaited save and lease release after a pending command settles. F5 moves the awaited handoff save before the character leaves `World`.
- What remains pending: a logout that waits more than 20 s falls back to the deferred detach and the lease expires after 60 s, as before.
- Stale state and retries: a failed reconnect save leaves the old session live, so nothing is lost and the new login can retry. Unused reserved item ids go back to the pool instead of being dropped.
- Disconnect and restart: unchanged; ground expiry and loot rules are the same, only their scheduling is fairer.
- Migration: none (no schema, content, or protocol migration).
- Tests: listed above; F4 is proven against PostgreSQL, F5 at the owner level only.

### Unverified

- The GitHub Actions workflow has not run. Linux, macOS and Windows CI jobs, and `scripts/check.ps1` (no PowerShell on this machine), are unverified.
- The bot client framing change has no dedicated test; it is covered only by compiling and by existing bot tests.
- F5 is tested at the owner level; the full reconnect path through `activate_owned_character` against PostgreSQL is not.
- The F4 wait loop (`finish_logout_within`) is tested on paused time (see Phase 0 review fixes), and its owner contract and the PostgreSQL sequence are tested too.
- The Hub-launched server with the per-launch token has not been smoke-tested by hand (start server from the Hub, use Server Commands).
- The replication change is not measured for performance; the 300-bot gate belongs to a later phase.
- The ignored macOS smooth-capture test compiles but was not run (it needs a display and `--test-threads=1`).

### Deviations

- Scope addition: the bot client had the same B1 bug (a 1 ms timeout around `read_exact` dropped partial prefixes) and got the same reader-task fix.
- The Character part lab JS test is not in the gate. It fails on `DEV` today (`humanoid_v0` `lower_arm_back.r` is 0, the test expects 0.5), which needs an owner decision on whether the contract or the test is right.
- The shipping client is only built in the gate, not linted with `-D warnings`: under `--no-default-features` it has five unused-import / unused-`mut` warnings and the test `ui_panel::tests::settings_v2_assets_resolve_by_logical_name` fails. Both exist on `DEV`.
- Two existing tests were made host-neutral so the macOS job can pass: `dev_runtime` `second_lock_on_same_workspace_fails` (flaky on `DEV`, 1 in 8 runs here; now retries the re-acquire for up to 2 s) and Mob Lab `test_path_cannot_escape_runtime_monster_directory` (macOS temp dir is a symlink).
- #11 is partly fixed: per-connection share plus pruning. DEV spawns still outlive their requester by design, and a new connection gets a new share.
- DEV_ADMIN Server Commands now need a server started by the Hub; an adopted server reports that the token is unknown.
- F8 (simulation reads the wall clock for the mint epoch) is not in Phase 0; the plan lists it under 4.4.

### For later phases

- Cargo features: server `dev-commands` and `dev-admin`, both default on. Shipping server: `cargo build -p purgatory-server --release --no-default-features` (client already uses `--no-default-features`, ADR-0060).
- Environment: `PURGATORY_DEV_ADMIN_TOKEN` (32+ bytes) enables DEV_ADMIN; the Hub sets it.
- `NetworkAbuseConfig.allow_dev_commands` and the `dev_commands_refused` stat are new.
- Protocol is still v35. `replication_record_encoded_len` is new public API in `purgatory-protocol`.
- `GameplayTx::stop_for_reconnect` is replaced by `freeze_for_reconnect` plus `complete_reconnect_stop`; the owner keeps `stop_for_reconnect` as a test helper only.

### Final gate

Run on the tree of commit `06f0adf` (the progress doc itself was edited during the run), macOS, 2026-12-11:

- `./scripts/check.sh` (includes `cargo fmt --all -- --check`, workspace clippy `--all-features -D warnings`, `cargo test --locked --workspace`; the shipping server test step did not exist yet at `06f0adf`): exit 0, "PURGATORY quality gate OK". Cargo tests: 2692 passed, 0 failed, 78 ignored. Python: Mob Lab, Item Lab, NPC Lab (50), load analyzer (5, 1 skipped, no matplotlib) OK. Node: authoring chart and asset slicer OK. Content validator OK.
- `PURGATORY_TEST_DATABASE_URL=postgres://<local user>@localhost:5432/<disposable db> cargo test --locked -p purgatory-persistence --lib postgres_tests -- --ignored --test-threads=1`: 39 passed.
- Same URL, `cargo test --locked -p purgatory-server --bin purgatory-server postgres_12c -- --ignored --test-threads=1`: 21 passed (includes the new F4 test).
- Same URL, `cargo test --locked -p purgatory-server --test postgres_startup -- --ignored --test-threads=1`: 1 passed.
- Earlier runs on this branch: `cargo test -p purgatory-server --no-default-features` 388 passed, 29 ignored (before the F3-F6 commit); `cargo clippy -p purgatory-server --no-default-features --all-targets -- -D warnings` clean.

Before the lock-test fix, one `check.sh` run failed only on `dev_runtime` `second_lock_on_same_workspace_fails`; the same test failed 1 of 8 runs on unmodified `DEV` `9d97763`. After the fix it passed 12 of 12 library runs and the full gate. A second run then failed only on the Mob Lab macOS temp-path test, which is also fixed. With the fixes in place, the run above was the only full run, so it is one clean run, not a flake rate.

### Phase 0 review fixes

Review of commits `9d97763..06f0adf` found nine items; all are fixed in the commit after `06f0adf`.

- ADR-0075 no longer says the DEV_ADMIN module is compiled only with `dev-admin`. It is always compiled and gated at runtime by `cfg!`; the Rejected list now names that cost. Read-ahead is stated as at most two control frames and nine replication frames (channel capacity plus the frame the reader holds in `send`); the comment on `CONTROL_READ_AHEAD` says the same.
- `check.sh` and `check.ps1` gain `cargo test --locked -p purgatory-server --no-default-features` (Hub step `server-shipping-tests`, "Shipping Server Tests"), so the shipping configuration is tested and not only linted.
- Stale docs corrected: `docs/README.md` points to `VERSION` and `PROTOCOL.md` instead of repeating a version and a protocol number; `docs/VERSIONING.md` says `master` trails `DEV`; `docs/MONSTER_AUTHORING_RUNTIME.md` says to continue from `DEV`; `.cursor/rules/30-testing-and-quality.mdc` lists the real gate commands.
- `DevAdminToken::generate` reads 32 bytes from the OS CSPRNG through `getrandom` 0.3 (already in `Cargo.lock`; the lock only gains the edge from `purgatory-common`). `DevAdminToken` no longer derives `PartialEq`/`Eq`; the only comparison is the constant-time `matches`.
- Hub: a test shows the token reaches the server `SpawnSpec` env and is not logged. The Hub forgets the token when the tracked server exits, is stopped, is killed, fails to spawn, or is replaced by an adopted server; a restart makes a new token.
- DEV_ADMIN closes a connection that sends no first line within 5 seconds (`AUTH_TIMEOUT`).
- `complete_reconnect_stop`: if the old connection's event queue is full, the owner returns that sender and the new connection's task delivers `AlreadyConnected` with an awaited send in a spawned task (5 s limit, logged on timeout). Before, the `try_send` result was dropped. (The timeout could still leave the old connection open. Since the Phase 0/1 review fixes, the old connection is closed from outside after 5 s.)
- `finish_logout_within` has paused-time tests: it settles after the pending command finishes, and it falls back to a deferred detach when the command never settles.
- The client drip test writes the first 8 bytes of each frame singly and the rest in two halves, with one sleep per step, so it no longer needs about 1500 sleeps (a Windows timer rounds 2 ms up to about 15 ms).

Still open: the Hub-launched token smoke test by hand, the Windows and CI runs, and the full F5 reconnect path against PostgreSQL.

## Phase 1: Make one zone scale

Status: implemented locally on `feat/mmo-overhaul`, not pushed, not merged.
Version `12.2.0` (MINOR: a capability bundle). Protocol stays **v35**; no
wire change, so no golden update. Under the channel model (each channel
server hosts a full copy of the world), "one zone instance" means one map
inside a channel, so the per-map cost is what this phase bounds.

### Done

| Item | Change | Where |
| --- | --- | --- |
| B3 known-set cap | Each observer knows at most `PURGATORY_AOI_KNOWN_CAP` others (default 64, clamped 8..=192). Ranking: party/target; then, inside the view, NPCs and interactables, then players, then world drops; then the same in the prefetch band. Nearer first, a 2 wu credit for Known entities, then id. A displaced Known entity gets a Leave. Saturated observers re-rank every 15 ticks, staggered. ADR-0077. | `apps/server/src/network/replication.rs` (`classify`, `known_set_tier`) |
| B3 per-pair cost reduction | Not a new classification scheme: each observer–subject pair is still classified on every publish. What changed is the cost per pair. Publish reads the observer's address and enter rect once, so each pending subject costs one position test (`classify_relation_in`). | `apps/server/src/network/replication_policy.rs` |
| B3 influence box | The AOI rects are clamped to map bounds (already true) and, when a map fits inside every view (`aoi_rects_cover_bounds`), a move inside it runs no influence query. A mover is dirtied as an observer only when its own rects change. | `crates/simulation/src/{aoi,world}.rs` |
| M1 allocations | Influence queries fill a reused buffer (`query_aabb_into`, clamped to the occupied cell extent, no duplicates); spatial and dirty maps use FxHash (`rustc-hash` 2.1). | `crates/simulation/src/{spatial,world}.rs`, `Cargo.toml` |
| M2 / #12 platforms | A per-address platform list (sorted by slot), kept on spawn, despawn and address change. Player FOOTNOTE and NPC physics read only their address's platforms through a reused buffer. No slot scan, no cap of 64. | `crates/simulation/src/{world,runtime}.rs`, `footnote/controller.rs` |
| M6 input mailboxes | (At Phase 1 only Input and HeldCancel used this path. Since the review fixes, every control-stream update does.) Each connection binds its own input mailbox (64) with `LifecycleCmd::BindInput`; the owner drains them every tick and forgets closed ones. The connection hands input over with `try_send`; on a full mailbox it keeps the update, pauses its control reader and waits for a slot in its own `select!` arm, so datagrams and replication writes keep flowing. Counted in `input_mailbox_stalls`, reported as `input_stall=` at the end of the `PURGATORY server stats` line. | `apps/server/src/network/{gameplay,handshake,stats}.rs` |
| M5 / B10 measurement | Capacity artifacts are built on the tick thread and written by the `purgatory-artifacts` thread (queue 4; a full queue drops the batch and counts it; shutdown waits up to 5 s). One OS resource sample per write instead of several. A whole-run tick histogram (log-linear, 1/64 precision) goes to `tick_histogram.json` / `.ndjson` and to a `PURGATORY tick histogram run` line at shutdown; `tools/tick_histogram_window.py` gives percentiles for any time span. | `apps/server/src/network/{tick_domains,tick_histogram,mod}.rs`, `tools/tick_histogram_window.py` |
| B10 client budget | First client frame-time budget: 16.7 ms p99 at 60 Hz with 100 remote players in view. Documented, **not measured**. | `docs/PERFORMANCE_BUDGETS.md` |
| Decisions | ADR-0077 (capped, ranked known set). | `docs/DECISIONS.md` |

### Tests added

- Known set (server): `known_set_cap_keeps_the_nearest_entities`, `known_set_below_the_cap_is_not_saturated`, `known_set_priority_is_party_then_npcs_then_players`, `players_in_view_outrank_npcs_in_the_prefetch_band`, `eviction_sends_leave_and_known_entities_are_sticky`, `saturated_observer_reranks_when_motion_dirties_nobody`, `known_set_cap_bounds_fanout_on_a_crowded_covered_map`.
- Platform list (simulation): `a_player_stands_on_a_platform_beyond_the_old_cap_of_64` (101 platforms), `platform_list_follows_spawn_address_change_and_despawn`, `platform_list_matches_the_slot_scan_order_per_address`, `a_mover_only_reads_platforms_at_its_own_address`.
- AOI: `cover_predicate_matches_brute_force_rects`, `a_move_on_a_map_inside_every_view_dirties_nobody`, two `spatial` tests for `query_aabb_into`.
- Input: `connection_input_mailbox_is_drained_and_released`; `handshake::input_handoff` (stash on full, reserve after a drain, closed on owner exit).
- Measurement: five `tick_histogram` tests; `run_histogram_sees_every_tick_beyond_the_window`, `artifacts_are_written_by_the_writer_thread`.
- Changed contract: four AOI tests and `local_motion_does_not_reclassify_unrelated_observers` asserted that a mover is always dirtied as an observer. They now assert that it is dirtied when its own rects change.

### Gate result

Run on one machine (Apple M5, 10 cores, 32 GB, macOS 27, cargo 1.100.1, release builds, default features) on 2026-12-11. The server and all 300 bots ran on the same machine over loopback. PostgreSQL 18 (Homebrew) ran as a disposable local cluster; the database settings came from `PURGATORY_DATABASE_URL`, `PURGATORY_DATABASE_MIGRATION_URL`, `PURGATORY_DATABASE_ADMIN_URL`, `PURGATORY_DATABASE_SCHEMA` and `PURGATORY_DEPLOYMENT_ID=purgatory-dev`. Bot logins `rp1g.0000` to `rp1g.0319` were registered with `purgatory-server --database-add-user`.

Each run:

```sh
# Before every run: wait 75 s so leases from the previous server expire, then give every bot character full health.
psql ... -c "update purgatory_game.characters set current_health = NULL"
PURGATORY_ADMISSION_CAP=320 PURGATORY_CAPACITY_ARTIFACT_DIR=<run>/artifacts PURGATORY_SHUTDOWN_FILE=<run>/stop \
  target/release/purgatory-server &
sleep 3
target/release/purgatory-load --count 300 --profile mixed --duration 2m --seed 1234 --run-id p1g \
  --max-bots 400 --allow-high-count --ramp-ms 50
touch <run>/stop
python3 tools/tick_histogram_window.py <run>/artifacts --from 20 --to 120   # Phase 1 build only
```

The baseline is `9ef16bb`, the commit before Phase 1. The Phase 1 build is `5a91266` plus the `input_stall=` stats field and `VERSION` 12.2.0 from the docs commit. All 300 bots connected in every run below. All bots were on `map1`, 23.2 × 13 wu, which is smaller than one view, so before Phase 1 every player knew every other player.

| Run | Tick p99 (histogram, 20–120 s) | Tick p99 / p95, 4 s windows, median (max) over 20–120 s | Overruns > 33 ms | Replication / AOI / movement, mean ms per tick | Starvation: `publish_attempt − encoded` | Moves | Bytes sent |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Baseline A | not available (no histogram before Phase 1) | 37.5 (215.2) / 35.3 | 467 | 17.9 / 7.4 / 3.8 | 1,009,798 − 1,009,798 = **0** | 634,993 | 1.00 GB |
| Baseline B | not available | 36.0 (47.2) / 33.5 | 292 | 17.8 / 7.4 / 3.7 | 1,012,896 − 1,012,896 = **0** | 644,550 | 1.04 GB |
| Phase 1 A | **12.5 ms** (whole run: p50 5.0, p95 7.7, p99 12.5, p99.9 16.0, max 44.6) | 11.3 (15.9) / 7.2 | 1 | 3.6 / 0.53 / 0.07 | 1,007,250 − 1,007,250 = **0** | 652,444 | 405 MB |
| Phase 1 B | **9.1 ms** (whole run: p50 4.8, p95 7.2, p99 9.2, p99.9 20.7, max 38.0) | 8.6 (28.5) / 7.1 | 1 | 3.4 / 0.49 / 0.06 | 1,006,600 − 1,006,600 = **0** | 638,517 | 398 MB |

`writer_queue_push_fail_total` was 0 and `input_stall` was 0 in every run.

Result: on one machine over loopback, tick p99 met the plan's ≤ 25 ms target with 300 moving bots on one map (12.5 and 9.1 ms), and no observer was starved. Before Phase 1 the same load ran at about 36 ms windowed p99, with 292–467 overruns. **This is not the plan's gate.** The plan asks for bots on two remote machines over a real network, and that has not been run.

Notes on these runs:

- **Characters persist between runs.** Bots reuse the same characters, and NPC contact damage kills most of them during a 2-minute run. The next run restores them dead, and dead players do not move. Four earlier runs, two on each build, were made this way: 300 players who never moved. They gave Phase 1 p99 of about 5–8 ms and are **discarded**. The table above uses only runs with health reset first. Even in those runs, moves fall off after about 80 s as bots die, so the last 40 s are lighter than the first.
- **Leases.** A run started within about a minute of the previous server's exit loses bots whose characters are still leased (one Phase 1 run got 202 of 300) and is discarded. The table uses only runs that waited 75 s first.
- **Unexpected disconnects.** Bots lost connections at about 75–95 s with `write: connection lost`. The server counted these as `transport_loss`: 3 and 0 in the two baseline runs, 7 and 6 in the two Phase 1 runs. The cause is not found. The counts happen around the time bots die in bulk and NPC "Hurt" one-shots flood the control stream; 4,000–5,800 `A5_ONESHOT fanout dropped` lines appear in every run on both builds. One unconfirmed idea is that a server task writing a control message and a bot writing input on the same control stream both stop reading, both stream windows fill, and the connection goes idle until it times out. Two runs per side cannot show whether Phase 1 changes the rate. **Open: investigate before accepting Phase 1.** (Resolved under "Phase 0/1 review fixes" below: quinn's "too many gaps in stream buffer" on the bot side, driven by one-shots sent to every connection. Five more runs per build gave 60 Phase 1 disconnects against 9 on the baseline, and 0 after the fix.)
- **Shutdown.** In 4 of about 37 runs (3 on Phase 1 builds, 1 on the baseline), the server ignored the shutdown file and kept ticking until it was killed. In the baseline case it also ignored SIGINT. A killed server leaves its channel lease live, so the next start fails for about a minute. The likely cause is a race in `run` (`apps/server/src/network/mod.rs`). The shutdown arm has the guard `if !*shutdown_file_rx.borrow()`. If the watcher sets the flag while the loop body is running, every later `select!` disables that arm. This bug predates Phase 1 and is not fixed here. (Fixed under "Phase 0/1 review fixes" below.)
- Run artifacts (`tick_histogram.json`, `network_pressure.json`, `tick_domains.ndjson` and the rest) stayed in the session's scratch directory and are not committed.

Quality gate: `./scripts/check.sh` on the final Phase 1 tree, before the docs commit, on macOS: exit 0, "PURGATORY quality gate OK". It includes fmt, workspace clippy `--all-features -D warnings`, `cargo test --locked --workspace`, and the shipping server tests. Cargo results summed over all test binaries in the log: 3139 passed, 0 failed, 109 ignored. The Python, Node and content-validator steps all passed. The PostgreSQL `--ignored` suites were not rerun in this phase, and Phase 1 does not touch persistence.

### Unverified

- **Remote machines.** The plan's gate is 300 bots from two remote machines over a real network. Every run here had the server and all bots on one machine over loopback. Not run.
- The plan's target of tick p99 ≤ 25 ms is met locally (see the table); whether it holds with bots on remote machines, real latency and loss is unknown.
- Windows and Linux, GitHub Actions, `scripts/check.ps1`: not run.
- The client frame-time budget is a number on paper; nothing measures it yet.
- The input-mailbox stash path is tested at the function level (`input_handoff`) and the owner level, not through a QUIC connection that actually fills its mailbox. `input_stall` was 0 in every gate run, so the gate did not exercise that path either.
- Party and target tier 0 exist only through `RelationOverrides` test overlays; there is no party system yet.

### Deviations

- "Hostile first" is approximated: there is no hostility or faction data, so every non-player, non-drop entity (NPCs, monsters, interactables) ranks above players.
- The tick histogram is in house (about 100 lines) instead of the `hdrhistogram` crate; ADR-0077 records why.
- The second half of review M2 (NPC contact damage checks every player in the world) is not changed.
- `tools/tick_histogram_window.py` is not in `scripts/check.sh`; the check scripts were left alone in this phase.
- Contract change: a moving player is dirtied as an observer only when its own AOI rects change (see Tests).

### For later phases

- Environment: `PURGATORY_AOI_KNOWN_CAP` (8..=192, default 64).
- New artifacts: `tick_histogram.json`, `tick_histogram.ndjson` (schema 1). New stat: `input_mailbox_stalls`.
- `GameplayTx::send_input` and `send_held_cancel` are gone; connections call `with_connection_mailbox` once and hand input over with `try_send`.
- `World::platforms_at`, `platform_count_at`, `take_platform_scratch` / `return_platform_scratch` are the way to read platforms; `iter_platforms` still scans every slot and is for tools and tests.
- Open costs: `InterestFanoutIndex::clear_observer` is O(subjects); the 120-sample ring still uses `remove(0)`; NPC contact damage is still world-wide; the cap is one budget shared by NPCs and players (a crowd of NPCs can hide players).
- Load harness: before trusting a run, read the gate notes on dead characters, leases, unexpected disconnects and the shutdown race.
- Before Phase 2: find the cause of the mid-run `transport_loss` disconnects (see the gate notes). Done: see "Phase 0/1 review fixes".

## Phase 0/1 review fixes

Status: committed locally on `feat/mmo-overhaul` (not pushed). Protocol stays v35; no wire change. ADR-0078 records the one-shot and supersede decisions.

### Unexpected disconnects (review B.1): cause found and fixed

**What the disconnects were.** The bot now prints the inner quinn error for `write: connection lost`. The server's `disconnect` line now gives `exit=` (which part of the connection loop ended) and `close_reason=` (the transport's own reason). In every disconnect counted below, on both builds, the bot's error was quinn's `the endpoint encountered an internal error and cannot continue with the connection: too many gaps in stream buffer`. On the Phase 1 diagnostic server the same connections show `exit=datagram transport_loss=true close_reason=aborted by peer: the endpoint encountered an internal error`. The bot's own QUIC stack aborted the connection; the server did not close it. (Verified from the bot event logs and the server logs of the runs below.)

**Why there was so much control traffic.** `broadcast_presentation_oneshot` sent every presentation one-shot to every connection on the server. In each run about 5,690 Hurt one-shots started in roughly 105 s on both builds. With 300 connections that is about 16,000 control messages a second, about 54 a second per bot. The bot harness reads one control frame per bot per tick: `poll_control` takes one frame, and the reader task's channel holds one. So each bot's unread control data grew by about 24 messages a second. (Counts verified from the server logs. The read rate comes from reading `tools/bot_client/src/session.rs`.)

**Why that ends in "too many gaps" (inferred, not verified).** From reading quinn-proto 0.11.17 `connection/assembler.rs`: the receive buffer defragments when its over-allocation passes a threshold, and it never merges buffers it has already defragmented. A growing unread backlog of tiny frames can therefore push the chunk count past `MAX_CHUNKS` (1024) without any packet loss, and quinn reports that as "too many gaps". Packet loss on loopback could add real holes as well. Neither was measured directly.

**Fix.** A one-shot now goes only to the actor's own connection and to the observers whose known set holds the actor (`InterestFanoutIndex::knows`). The connection task writes the events already queued (up to 32) as one buffer instead of one write each.

**Runs.** Each build ran 300 bots for 2 minutes with the same command as the Phase 1 gate. Before each run the script waited 75 s and reset health. Baseline and Phase 1 runs were interleaved. All runs used the same bot binary, which only adds the error detail. "Phase 1" is `b0d9a76` plus disconnect logging. "Baseline" is the original `9ef16bb` server. Tick p99 is from `tools/tick_histogram_window.py --from 20 --to 120`. The baseline server has no histogram.

| Build | Unexpected disconnects per run | All "too many gaps"? | `A5_ONESHOT fanout dropped` per run | Tick p99, 20-120 s (ms) | Overruns per run |
| --- | --- | --- | --- | --- | --- |
| Baseline `9ef16bb` | 4, 1, 1, 1, 2 (9 in total) | yes | 4,516-5,816 | n/a | 237-352 |
| Phase 1 `b0d9a76` + logging | 8, 10, 17, 5, 20 (60 in total) | yes | 4,481-6,103 | 9.6, 12.9, 11.1, 14.1, 10.1 | 0-6 |
| Review fixes (this section) | **0, 0, 0, 0, 0** | n/a | 549-1,090 | 9.9, 11.6, 9.0, 10.4, 10.0 | 1-5 |

All 300 bots connected in every run, and every server shut down cleanly on the shutdown file. With the fixes, every run ended `run_status=COMPLETE`. `input_stall` and `artifact_batches_dropped` were 0 in all five fixed runs, and no superseded connection had to be force-closed.

**Not explained.** Phase 1 disconnected more often than the baseline (60 against 9 over five runs each) with the same one-shot volume. The fix removes the disconnects on Phase 1 either way, so this was not bisected. One unchecked idea: the baseline server's overrunning ticks (about 36 ms p99) spaced out its control writes.

**Still a harness limit.** The bot still reads one control frame per tick. A future burst of any other control message could rebuild the backlog. Draining every ready frame per tick in `poll_control` is a follow-up. It was not changed here because it would change what the gate measures.

### Other fixes

| Review item | Change | Where |
| --- | --- | --- |
| Phase 0: supersede close could be lost | Each live connection registers a close handle in `SessionTable`. After a same-process reconnect, a spawned task delivers the notice if the owner could not queue it. If the old connection is still in the table 5 s later, the task closes it from outside, which fails any write the old task is parked in. The old loop also closes after its notice even if writing it does not finish (2 s). | `apps/server/src/network/{session,handshake}.rs` |
| Phase 0: vacuous supersede test | The full-queue test fills the queue with `EnterCharacterRejected` markers and checks that the `AlreadyConnected` close comes last. | `gameplay.rs` |
| B.2 shutdown race | `ctrl_c()` and the shutdown-file wait are built and pinned once, outside the loop (`wait_for_shutdown`), so a request that arrives during a tick is latched. The line reads `PURGATORY server shutting down cause=signal|file`. | `apps/server/src/network/mod.rs` |
| B.3 input queue stats | `input_queue_current` is the deepest of the shared queue and any one connection mailbox at the start of each drain, and `input_queue_max` is its run maximum. Before, both read only the shared queue, which has carried no gameplay input since Phase 1. | `gameplay.rs`, `mod.rs`, `stats.rs`, `docs/PHASE_6G_QUEUE_INVENTORY.md` |
| B.4 artifact writer | `artifact_batches_dropped` appears in `tick_histogram.json` / `.ndjson` and at the end of the `PURGATORY tick histogram run` line. The interval histogram is cleared only after its batch was queued. The shutdown flush uses `try_send` against its deadline and cannot block forever. | `tick_domains.rs`, `tick_histogram.rs`, `mod.rs` |
| B.5 M6 was partial | Every control-stream update (interact, dialogue, portal, equipment, items, abilities, respawn, DEV commands), not only Input and HeldCancel, goes through `queue_update`: a `try_send` to the connection mailbox, with the stash and paused reader on a full mailbox. The `GameplayTx::send_*` methods that only the connection task used are removed; the DEV_ADMIN listener keeps the ones it uses. | `handshake.rs`, `gameplay.rs` |
| B.6 wording | The Phase 1 "per-subject classification" row and ADR-0077 now say per-pair cost reduction: every pair is still classified; each costs one position test. | this file, `docs/DECISIONS.md` |

### Tests added

- Supersede: `held_reconnect_with_a_full_old_queue_delivers_the_close_last`, `held_reconnect_force_closes_an_old_connection_that_never_drains` (both drive the Held branch of `activate_owned_character` with paused time); `reconnect_hands_back_the_sender_when_the_old_queue_is_full` rewritten.
- One-shots and control writes: `presentation_oneshot_reaches_only_the_actor_and_its_observers`; three `control_coalesce` tests (bounded batch with the same frames in order; a supersede notice ends the batch; a lone event).
- Shutdown: four `shutdown_tests` (flag set between polls, flag already set, signal between polls latched, no shutdown file means only the signal stops the server).
- Artifacts: `shutdown_flush_gives_up_when_the_writer_queue_stays_full`, `shutdown_flush_waits_at_most_the_limit_for_confirmation`, `a_dropped_batch_keeps_its_ticks_for_the_next_interval_line`.
- Known set: `eviction_with_the_leave_deferred_by_the_frame_budget`, `want_enter_dropped_before_it_is_sent_sends_nothing`, `known_cap_env_is_clamped_and_falls_back_to_the_default` (parsing moved into `known_cap_from`), `dirty_only_classify_matches_always_classify_on_random_moves` (400 ticks of seeded random moves, below the cap).

None of these was run against the code before its fix, so none is claimed to have failed before it.

### Gate result

- `./scripts/check.sh` on the code of commit `4e0bfdf`, macOS, 2026-12-11: exit 0, "PURGATORY quality gate OK". Only docs were being edited during the run, plus one comment in `gameplay.rs` (DEV_ADMIN wording) after it. The run includes fmt, workspace clippy `--all-features -D warnings`, `cargo test --locked --workspace` and the shipping server tests. Cargo results summed over all test binaries in the log: 3173 passed, 0 failed, 109 ignored. The Python, Node and content-validator steps passed.
- Each intermediate commit (`baff8dc`, `a8d0df2`, `925ebe5`) was checked alone in a temporary worktree with `cargo clippy -p purgatory-server -p purgatory-bot-client --all-targets --all-features -D warnings` and `cargo test -p purgatory-server`. All three were clean and passed: 418, 425 and 429 server tests, 0 failed.
- Load: the five runs in the table above (release build of the same code as `4e0bfdf`, bots from the diagnostic build). The PostgreSQL `--ignored` suites were not rerun; nothing here touches persistence.

### Unverified

- The quinn mechanism above was inferred from reading quinn-proto, not reproduced in isolation.
- Why Phase 1 disconnected more often than the baseline before the fix.
- The force-close path is tested with a fake close handle in the session table, not through a real QUIC client that stops reading.
- Remote machines, Windows, Linux and CI: not run, the same as Phase 1.

## Phase 2: Accounts, authentication, transport security

Status: implemented locally on `feat/mmo-overhaul`, not pushed, not merged.
Version `12.3.0` (MINOR: a capability bundle). Protocol **v36**.
Decisions: ADR-0079 (accounts and signed session tokens) and ADR-0080
(verified TLS and admission hardening) in `docs/DECISIONS.md`.

### Done

| Item | Change | Where |
| --- | --- | --- |
| Token format | Ed25519 (`ring`) signed tokens `pgt1.<kid>.<claims>.<sig>`, 600 s lifetime, at most 900 s accepted, 30 s clock skew, key ids so several public keys can be live during rotation. Claims: account id, login, session id, token id. | `crates/auth_token` |
| Account store | Migration `0005_accounts`: `accounts`, `account_sessions`, `refresh_tokens` (SHA-256 only), `consumed_session_tokens`, `characters.account_id` with a composite foreign key to `(login, account_id)`, `register_account()` (SECURITY DEFINER). `AccountStore` trait with PostgreSQL and memory implementations and one contract test. | `crates/persistence/{migrations/0005_accounts.sql,src/accounts.rs,src/postgres.rs}` |
| Account service | `apps/auth` (axum on hyper, TLS via tokio-rustls or plain HTTP on loopback only): `/v1/register`, `/v1/login`, `/v1/refresh`, `/v1/logout`, `/v1/channels`, `/healthz`. argon2id (19 MiB, t=2), lockout after 5 failures for 15 min (unknown names too), per-IP fixed-window limits (login 20/min, register 5/10 min, refresh 60/min; IPv6 per /64), at most 4 concurrent hashes, 4 KiB bodies, 10 s header and TLS deadlines, 256 connections. Refresh tokens rotate; reuse revokes the session; a new login supersedes older sessions. | `apps/auth/src/*` |
| Protocol v36 | `Hello.credential: HelloCredential` (`SessionToken` kind 1 or `DevLogin` kind 2); `DisconnectReasonCode::Unauthenticated` (8) and `PreGameTimeout` (9). New golden bytes. | `crates/protocol/src/{message,version}.rs`, `crates/protocol/tests/wire_golden.rs` |
| Token check on the channel | Signature with `PURGATORY_AUTH_PUBLIC_KEYS`, then one persistence round trip that checks account, session and token id and records the token id (single use). Failures close with `Unauthenticated` and a short code. | `apps/server/src/network/{auth,handshake,persist}.rs` |
| Development login | Server feature `dev-login` (default on). Without it a `DevLogin` Hello and the `dev.probe` probe get `Unauthenticated`. A name that is an account cannot enter by development login. | `apps/server/Cargo.toml`, `abuse.rs`, `auth.rs` |
| Server TLS | `PURGATORY_TLS_CERT_FILE` / `PURGATORY_TLS_KEY_FILE`; the in-memory self-signed certificate only with feature `dev-tls` (default on). A shipping build refuses to start without a certificate, or without public keys. `PURGATORY_BIND_ADDR`. | `apps/server/src/network/{cert,endpoint,config,mod}.rs` |
| Admission | QUIC Retry before an admission slot is taken; one deadline over `incoming.await` and the Hello; 180 s pre-game deadline; the probe is rate limited like a player. A refusal finishes the control stream and waits up to 300 ms so the client reads the reason. New stats: `address_retries`, `unauthenticated`, `pre_game_timeouts`. | `apps/server/src/network/{mod,handshake,stats}.rs` |
| Client | Login screen gains a masked password field (Tab switches fields), a log-in / create-account toggle and an empty-password development login (feature `dev-login`). Account sign-in over HTTP/1.1 (`PURGATORY_AUTH_URL`, `https` required off loopback), then QUIC to the first listed channel with the token. Certificate trust from `PURGATORY_TLS_CA_FILE`; skip-verify only toward loopback and only with feature `dev-insecure-tls`. The QUIC endpoint binds `0.0.0.0` instead of `127.0.0.1`. New failure kinds. | `apps/client/src/{frontend_ui,app}.rs`, `apps/client/src/network/{auth_client,cert,runtime,state,failure}.rs` |
| Bot client | Sends `HelloCredential::DevLogin`; still needs a server with `dev-login`. | `tools/bot_client/src/session.rs` |
| Gate | `scripts/check_shipping_markers.py`: the development warning strings must be in default builds and absent from `--no-default-features` builds of server and client. Added to `check.sh`, `check.ps1` and the Hub gate list. | `scripts/*`, `apps/dev_hub/src/ui/gate_pipeline.rs` |
| Docs | `docs/SECURITY_PENTEST_CHECKLIST.md` (with local results), PROTOCOL v36, ARCHITECTURE networking note, POSTGRESQL_LOCAL_RUN, persistence contract, README / rules crate tables, VERSION. | `docs/*`, `README.md`, `.cursor/rules/00-purgatory-core.mdc` |

### Tests added

- `crates/auth_token`: 11 unit tests (round trip, tamper, wrong key, expiry, not yet valid, over-long lifetime, unknown fields, key list parsing, PEM).
- `crates/persistence`: memory account tests; PostgreSQL `account_contract_holds_on_postgresql` and `runtime_role_registers_accounts_and_characters_name_their_account` (runtime role, `LoginTaken` for development users and `dev.probe`, `account_id` set only on account characters, the foreign key refuses a mismatch, no direct inserts or deletes by the runtime role); the migration test checks existing characters keep `account_id` NULL.
- `apps/auth`: 25 tests (registration, generic answers, malformed bodies, lockout including unknown names, rate limits, refresh rotation and reuse, expiry, replay, supersede, logout, no-store, socket address, slow and oversized headers, TLS) plus 1 PostgreSQL test (`--ignored`).
- Protocol: `hello_v36_session_token_matches_golden_bytes`, `hello_v36_dev_login_matches_golden_bytes`, `disconnect_reasons_added_in_v36_match_golden_bytes`, `hello_v36_credential_bounds_are_enforced`, `session_tokens_are_not_printed_by_debug`, `current_protocol_version_is_36`; the discriminant test covers 8 and 9.
- Server, over real QUIC: `a_session_token_enters_pre_game_once_and_a_replay_is_refused`, `tampered_expired_foreign_and_unknown_account_tokens_are_refused`, `a_newer_login_supersedes_the_older_session_token`, `tokens_are_refused_when_no_public_key_is_configured`, `development_login_is_refused_when_disabled_but_the_probe_still_connects`, `an_account_name_cannot_enter_by_development_login`, `an_idle_pre_game_session_is_closed_at_the_deadline`, `an_entered_character_is_not_closed_by_the_pre_game_deadline`, `new_addresses_are_validated_with_a_quic_retry`, `the_readiness_probe_is_rate_limited_like_a_player`; unit tests for TLS sources and PEM loading.
- Client: `a_pinned_certificate_is_verified_by_key_and_name` (real QUIC), `without_anchors_only_loopback_may_skip_verification`, `a_ca_file_must_hold_a_certificate`, `auth_urls_require_tls_off_loopback`, `signed_in_debug_hides_the_token`, and three login-screen tests (masking, Tab, toggle, password handed over and cleared, password required without development login).

None of these ran against the code before its change, except that the existing suites ran before and after.

### Gate result

macOS (Darwin 27), cargo 1.100.1, PostgreSQL 18 (Homebrew), 2026-12-11.

- `./scripts/check.sh` on the code of commit `38ad4d2`: exit 0, "PURGATORY quality gate OK". 3253 passed, 0 failed, 112 ignored summed over all cargo test binaries; the shipping-marker step printed "development markers present, shipping build clean" for server and client. Docs and `VERSION` were edited while it ran, so it was run again on the final tree (commit `339d37a`, docs and `VERSION` included): exit 0, "PURGATORY quality gate OK", 3253 passed, 0 failed, 112 ignored, shipping markers clean.
- PostgreSQL, database `purgatory_p2_test` on a scratch cluster (not `Purgatory_dev`), `-- --ignored --test-threads=1`:
  - `cargo test --locked -p purgatory-persistence --lib postgres_tests`: 41 passed.
  - `cargo test --locked -p purgatory-server postgres_12c`: 21 passed (plus 1 in the startup binary).
  - `cargo test --locked -p purgatory-server --test postgres_startup`: 1 passed.
  - `cargo test --locked -p purgatory-auth postgres`: 1 passed.
- Release shipping build: `cargo build --locked --release -p purgatory-server -p purgatory-client -p purgatory-auth --no-default-features` exit 0. `grep -c -a -F` over the three release binaries found 0 occurrences each of "development logins are enabled", "in-memory self-signed development certificate", "server certificate verification is skipped", `DevOnlySkipServerVerification` and `generate_simple_self_signed`. `cargo tree --no-default-features -e normal` shows no `rcgen` in the server or client.
- Pentest: `docs/SECURITY_PENTEST_CHECKLIST.md`; every item run locally passed. Items not run are marked there.

### Persistence Impact

- Data class: account credentials (argon2id hashes), sessions, refresh-token hashes and consumed token ids in PostgreSQL; a new nullable `characters.account_id`. No authored content.
- Owner and commit boundary: `apps/auth` owns accounts, sessions and refresh tokens and commits each request in its own transaction. Channel servers only admit token ids (insert-if-absent) through the persistence worker. Character rows are still written by the game server; `account_id` is filled from `accounts` at insert.
- Pending: none; every write is synchronous to its request.
- Stale state and retries: a replayed or superseded token is refused; consumed token ids and finished sessions are pruned on later writes. A crash between login and channel entry leaves an unused token that expires in 10 min.
- Disconnect and restart: sessions survive restarts of either process; in-memory rate limits and lockout counters for unknown names reset with the auth process (account lockout is in the database and survives).
- Migration: `0005_accounts` (versioned, forward only). Existing characters keep `account_id` NULL and stay playable through development logins in development builds. Runtime grants are extended in `grant_runtime`.
- Tests: the PostgreSQL suites above.

### Unverified

- A stalled TLS handshake held against the new combined deadline (the tests cover a stalled Hello, not a peer that stops mid-handshake).
- Shipping server start-up refusals (no certificate, no keys) were not exercised by starting a process; they are checked by reading the code.
- Server-side token admission against PostgreSQL through a real QUIC connection: the QUIC tests use the fixture store; PostgreSQL admission is covered at the store level.
- The client login screen was not run interactively (no window opened); its input logic is unit tested.
- Windows, Linux and CI were not run.
- The argon2 concurrency cap (503 `busy`) has no test.

### Deviations

- **Screen order.** The owner's decision is account → character select → channel select. This phase keeps the existing order (login → channel select → character select) and enters the first channel the account service lists. Reason: the roster and character creation are served by the channel connection today; showing characters before choosing a channel needs account-level roster and creation calls (in `apps/auth` or a lobby service), which belongs with the Phase 3 channel split. The roster is already per account (`characters.account_id`).
- **No webpki roots.** The client trusts only `PURGATORY_TLS_CA_FILE` (a private CA or the pinned server certificate). Adding public roots needs a new dependency (`webpki-roots`), not in the lockfile; left for the deployment phase.
- **Refresh tokens are not used by the client yet.** It signs in again for each connection (the session token is single use per channel admission). Using refresh for reconnect and channel change is Phase 3 work.
- **Rate limits are per process and in memory.** Several auth processes multiply the per-IP limits; account lockout is in the database.
- **One database connection in `apps/auth`**, behind a mutex. Enough for local and small tests, not for load.
- **The login screen reuses the frontend's existing palette.** `docs/UI_DESIGN_LANGUAGE.md` tokens describe in-game windows; the new password field and toggle copy the existing username-field and button styles on that screen.
- **Login failure text is coarse.** The client shows one status per failure kind ("Login refused", "Account service unavailable"); the specific code (`locked`, `username_taken`, `password_too_short`) goes to the network trace only.

### For later phases

- Environment: `PURGATORY_AUTH_BIND`, `PURGATORY_AUTH_TLS_CERT_FILE`, `PURGATORY_AUTH_TLS_KEY_FILE`, `PURGATORY_AUTH_SIGNING_KEY_FILE`, `PURGATORY_AUTH_KEY_ID`, `PURGATORY_AUTH_CHANNELS` (auth); `PURGATORY_AUTH_PUBLIC_KEYS`, `PURGATORY_TLS_CERT_FILE`, `PURGATORY_TLS_KEY_FILE`, `PURGATORY_BIND_ADDR` (server); `PURGATORY_AUTH_URL`, `PURGATORY_TLS_CA_FILE` (client). `purgatory-auth --generate-key <path>` writes a 0600 key and prints the public key line.
- Phase 3 channel servers verify the same tokens with the same public keys; `crates/auth_token` has no server dependencies. Channel change should mint a new session token through `/v1/refresh` (tokens are single use per admission).
- Character select from the account (owner's screen order) needs roster and creation outside the channel connection.
- The load bots still use development logins; a token-based bot mode is needed before load tests on a shipping-feature server.

## Replication review fixes

Status: committed locally on `feat/mmo-overhaul` (not pushed). No wire or protocol change. ADR-0078 has an amendment and new consequence text.

- **One-shot on Enter.** A one-shot that started in the tick an actor appeared somewhere new (a respawn, a transition, a hit at an observer's first Enter) never reached the observers who got the actor's Enter in that publish: the fan-out ran first, the observer did not know the actor yet, and the Enter record carries no one-shot. `publish_snapshots` now collects the entities each observer was sent an Enter for (`ObserverReplicationState::take_entered`) and sends that observer each entity's live one-shot. The control stream and replication stream are unordered against each other, so the client must hold an early one-shot until the Enter. An observer can get the same one-shot twice in rare orderings (harmless). Test: `respawn_recovery_reaches_an_observer_at_the_new_place_on_enter` (owner level, no hand-seeded known edges; checked to fail when the new delivery is removed).
- **Interact channel overflow.** Results the client waits for were dropped silently when the 16-slot channel was full, and a one-shot burst could cause it. One-shots now use at most 4 slots (`ONESHOT_QUEUE_BUDGET`). Every owner-to-client send in `gameplay.rs` and `durable_owner_methods.rs` except the supersede notice goes through `deliver_result` (counts a full channel), and one-shots through `deliver_oneshot`. New stats `interact_results_dropped` and `oneshots_dropped`, on the `PURGATORY server stats` line as `interact_drop=` and `oneshot_drop=`. Tests: `a_burst_of_oneshots_cannot_displace_a_pickup_result`, `a_full_interact_channel_counts_the_dropped_result`, `enter_delivers_no_oneshot_for_an_actor_without_a_live_one`, and the summary assertions in `stats.rs`.
- **Missing tests.** `input_depth_at_drain_is_the_deepest_queue_when_the_drain_began` (mailbox, deepest-of-several, shared queue, empty); `a_non_input_update_into_a_full_mailbox_is_stashed_in_order` (pickup then equip stashed, order kept, applied after a slot frees, stall counter).
- **Not changed.** The `send_*_result` helpers in `gameplay.rs` are now `&self` methods (they count drops); `reject_pending_abilities` builds its events first and sends after the binding borrow ends.

## Phase 2 review fixes

Status: committed locally on `feat/mmo-overhaul` (not pushed). Version `12.3.1` (PATCH: security fixes). Protocol stays **v36**: the session token gained an `aud` claim, but `Hello` carries the token as opaque bytes and the protocol goldens use opaque test tokens, so no wire bytes changed. ADR-0079 and ADR-0080 have amendments; `docs/SECURITY_PENTEST_CHECKLIST.md` has a "Review-fix rerun" section.

- **Lockout race (review S9, major).** The lock was read before hashing and written after, so attempts sent together all checked a password. Attempts are now reserved first: `AccountStore::begin_login` is one conditional `UPDATE ... RETURNING` on the account row, and the in-memory layers use `AttemptLock::reserve` under their mutex; an attempt whose password was never checked is released. Tests: `concurrent_attempts_check_at_most_the_lock_limits_in_memory`, the PostgreSQL-backed auth test (now concurrent), persistence `concurrent_login_attempts_on_separate_connections_reserve_at_most_the_policy`, `a_busy_hashing_queue_does_not_count_the_attempt`.
- **Connection slots (major).** `serve.rs` caps each client (IPv4 address, IPv6 /64) at 8 of the 256 connections, checked on accept. A request body must arrive within 10 s (`408 body_timeout`). The per-client rate limit is route middleware that answers before the body is read. Tests: `one_client_cannot_hold_more_than_its_share_of_connections`, `each_client_has_its_own_connection_cap`, `a_body_that_never_arrives_is_cut_off`, `the_rate_limit_answers_before_the_body_is_read`.
- **Runtime role grants.** Column-level: `accounts` `SELECT` and `UPDATE (failed_logins, locked_until)`; `account_sessions` and `refresh_tokens` `SELECT, INSERT, DELETE` plus `UPDATE` of their revocation and spend columns; `consumed_session_tokens` `SELECT, INSERT, DELETE` (the game server's only account writes, for admission). `runtime_role_registers_accounts_and_characters_name_their_account` now runs the whole auth flow and token admission under the runtime role and checks 8 forbidden column updates.
- **Lockout DoS.** Two layers: a name from one client network (/24, /48) locks after 5 failures for that network only; a name from everyone locks after 50 (account row, or memory for missing names). `purgatory-auth --unlock <login>` clears an account. Tests: `five_failures_lock_a_name_for_that_network_only_even_against_the_right_password`, `failures_from_many_networks_lock_the_name_for_everyone`.
- **Name existence.** Missing names go through the same layers and answers as accounts (`unknown_names_lock_like_accounts_so_lockout_does_not_reveal_accounts`); their name-wide count is forgotten on registration (`an_unknown_name_lock_does_not_follow_the_name_into_a_new_account`); a full map evicts instead of failing open. The register 409 is accepted in ADR-0079.
- **Limiter maps.** No global refusal at 100 000 keys: a full map evicts one entry (an expired one if any of 32 probed is). Expired entries are swept every 30 s by `AuthState::spawn_sweeper`, not on the request path.
- **Shipping proxy check.** `check_shipping_markers.py` also looks for `generate_simple_self_signed`, `generate_dev_only_self_signed` and `DevOnlySkipServerVerification` by symbol; `abuse.rs` has a const assert that a non-test build without `dev-login` admits no development login.
- **Client plain HTTP.** Sent only to a resolved loopback address (`plain_http_connects_only_to_a_resolved_loopback_address`).
- **Token audience.** `aud` = `PURGATORY_DEPLOYMENT_ID`; `VerifyingKeys::parse_list(list, audience)`; `wrong_audience` refusal (`a_token_for_another_deployment_is_refused`, and a case in `tampered_expired_foreign_and_unknown_account_tokens_are_refused`). Channel servers take the audience from their PostgreSQL settings, so `PURGATORY_AUTH_PUBLIC_KEYS` now requires PostgreSQL to be configured.
- **Bad CA file.** The client network task keeps running; each connect ends in `TlsNotConfigured` (`a_bad_ca_file_fails_each_connect_as_tls_not_configured`).

### Persistence Impact

- Data class: account lockout counters (`accounts.failed_logins`, `locked_until`); no schema change and no migration. Grants on the account tables change at the next bootstrap (revoke, then grant).
- Owner and commit boundary: `apps/auth`. `begin_login` reserves an attempt in one statement (autocommit) before the password is checked; `open_session` clears the count and lock in its transaction; `unlock_login` is one statement run by the operator command.
- Pending and retries: none. An attempt reserved and then interrupted (a crash between the reservation and the password check) stays counted: at most one extra failure per interrupted attempt. A client that disconnects does not interrupt it: from its first in-memory reservation the login runs as its own task to its end, so the database count and the per-network count are always settled together (a panic in that task still unwinds and releases the in-memory reservation; the database count stays). A right password on a disabled account (403) or a failed `open_session` clears the count (`unlock_login`, best effort).
- Stale state: in-memory per-network locks, missing-name counts and rate limits are lost on restart and are per process (accepted, ADR-0079 amendment).
- Rollback: the old binaries read `failed_logins` and `locked_until` the same way; the narrower grants break nothing the old code did except `UPDATE` of other columns, which the old code did not run.

### Gate result

macOS (Darwin 27), PostgreSQL 18 (Homebrew) scratch cluster, database `purgatory_p2_test` (not `Purgatory_dev`), 2026-12-11.

- `./scripts/check.sh`: exit 0, "PURGATORY quality gate OK"; 3283 passed, 0 failed, 113 ignored summed over all cargo test binaries; shipping markers (strings and symbols) clean for server and client. The first run failed one test, `serve::tests::a_client_that_never_finishes_its_headers_is_disconnected`. It was already flaky before these fixes: at `fb98ba4` it failed 8 of 12 runs alone, because a paused tokio clock with real sockets can jump to the client's timeout before the server arms its header timer. It now runs on real time and also checks the close comes at the header timeout; after that it passed 3 of 3 runs of the auth suite and the whole gate.
- PostgreSQL, `-- --ignored --test-threads=1`: persistence `--lib postgres_tests` 42 passed (new: concurrent reservation; the runtime-role test now runs the auth flow and admission); server `postgres_12c` 21 passed; server `--test postgres_startup` 1 passed; `purgatory-auth postgres` 1 passed (now concurrent).
- Live pentest of the changed rows against `purgatory-auth` (disposable schema `p12a_rf_pentest`, dropped): 12 of 12 passed; details in `docs/SECURITY_PENTEST_CHECKLIST.md`.

### Re-review fixes (2026-12-11)

- **Disconnect mid-login (major).** `login` validates the request, then runs `login_attempt` in `tokio::spawn` and awaits it, so a dropped handler future cannot release the in-memory reservation while the database keeps its count. Test: `a_client_that_disconnects_mid_login_does_not_release_its_counted_attempt` (fails without the spawn).
- **Disabled account.** A right password on a disabled account (403), or a failed `open_session`, clears the count with `unlock_login` (best effort). Test: `right_passwords_on_a_disabled_account_do_not_build_up_the_name_lock` (fails without the clear); the failed-`open_session` clear has no test.
- **Shipping markers on Windows.** Symbol markers are required in the default build only off Windows (the MSVC .exe keeps names in the PDB); absent-in-shipping is checked everywhere. `check.sh` and `check.ps1` call the same script. Not run on Windows.
- **Client.** The `resolve_target` doc comment is back on `resolve_target`.
- Gate: clippy (auth, persistence, client; all targets and features; `-D warnings`) clean; `cargo test -p purgatory-auth -p purgatory-persistence` pass; auth `postgres` 1 and persistence `postgres_tests` 46 pass against a throwaway database (dropped); `check_shipping_markers.py` pass.

### Not verified

- Many real source addresses (only 127.0.0.1 was used live; network separation is tested through the router with injected client addresses).
- Windows (`scripts/check.ps1` not run), Linux and CI.
- A release build was not rebuilt for this change; the marker check uses debug builds.
- A channel server process started with `PURGATORY_AUTH_PUBLIC_KEYS` and no PostgreSQL now fails at startup; this path has no test.

### Follow-ups

- A dedicated auth database role (ADR-0079 amendment, residual risk): the game server can still insert sessions and refresh tokens and read password hashes.
- Shared lockout and rate-limit state if several auth processes run (today each has its own).

## Phase 3: Split the process — channel processes and the World Director

Status: committed locally on `feat/mmo-overhaul`, not pushed, not merged.
Version `12.4.0` (MINOR: a capability bundle). Protocol **v37**.
Decisions: ADR-0081 (one channel server process per channel; channel change reconnects with a ticket), ADR-0082 (Director link over HTTP; PostgreSQL stays the only durable bus) and ADR-0083 (the lease generation is the transfer epoch; Director-signed channel tickets) in `docs/DECISIONS.md`.

The owner's decision replaces the plan's zone split: MapleStory-style **channels**. One process hosts one channel with every open map, so portals stay in-process. The cross-process transfer is used for channel change (with a cooldown); login placement uses the Director's channel list. Characters and items are shared through PostgreSQL. Private instances stay inside the channel process as before.

### Done

| Item | Change | Where |
| --- | --- | --- |
| ADRs | ADR-0081, ADR-0082, ADR-0083. | `docs/DECISIONS.md` |
| Channel tickets | `typ` = `channel_ticket` in the ADR-0079 envelope, signed by the Director's own Ed25519 key; claims `aud`, `sub`, `login`, `sid`, `chr`, `ch`, `generation`, `jti`, 15 s lifetime. A ticket is not a session token and the other way round. | `crates/auth_token` |
| Lease epoch | Migration `0006_channel_leases`: `character_leases.holder_channel`. `move_lease` (Director: g → g+1 at the target, 10 s arrival window, target generation must be live) and `admit_transfer` (target: g+1 → g+2). Runtime grants extended. | `crates/persistence/{migrations/0006_channel_leases.sql,src/lifecycle.rs,src/postgres.rs,src/service.rs}` |
| Protocol v37 | Client `ChangeChannel` (50), server `TransferTo` (51) and `ChangeChannelRejected` (52), `HelloCredential::TransferTicket` (kind 3, v37 only), `DisconnectReasonCode::TransferFailed` (10). Golden bytes. | `crates/protocol/src/{channel,message,version}.rs`, `crates/protocol/tests/wire_golden.rs` |
| World Director | `apps/world_director` (axum): heartbeat registry (2 s, down after 6 s), `GET /v1/channels`, `POST /v1/transfer` (lease compare-and-set plus ticket), `GET /v1/presence/{login}`, service token, loopback-only bind. `crates/world_link`: the shared HTTP client and wire types (plain HTTP only to loopback). | `apps/world_director/*`, `crates/world_link/*` |
| Channel server | `PURGATORY_CHANNEL_ID` (1..=99) claims `channel_generations` row N instead of 0; heartbeats to the Director; `ChangeChannel`: 5 s cooldown, freeze, wait for the pending durable command (up to 5 s), save under the lease, Director move (3 s timeout), `TransferTo`, remove without a second save. An unclear Director answer is settled by one lease renewal. Ticket arrivals are checked for channel, character, single use (account tickets through the account store) and admitted by `admit_transfer`. Shutdown prints `PURGATORY channel stats`. | `apps/server/src/network/{channel,auth,handshake,gameplay,persist,mod}.rs` |
| Auth placement | `PURGATORY_AUTH_DIRECTOR_URL`: `/v1/channels` and the login reply list the Director's channels, live ones least loaded first, then full, then down; 1 s cache; falls back to `PURGATORY_AUTH_CHANNELS` when the Director is unreachable or lists none. | `apps/auth/src/{api,config,main}.rs` |
| Client | `TransferTo` closes the session and reconnects inside the same attempt with the ticket; enters the same character without the frontend; must reach `Welcome` within 10 s, otherwise `TransferFailed`. A non-dismissible "Changing Channel" dialog covers the move; the old world is reset while open windows stay. `C` opens Attributes; channel change is Settings → Change Channel (`PURGATORY_CLIENT_CHANNELS`, default 1). Refusals show their reason. The dev overlay channel buttons send `ChangeChannel`; the client no longer sends `DevSetChannel`. | `apps/client/src/{channel_ui,app,lifecycle,main}.rs`, `apps/client/src/network/{runtime,state}.rs`, `apps/client/src/debug/*` |
| Soak bot | `purgatory-channel-soak`: N bots hop channels at random holds, toggle an item on and off between hops, recover through a development login on another channel when a channel dies, and write JSON stats (transfer p50/p95/p99, source time, refusals, errors). | `tools/bot_client/src/{channel_soak,bin/purgatory_channel_soak}.rs` |
| Launcher | `scripts/start_world.sh --channels N [--release] [--no-auth]`: Director, N channels, optional auth; generates the Director key and service token in the run directory (mode 600, never printed). | `scripts/start_world.sh` |
| Docs | PROTOCOL v37, ARCHITECTURE, persistence contract (migration 6), README (local world, env vars), VERSION. | `docs/*`, `README.md`, `VERSION` |

### Tests added

- `crates/auth_token`: `a_channel_ticket_round_trips_and_is_not_a_session_token`, `a_ticket_is_refused_when_expired_foreign_or_from_another_key`, `ticket_fields_are_validated_after_the_signature`.
- `crates/persistence` (PostgreSQL, `--ignored`): `a_moved_lease_fences_the_source_and_admits_the_target_once`, `an_unclaimed_arrival_expires_and_the_character_logs_in_anywhere`, `concurrent_moves_of_one_lease_admit_exactly_one`, `the_runtime_role_can_move_and_admit_leases`.
- Protocol: `channel_change_messages_v37_match_golden_bytes`, `hello_v37_transfer_ticket_matches_golden_bytes`, `channel_change_v37_bounds_are_enforced`, `grants_do_not_print_tickets_and_messages_round_trip`.
- World Director and link: `a_transfer_moves_the_lease_once_and_signs_a_ticket_for_the_target`, `down_full_and_storage_failures_are_refused_without_a_ticket`, `a_silent_channel_is_down_and_refuses_arrivals`, `service_routes_need_the_token`, `channels_go_down_without_heartbeats_and_fill_with_arrivals`, `an_older_generation_cannot_replace_a_restarted_channel`, `config_needs_a_key_a_token_and_a_loopback_bind`, `director_urls_are_loopback_http_only`, `an_unreachable_director_is_unavailable`, `tokens_compare_exactly`.
- Server: `transfer_freeze_saves_then_leaves_without_a_second_save_or_thaws`, `a_lost_lease_or_an_unfrozen_binding_cannot_transfer`, `channel_config_defaults_and_bounds`.
- Auth: `director_lists_put_the_emptiest_live_channel_first`, `an_unreachable_director_falls_back_to_the_configured_list`.
- Client: `a_channel_change_stays_in_game_and_a_failed_one_returns_to_the_frontend`, `the_picker_offers_other_channels_and_returns_the_pick`, `transfer_and_refusal_dialogs_fit_the_dialog_rules`.
- Soak bot: `channel_lists_parse_and_need_two_channels`, `percentiles_use_nearest_rank`, `the_toggle_follows_the_inventory`.

None of these ran against the code before its change; the existing suites ran before and after.

### Gate result

macOS (Darwin 27), PostgreSQL 18 (Homebrew) scratch cluster, 2026-12-12. Live runs used release builds, database `purgatory_p3_soak` (deployment `p3-soak`, not `Purgatory_dev`) with 18 development characters holding 3 items each (54 live items, quantity 162), three channels on 127.0.0.1:5001/5011/5021 and the Director on 127.0.0.1:7790. "Item ledger" means: before and after each run, every live `item_instances` row (id, owner, definition, quantity) was listed and compared, plus counts of live, owned, ground and retired items and live leases. After the last process stopped, the runs waited for leases to expire (chaos) before counting.

| Run | Result |
| --- | --- |
| Soak, 12 min (`--bots 18 --duration 720s --hold-min 5s --hold-max 9s`) | 1831 channel changes, 1831 arrivals, 0 errors, 0 refusals, 0 `TransferFailed`. Transfer (request to `Welcome` on the target) p50 21.3 ms, **p95 29.8 ms**, p99 48.1 ms, max 122.9 ms; source side (freeze, save, Director move) p50 13.3 ms, p95 17.5 ms. Director compare-and-set p50 1.2 ms, p95 2.0 ms, max 34.7 ms. 9849 equip/unequip toggles accepted between changes. Channel stats: out 609/604/618, in 610/602/619 (sums 1831 = 1831), 0 lost. Tick p99 about 0.26 ms, max 20.1 ms. **Item ledger: 54 rows before and after, ids, owners, definitions and quantities identical; 0 duplicated, 0 lost; 0 leases left.** |
| Chaos (`kill -9` channel 2 at +30 s right after a channel change line, restart after 67 s, 18 bots for 200 s) | 454 completed changes, transfer p95 29.3 ms, 0 `TransferFailed`. The Director showed channel 2 down 9 s after the kill (up at +3 s) and refused 84 moves to it (`channel down`). 8 tickets issued to channel 2 in the 6 s before it was marked down could not be used (connection timeout); those characters' leases expired 10 s later. Bots whose character had been on channel 2 got `Occupied` until its leases expired (36 refusals); recovery by logging in elsewhere took p50 9.0 s, max 41.1 s (10 recoveries). The restarted channel 2 claimed a new generation and took 108 arrivals. **Item ledger: identical; 0 duplicated, 0 lost; 0 leases left.** |
| Chaos, first attempt | Restart 40 s after the kill was refused (`channel 2 generation 2 is still live; refusing to start`), as designed: a channel generation lives 60 s. The script was changed to restart after 67 s. Ledger identical. |
| Chaos, invalid attempt | The Mac went to sleep for 16 min during the run. Every channel lost its generation and its leases; channels stopped admission and refused saves with `LeaseLost`, changes were refused (`busy`, `storage failure`). Ledger identical. Not counted; later runs held the machine awake with `caffeinate`. |
| Smoke | 6 bots 30 s: 17/17 changes, p95 25 ms. 18 bots 45 s with items: 80 changes, p95 25.2 ms, 608 equips, 0 errors, ledger identical, channel stats out 290 = in 290. |

The plan's gate is: bots cross between 3 processes for **an hour** with 0 item duplication or loss; a chaos kill mid-transfer; transfer p95 ≤ 2 s. Met: 3 processes, 0 duplication or loss, chaos kill, p95 about 30 ms. **Not met: the one-hour duration** (12 min run).

Checks on the final code (docs edited afterwards):

- `./scripts/check.sh`: exit 0, "PURGATORY quality gate OK"; 3316 passed, 0 failed, 117 ignored summed over all cargo test binaries; shipping markers clean for server and client. `VERSION` 12.4.0 was in the tree.
- PostgreSQL, throwaway database on the scratch cluster (not `Purgatory_dev`), `-- --ignored --test-threads=1`: persistence `--lib postgres_tests` 46 passed (4 new lease-move tests); server `postgres_12c` 21 passed (plus 1 in the startup binary); server `--test postgres_startup` 1 passed; `purgatory-auth postgres` 1 passed. The Director has no PostgreSQL-only tests; its lease moves go through the persistence functions tested above.

### Persistence Impact

- Data class: character lease rows (`character_leases.generation`, new `holder_channel`), channel generation rows (one per channel id instead of the single id 0), consumed ticket ids for account tickets (same table as session tokens). Character snapshots and items are written exactly as before; no new item path.
- Owner and commit boundary: the source channel owns the character until the Director's `move_lease` commits (one transaction, row lock, compare-and-set on generation, holder channel, expiry and a live target generation). From that commit the target owns it; `admit_transfer` is the target's own compare-and-set. The source saves the snapshot under its lease **before** asking for the move, and removes the character afterwards without a second save.
- Pending: the source waits up to 5 s for the character's pending durable command before saving; a still-pending command refuses the change (`busy`). Nothing is written behind the move.
- Stale state and retries: after the move every lease-checked write by the source (save, durable command, renew, release) fails with `LeaseLost`. A ticket is single use (generation g+1 can be admitted once). An unclear Director answer (timeout) is settled by one lease renewal on the source: renewed means nothing moved, `LeaseLost` means it moved and the client is disconnected with `TransferFailed`.
- Disconnect and restart: a client that never arrives leaves a lease that expires 10 s after the move; the next login anywhere admits the character at the snapshot the source saved. A killed channel leaves its leases and its channel generation to expire (60 s); a restart before that is refused (`channel N generation G is still live`), by design. The Director keeps no durable state; it rebuilds its registry from heartbeats within one interval.
- Migration: `0006_channel_leases` (versioned, forward only). Existing databases must be migrated before a Phase 3 server starts. Existing leases keep `holder_channel` NULL and cannot be moved until re-admitted.
- Tests: the PostgreSQL suites below (four new lease-move tests in `postgres_tests`) and the item ledger in the gates.

### Unverified

- **The 1 h soak was not run.** The gate asks for an hour; a 12 min soak was run instead (below).
- **The client's channel change was not run against a live world.** No game window was opened; the client runtime's `TransferTo` reconnect, the 10 s entry deadline, the loading dialog and the `C` picker are covered by unit tests (lifecycle, dialogs) and by reading the code. The live soak drives the same server path through the bot client, which has its own copy of the reconnect.
- An **account** (session token) channel change was not run live: the soak uses development logins and development tickets. The account ticket path (`admit_session_token` with the ticket's `jti`/`sid`) is covered by reading the code and the shared admission test of Phase 2, not by a ticket-specific test.
- The auth service's Director-backed channel list was unit tested (ordering, and the fallback when the Director is unreachable), not run against a live Director (the bots enter channels directly).
- `scripts/start_world.sh` was used for the smoke runs; the gate runs used a scratch harness with the same binaries and environment so the processes could be killed one by one.
- A Director restart during a soak (registry rebuilt from heartbeats) was not exercised live; its unit tests cover the registry.
- Windows (`scripts/check.ps1`, Dev Hub), Linux and CI were not run.

### Deviations

- **Channels instead of zones** (owner's decision): portals stay in-process; the plan's "portals to non-local zones go through transfer" does not apply. The transfer machinery is the same one a zone split would need.
- **No `characters.lease_epoch` column.** The epoch is the existing `character_leases.generation` plus a new `holder_channel` (ADR-0083).
- **Plain-HTTP Director on loopback only**, with a shared service token. TLS or mTLS for a Director on another host is future work (ADR-0082).
- **Login placement is the auth list order** (live channels least loaded first). The client still enters the first listed channel; there is no channel select screen yet (the Phase 2 screen-order deviation stands).
- **The channel picker is minimal**: a message dialog with up to three other channels (Settings), not a designed window.
- **No automatic restart of a dead channel.** The plan's "the Director then reassigns the zone" becomes: the Director shows the channel down within 6 s and refuses moves to it; players reconnect through login elsewhere; an operator (or the launcher) restarts the process after its generation expires (60 s).
- **Dev Hub** was not extended; the one-command start is the POSIX `scripts/start_world.sh` only. It stops on Ctrl-C / SIGTERM (a backgrounded bash job ignores SIGINT).
- **Existing databases need migration 6** before a Phase 3 server starts.

### For later phases

- Environment: `PURGATORY_CHANNEL_ID`, `PURGATORY_CHANNEL_NAME`, `PURGATORY_CHANNEL_PUBLIC_ADDR`, `PURGATORY_CHANNEL_SERVER_NAME`, `PURGATORY_CHANNEL_CAPACITY`, `PURGATORY_DIRECTOR_URL`, `PURGATORY_DIRECTOR_SERVICE_TOKEN`, `PURGATORY_DIRECTOR_PUBLIC_KEYS` (server); `PURGATORY_DIRECTOR_BIND`, `PURGATORY_DIRECTOR_SIGNING_KEY_FILE`, `PURGATORY_DIRECTOR_KEY_ID`, `PURGATORY_DIRECTOR_SERVICE_TOKEN` (Director; `purgatory-world-director --generate-key <path>`); `PURGATORY_AUTH_DIRECTOR_URL` (auth); `PURGATORY_CLIENT_CHANNELS` (client).
- Phase 4: every channel change costs one snapshot save, one Director transaction (row lock on the lease) and one admission transaction; the Director's compare-and-set (`cas_us` in its log) had p50 1.3 ms, p95 2.0 ms, p99 3.3 ms and max 58 ms over 462 moves in the chaos run. Lease renewal and channel generation renewal share the persistence worker with saves; the plan's dedicated renewal lane matters more with N processes. ID allocation is still the global `next_item_instance_id` row.
- The killed channel's players cannot log in for up to 60 s (their leases are still live); a shorter lease or an operator "release channel N" command would shorten recovery.
- Phase 5 (social) should run beside the Director, not inside a channel; presence is already answerable from the lease rows (`GET /v1/presence/{login}`).
- A channel select screen (owner's screen order) can use the Director list the auth service already returns.

## Phase 3 review fixes

Status: committed locally on `feat/mmo-overhaul`, not pushed, not merged. Version `12.4.1` (PATCH). Protocol stays **v37**; no wire change. Amendments to ADR-0081, ADR-0082 and ADR-0083 in `docs/DECISIONS.md`.

| Review item | Fix | Where |
| --- | --- | --- |
| MAJOR: a refused or unclear change thawed with stale revisions | The handoff save commits revision r+1 before the Director answers. `complete_transfer_stop` takes the saved revision; a thaw after a committed save adopts it as committed and persistence revision (max, like a save report). Before, the next durable command expected r and failed `StateBlocked`. | `apps/server/src/network/{gameplay,channel}.rs` |
| MAJOR: heartbeat ignored `channel_live` | The heartbeat loop stops for good once the channel generation is lost, so the Director shows the channel down within 6 s instead of listing a channel that refuses everyone. | `apps/server/src/network/{channel,mod}.rs` |
| Client channel never set from login | `SessionTarget` carries the channel id (account login: the first listed channel; `TransferTo`: its channel; development login: none). `Connected` and `FrontendSessionReady` carry it; `NetworkView.channel` is set on `Connected` and cleared in `clear_session_local`. | `apps/client/src/network/{runtime,state}.rs` |
| Director URL without ticket keys | `ChannelRuntime::from_vars` refuses `PURGATORY_DIRECTOR_URL` without `PURGATORY_DIRECTOR_PUBLIC_KEYS`, so the process does not start. | `apps/server/src/network/channel.rs` |
| `change_channel` branches untested | A loopback fake Director plus scripted persistence: refused → thaw at the saved revision; unclear answer + renewed lease → thaw; unclear answer + lost lease → `Lost`, character out of `World`; granted → `Moved`. | `apps/server/src/network/{channel,persist}.rs` |
| Transfer left interaction UI state | `reset_session_world` also resets `ui_runtime`, the speech and choice bubble hit areas and the click edges. | `apps/client/src/app.rs` |
| `Busy` doc vs code | Enforced: `freeze_for_transfer` refuses a dead character, one in a dialogue and one in a private instance (plus the existing pending-command wait). PROTOCOL.md lists the four reasons. | `apps/server/src/network/gameplay.rs`, `docs/PROTOCOL.md`, `crates/protocol/src/channel.rs` (doc already said so) |
| Docs drift | DECISIONS: `transfer_lease` → `move_lease`, `TransferRefused` → `TransferFailed`; persistence contract and this file: `move_lease`. `check_shipping_markers.py` docstring says what Windows checks. | `docs/*`, `scripts/check_shipping_markers.py` |
| Gate not reproducible | `scripts/channel_soak.sh`: the soak plus item ledger from the gate, repo-relative (see "Gate result" below). `tools/bot_client/src/channel_soak.rs` already pointed at this path. | `scripts/channel_soak.sh` |
| Auth Director fallback | A failed or empty Director answer is cached like a list (1 s), so an unreachable Director costs one request per second; the warning is logged at most once a minute with a suppressed count, and recovery is logged once. | `apps/auth/src/api.rs` |
| `start_world.sh` chmod | Only a run directory the script creates is set to mode 700. | `scripts/start_world.sh` |

### Tests added

- Server (owner): `a_thaw_after_a_committed_transfer_save_adopts_its_revision`, `a_dead_character_or_one_in_a_dialogue_cannot_change_channel`.
- Server (`change_channel` with a fake Director): `a_refused_change_thaws_at_the_saved_revision`, `an_unclear_answer_with_a_renewed_lease_thaws`, `an_unclear_answer_with_a_lost_lease_leaves_world`, `a_granted_change_moves_the_character_out`, `heartbeats_stop_once_the_channel_generation_is_lost`; `channel_config_defaults_and_bounds` now also refuses a Director URL without keys.
- Server (PostgreSQL, `--ignored`): `postgres_12c_refused_channel_change_thaws_at_the_saved_revision` (freeze, save under the lease, Director refuses, thaw, equip commits). **Run against the code with the fix removed (thaw without the revision), it fails**: the equip expected revision 2, the database held 3.
- Client: `the_session_channel_comes_from_the_connect_target_and_is_cleared`.
- Auth: `a_failed_director_answer_is_cached_like_a_list`.

Apart from the PostgreSQL test above, none of these ran against the code before its change.

### Gate result

macOS (Darwin 27), cargo 1.100.1, PostgreSQL 18 (Homebrew) scratch cluster, 2026-12-12.

- `./scripts/check.sh` on the code changes (before the docs and `VERSION` edits): exit 0, "PURGATORY quality gate OK"; 3332 passed, 0 failed, 119 ignored summed over all cargo test binaries; shipping markers clean for server and client. The first run stopped at `cargo fmt --check` (formatting only) and was rerun after `cargo fmt --all`. Run again on the final code tree (after the `heartbeat_loop` cleanup, the soak-script build fix and `VERSION` 12.4.1; only Markdown docs were edited afterwards): exit 0, "PURGATORY quality gate OK", 3332 passed, 0 failed, 119 ignored, shipping markers clean.
- PostgreSQL, database `purgatory_p3_test` (not `Purgatory_dev`), `-- --ignored --test-threads=1`: persistence `--lib postgres_tests` 46 passed; server `postgres_12c` 22 passed (the new thaw test included); server `--test postgres_startup` 1 passed; `purgatory-auth postgres` 1 passed. These ran before one later edit, which only removed a redundant block in `heartbeat_loop` (no PostgreSQL path).
- Channel soak through the new script, database `purgatory_p3_soak` (deployment `p3-soak`), release builds, 3 channels, 18 bots, 3 items each:

  ```sh
  # PURGATORY_DATABASE_URL (admin role on the scratch database) and PURGATORY_DEPLOYMENT_ID set in the environment
  scripts/channel_soak.sh --scratch-database --duration 180s
  ```

  453 channel changes of 453 requests, 0 refused, 0 `TransferFailed`, 0 errors, 2470 equips accepted. Transfer p50 21.2 ms, p95 25.3 ms, p99 55.2 ms, max 90.5 ms. Item ledger: 54 live items before and after, identical (each live item's id, owner, definition and quantity, plus the live, owned, ground and retired counts), 0 leases left: **0 items duplicated or lost**.
- **The script's first run tested stale binaries.** Its build step was one `cargo build -p purgatory-server -p purgatory-world-director -p purgatory-bot-client --bin purgatory-channel-soak`; the `--bin` filter applies to every package, so only the soak bot was rebuilt and the run used the server and Director built the night before (it passed, but proves nothing about these fixes). The script now builds in two commands. The run above rebuilt all three binaries, and the server binary contains the new heartbeat-stop message.

### Soak script and Director warning follow-ups (2026-12-12)

| Review item | Fix | Where |
| --- | --- | --- |
| MAJOR: the soak script could pass vacuously (the soak binary exits 0 with login failures, errors or no transfers) | After the soak, a Python check reads `soak.json` and fails the run when `transfers` is 0, `login_failures` or `errors` is non-zero, `transfer_failed_disconnects` is non-zero outside `--kill-channel` runs, `equip_accepted` is 0, the ledger before the soak is empty, or `soak.json` is missing or unreadable. A `soak.json` left in a reused run directory is deleted before the soak. | `scripts/channel_soak.sh` |
| `Purgatory_dev` guard read only the URL's last path segment | Asks the server (`SELECT current_database()`, for the server URL and the psql URL) and refuses `Purgatory_dev` in any case; a URL that cannot be queried is refused. | `scripts/channel_soak.sh` |
| `LIKE '<prefix>.%'` treated `_` in the prefix as a wildcard | `starts_with(owner_login, '<prefix>.')`. | `scripts/channel_soak.sh` |
| The soak bot outlived an interrupted script | The EXIT trap kills and waits for the soak process before stopping the world. | `scripts/channel_soak.sh` |
| Director warning limit reset on recovery | `DirectorWarn` keeps `last` and `suppressed` across a recovery and has a `down` flag for the one "reachable again" line, so a flapping Director warns at most once a minute. Test: `a_flapping_director_warns_at_most_once_per_interval`. | `apps/auth/src/api.rs` |
| Review document status | One-line dated status note at the top. | `docs/PURGATORY_REVIEW_2026-12-11.md` |

Checked (2026-12-12, throwaway database `purgatory_soakfix_20261212`, dropped afterwards; bootstrapped to `purgatory_game`, so this was the first run of the warm-up and seeding steps from an empty database): a 120 s run through the changed script passed (298 transfers of 298, 1639 equips accepted, 0 login failures, 0 errors, 54 live items before and after, 0 leases left). A run with `--hold-min 60s --hold-max 60s --duration 15s` (no channel change can complete) now exits 1 with "no channel change completed"; before, it would have passed. A URL carrying `?dbname=Purgatory_dev` is refused by the new guard. SIGTERM mid-soak exits 130 and leaves no process. `cargo test -p purgatory-auth` 46 passed; clippy on `purgatory-auth` with `-D warnings` clean; `./scripts/check.sh` exit 0 (3333 passed, 0 failed, 119 ignored). Not run: `--kill-channel` with the new checks (a chaos run may report login failures or errors that now fail it).

### Unverified

- The 1 h soak is still not run (this run was 3 min).
- `scripts/channel_soak.sh --kill-channel` (the chaos variant) was not run; it follows the gate's chaos script step by step.
- The script's warm-up (character creation) and item-seeding steps did nothing in this run: the scratch database already had 18 soak characters with 3 items each. They reuse the Phase 3 gate harness's SQL, but have not run from a fresh database through this script.
- The heartbeat stop was tested with a fake Director, not by expiring a live channel's generation and watching the Director mark it down.
- The client changes (channel from the connect target, interaction reset) were not run in a game window.
- The dialogue and dead checks are tested at the owner level; the private-instance check is covered only by reading the code (no test puts a player in a non-default instance).
- Windows (`scripts/check.ps1`), Linux and CI were not run.

## Merge of fix/review-2026-12-11 (2026-12-13)

`fix/review-2026-12-11` (34 commits on `DEV` `9d97763`, tip `2344504`) fixed the findings of [`PURGATORY_REVIEW_2026-12-11.md`](PURGATORY_REVIEW_2026-12-11.md) on a separate line. It was merged into this branch with `git merge --no-ff`. This branch's architecture is the base (protocol v37, channels, accounts, mailboxes, known-set caps); every review fix this branch did not already cover was ported. Where both branches fixed the same bug, one implementation was kept. `VERSION` is `12.4.2` (one patch above both). The review branch's ADR-0075 is now **ADR-0084** and is marked superseded by this branch's ADR-0075.

Outcome per review-branch commit (oldest first). "Superseded" means this branch already fixed the same finding and its fix was kept; the review's code for it was not taken.

| Review commit | What it did | Outcome |
| --- | --- | --- |
| `075ea34` | Client tests compile on macOS | Superseded by this branch's own macOS fix (`smooth_capture` stays `#[cfg(test)]` with the `with_any_thread` split). |
| `223dcd5` | Density diagnostics write to `$PURGATORY_ARTIFACT_DIR` or the temp dir | Kept (`smooth_arm.rs` taken from the review). |
| `4f5d51c` | Docs: protocol v35 / version references | Merged; every current-version line now says v37 and `12.4.2`. |
| `1c01e31` | Docs: DEV/master policy, non-Cargo tools | Kept. |
| `997ad40` | Docs: stale architecture paragraphs, gate note | Merged into `ARCHITECTURE.md` with this branch's R5A text. |
| `bc82dec` | Cursor rules: gate points at scripts, crate graph | Merged; crate graph gained this branch's `auth_token`, `world_link`, `auth` and `world_director` edges. |
| `9c3dbcf` | Merge commit | — |
| `ffb6a74` | FOOTNOTE platform index per address | Superseded by `9a4e816` (per-address platform list). The review's test `platforms_past_sixty_four_per_address_still_collide` was kept and passes on this branch's index. |
| `f0fc57a` | Item mint epoch out of the simulation | Kept and ported: `World::with_item_mint_epoch`, `ItemRuntimeState::with_mint_epoch`, `network::item_mint_epoch()` used by the gameplay owner. |
| `b7de60b` | Merge commit | — |
| `a757571` | Replication record and trailer caps | Superseded by `4d6a49b` (256-record cap, break on full, size once). The review's burst tests were not ported. |
| `d33c49d` | Replication env read once | Superseded by `4d6a49b`. |
| `8c8448e` | CI: DEV trigger, dispatch, concurrency, permissions, macOS and Windows jobs | Merged into this branch's OS matrix: `workflow_dispatch` added, non-Linux legs `continue-on-error`. The separate macOS and Windows jobs were not added (the matrix already runs them). |
| `5997203` | Gate: NPC Lab and load-analysis tests, HUB_GATE markers, `network_soak.sh` executable | Merged: `check.sh` uses the review's `gate_step` wrapper with this branch's 15 steps (NPC Lab and load analyzer were already in them). |
| `7b10147` | Developer Hub on macOS | Kept. Gate pipeline list stays at this branch's 15 steps. |
| `cf6ea97` | Lab localhost guards | Kept (`tools/lab_http_guard.py` and tests). |
| `cf86020` | Safer `.bat` helpers | Kept. |
| `882c120` | Merge commit | — |
| `2f29271` | Capacity artifact writes off the tick thread | Superseded by this branch's artifact writer thread. Ported on top: interest-locality, fan-out and workload snapshots are built only on the tick that writes (`TickDomainAccounting::push_with`, test `snapshots_are_refreshed_only_on_the_tick_that_writes`). |
| `53e7f09` | `VecDeque` tick sample ring | Kept in `metrics_export.rs`; ported to the `tick_domains.rs` ring. |
| `f958a42` | Shipping client build restored and gated | Merged: the gate's `client-shipping` step is now `cargo clippy --locked -p purgatory-client --no-default-features --all-targets -- -D warnings` (it was build-only). |
| `c91cb8e` | Merge commit | — |
| `4349c61` | Server cancel-safe control reads, `dev-commands` gate, 600 s pre-game idle, probe rate limit | Superseded by `29e9ae8` (B1 reader task, Dev gate that refuses and counts instead of disconnecting) and `5b14ca1` (180 s pre-game deadline, ADR-0080). Docs that described the review's disconnect and 600 s timeout were rewritten. |
| `d5f27e8` | DEV_ADMIN bounded lines, close on invalid request | Superseded by `29e9ae8` and `9ef16bb` (token on the first line, `dev-admin` feature, bounded reads). |
| `fc1021d` | DEV spawn caps count live entities | Superseded by `768df94` (prune plus a per-connection cap of 16). |
| `d0e06ac` | Client cancel-safe reads | Merged: the review's `network/stream_reader.rs` (7 unit tests) replaced this branch's client reader; control read-ahead set to 1 as in ADR-0075. |
| `101b1db` | Merge commit | — |
| `2aa8cc6` | Stuck ground and loot entries | F3 (ground expiry) superseded by `768df94`. F6 duplicate id ported: a reserved id already live in `World` is discarded and the same drop retries with the next id (test `a_duplicate_reserved_id_is_discarded_and_the_drop_uses_the_next_id`). |
| `cfa938b` | TLS for non-loopback PostgreSQL | Kept (`crates/persistence/src/postgres.rs`, the only PostgreSQL connector, so it covers server, auth and tools). |
| `834f85e` | Bot cancel-safe reads | Merged: the review's `tools/bot_client/src/stream_reader.rs` replaced this branch's bot reader; control read-ahead 1. |
| `fb96a3e` | Deferred logout releases the lease; reconnect unlinks after supersede | Superseded by `768df94` and ADR-0076 (freeze, save, then remove; logout waits up to 20 s for pending work). The review's handshake close on a closed gameplay channel is covered by this branch's `replication_closed` exit, which ends the session when the binding leaves `World`. **That exit did not work as merged** (found in the merge review, 2026-12-13): the connection task held a `ReplicationPipe`, which owns a clone of the wake `watch::Sender`, so the wake receiver never reported closed and the arm never fired; an unlink without a notice left the session open until the peer or the idle timeout ended it. Fixed: the task now holds a pop-only `ReplicationDrain` (`ReplicationPipe::drain`) and the simulation's clone is the only sender, so the wake closes when the binding leaves `World`. The arm first delivers a supersede notice still queued on the interact channel (the arm is polled before it, and `complete_reconnect_stop` queues the notice and unlinks in one call), otherwise closes with `ServerShutdown`. Tests `a_binding_unlinked_without_a_notice_ends_the_session_with_server_shutdown` and `a_supersede_notice_queued_before_the_unlink_still_reaches_the_peer`. |
| `4d51e43` | Docs for the review branch | Merged; passages that described the review's reconnect hold, Dev disconnect, 600 s timeout, 11-step gate and `tick_total_run.json` were rewritten to this branch's behaviour. |
| `d301c59` | Bugbot fixes | Client re-exports and NPC Lab path kept. The reconnect-hold abort was ported in this branch's form: if the reconnecting task is gone before the owner answers `FreezeForReconnect`, the owner thaws the binding (test `a_dropped_freeze_reply_thaws_the_old_session`). Its `VERSION` bump is replaced by `12.4.2`. |
| `2344504` | Release a reconnect hold if the task drops after the reply | Ported in this branch's form after the merge review (2026-12-13). The window is the reconnecting task dropped after it read the freeze answer and before `CompleteReconnectStop` (for example during the handoff save). Merged as first written, the binding stayed frozen until its connection ended, and the earlier note that production code never cancels a connection task mid-admission was not a reason to leave it open (the task is dropped when the runtime stops and `serve_connection` can end on an error). Now `activate_owned_character` holds a `ReconnectThaw` drop guard from the freeze reply until the stop command has been delivered; on drop it queues `CompleteReconnectStop { saved: false }` (non-blocking, with an awaited fallback when the lifecycle queue is full). Test `a_reconnect_task_dropped_after_the_freeze_reply_thaws_the_old_session`. Limit: a handoff save that did commit before the drop is not adopted by the thawed binding, which keeps its older revision, so its next save may be refused as stale; that is accepted over leaving the character frozen. |

### Conflicts and how they were resolved

- Taken from this branch: `apps/server` (Cargo.toml, abuse, dev_admin, durable tests, durable owner methods, gameplay, handshake, mod, replication, replication policy, tests, tick domains; `config.rs` reset), `crates/simulation` (`world.rs`, `runtime.rs`, `footnote/controller.rs`, `spatial.rs`), `crates/protocol/tests/wire_golden.rs` (v37 goldens), `tools/mob_lab/test_server.py`, `AGENTS.md`, `docs/VERSIONING.md`, `docs/README.md`, `docs/PERFORMANCE_BUDGETS.md`, `apps/client/src/renderer/gpu.rs`.
- Taken from the review: `smooth_arm.rs`, `docs/WIKI.md` (with the v37 note), `metrics_export.rs` ring.
- Combined: `VERSION`, `README.md`, `docs/ROADMAP.md`, `docs/PROTOCOL.md`, `docs/ARCHITECTURE.md`, `docs/DECISIONS.md` (ADR-0084; the review's ADR-0071 amendment rewritten to ADR-0076's order), the three cursor rules, `scripts/check.sh`, `scripts/check.ps1`, `apps/dev_hub/src/ui/gate_pipeline.rs`, `.github/workflows/quality.yml`, client `network/runtime.rs` and bot `session.rs` (review reader modules under this branch's API).

### Gate result

macOS (Darwin 27), cargo 1.100.1, PostgreSQL 18 (Homebrew), 2026-12-13, on the merged tree before the merge commit.

- `./scripts/check.sh`: exit 0, "PURGATORY quality gate OK", all 15 steps PASS; 3362 passed, 0 failed, 119 ignored summed over the cargo test binaries; shipping markers clean for server and client. The first run failed at `client-shipping`: now that the shipping client is linted, clippy flagged `impl Default for FrontendUi` as derivable (this branch's Phase 2 code; derivable only when `dev-login` is off). It carries `#[allow(clippy::derivable_impls)]` with the reason, and the second run passed.
- `cargo clippy --locked --workspace --all-targets --all-features -- -D warnings`: clean.
- PostgreSQL, throwaway database `purgatory_merge_test_20261213` (not `Purgatory_dev`), `-- --ignored --test-threads=1`: persistence `--lib postgres_tests` 46 passed; server `postgres_12c` 22 passed; server `--test postgres_startup` 1 passed; `purgatory-auth postgres` 1 passed.
- Channel soak, throwaway database `purgatory_merge_soak_20261213` (schema `purgatory_game`, initialized with `PersistenceService::bootstrap_from_env` from a scratch crate outside the repository, because `--database-create` accepts only `Purgatory_dev`), `scripts/channel_soak.sh --scratch-database --duration 120s`, run twice: both exit 0, 298 channel changes of 298, 0 refused, 0 `TransferFailed`, 0 login failures, 0 errors, about 1635 equips accepted, 54 live items before and after, 0 leases left: **0 items duplicated or lost**. Transfer p50 24.8 / 23.2 ms, p95 112.8 / 139.6 ms, p99 228.8 / 655.1 ms, max 358 / 1002 ms. The p50 matches the Phase 3 runs (21.2 ms); the tail is much higher than the Phase 3 180 s run (p95 25.3 ms). The machine was loaded by unrelated processes (load average 19.8 on 10 cores at the start of the second run), and no A/B run against the pre-merge bot was made, so the tail is **not attributed**: machine load is the likely cause. The adopted bot stream reader is **not** a suspect for this tail: `tools/bot_client/src/channel_soak.rs` does not use it (it calls `read_server_control` and `write_client_control` from `session.rs` directly), so the reader change cannot show up in this soak's transfer timings. Not checked: whether the soak's PostgreSQL URL was a loopback or Unix-socket host. `cfa938b` makes any non-loopback host use required TLS, which would add connection and per-query cost to the Director's lease moves; a local Homebrew server is plain, but the URL used was not recorded. Re-run on a quiet machine and record the database host before reading the tail as a regression.
- Not run: Windows (`check.ps1`), GitHub Actions (the merged `quality.yml` was not validated by a YAML parser or by a CI run), a `purgatory-server --no-default-features` run against a live client, the 1 h soak.


## Merge review follow-ups (2026-12-13)

Fixes and plan corrections found by reviewing the merge. Not committed to `DEV`; on `feat/mmo-overhaul`, local only.

- **`fb96a3e` `replication_closed` exit (`handshake.rs`).** It did not work as merged: the connection held a `ReplicationPipe`, which carries a clone of the `watch::Sender` wake, so the receiver never saw "all senders dropped". The connection now holds a `ReplicationDrain` (queue only, no wake sender). The arm first drains the interact channel, because a same-process reconnect unlinks the binding and queues the supersede `Disconnect(AlreadyConnected)` in one call, so the replication arm is polled before the notice is read; if it is a supersede it is delivered, otherwise the session ends with `ServerShutdown`. Tests in `network/tests.rs`: `a_binding_unlinked_without_a_notice_ends_the_session_with_server_shutdown` (failed with the old sender-holding handle, by mutation) and `a_supersede_notice_queued_before_the_unlink_still_reaches_the_peer` (failed without the drain, by mutation).
- **`2344504` ported (L-05).** `ReconnectThaw` drop guard in `activate_owned_character`; test `a_reconnect_task_dropped_after_the_freeze_reply_thaws_the_old_session` (fails if the guard is disarmed immediately, by mutation). Limit: a thaw after a committed save does not adopt the saved revision; see `PHASE_12B_LIFECYCLE.md`.
- **Update-record cap test** `a_frame_never_carries_more_update_records_than_the_codec_accepts` in `replication.rs` (fails without the record-cap check, by mutation).
- **Bot `disconnect_summary` doc and test** use reasons the server really sends (`PreGameTimeout`, `Malformed` with detail `identity`).
- **Docs:** `TEST_GATES.md` smooth-capture sentence, the "16 steps" rules line (now 15), the soak p95 tail note (the bot reader is not a suspect; machine load and a TLS-on-non-loopback database host are), and the plan (placeholders marked, L-07/L-08/L-15/L-19 and §3.2/§3.3/§3.5 corrected, ADR-0070/0071 amendments listed).
- **§3.2 recipe run.** The scratch-crate bootstrap was run for real on a scratch database: it worked as written; a second run on the same database ends with `Conflict "database is already bootstrapped"` (the plan now says so and specifies how L-01 handles it).
- **Gate result** (macOS, 2026-12-13): `./scripts/check.sh` exit 0, "PURGATORY quality gate OK", all 15 steps; 3370 passed, 0 failed, 119 ignored (3362 at `3add486`; this round adds four tests: the two network tests, the thaw test, the Update-cap test; the rest of the difference was not itemised). PostgreSQL on a throwaway database `purgatory_handoff_20261213` (dropped): persistence 46, server `postgres_12c` 22, `postgres_startup` 1, auth 1 passed, 0 failed. No PostgreSQL test was added.
- **Not run:** Windows, GitHub Actions, any soak (the soak was not re-run after the `handshake.rs` change; it touches the connection exit path, so L-11 or a 180 s soak should cover it).

## Next steps / open questions

Collected from every phase above (2026-12-12). Nothing here is decided; each needs the owner or a later phase. Since 2026-12-13 the consolidated list, with recommended defaults and task ids, is in the plan's §6 and §7; this section is kept as the record it was built from.

### Owner questions

- **Phase 3 gate length.** Run the 1 h channel soak (`scripts/channel_soak.sh --scratch-database --duration 60m`, about 70 min with set-up and lease waits), or accept the 12 min run plus the chaos kill as the gate?
- **Channel picker UI.** The in-game picker is a message dialog with up to three other channels (`C`). A designed window, and a channel select screen at login with load per channel (the auth service already returns the Director list), are open.
- **Screen order.** The owner's order is account → character select → channel select. The client still does login → (first listed channel) → character select, because roster and creation live on the channel connection. Moving them to the auth service or a lobby service is open.
- **Dedicated auth database role.** The auth service and the game server share one runtime role: a compromised game server can write sessions and refresh tokens and read password hashes (ADR-0079 residual risk). A separate auth role closes this.
- **Public TLS roots.** The client trusts only `PURGATORY_TLS_CA_FILE`; `webpki-roots` (a new dependency) for publicly issued certificates was deferred to deployment.
- **Character part lab test data vs test.** The lab's JS test fails on `DEV` (`humanoid_v0` `lower_arm_back.r` is 0, the test expects 0.5) and is kept out of the gate until the owner says whether the data or the test is right.
- **Shipping client tests.** Since the merge of `fix/review-2026-12-11` the gate lints the `--no-default-features` client with clippy (`-D warnings`). Its tests are not run; `ui_panel::tests::settings_v2_assets_resolve_by_logical_name` failed there on `DEV` (not re-checked after the merge).
- **Plan §10 questions** (unanswered): target scale of the first public test (100, 1,000 or 5,000), hosting budget and provider, free-to-play economy scope, who runs operations.

### Not run yet (any phase)

- Windows (`scripts/check.ps1`, Dev Hub), Linux and GitHub Actions CI.
- Phase 1's gate from two remote machines over a real network.
- The client in a game window: login screen (Phase 2), channel change, loading dialog and `C` picker (Phase 3).
- A channel change with an account (session token) login, and the auth service's Director-backed list against a live Director.
- A Director restart during a soak; `scripts/channel_soak.sh --kill-channel` (the chaos variant of the committed script).
- Load bots on a shipping-feature server: they still use development logins (a token-based bot mode is needed).

### Phase 4 starting points

- **Renewal lane.** Lease renewal and channel generation renewal share the persistence worker with saves; with N channel processes, a dedicated renewal lane (plan Phase 4) matters more. A starved renewal stops a whole channel.
- **Item ids.** ID allocation is still the single global `durable_meta.next_item_instance_id` row: each channel reserves ranges of up to 256 under its row lock, and `place_new` advances the same counter. With many channel processes this row is shared by all of them; plan §4.4 (ID block leasing) is where to change it.
- **Channel-change cost.** Each change is one snapshot save, one Director transaction (row lock on the lease; compare-and-set p50 1.3 ms, p95 2.0 ms, max 58 ms in the chaos run) and one admission transaction.
- **60 s lockout after a channel crash.** A killed channel's players cannot log in for up to 60 s (their leases are live), and the channel cannot restart before its generation expires. A shorter lease, or an operator "release channel N" command, would shorten recovery.
- **Auth at scale.** One database connection behind a mutex in `apps/auth`; rate limits and lockout counters for unknown names are per process and in memory.
- **Director link off loopback.** Plain HTTP with a shared token, loopback only; TLS or mTLS is needed before a Director on another host (ADR-0082).
- **Phase 5 placement.** Social services should run beside the Director, not inside a channel; presence is already answerable from the lease rows (`GET /v1/presence/{login}`).
- Open Phase 1 costs: `InterestFanoutIndex::clear_observer` is O(subjects); NPC contact damage is still world-wide; the interest cap is one budget shared by NPCs and players.
