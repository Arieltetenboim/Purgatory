# PURGATORY: multi-aspect review

> Status 2026-12-12: some of these findings have since been addressed on `feat/mmo-overhaul`; `docs/MMO_OVERHAUL_PROGRESS.md` says which.

**Repo:** github.com/Arieltetenboim/Purgatory, branch `DEV` @ `9d97763` (VERSION 12.1.15, PHASE 12.12C, protocol v35 in code)
**Date:** 2026-12-11
**Method:** 7 independent read-only agent runs. They were security, correctness (bugbot), architecture/gates/docs, product, design, performance and macOS compatibility, after a scoping pass. An independent fact-check then re-read every top-priority claim against the code; this version includes its corrections. The review itself was static. Afterwards, a Rust toolchain was installed and the gate run on macOS, which confirmed #7 and found #7b. Findings cite `file:line` on `DEV` @ `9d97763`. The "Found by" IDs (F1, H2, …) refer to the individual run reports.

---

## 1. Top priorities

Items found independently by more than one run are marked ⟂.

| # | Sev | Finding | Where | Found by |
|---|---|---|---|---|
| 1 | **HIGH** | ⟂ **Control/replication stream reads are not cancel-safe.** `read_exact` framing is used as a `tokio::select!` branch on server *and* client. Quinn documents `read_exact` as not cancel-safe. If another arm wins mid-frame, the consumed bytes are lost. The next read misframes, causing a spurious disconnect or a garbled message. No attacker is needed, and the client is most exposed because replication frames span packets. | `apps/server/src/network/handshake.rs:812, 1669-1693`; `apps/client/src/network/runtime.rs:1379, 1509, 1651-1697` | Security F1, Bugbot F1 |
| 2 | **HIGH** | ⟂ **`Dev*` gameplay commands are accepted from any player in every server build.** These are speed, jump, channel hop, spawn monster or NPC, and reset/teleport. They are clamped, content-validated and capped, but never permission-checked; the only gate is a client-side Cargo feature. The repo already tracks this as a deferred follow-up (ADR-0060; `docs/TEST_GATES.md:555`). It is localhost-bound today. | `handshake.rs:1107-1415` (e.g. `:1137, :1167, :1391`); `gameplay.rs:4709-4890` | Security F2, Bugbot F2 |
| 3 | **HIGH** | ⟂ **CI never runs on `DEV`.** `quality.yml` triggers only on push or PR to `master`, while `AGENTS.md` says all work lands on `DEV`. In practice the gate is a manual local run. | `.github/workflows/quality.yml:3-7` | Arch H1, Security F13, Scoping |
| 4 | MED (unmeasured risk) | **Replication is all-pairs or near-all-pairs on the shipped maps.** The AOI influence box is 57×35.2 wu. map1 (23.2×13) is fully covered. map2 (40×13) and map3 (23.2×30) are nearly covered. Applying the Phase 7.6 per-scan coefficient (~5.6e-4 ms) to a worst-case P² scan gives a full 33 ms tick at roughly 240 active players on one map. That is our extrapolation, about 20× beyond measured data. The repo itself says scaling is "Not O(N²)" in measured cells and declines far extrapolations (`docs/PERFORMANCE_BUDGETS.md:95-105`). | `crates/simulation/src/aoi.rs:46`; `content/shared/maps/map.map{1,2,3}.json`; `replication.rs:1041-1147` | Perf H2 |
| 5 | MED (unmeasured) | **`std::env::var` is read once per pending stranger update** (`decide_update_policy` for Nearby/DistantStranger relations) in the selective replication policy. The frame-budget env var is read once per observer publish. Cost was not measured; caching it is a trivial fix. | `apps/server/src/network/replication_policy.rs:354, 399-400`; `replication.rs:39-44, 866` | Perf H1 |
| 6 | MED (latent) | **A frame can exceed 256 records.** The publish loop budgets bytes only, but `encode` rejects more than 256 records. The frame fails, nothing commits, and the same frame is rebuilt every tick, so that observer stops getting snapshots. Only 9-byte Leave records are small enough to exceed 256 within 4096 B, so it needs one observer losing at least 257 known entities in one frame. That is beyond the measured scale (128 players, ≤96 NPCs). | `replication.rs:972, 1005, 1178, 1208`; `crates/protocol/src/frame.rs:216` | Perf H3 |
| 7 | **HIGH (Mac)** | **`./scripts/check.sh` should fail on macOS.** A client test module calls `with_any_thread`, which winit 0.30 does not provide on macOS. It is `cfg(test)`, so `clippy --all-targets` and `cargo test` break. **Confirmed by compiling on macOS** (`E0599 no method named with_any_thread`). | `apps/client/src/character_presentation/smooth_capture.rs:13-16, 80-81` | Mac H1 |
| 7b | **HIGH (all non-Cursor hosts)** | **A non-ignored client test writes to the hardcoded Cursor cloud path `/opt/cursor/artifacts/character-density`.** It panics with PermissionDenied on any normal machine, so `cargo test --workspace` fails even after #7 is fixed. This was found by running the suite on macOS, and is likely to fail on CI runners too. | `apps/client/src/character_presentation/smooth_arm.rs:1613` | Gate run after review |
| 8 | MED | ⟂ **Python authoring labs (Mob, Item, NPC) are exposed to CSRF and DNS rebinding.** They have no Origin or Host check, accept `text/plain` JSON, and write repo content plus Rust source (`crates/common/src/content_catalog.rs`). Item Lab's GET `label` is not regex-checked, and Mob and Item Lab do not cap Content-Length. | `tools/mob_lab/server.py:987-990, 1045-1068`; `tools/item_lab/server.py:725-728, 765-767, 815`; `tools/npc_lab/server.py:384` | Security F8-F10, Bugbot F10, Arch M6 |
| 9 | MED | **DEV_ADMIN TCP (127.0.0.1:7790) has no auth and is always on.** Any local process can spawn items into any session, teleport players or set facts. A browser page can probably reach it blind. Line length is checked only after the whole line is read, so memory is unbounded. | `apps/server/src/network/dev_admin.rs:36-40, 126-148, 168-176` | Security F3, F4 |
| 10 | MED | **Durable-state edge cases.** (a) Logout with a pending durable command leaves the lease held for up to 60 s, so the player is locked out on re-login. (b) A reconnect supersede discards live state before `save_leased`, so a failed save loses it, and the old connection is never closed. (c) A reserved deferred ground item starves all ground expiry. (d) The loot manifest leaks reserved ids and blocks the head of the queue on non-`SpawnFailed` errors. | `handshake.rs:518-534, 688-718`; `gameplay.rs:2233-2287, 2433-2485`; `durable_owner_methods.rs:1522-1553, 1699-1753, 1819-1843` | Bugbot F3-F6 |
| 11 | MED | ⟂ **DEV spawn caps (64) are global and never pruned.** One client can disable DEV spawning for everyone until a restart. | `gameplay.rs:68-69, 4794, 4849, 4880` | Security F15, Bugbot F7 |
| 12 | MED | ⟂ **`PlatformScratch` CAP=64 silently drops platforms**, which would let players fall through floors on a large map. Not hit by today's maps, and no validator enforces the limit. | `crates/simulation/src/footnote/controller.rs:15-30` | Perf M3, Bugbot F11 |
| 13 | LOW | ⟂ **Stale protocol version numbers.** Code says 35. `PROTOCOL.md:3` says 32. README:22, ROADMAP:20 and WIKI:50 say 34. The test is named `current_protocol_version_is_34` but asserts 35. (PROTOCOL.md:6 and :49 are explicitly historical, so they are not drift.) | `crates/protocol/src/version.rs:56`; `docs/PROTOCOL.md:3`; `README.md:22`; `crates/protocol/tests/wire_golden.rs:702` | Arch M3, Bugbot F12, Scoping |
| 14 | MED | **The quality gate skips existing tests.** It never runs npc_lab (5 Python files plus `web/test_*.js`), the load-analyzer test, the Character part lab and asset_slicer JS tests, or the `--no-default-features` shipping client build. | `scripts/check.sh:7-14`, `scripts/check.ps1:41-49` | Arch M1 |
| 15 | HIGH (product) | **No first playable loop yet.** The engine loop works (combat → loot → inventory → death/respawn → persistence), but the Welcome content is not wired. 1 of 4 NPCs is placed, the Watchman chain dead-ends (its fact flags have no setter), there are no drops on real monsters, and items are debug-named. Most recorded phases are infra and tooling rather than player-facing work (qualitative; no measured split). | `content/server/placements/map.map1.json:36-44`; `content/authoring/npcs/welcome/npc.welcome.gate_watchman.json:834-836` | Product H1-H2 |

---

## 2. Public-exposure blockers (security)

Today everything is hard-bound to 127.0.0.1, so these are accepted for DEV. Before *any* non-local test:

1. **Authentication.** The dev username allowlist is not authentication. Knowing a username lets anyone log in, supersede the live session and take the character. `UnknownUser` responses also enumerate usernames. (`handshake.rs:148-160, ~510-525`)
2. **TLS.** Every build, including the documented `--no-default-features` shipping client, uses the in-memory self-signed cert plus `DevOnlySkipServerVerification`, and no other path exists. (`server endpoint.rs:37`, `cert.rs:10-14`; `client runtime.rs:1618-1621`; `bot_client endpoint.rs:23-24`)
3. **Dev command surfaces.** Add a server-side privilege gate for `Dev*` messages (#2 above). DEV_ADMIN needs to be compiled out or token-protected (#9).
4. **Admission hardening.** There are 32 pre-auth slots. There is no QUIC Retry, so spoofed Initials each hold a slot for about 15 s. `dev.probe` can be claimed by anyone, sits pre-game indefinitely, and skips the control rate limiter. (`mod.rs:67-83`; `handshake.rs:140-145, 816-823`; `endpoint.rs:36-61`)
5. Fix #1 (cancel-safety) before any load or latency exposure.
6. **Persistence.** Postgres TLS is used only for `sslmode=require/verify-*`. `prefer`, or no sslmode, means plaintext to a remote DB. (`crates/persistence/src/postgres.rs:887-905`)

**Verified OK.**
- No panic path from client bytes was found in the protocol decoders that were read.
- The 4096-byte control cap is enforced before allocation.
- Item, equip and pickup actions check ownership server-side.
- SQL is parameterised, and DDL identifiers are quoted or allowlisted.
- No secrets are in the tree or history except a disposable CI password. `config/local/database.env` is gitignored and was never committed.

**Dependencies to audit** (cargo-audit not available): quinn 0.11.11, rustls 0.23.43, ring 0.17.14, rcgen 0.13.2, tokio 1.53.1, postgres 0.19.14, openssl 0.10.81, quick-xml 0.31.0 *and* 0.41.0, tiled 0.16.0, image 0.25.9.

Lower: `add new user.bat` quoting, and it falls back to the Windows `%USERNAME%` on empty input. `Commit n Push.BAT` uses `git add -A` plus `-m "%MSG%"`. The Hub redaction helper can panic on `%` followed by multi-byte UTF-8 (`crates/dev_runtime/src/backend.rs:360-370`). Valid pings are unlimited. The loot RNG uses weak entropy.

---

## 3. Correctness (bugbot)

- **No CRITICALs.** The codec, lease clock and persistence lifecycle code is careful.
- The HIGH and MEDIUM items are covered in §1 (#1, #2, #10, #11, #12).
- **F8, determinism:** `crates/simulation/src/item_runtime.rs:82, 587-595` reads `SystemTime::now()` and the pid to make the mint epoch. That breaks the "sim doesn't read the wall clock" rule. Inject the epoch from the server instead.
- **F9, scaling:** every durable command takes `SELECT … durable_meta … FOR UPDATE` on one row (`postgres.rs:1383-1386`), so all characters serialize on that row.
- **Panic surface:** no `unwrap`, `expect` or indexing reachable from untrusted bytes was found. The non-test ones are guarded or run at startup.
- **Test gaps:**
  - Nothing exercises the partial-frame desync.
  - Nothing covers disconnect with a pending durable command followed by re-login, or supersede-save failure.
  - There are no frozen golden bytes for pickup, drop, inventory or enter-character.
  - About 8 brittle `PROTOCOL_VERSION == 35` change-detector asserts exist in client phase tests.
- The phase tests assert behaviour contracts, not snapshots, which is good.
- `authoring_save.py` and `authoring_catalog.py` are sound, apart from a nit where `finish()` flips status before removing the tree.

## 4. Performance

- **All budget-table constants match the code.** That covers tick 30 Hz, frame budget 4096 (plus pressure scaling and a clamp from 512 to 8192 that the doc omits), writer queue 4, scheduler 4096/1024/32, admission 32, and the protocol caps.
- **Problems beyond #4-#6 in §1:**
  - **M1:** every moving entity runs an AOI influence query each tick, about 150 SipHash cell lookups plus a fresh `HashSet` and `Vec`, with the box not clamped to map bounds. The cost is booked to movement and NPC activity, so it is hidden in the breakdown. (`world.rs:242-310, 2189-2192`; `spatial.rs:117`)
  - **M2:** each player and NPC walks every world slot to find platforms. NPC contact damage is checked against all players world-wide. (`footnote/controller.rs:120-128`; `runtime.rs:1072-1256`)
  - **M4:** records are encoded 2-3× per observer per tick, and Enter records that don't fit are re-encoded every tick (`continue`, not `break`).
  - **M5:** the measurement harness writes about 15 JSON files plus Win32 queries once a second *on the tick thread*. Its "p99" over 120 samples is actually the second-largest tick of the last 4 s. Published numbers are inflated and mislabelled.
  - **M6:** input backpressure stalls outbound replication. There is one shared input queue, and `send().await` sits in the arm that also drains the writer.
  - **M7:** all DB work goes through one `purgatory-persist` thread with no prepared-statement reuse, which allows roughly 160-220 durable ops/s at the debug-measured latency. Code reading shows the tick only uses `try_send` toward persistence, so it should never block on the DB (not measured).
  - **LOW:**
    - The `entity→cid` map is rebuilt every tick.
    - A global mutex guards the network-pressure book.
    - `gameplay.rs` has 102 `println!` calls, some on the tick.
    - The "0 heap" FOOTNOTE budget is overstated.
    - The client creates UI vertex buffers per batch per frame, and moving labels re-shape their text every frame.
- **Measured vs asserted:**
  - The measured server numbers are all localhost, with bots on the same 20-core Windows box.
  - The 7.6 model is calibrated only up to about 3k scanned pairs per tick.
  - There is **no client frame-time or memory budget**.
- **First measurements to run:**
  1. Profile the selective policy with `phase_78_gate.ps1 -Only dense_dense64`.
  2. Run a single-map hotspot at 96, 128, 192 and 256 and watch `frames_publish_attempt_total − frames_encoded_total` for #6.
  3. Re-attribute the influence-query cost.
  4. Run with and without the artifact dir to measure harness overhead.
  5. Get a first client frame-time baseline and a Release DB baseline.

## 5. macOS compatibility

| Area | Status |
|---|---|
| Server and client build and run | Should work. wgpu `Backends::PRIMARY` includes Metal, Retina scale factor is handled, and the persistence code is portable. |
| Quality gate (`check.sh`) | **Broken** (#7 and #7b; both confirmed by building on macOS). |
| `crates/common/src/memory.rs` | Works in degraded form. It returns `None` off Windows, so capacity runs lose RSS and CPU. |
| Dev Hub | Degraded. Gate, Phase 7.8 and the Lab, Asset Slicer and Character Lab launchers go through `powershell.exe`, `rundll32` or `cmd.exe` and report "Windows only". "Open logs" uses `xdg-open`, which macOS doesn't have. Stop and kill don't kill the process tree on POSIX, so `rustc` and server children get orphaned. |
| Python labs | Work when started with `python3 tools/<lab>/server.py`. Mob Lab's Item Lab hand-off passes `creationflags=0x10`, which raises `ValueError` on POSIX (`mob_lab/server.py:939-960`). |
| Scripts | Only `check.sh` and `network_soak.sh` have POSIX versions, and `network_soak.sh` is not executable (mode 100644). Everything else is `.BAT`, `.vbs` or `.ps1`. |
| Postgres | Works. The runbook is Windows-only. Use `brew install postgresql@18`. |
| Case sensitivity | No collisions in tracked paths, and asset references match on-disk case (spot check). |
| CI | Ubuntu only. There are no macOS or Windows jobs, although Windows is the primary host. |
| Minor | Window is non-resizable (no fullscreen), Ctrl instead of Cmd for word navigation, no Hub sound, `/proc` used in an ignored test, `python` or `py` lookup but no `python3`. |

**To run on this Mac:**
1. `xcode-select --install`
2. Install rustup.
3. `cargo build --workspace`
4. Postgres 18 through brew. Copy `config/local/database.env.example` to `config/local/database.env`.
5. `cargo run -p purgatory-server -- --database-add-user --user NAME`
6. Run server, client, Hub and labs directly. `check.sh` passes only once #7 and #7b are fixed.

## 6. Architecture, gates and docs

- **Crate boundaries are clean.** simulation, protocol and content are free of winit, wgpu, tokio, quinn and egui, and the server has no client or GPU dependencies.
- **`check.sh` and `check.ps1` run the same 8 steps.** The ps1 additionally emits `HUB_GATE` markers.
- **Hotspots:**
  - `gameplay.rs` is 11,049 lines, about 5.5k of them inline tests.
  - `dev_runtime/src/session.rs` is 5,399 lines and kills processes matched by command line.
  - Splitting `GameplayOwner` state is not recommended. Moving the inline tests out is.
- **Branch docs contradict git.** README and AGENTS say "master = same tip as DEV", but the tips are `5fc4ad0` and `9d97763`. ROADMAP still says to continue from `master`. About 26 other remote branches remain despite the documented cleanup.
- **ARCHITECTURE.md is stale.**
  - `:15` says "Do not begin 8E".
  - `:387` describes `identity.json` file persistence, which ADR-0073 removed.
  - `:451` says "Protocol is v11".
  - The persistence `Cargo.toml` description is outdated.
- **Windows-only code is never compiled in CI.** That covers 11 files with `cfg(windows)`, including the only `unsafe` in the repo.
- **Feature unification:** `map_lab` turns on `content/map-authoring`, so the server's default-feature `content` build is never checked.
- **Hygiene:**
  - No LICENSE or "all rights reserved" notice, while `Cargo.toml` says `UNLICENSED`.
  - The `Graphic/` asset pack has no provenance or licence record.
  - Tracked binaries include `docs/ALL DOCS TILL 4.9.26.zip`, `retired-branches.bundle`, PSDs and `character_assets.zip`, with no LFS.
  - The toolchain channel is floating `stable` while clippy runs with `-D warnings`.
  - CI has no `--locked`, no `permissions:`, no timeouts and no cargo-audit or dependabot, and actions are pinned to mutable tags.
- **Stale `.cursor/rules`.** Rule 30 lists 4 gate steps where the scripts run 8. Rule 10's crate graph is incomplete.

## 7. Product

| Loop step | Status |
|---|---|
| Spawn / enter world | Implemented (dev login) |
| NPC interaction | Partial: 1 of 4 Welcome NPCs placed |
| NPC quest chain | Missing: Watchman facts have no setter, and the quest items are never granted |
| Combat | Implemented (Basic Strike, Dash). Real monsters have no drops. |
| Loot | Implemented, but only dev fixtures drop |
| Inventory / equipment | Partial: the production window is read-only, and items are `debug.*` |
| Death / respawn | Implemented. The two-client manual acceptance is not recorded. |
| Persistence | Implemented (12A-12C). Phase 12 exit is open. |

- **Recommendations:**
  1. Declare a "Slice Zero" milestone: a stranger plays 15-30 minutes. Freeze new labs and tracks until it works.
  2. Wire the Watchman chain: place all 4 NPCs, give real monsters real drops, and add one owner for the kill-count fact using the existing `give_item`, `remove_item` and `set_fact` actions.
  3. Add one visible reward. XP, currency and shops can wait.
  4. Run the 3 open manual smokes in one sitting: FORGE M4 #75, the Item Lab end-to-end smoke, and death/respawn.
  5. Build a closed-alpha ops kit: hosted server, release client, manual allowlist, quickstart and DB backup.
- **Content issues:**
  - `FIRST_PLAYABLE_SLICE.md` and `WELCOME_AREA_ARC.md` disagree. The first should carry a banner pointing to the second.
  - The dev fixture `monster.dev.guaranteed_drop` is placed on the real map1.

## 8. Design

- **Tokens:** the 5 tokens in `UI_DESIGN_LANGUAGE.md` are used **0 times in Rust**. All colours are ad-hoc `[f32;4]` literals (many constants and inline arrays in `ui_panel.rs` and `frontend_ui.rs`), and the web labs have a few hundred hex values (count depends on scope).
- **Four separate visual languages:**
  - in-game slate and cream;
  - login and character-select with flat tan buttons (`frontend_ui.rs:424-433`);
  - the Dev Hub in GitHub-style blue;
  - four drifting dark-teal lab palettes.
- **Accessibility:**
  - The client UI has no focus state and no keyboard or controller navigation.
  - The labs have no `:focus-visible`.
  - Gold, silver and disabled text on cream is roughly 2.0-2.8:1 contrast (inferred).
  - Among the token pairs, `#93A5B0` on `#EFEAE0` is 2.1:1, which fails.
- **Typography:** 10 sizes from 7 to 16 in half steps, everything in DejaVu Sans Bold, no weight hierarchy.
- **Art:** painterly, vector, 3D-render, pixel and chibi styles are mixed with no px-per-unit rules.
  - The slime sheet has red halo artefacts (`Graphic/creature/redslime/redslime.png`).
  - A runtime character capture shows a hair-fragment and pauldron overlap (`runtime_captures_v1/armored_walk_right.png`).
  - The Animation Lab toolbar clips at the default width.
- **Next additions to the design language:**
  - a `ui_tokens` source of truth for Rust and CSS;
  - a type scale with a minimum size;
  - a spacing scale;
  - a state matrix including focus;
  - an icon grid;
  - an art bible with px-per-unit;
  - an asset provenance manifest;
  - a localisation note (RTL not required per the repo).

---

## 9. Not covered or limits

- The review was static. Afterwards the gate was run on macOS, which confirmed #7 and found #7b. Metal rendering was not run.
- Not read in full: `gameplay.rs` (sampled), the rest of `postgres.rs`, `collision.rs`, `npc.rs`, `ability.rs`, client `interp.rs`, `replica.rs` and `parallax.rs`, the npc_lab and map_lab servers, `DECISIONS.md` (partial), and most `docs/PHASE_*` reports.
- Not checked: GitHub settings (branch protection, the base branch of PR #127), dependency advisories, file sizes, and asset licence content.
- The browser-based CSRF and DEV_ADMIN attacks were reasoned from code and not executed.

## 10. Open questions for the owner

1. Is `DEV`-only CI intentional? How did PR #127 get CI if it targeted `DEV`?
2. Which Welcome design is canonical: `FIRST_PLAYABLE_SLICE.md` or `WELCOME_AREA_ARC.md`?
3. Who are the first testers? That decides whether the dev allowlist is enough for a closed alpha.
4. `.cursor/rules/30-testing-and-quality.mdc:13` already lists `./scripts/check.sh` for macOS. Should there be a `macos-latest` CI job? It would have caught #7 and #7b. A `windows-latest` job is also needed.
5. Are the `Graphic/` asset-pack assets third-party, and under what licence?
6. Is the repo meant to be public? It is currently PUBLIC on GitHub while `Cargo.toml` says `UNLICENSED` and there is no LICENSE file.
