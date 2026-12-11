# MMO Overhaul Progress

Tracks the phases of the MMO overhaul plan (`PURGATORY_MMO_OVERHAUL_PLAN.md`,
kept outside this repository) on the branch `feat/mmo-overhaul`, cut from
`DEV` at `9d97763`. Review findings are cited by their number in the
2026-12-11 review (B = blocker, F = Bugbot finding, M = performance item).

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

- Server: `control_frame_dripped_between_datagrams_stays_framed` (failed before the fix), `dev_commands_are_refused_when_not_allowed`, `dev_command_gate_follows_the_cargo_feature`, five `dev_admin::tests` (no token, wrong token, valid token, oversized line, bounded reader).
- Common: `generated_tokens_are_long_distinct_and_redacted`, `token_match_rejects_prefixes_and_short_configuration`.
- Client: `dripped_frames_survive_datagrams_between_pieces` (failed before the fix).
- Durable: `logout_with_pending_durable_hands_back_the_snapshot_after_settle` (F4), `reconnect_freeze_keeps_the_character_until_the_save_settles` and `logout_during_a_failed_reconnect_save_still_detaches` (F5), `one_reserved_deferred_item_does_not_starve_other_ground_expiry` (F3, failed before the fix), `a_failed_loot_drop_returns_its_id_and_does_not_block_the_queue` (F6, failed before the fix), `postgres_12c_logout_after_a_pending_drop_releases_the_lease` (F4 against PostgreSQL, `--ignored`).
- DEV caps: `dev_spawn_cap_is_per_connection_and_prunes_departed_entities`.
- Replication: `a_frame_never_carries_more_records_than_the_codec_accepts` (failed without the cap); protocol `arithmetic_record_len_matches_the_encoder`.

### Gate result

Run on macOS (Darwin 27, cargo 1.100.1, PostgreSQL 18 from Homebrew), 2026-12-11:

- `./scripts/check.sh` runs `cargo fmt --all -- --check`, `cargo check --locked --workspace`, `cargo clippy --locked --workspace --all-targets --all-features -- -D warnings`, `cargo test --locked --workspace`, the shipping client build, shipping server clippy, the Python and Node tests, and the content validator.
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

- `./scripts/check.sh` (includes `cargo fmt --all -- --check`, workspace clippy `--all-features -D warnings`, `cargo test --locked --workspace`): exit 0, "PURGATORY quality gate OK". Cargo tests: 2692 passed, 0 failed, 78 ignored. Python: Mob Lab, Item Lab, NPC Lab (50), load analyzer (5, 1 skipped, no matplotlib) OK. Node: authoring chart and asset slicer OK. Content validator OK.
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
- `complete_reconnect_stop`: if the old connection's event queue is full, the owner returns that sender and the new connection's task delivers `AlreadyConnected` with an awaited send in a spawned task (5 s limit, logged on timeout). Before, the `try_send` result was dropped.
- `finish_logout_within` has paused-time tests: it settles after the pending command finishes, and it falls back to a deferred detach when the command never settles.
- The client drip test writes the first 8 bytes of each frame singly and the rest in two halves, with one sleep per step, so it no longer needs about 1500 sleeps (a Windows timer rounds 2 ms up to about 15 ms).

Still open: the Hub-launched token smoke test by hand, the Windows and CI runs, and the full F5 reconnect path against PostgreSQL.
