# Test gates

Current-status reading rule: this file preserves historical gate entries with the status that was true when they were recorded. For current project sequencing use [`README.md`](README.md), [`ROADMAP.md`](ROADMAP.md), and root `PHASE`. The current gate is whatever `scripts/check.sh` / `scripts/check.ps1` run; early entries (for example Gate 0D) list the smaller gate that existed at that time.

## 2026-12-14 — ADR-0087 accepted (CoS sign-off at `fcc2c6a`; PR #159)

- Sign-off head `fcc2c6a`; follow-ups head `3ecb172` (`VERSION` **12.4.6**). Scratch PostgreSQL **16.16** (not `Purgatory_dev`).
- **Local full gate** (blockers head): **PASS** (`/tmp/full-gate-cos.log`).
- **Forced-restart chaos** (`target/channel-soak/chaos-kill2-cos-a87b42d` on follow-ups): script **exit 0**. Window **[30000, 112000] ms** (kill_at=30s, observed restart=97s, grace=15s). Holders at kill = auto-settled = **[2, 4, 7, 8, 13, 16]**. `error_events` all inside window (min 35968); `transfer_fail_events` 79 = failed_transfers. **78-vs-79**: 67 `channel down` + 6 ticket + 5 connection_lost + **1 no_reply** = 79. Ledger **54**; checker **0**.
- Companion normal soak (earlier): `normal-6787757` — **454/454**, equips **2472**, errors **0**.
- **PostgreSQL fresh**: persistence ignored **53/0** on blockers head (`target/evidence/pg-fresh-f89a7b7.log`).

## 2026-12-14 — integration/#159 soak + PostgreSQL evidence (historical; ADR-0087 now accepted)

- Branch head at evidence collection: `6787757`; evidence docs commit `8a4af68`. Scratch PostgreSQL **16.16** on the agent host (not `Purgatory_dev`).
- **Local full gate** (`./scripts/check.sh`, clean env without `PURGATORY_*` database URLs): **PASS** all steps (`target/evidence/local-full-gate-6787757.log`).
- **Normal 3-channel soak** (`target/channel-soak/normal-6787757`): **PASS**. 18 bots / 180 s / 3 channels. Transfers **454/454**, transfer p50 **20.211** ms p95 **25.757** ms, equips accepted **2472**, errors **0** (equip `InvalidRequest` **0**), ledger **54** live items identical, fixed lease checker **0**.
- **Forced-restart chaos** (`target/channel-soak/chaos-kill2-6787757`, `--kill-channel 2 --kill-at 30`): settlement evidence **PASS**; soak *script* exits 1 because `login_failures`/`enter_Occupied` during the kill window still fail the Python gate (expected under ADR-0075 until claim). Channel 2 logged `auto-settled orphans=6` (ADR-0087). Transfers **310**/389, recoveries **12**, equip rejects **0**, ledger identical **54**, final continuity all `settled`, fixed checker **0**. CoS focus characters 1/4/15/16 were on channel 2 at pre-kill; character 6 was on channel 1; all five were `settled` with checker 0 after stop. See ADR-0087 evidence mapping in [`DECISIONS.md`](DECISIONS.md).
- **PostgreSQL fresh** (`purgatory_12a_test`): persistence `postgres_tests` ignored **50/0**, server `postgres_12c` **50/0**, `postgres_startup` **2/0** (`target/evidence/pg-fresh-6787757.log`).
- **PostgreSQL upgrade-from-DEV**: installed migrations **0001–0006**, then `bootstrap_from_env` applied **0007–0008** on `purgatory_upgrade_from_dev`. Persistence ignored **50/0**; server `postgres_12c` **50/0**; `postgres_startup` **2/0** (`target/evidence/pg-upgrade-*.log`).

## 2026-12-13 — merge of `fix/review-2026-12-11` into `feat/mmo-overhaul`

- The gate after the merge has 15 steps (`fmt`, `check`, `clippy`, `tests`, `client-shipping` (now `cargo clippy --locked -p purgatory-client --no-default-features --all-targets -- -D warnings`, which replaces the review branch's separate `clippy-shipping` step), `server-shipping`, `server-shipping-tests`, `shipping-markers`, `mob-lab`, `item-lab`, `npc-lab`, `load-analyzer`, `authoring-chart`, `asset-slicer`, `content`). The entry below is the review branch's own run and describes its 11-step gate, its Dev* disconnect, and its 600 s pre-game idle timeout, none of which survived the merge (see "Merge of fix/review-2026-12-11" in [`MMO_OVERHAUL_PROGRESS.md`](MMO_OVERHAUL_PROGRESS.md) for the per-commit outcome and the gate results).

## 2026-12-11 — review-fix branch `fix/review-2026-12-11`, macOS gate run

- Status: **pass** for `./scripts/check.sh` on the branch: all 11 steps PASS on macOS arm64 with `rustc 1.100.1` (result as reported by the session that ran it; this documentation update did not re-run it).
- Steps, in order (step ids as printed in the `HUB_GATE|...` markers): `fmt`, `check`, `clippy`, `clippy-shipping` (`cargo clippy -p purgatory-client --no-default-features --all-targets -- -D warnings`), `tests` (`cargo test --workspace`), `mob-lab`, `item-lab`, `npc-lab`, `load-analysis` (`tools/test_analyze_load_run.py`), `authoring-chart`, `content`. `clippy-shipping`, `npc-lab` and `load-analysis` are new in the gate on this branch; `scripts/check.ps1` has the same steps.
- Gate changes on this branch: `check.sh` emits `HUB_GATE|START|PASS|FAIL|DONE` markers that Developer Hub's gate pipeline reads (it now lists 11 steps), and Developer Hub runs `check.sh` on non-Windows hosts. CI `quality.yml` triggers on `master` and `DEV`, can be started manually, cancels superseded runs, has read-only permissions and job timeouts, and adds non-blocking `macos-latest` and `windows-latest` jobs that run the same gate.
- Not covered by this run: the PostgreSQL 12A/12B/12C ignored tests (separate CI job), a `purgatory-server --no-default-features` build (the gate builds the server with default features, including `dev-commands`; ADR-0085), and manual native-client and multiplayer observation. macOS and Windows quality-gate jobs are blocking on the platform matrix (#158, 14/12).
- Client test artifacts: the density diagnostics test (`selected_density_raster_matches_the_dense_art`, `apps/client/src/character_presentation/smooth_arm.rs`) writes its PNGs to `$PURGATORY_ARTIFACT_DIR/character-density` when that environment variable is set, otherwise to `character-density` under the OS temp directory (it previously wrote to a fixed `/opt/cursor/artifacts` path). The window-capture test module `smooth_capture` compiles on every host (`with_any_thread` is used off macOS only, because winit 0.30 does not provide it there), and its one test is `#[ignore]`d: it opens a window, so it runs only with `--ignored` on a machine with a display. On macOS winit needs the main-thread event loop and libtest runs tests on worker threads, so that test is not expected to pass there.
- Documentation for the behavior changes on this branch: ADR-0085, `ARCHITECTURE.md` (cancel-safe stream framing, pre-game idle timeout), `PERFORMANCE_BUDGETS.md`, `PHASE_12B_LIFECYCLE.md`, `POSTGRESQL_HOST_MOVE.md`.

## Choosing a gate

For a local edit, select the profile covering the changed owner. Combine profiles when a change crosses owners. Use `full` before integrating changes to shared interfaces, workspace dependencies, or gate infrastructure. A bare command retains the full integration run. Pull requests to DEV select profiles for recognized character-client or standalone tool paths. A mixed change includes all matching profiles. Any unclassified path selects full integration plus PostgreSQL. Pull requests to master and pushes to master always run both integration jobs.

```powershell
./scripts/check.ps1 --list
./scripts/check.ps1 --plan character
./scripts/check.ps1 character-lab
./scripts/check.ps1 character items
```

On Linux or macOS use `./scripts/check.sh` with the same arguments. On Windows the Developer Hub Dashboard's **Quality Gate** menu runs a single profile and shows its planned steps. The CLI accepts multiple profiles and runs each shared step once. Node.js runs the catalog, Cargo runs Rust steps, and Python 3 runs the Python suites. Python discovery and filtered Rust runs fail when they execute zero tests. A filtered run is streamed and is finished when Cargo exits. The runner does not wait for that process's output pipes to close, because a PostgreSQL restart test leaves the database server running and that server can inherit the pipe.

| Profile | Choose it for |
| --- | --- |
| `character-lab` | Character Lab assembly, atlas generation, template conversion and preview/export parity. Fast JavaScript-only check. |
| `character` | Rig, animation, Animation Lab, character presentation, client character assets and skeleton debugging. Includes Character Lab. Inspect the in-game result for art or pose changes. |
| `character-visual` | Export five dense/selected arm raster pairs to `$PURGATORY_ARTIFACT_DIR/character-density/` for visual review. Export success confirms file generation. The regular character gate tests numeric mesh and texture-coordinate tolerances. |
| `assets` | Asset Slicer geometry and export. Combine with `character` when a change affects both tools. |
| `items`, `mobs`, `npcs` | Item Lab and Mob Lab include their shared drop chart. NPC Lab checks its own authoring, pools and preview. Add `content` for changed authored files. |
| `gameplay`, `network`, `persistence` | Simulation and server, protocol and network consumers, or offline storage and server tests respectively. For changes to wire behavior in the client, also select `client`. |
| `client`, `hub`, `maps` | Entire client, Developer Hub and dev runtime, or Map Lab. |
| `content`, `load` | Content schema plus validation of repository data, or offline load-report analysis. Plot coverage requires Matplotlib. |
| `full` | Workspace formatting, default-feature compilation, strict all-feature Clippy, shipping builds and marker checks, all regular Cargo tests, authoring suites, load-report tests and content validation. |
| `postgres` | Storage, durable gameplay commands, real server startup and account admission. Requires a disposable test database in `PURGATORY_TEST_DATABASE_URL` and a free UDP port 5001 for the real server startup check. |
| `network-soak` | Extended localhost server churn and client shutdown tests. Existing network soak scripts delegate to this profile. |

**Performance and manual checks.** Run `scripts/phase_78_gate.ps1` for release-mode capacity or replication-budget changes. It owns workload selection, thresholds and baseline handling. GPU captures and visual review remain explicit checks. A character placement change may need Character Lab, the client and a visual check; an equipment persistence change calls for gameplay, persistence and PostgreSQL.

**Audit decisions.** Formatting, default-feature compilation and all-feature lint cover different configurations. Workspace tests check behavior and the content validator checks authored inputs. Retain these steps for integration. Run the previously omitted Character Lab, Asset Slicer, NPC Lab and load-analysis suites in their own profiles and in full. Scope extended network runs to the relevant ignored network tests. Treat rest-pose coordinates as editable data and test inherited rotation with an explicit rotated fixture.

The executable catalog is [quality-gates.json](../scripts/quality-gates.json). Use `--plan` to inspect the selected steps without running them.

## Historical evidence

The dated entries below record results at their original revisions. For the current phase, see the root [PHASE](../PHASE) and [roadmap](ROADMAP.md).

## 2026-10-03 — editable-content fixture regression repair

- Status: **pass** for the automated repair on PR #127. GitHub Actions run `37142280327` passed both required jobs on repair head `5afdc30389742a5c839ac54051c69585421d9720`.
- Quality regression root cause: the inventory hover/click test loaded the real practice-sword presentation and froze its old text count/name. After that first failure was removed, the same Quality job exposed `authored_death_reserves_one_id_and_pickup_keeps_it`, which also froze the old guaranteed-drop scrap/quantity. Both Quality tests now use isolated fixtures instead of the editable owner content.
- PostgreSQL regression root cause: the restart proof killed `monster.dev.guaranteed_drop` but assumed its old scrap/quantity authored drop. The repair adds a test-only drop override and keeps the real lethal-hit → loot roll → reserved `ItemInstanceId` → ground → pickup → durable commit → logout/restart path.
- Production behavior/content impact: none intended. The loot override exists only under `cfg(test)`; no content, database migration, protocol, or `PHASE` change.
- `PURGATORY quality gate`: **PASS**. `PostgreSQL 12A, 12B, and 12C tests`: **PASS**. This status-recording change is documentation-only; PR merge still requires its final head checks to remain green.

Historical gate vocabulary below: `pending`, `pass`, `fail`, `skipped`.

Owner Phase 0 clarifications:

- Project root is this directory.
- `Graphic/` is left in place. Phase 5.0B later loads **only** `Graphic/LOGO.png` for the Connection Frontend.
- Git init was skipped in Phase 0. The workspace is now a Git repository at this project root.

## Gate 0A — Environment detection

- Status: pass
- Command/test: `rustc --version`, `cargo --version`, `rustup --version`, `rustup component list --installed`
- Date: 2026-08-26
- Notes: Rust was not on PATH. Official `rustup-init.exe` installed `stable-x86_64-pc-windows-msvc`. Detected `rustc 1.98.0 (88d9e12ae 2026-08-18)`, `cargo 1.98.0`, `rustup 1.29.0`, with `rustfmt` and `clippy` installed. Existing `C:\Users\Ariel\.rustup\settings.toml` caused rustup to keep the default host triple `x86_64-pc-windows-msvc`. Visual Studio 2022 Community with MSVC tools was already present.

## Gate 0B — Initialize repository

- Status: skipped (Git deferred)
- Command/test: `.gitignore` created; `git init` not run
- Date: 2026-08-26
- Notes: Owner deferred Git at Phase 0. `.gitignore` ignores `/target/`, OS/editor temp files, local logs, profiling output, and local secrets/certificates. `Cargo.lock` is not ignored. Git was enabled later at this project root; no interaction with `C:/Users/Ariel` or any parent Git repository.

## Gate 0C — Cargo workspace and Phase-0 crates

- Status: pass
- Command/test: `cargo check --workspace`, `cargo build --workspace`, `cargo test --workspace`; `cargo run -p purgatory-client|server|content-validator|bot-client`
- Date: 2026-08-26
- Notes: Virtual workspace at project root, resolver 3, edition 2024. All members compile. Workspace tests passed (12 unit tests). Bootstrap output: `PURGATORY client bootstrap OK`, `PURGATORY server bootstrap OK`, `PURGATORY content validator bootstrap OK`, `PURGATORY bot client bootstrap OK`. `Cargo.lock` generated and present. Server has no window/GPU dependencies.

## Gate 0D — Quality gate scripts

- Status: pass
- Command/test: `./scripts/check.ps1`
- Date: 2026-08-26
- Notes: Script ran `cargo fmt --all -- --check`, `cargo check --workspace`, `cargo clippy --workspace --all-targets --all-features -- -D warnings`, and `cargo test --workspace`. Result: `PURGATORY quality gate OK`. `scripts/check.sh` is present for Linux/macOS and was not executed on this Windows host.

## Gate 0E — Core documentation

- Status: pass
- Command/test: docs under `/docs` plus root `README.md`
- Date: 2026-08-26
- Notes: Architecture, ADRs 0001–0010, protocol boundary, content pipeline, performance budgets, roadmap, and this gate log are in place. A new developer/agent can see what is being built, what is not, authority boundaries, crate ownership, and how to verify the repository.

## Gate 1 — Custom runtime and clock

- Status: pass
- Command/test: `cargo test -p purgatory-simulation --lib`; `cargo test -p purgatory-server`; `cargo run -p purgatory-server`; `./scripts/check.ps1`
- Date: 2026-08-26
- Notes: `purgatory-simulation` owns `SimulationClock` with a 30 Hz integer nanosecond step (`33_333_333` ns). Catch-up clamp is 1 s of supplied elapsed time (30 ticks from rest, 31 max with remainder). Tests cover 1 s → 30 ticks, 10×100 ms vs 100×10 ms, remainder retention, spike discard, monotonic ticks, `simulation_time = ticks × step`, zero elapsed, and Cargo.toml exclusion of winit/wgpu/tokio/quinn. Server drives the clock with a canned 1 s `Duration` and exits; no window/GPU/network/async dependencies were added to simulation. Interpolation is not implemented; remainder is exposed as `Duration` only.

## Gate 2 — Native window + placeholder renderer

- Status: pass
- Command/test: `cargo test --workspace`; `cargo run -p purgatory-client`; resize/minimize/restore/close; `cargo run -p purgatory-server`; `./scripts/check.ps1`
- Date: 2026-08-26
- Notes: Client opens a 1280×720 native window titled `PURGATORY — Engine Dev`. Custom wgpu path draws a dark clear, a cyan rectangle, and a yellow debug marker. Adapter on this machine: NVIDIA GeForce RTX 4050 Laptop GPU, backend Vulkan, format `Bgra8UnormSrgb`. Logical viewport is 16×9 world units at that size (height fixed at 9, width from aspect). Title showed independent counters (example: tick 2822 / frames 13358). Resize to ~900×700 updated projection and kept both primitives visible. Minimize/restore did not crash. Close printed `PURGATORY client closing` and exited 0. Server still headless. `winit`/`wgpu` are client-only. wgpu 30 surface recovery uses `CurrentSurfaceTexture` rather than `SurfaceError::OutOfMemory`. Renderer module is `gpu.rs` instead of `renderer.rs` to satisfy Clippy `module_inception`.

## Gate 3 — Input + local placeholder character

- Status: pass
- Command/test: `cargo test -p purgatory-simulation --lib`; `cargo test --workspace`; `cargo run -p purgatory-client`; `cargo run -p purgatory-server`; `./scripts/check.ps1`
- Date: 2026-08-26
- Notes: Semantic `Action` / `PlayerInput` in the client and simulation. Movement, gravity, jump, and AABB collision live in `purgatory-simulation`. Collision detection is separate from intent and solid response. Platforms are `Platform` values (id, kind, `top_surface`, `blocks_approach`); Phase 3 only implements solid blocking. FOOTNOTE is documented as the future owner of advanced platform interaction and is not implemented. Speeds are units/second × fixed `dt`. Tests cover idle, left/right, 1 s distance, 30 Hz vs 40 Hz dt, outer-frame 100 ms vs 10 ms patterns, gravity, floor, grounded jump, airborne reject, held-jump while airborne, walk-off, landing, raised platform, velocity retention, overlap detection without mutation, and no `use winit`/`wgpu` in movement sources. Manual client run: 1280×720 window, cyan player on floor, tan elevated platform, yellow debug marker, static camera, independent tick/frame counters, close printed `PURGATORY client closing` and exited 0. Server still headless with the Phase-1 clock sample only (`ticks=30`). `Graphic/` is unused (no textures/sprites/logo).

## Gate 4 — World and entity foundation

- Status: pass
- Command/test: `cargo test -p purgatory-simulation --lib`; `cargo test --workspace`; `cargo run -p purgatory-client`; `cargo run -p purgatory-server`; `./scripts/check.ps1`
- Date: 2026-08-26
- Notes: Generational `EntityId` (index + generation) in a `World` slot vector. Stale IDs rejected; reused slots get a new generation. Player and platforms are world entities. `grounded_on` is `Option<EntityId>`; despawned supports are cleared next tick and the player falls. Movement/collision behavior unchanged. FOOTNOTE not implemented. 1,000-entity Debug lifecycle: spawn ≈ 86 µs, iter ≈ 27 µs, despawn ≈ 58 µs (Windows MSVC, not a scale claim). 10,000-entity storage correctness test also passes. Server instantiates `World::dev_stage()` headlessly. No ECS crate. No `winit`/`wgpu` in simulation.

## Gate 4.1 — Development debug overlay

- Status: pass
- Command/test: `cargo test -p purgatory-simulation --lib`; `cargo test --workspace`; `cargo run -p purgatory-client`; `cargo run -p purgatory-server`; `./scripts/check.ps1`
- Date: 2026-08-26
- Notes: Client-only `egui` 0.36.1 / `egui-winit` 0.36.1 / `egui-wgpu` 0.36.1 over the existing winit/wgpu window. Physical Backquote toggles `PURGATORY DEBUG` (hidden at start; key-repeat ignored). Overlay reads a `DebugSnapshot`; mutations go through `DebugAction::ResetPlayer`. Opening the overlay does not block movement/jump; only a focused text-like egui widget steals key presses. Mouse hits on the overlay stay with egui. FOOTNOTE section is a placeholder only. Simulation and server Cargo.toml exclude egui. No pixel-level UI tests. `Graphic/` unused. Do not start Phase 4.5 or networking.

## Gate 4.5 — FOOTNOTE foundation

- Status: pass
- Command/test: `cargo test -p purgatory-simulation --lib`; `cargo test --workspace`; `cargo run -p purgatory-client`; `cargo run -p purgatory-server`; `./scripts/check.ps1`
- Date: 2026-08-26
- Notes: `footnote/` module with `FootnoteConfig`, accel/decel, air control, momentum preservation, `ContactEvent`, `PlatformKind::OneWay`, drop-through via `ignored_platform`, previous-bottom top-surface landing. Client `down_held` (S/Down); Down+Jump drops OneWay only. Dev stage: solid floor + raised solid + two OneWays. Debug FOOTNOTE panel + overlay-gated world gizmos. No egui/winit/wgpu in simulation/server. No networking. Do not start Phase 5.

## Gate 4.6 — FOOTNOTE expanded development test map

- Status: pass
- Command/test: `cargo test -p purgatory-simulation --lib`; `cargo test --workspace`; `cargo run -p purgatory-client`; `cargo run -p purgatory-server`; `./scripts/check.ps1`
- Date: 2026-08-27
- Notes: `World::footnote_test_stage()` hard-coded arena (thinned ~26 platforms + player): main flow P0–P4, descent D1–D4 + LP, multi-drop stack, freestyle (~5), momentum (3), slope approximation (3 AABB steps), isolated **OV overlap regression** pair. Vertical resolve selects one nearest crossed surface (no sequential overlap teleport). Drop-through ignore clears below platform top. Compact `dev_stage()` retained for unit tests. No map loader, no rotated colliders, no networking. Do not start Phase 5.

## Gate 4.7 — Collision robustness & edge-case hardening

- Status: pass
- Command/test: `cargo test -p purgatory-simulation --lib`; `cargo test --workspace`; `./scripts/check.ps1`
- Date: 2026-08-27
- Notes: Crossing-only normal collision; removed stale nearest-face horizontal depen (Entity-16 fix). Separate capped Solid recovery. `CONTACT_EPSILON=1e-3`. Regression matrix (head-bonk, seam, corners, order, 30/40 Hz, seeded). Diagnostics tab: detector/log/verbose default OFF; 16-event history. No networking.

## Gate 4.8 — Camera, world bounds & development harness

- Status: pass
- Command/test: `cargo test --workspace`; `cargo run -p purgatory-client`; `cargo run -p purgatory-server`; `./scripts/check.ps1`
- Date: 2026-08-27
- Notes: `WorldBounds` (−24…24 × −8…10); player side clamps + fall-below respawn; client follow camera with bound clamp; 3-layer parallax; debug tabs + gizmo toggles + local time scale 1.0/0.5/0.25; map width ≈ 2× Phase 4.6 without doubling platforms (~26). Simulation/server remain free of egui/wgpu camera deps.

## Gate 5 — Network connection foundation

- Status: pass
- Command/test: `cargo test -p purgatory-protocol --lib`; `cargo test -p purgatory-server`; `cargo test --workspace`; `cargo run -p purgatory-server`; `cargo run -p purgatory-client`; `./scripts/check.ps1`
- Date: 2026-08-27
- Notes: Quinn/QUIC on Tokio. Listen `127.0.0.1:5001`. `PROTOCOL_VERSION = 1`. Hello/Welcome, server `ConnectionId`, 5 s handshake timeout, 4096-byte control frames, datagram nonce ping (client-local Instant RTT). Wire disconnect codes vs local client failures (later unified as `NetworkFailureKind` in 5.0D). DEV-ONLY self-signed cert + skip-verify. Client Network debug tab. No gameplay replication. Two simultaneous sessions get distinct ids. Simulation tick independent of packets.

## Gate 5.0B — Connection frontend + client lifecycle

- Status: pass
- Command/test: `cargo test -p purgatory-client`; `cargo test --workspace`; `cargo run -p purgatory-server`; `cargo run -p purgatory-client`; `./scripts/check.ps1`
- Date: 2026-08-27
- Notes: Client starts on Connection Frontend, no auto-connect. Explicit CONNECT. Client-local `ConnectionAttemptId`. Stale events ignored. Welcome only from active Handshaking enters Game. Immediate client-side Disconnect invalidation (delayed Welcome ignored). Input gated on frontend; SimulationClock not advanced while waiting. `Graphic/LOGO.png` loaded once. Bounded event queue: 4-slot RTT reserve was a mitigation, closed by Gate 5.0C. No protocol expansion, no gameplay replication.

## Gate 5.0C — Connection lifecycle & race hardening

- Status: pass
- Command/test: `cargo test -p purgatory-client`; `cargo test -p purgatory-server`; `cargo test --workspace`; `./scripts/check.ps1`
- Date: 2026-08-27
- Notes: Central stale-attempt filter. Duplicate Connect rejected in lifecycle and runtime (no parallel QUIC). Split lifecycle/telemetry queues; Disconnect/Shutdown via watch epoch. SessionLease exactly-once cleanup. Accept loop spawns per connection (cap 32). 2/5/10 simultaneous clients, malformed/stalled isolation, 20-cycle churn + 5×8 multi-client churn. Ping outstanding bound 4 (drop oldest). No gameplay replication. Phase 5.0D follows.

## Gate 5.0D — Network diagnostics & failure semantics

- Status: pass
- Command/test: `cargo test -p purgatory-protocol --lib`; `cargo test -p purgatory-client`; `cargo test -p purgatory-server`; `cargo test --workspace`; `./scripts/check.ps1`
- Date: 2026-08-27
- Notes: `NetworkFailureKind` maps wire codes and transport symptoms; retryability and frontend strings are single mappings. Manual disconnect / local shutdown are benign. Bounded 48-event history; RTT EWMA resets between sessions; history does not record RTT. Explicit `IDLE_TIMEOUT` = 15 s vs `HANDSHAKE_TIMEOUT` = 5 s. Server `ServerNetStats` atomics; Ctrl+C sends `ServerShutdown`. No gameplay replication. Phase 5.0E follows.

## Gate 5.0E — Security & abuse foundation

- Status: pass
- Command/test: `cargo test -p purgatory-protocol --lib`; `cargo test -p purgatory-server`; `cargo test --workspace`; `./scripts/check.ps1`
- Date: 2026-08-27
- Notes: Central `NetworkAbuseConfig`. Length prefix validated before alloc. Random decoder corpus. Admission cap refuse + release. Malformed churn then healthy connect. Control rate limit and datagram budget isolate offenders. Stream cap 1 bidi / 0 uni. No gameplay replication. Phase 5.0F follows.

## Gate 5.0F — Soak / stress / chaos hardening

- Status: pass
- Command/test: `cargo test -p purgatory-client`; `cargo test -p purgatory-server`; `cargo test --workspace`; `./scripts/check.ps1`; then `./scripts/network_soak.ps1` (extended `#[ignore]` soaks)
- Date: 2026-08-27
- Notes: Recovery-to-baseline is the acceptance criterion. Active gauges (sessions, handshakes, inflight tasks, admission permits) are polled back to baseline by `wait_until_baseline`; cumulative counters and high-water marks (`max_sessions`, `max_inflight`, `max_handshakes`) are reported separately. CI: 50 sequential cycles, 30 rapid reconnects, 4×5 and 8 concurrent clients, admission cap 4 fill/refuse/release ×3, stalled + mixed pressure, 40 malformed handshakes, 16 version mismatches, deterministic chaos over seeds `0x1 / 0xC0FFEE / 0xDEADBEEF` (40 ops each), repeated idle/handshake timeouts, abrupt drops, graceful and abrupt server loss, server restart, telemetry saturation vs lifecycle delivery, command-queue pressure, 500-cycle diagnostic history bound. Extended: 1000 sequential cycles (≈31 s), 10×100 multi-client (≈6 s), 8-seed × 120-op chaos matrix (≈3.5 s), 200 malformed, 20 admission rounds, 4 restart rounds, sustained ping cadence (≈21 s); total ≈68 s. Every chaos family ends with a healthy probe. Localhost stress is not player capacity. No gameplay replication in 5.0F.

## Gate 5.0 final follow-up — Wire stability, live handshake shutdown, bind failure

- Status: pass
- Command/test: `cargo test -p purgatory-protocol --test wire_golden`; `cargo test -p purgatory-client`; `cargo test -p purgatory-server`; `cargo test --workspace`; `./scripts/check.ps1`
- Date: 2026-08-27
- Notes: Protocol v1 golden vectors in `crates/protocol/tests/wire_golden.rs` freeze exact bytes for `Hello` (non-empty + empty string), `Welcome`, `DisconnectReason`, Ping and Pong datagrams, plus the complete framed `Hello` and `Welcome`. Each vector asserts both directions (message → bytes and bytes → message) and pins little-endian layout, `u8`-length + UTF-8 strings, field order, and reason-code discriminants. Byte arrays live in source; there is no fixture file and no auto-update path, so a wire change fails loudly. **No Protocol v1 byte changed.** Live QUIC shutdown during `Handshaking` is regression-tested on both sides: the client test stands up a test-only listener that completes the real transport handshake, reads the Hello, and never answers Welcome (6 CI rounds, 25 in the extended soak), asserting the real `Handshaking` event and a bounded network-thread join; the server tests interrupt 8 pre-Welcome handshakes and 8 post-Hello handshakes, plus a full admission cap of interrupted peers, asserting no session, no permit leak, convergence to baseline, and a mandatory healthy probe afterwards. Bind failure is covered with a reserved ephemeral localhost port (never the fixed dev port): `endpoint::bind` returns `failed to bind <addr>: <io error>`, `run_blocking` returns that error instead of panicking or retrying, the reserved socket keeps the port, and the address binds cleanly once released. Startup order and the `network listening on <addr>` log are asserted to follow a successful bind. No production sleeps or handshake-timing changes were added.

## Gate 5.1 — Authoritative input

- Status: pass
- Command/test: `cargo test -p purgatory-protocol --lib`; `cargo test -p purgatory-protocol --test wire_golden`; `cargo test -p purgatory-server`; `cargo test -p purgatory-client`; `cargo test --workspace`; `./scripts/check.ps1`
- Date: 2026-08-27
- Notes: Protocol v2 `InputCommand` (sequence, move_axis, jump_pressed, down_held). v1 golden vectors unchanged. Old protocol Hello rejected. Server `GameplayOwner` binds `ConnectionId → EntityId`, bounded handoff, held vs jump-edge, separate input rate policy. Packet bursts do not tick `World`. Disconnect/loss despawn the player. Client send-on-change; local FOOTNOTE marked LOCAL DEV / NON-AUTHORITATIVE. No snapshots/prediction.

## Gate 5.2 — Authoritative world snapshots

- Status: pass
- Command/test: `cargo test -p purgatory-protocol --lib`; `cargo test -p purgatory-protocol --test wire_golden`; `cargo test -p purgatory-server`; `cargo test -p purgatory-client`; `cargo test --workspace`; `./scripts/check.ps1`
- Date: 2026-08-27
- Notes: Protocol v3 `WorldSnapshot` (sequence, server_tick, local_player_entity, bounded entities). v1/v2 golden vectors unchanged. Full snapshots; entity count and payload size bounded before allocation; NaN/Inf rejected. SnapshotBuilder + per-connection latest-wins watch. Client `ReplicatedWorld` atomic apply, stale/duplicate ignore. Renderer uses replica positions. Static platforms not replicated. Two clients see both players. Disconnect despawn; reconnect new generation. Slow snapshot consumer does not stall simulation. Closed by Phase 5.3.

## Gate 5.3 — Remote entity interpolation

- Status: pass
- Command/test: `cargo test -p purgatory-client interp::`; `cargo test -p purgatory-client`; `cargo test --workspace`; `./scripts/check.ps1`
- Date: 2026-08-28
- Notes: Client-only `InterpolationBuffer` (cap 16, delay 3 ticks). Monotonic estimated/render clock. Local was replica in 5.3; remotes lerp. Spawn/despawn on render timeline. No cross-generation lerp. Underrun hold; teleport snap presentation-only. No protocol bump. Server unchanged. Closed by Phase 5.4 for local presentation path.

## Gate 5.4 — Local player prediction

- Status: pass
- Command/test: `cargo test -p purgatory-client prediction::`; `cargo test -p purgatory-client`; `cargo test --workspace`; `./scripts/check.ps1`
- Date: 2026-08-28
- Notes: Client-only `LocalPrediction` + shared FOOTNOTE `World::tick`. Local render/camera from predicted pose; remotes unchanged (interp). `ReplicatedWorld` never overwritten. **Lead vs aligned:** re-anchor uses the aligned residual (best history match on position + velocity, within 16 ticks of plausible lag), never pred-now vs lagged snapshot; lead ≥ 8 wu is last-resort safety; settled vertical snap uses aligned `|dy|` at 2 wu (unchanged). Sustained residual ≥ 0.05 wu over 4 snapshots = drift with no temporal explanation → offset correction preserving lead. Covered by `temporal_lag_within_window_is_not_corrected`, `persistent_at_rest_drift_is_corrected_by_offset`, `stale_match_outside_window_does_not_excuse_divergence`. **Input tick alignment:** intent is sent from the same fixed-tick `PlayerInput` sample as prediction (keydown only latches `ActionState`); fixes ±1 tick press/jump/release phase offset that produced same-tick path splits (platform walk-off / failed jumps). Remaining same-tick residual after that is pure RTT/unacked input — Phase 5.5. Protocol v3 unchanged. Catch-up via `SimulationClock` bounds.

## Gate 5.5 — Authoritative input acknowledgement and local reconciliation

- Status: pass (automated); **STOP for two-client manual verification** before Phase 5.6
- Command/test: `cargo fmt --all`; `cargo check --workspace`; `cargo clippy --workspace --all-targets -- -D warnings`; `cargo test --workspace`
- Date: 2026-08-28
- Notes: Protocol v4. Per-tick commands, continuation debt (`unmatched_continuation_ticks`), late-collapse compaction, HeldCancel idempotent cancel-ack with immutable `(epoch, target_sequence)` barrier, restore+replay via `tick_player`. Covered: split HOL remainder debt, `K=0` no collapse, repeated HeldCancel, late-jump after grounded change (legitimate correction), hitch one-command, two-recipient headers, epoch-at-MAX no wrap. Manual: two clients, movement, hitch, focus-loss Neutral vs HeldCancel.

## Gate 5.6 — Controlled network impairment lab

- Status: pass (automated); **STOP for two-client manual matrix** before Phase 5.7
- Command/test: `cargo fmt --all`; `cargo check --workspace --all-targets`; `cargo clippy --workspace --all-targets -- -D warnings`; `cargo test --workspace`
- Date: 2026-08-28
- Notes: Dev-only deterministic FIFO delay/stall lanes. Off by default. No protocol bump. Input delay after pending / before QUIC write. Snapshot delay is post-uni-read application delivery. Watch=config, mpsc=stall. Off flush is bounded FIFO. Independent PRNG streams. Correction = pre→post restore+replay. Ack delta is not late-collapse. Interpolation 3-tick buffer unchanged; underrun is measured, not an automatic fail. Manual matrix: [`docs/PHASE_56_LATENCY_MATRIX.md`](PHASE_56_LATENCY_MATRIX.md). Closed by Phase 5.7.

## Gate 5.7 — Multiplayer load, soak, churn & scaling validation

- Status: **GREEN**
- Command/test: `cargo fmt --all`; `cargo check --workspace --all-targets`; `cargo clippy --workspace --all-targets -- -D warnings`; `cargo test --workspace`; Phase 5.7 steady-state input-handoff isolation (before/after matrix)
- Date: 2026-08-29
- Notes: Real QUIC bots (`purgatory-load`). `MAX_ENTITIES_PER_SNAPSHOT` 256 (mechanical). Default admission 32; load mode `PURGATORY_ADMISSION_CAP=256`. UDP localhost metrics `LoadMetricsV1`. Guide: [`docs/PHASE_57_LOAD_TESTING.md`](PHASE_57_LOAD_TESTING.md).
- **Authoritative final gate:** steady-state input-handoff isolation, Mixed / seed 4242 / quiet then 180 s active, 100 / 150 / 200 / 256 connected. After the correctness-preserving handoff fix (`send().await` + inter-tick drain), `input_handoff_dropped` = 0 at every population; all four after-runs COMPLETE. Report: `logs/load/capacity/20260829_002013/steady_input_final_report.md` (mirrored at `logs/load/capacity/20260828_235654/steady_input_final_report.md`).
- Verdict: **PHASE 5 GREEN — Phase 6 may begin.**
- Non-blocking Phase 6 follow-ups (not Phase 5 failures): admission/entity wall remains 256; full-visibility snapshot fan-out is O(N²)-like on the network; snapshot/sim-thread pose-copy pressure remains; WorldAddress / visibility / relevance / dirty tracking / replication budgeting are Phase 6 contracts.

## Gate 6.0 — Runtime foundation and replication contracts

- Status: **GREEN**
- Command/test: `./scripts/check.ps1`
- Date: 2026-08-29
- Notes: `WorldAddress`, identity separation, lifecycle, query, `World::relevance_for(RuntimeEntityId)`, replication metadata (no scheduler). Protocol v4 unchanged. ADR-0034. Report: [`docs/PHASE_60_REPORT.md`](https://github.com/Arieltetenboim/Purgatory/blob/d7ec48796fd62ec8623443918402b37eae458fe7/docs/PHASE_60_REPORT.md). Phase 6A may begin.

## Gate 6A — Runtime model

- Status: **GREEN**
- Command/test: `./scripts/check.ps1`
- Date: 2026-08-29
- Notes: Optional capabilities on the existing slot-vector `World` (not an ECS). `Transform` is optional. Per-domain dirty flags. `RuntimeSpawnRequest`. Protocol v4 unchanged. No scheduler. Report: [`docs/PHASE_6A_REPORT.md`](https://github.com/Arieltetenboim/Purgatory/blob/d7ec48796fd62ec8623443918402b37eae458fe7/docs/PHASE_6A_REPORT.md). Phase 6B may begin.

## Gate 6B — Interaction + UI runtime

- Status: **GREEN**
- Command/test: `./scripts/check.ps1`
- Date: 2026-08-29
- Notes: Server-authoritative interaction. `InteractionSession` is domain state, not a UI window. Protocol **v5**. Client nearest-target is advisory. Replica interactables are the only client draw source (no local-World visual substitute). Automated gate GREEN; **manual E/overlay interaction check is still required**. Report: [`docs/PHASE_6B_REPORT.md`](https://github.com/Arieltetenboim/Purgatory/blob/d7ec48796fd62ec8623443918402b37eae458fe7/docs/PHASE_6B_REPORT.md). Stop before 6C.

## Gate 6C — World + content runtime

- Status: **GREEN (automated).** Manual Map A ↔ Map B portal check is **still required**.
- Command/test: `./scripts/check.ps1` (includes `purgatory-content-validator`)
- Date: 2026-08-29
- Notes: Authored-string `ContentId`. Shared vs server-only content. Registry-assigned `MapId`. Protocol **v7** observer address, `ReplicatedKind::Portal`, and `PortalActivate`. Content-driven linked portal travel. E excludes portals; Up Arrow uses the activation zone. Client fails clearly on missing MapId. Report: [`docs/PHASE_6C_REPORT.md`](https://github.com/Arieltetenboim/Purgatory/blob/d7ec48796fd62ec8623443918402b37eae458fe7/docs/PHASE_6C_REPORT.md).

## Gate 6D — Runtime query, AOI, and replication relevance

- Status: **GREEN (automated).** Manual runtime check is **still required**. Final status: `CAMERA DEAD-ZONE SMOOTH FOLLOW READY FOR USER CHECK` / `TRANSITION BLACKOUT COMMIT FIX READY FOR USER CHECK` / `LOCAL PLAYER CAMERA JITTER READY FOR USER CHECK` / `TRANSITION INPUT BARRIER READY FOR USER CHECK`.
- Command/test: `./scripts/check.ps1` (includes `purgatory-content-validator`)
- Date: 2026-08-30
- Notes: World-owned spatial grid. Server interest-policy AOI. Protocol **v9** (`ReplicationFrame` tag 16 plus DEV `DevSetChannel` tag 17). Epoch purge after queue-commit. `write_all` failure tears down the session. Load metrics schema **2**. Channel transition: same MapId, live `RuntimeEntityId`, spatial relocate, observer epoch reset. Presentation is **readiness-gated** (ADR-0041): map `DestinationReady`, membership `MembershipReady`; FadeIn is not timer-revealed; visible presentation commits only at fully black. **Transition gameplay input barrier** (ADR-0042): server-neutralized held input + tick-gated idle apply; client lock until FadeIn. Client camera is Dead Zone + exponential follow (presentation only; not AOI). Local player draw and camera follow share one finalized presentation pose; small reconcile corrections are absorbed into a decaying visual offset. **WorldAddress boundary ≠ social identity boundary** (`AddressChanged` closes world-bound `InteractionSession` only; server emits Closed on Channel change). Overlay: categorized inspector; Observer AOI Map/Channel/Instance; DEV Channel `[0] [1]`; transition banners; `INPUT:` gate chip; camera Dead Zone gizmo. Automated gate GREEN; **manual two-client Channel + portal fade + held-input barrier + camera-feel check is still required**. Report: [`docs/PHASE_6D_REPORT.md`](https://github.com/Arieltetenboim/Purgatory/blob/d7ec48796fd62ec8623443918402b37eae458fe7/docs/PHASE_6D_REPORT.md).

## Gate 6E — Character + persistence

- Status: **GREEN (automated).** Manual first-connect / reconnect / restart / duplicate-login / sentinel replica check is **still required**.
- Command/test: `./scripts/check.ps1` (includes `purgatory-content-validator`)
- Date: 2026-08-30
- Notes: Protocol **v10** `Hello.dev_login`. Server-minted `CharacterId` (not `PersistentId`). File-backed identity + character store. RestoreIntent ≠ WorldAddress. Welcome after bind. Report: [`docs/PHASE_6E_REPORT.md`](https://github.com/Arieltetenboim/Purgatory/blob/d7ec48796fd62ec8623443918402b37eae458fe7/docs/PHASE_6E_REPORT.md).

## Gate 6F — Runtime gameplay readiness

- Status: **GREEN (automated).** Manual two-client dirty/AOI, overlay Enter/Update/Leave, and opt-in `PURGATORY_RUNTIME_PROBE` check is **still required**.
- Command/test: `./scripts/check.ps1` (includes `purgatory-content-validator`)
- Date: 2026-08-30
- Notes: No protocol bump (v10). Simulation-time scheduler (Critical ceiling 1024, Deferred budget 32, capacity 4096). Lean Action storage (`Active` + terminal). `InputGateReason` absorbed as `ActionDenialReason::TransitionLocked`. Staged events, not a bus. Dirty/delta = `DomainRevs` per observer. Load metrics schema **3**. Probe is opt-in. Report: [`docs/PHASE_6F_REPORT.md`](https://github.com/Arieltetenboim/Purgatory/blob/d7ec48796fd62ec8623443918402b37eae458fe7/docs/PHASE_6F_REPORT.md). Stop before the next phase.

## Gate 6G — Runtime hardening and Phase 6 exit

- Status: **GREEN (automated).** Architecture closed in 6G.7C. Official Mixed soak recorded in Gate 6G.2. Residual 6B–6F two-client presentation manuals remain evidence debt, not 6G reopeners.
- Command/test: `./scripts/check.ps1` (includes `purgatory-content-validator`)
- Date: 2026-08-31
- Notes: Protocol stays v10. Runtime metrics contract stays schema **3**. `PURGATORY_LOAD_VALIDATION` is load-mode-only. Isolated persist / failure injection never uses `%LOCALAPPDATA%\Purgatory`. MixedRuntime is the canonical workload: persistent real QUIC baseline + independent churn + in-zone portal transition + AOI/replication over the soak (not timer `PortalActivate`, not “duration after all bots disconnected”). Soak duration is configurable. Gate re-run after the harness tick-path spawn / replica-lag portal walk fix (see [`docs/PHASE_6G_REPORT.md`](https://github.com/Arieltetenboim/Purgatory/blob/d7ec48796fd62ec8623443918402b37eae458fe7/docs/PHASE_6G_REPORT.md)). Reports: [`docs/PHASE_6G_REPORT.md`](https://github.com/Arieltetenboim/Purgatory/blob/d7ec48796fd62ec8623443918402b37eae458fe7/docs/PHASE_6G_REPORT.md), [`docs/PHASE_6_EXIT_REVIEW.md`](PHASE_6_EXIT_REVIEW.md), [`docs/PHASE_6G_QUEUE_INVENTORY.md`](PHASE_6G_QUEUE_INVENTORY.md). Closing chain: [`docs/PHASE_6G7C_REPORT.md`](https://github.com/Arieltetenboim/Purgatory/blob/d7ec48796fd62ec8623443918402b37eae458fe7/docs/PHASE_6G7C_REPORT.md). Local-player standing jitter / falling remainder-Y clip were corrected on the presentation path (see 6G report). The previously observed ~128-client load stall is **not** an established server bottleneck (6G.2 did not reproduce a server-domain hang; 6G.7B/C showed cheap replication at 128). Phase 7 is planned separately ([`docs/PHASE_7_PLAN.md`](PHASE_7_PLAN.md)).

## Gate 6G.2 — Capacity characterization (Pass 1)

- Status: **Pass 1 characterization recorded 2026-09-01 — stop for owner review (no 6G.3 redesign)**
- Command/test: `./scripts/check.ps1` (PASS); Release ladder via `scripts/capacity_ladder.ps1`; official soak `--preset soak --duration 30m`
- Date: 2026-09-01
- Notes: Root `PHASE` = `6G.2`. Adopted live `PURGSTAT` contract is **schema 3** (schema 4 execution totals were inventoried/deferred; **domain timings stay in run artifacts**, ADR-0053). Freeze + ladder + soak: [`docs/MMO_RUNTIME_BASELINE.md`](MMO_RUNTIME_BASELINE.md). Report: [`docs/PHASE_6G2_REPORT.md`](https://github.com/Arieltetenboim/Purgatory/blob/d7ec48796fd62ec8623443918402b37eae458fe7/docs/PHASE_6G2_REPORT.md). Artifacts: `logs/load/capacity_6g2/`. **AOI dominant in this Pass 1 snapshot** (idle@256 tick p99 ≈ 16 ms, AOI ≈ 13 ms ≈ 79%) — not the post-6G.7C bottleneck claim. High-N ramp disconnects observed. 128-load hang **not reproduced**. Official soak **COMPLETE** 1800s (`logs/load/20260901_050045_8bots_soak_seed4242_r10925bfd`; capacity `.../20260901_080043_soak_official`); 1 overrun; summary tick p99 14.4 ms / max 101.9 ms; handoff_dropped=0. Windows Stop-then-replace evidence recorded. **No architectural optimization in this gate.**

## Gate 6G.3 — Targeted AOI fan-out optimization

- Status: **recorded 2026-09-01** (idle high-N win; motion AOI remaining limit)
- Command/test: `./scripts/check.ps1` (PASS); Release idle/hotspot ladder via `scripts/capacity_ladder.ps1`
- Date: 2026-09-01
- Notes: Root `PHASE` = `6G.3`. Skip classify while `World::interest_generation` unchanged; one unsorted `spatial_candidates` when classifying. Idle@256: tick p99 16.0→7.95 ms, AOI p99 12.7→5.80 ms. Hotspot/motion: no reliable AOI win (generation churn). Report: [`docs/PHASE_6G3_REPORT.md`](https://github.com/Arieltetenboim/Purgatory/blob/d7ec48796fd62ec8623443918402b37eae458fe7/docs/PHASE_6G3_REPORT.md). No pending-cap raise, no replication redesign, no Phase 7.

## Gate 6G.4 — Motion / capacity gate (measure only)

- Status: **recorded 2026-09-01 — classification A: GREEN WITH KNOWN LIMIT**
- Command/test: Release `scripts/capacity_ladder.ps1` distributed + hotspot @ 64/128/256 (seed 4242, ramp 50)
- Date: 2026-09-01
- Notes: Root `PHASE` = `6G.4`. No AOI redesign. 128 motion COMPLETE with tick p99 ≈ 13–18 ms domain (hotspot summary peak p99 ≈ 27 ms). 256 = characterized limit (distributed ramp disconnects; hotspot AOI/tick saturation p99 ≈ 50 ms). Report: [`docs/PHASE_6G4_REPORT.md`](https://github.com/Arieltetenboim/Purgatory/blob/d7ec48796fd62ec8623443918402b37eae458fe7/docs/PHASE_6G4_REPORT.md). Artifacts: `logs/load/capacity_6g4/20260901_140001/`. Do not begin Phase 7 from this gate alone.

## Gate 6G.5 — Incremental AOI invalidation

- Status: **recorded 2026-09-01 — implemented + measured — stop for owner review (do not close all of 6G)**
- Command/test: `./scripts/check.ps1` components PASS; Release motion ladder distributed + hotspot @ 64/128/256; locality unit tests
- Date: 2026-09-01
- Notes: Root `PHASE` = `6G.5`. Per-observer dirty + spatial influence (`AOI_INFLUENCE_HALF_EXTENTS`); global `interest_generation` removed. Locality tests prove unrelated observers are not reclassified. vs 6G.4: hotspot@256 AOI/tick improved materially; distributed FOOTNOTE still dense under leave influence. Report: [`docs/PHASE_6G5_REPORT.md`](https://github.com/Arieltetenboim/Purgatory/blob/d7ec48796fd62ec8623443918402b37eae458fe7/docs/PHASE_6G5_REPORT.md). Design: [`docs/PHASE_6G5_DESIGN.md`](PHASE_6G5_DESIGN.md). Artifacts: `logs/load/capacity_6g5/20260901_161031/`. No pending-cap raise, no replication redesign, no Phase 7.

## Gate 6G.6 — AOI locality + relevance replication characterization

- Status: **recorded 2026-09-01 — characterization only — recommendation D — stop for owner review (do not close all of 6G)**
- Command/test: `phase6g6` locality tests; capacity ladder with `aoi_locality.json`; replication/code audit
- Date: 2026-09-01
- Notes: Root `PHASE` = `6G.6`. Tiny same-cell move: influence dirties observers while exact leave-XOR set is empty. Replication: DomainRevs change-driven payloads exist, but no entity→interested fan-out or relationship domain policy. Report: [`docs/PHASE_6G6_REPORT.md`](https://github.com/Arieltetenboim/Purgatory/blob/d7ec48796fd62ec8623443918402b37eae458fe7/docs/PHASE_6G6_REPORT.md). Artifacts: `logs/load/capacity_6g6/`. No Phase 7, no cap raise, no large redesign.

## Gate 6G.7A — Exact incremental AOI invalidation

- Status: **recorded 2026-09-01 — implemented + validated — accepted; closed for 6G.7A scope (do not close all of 6G)**
- Command/test: `phase6g7a` proofs; Release motion ladder @64/128/256; replication tests
- Date: 2026-09-01
- Notes: Root `PHASE` was `6G.7A`. Enter/leave XOR after influence prefilter; tiny-move ⇒ mover-only dirty. Ladder dirtied/move ≈1.5–1.8 vs ~35–45 influence-set (6G.6). Report: [`docs/PHASE_6G7A_REPORT.md`](https://github.com/Arieltetenboim/Purgatory/blob/d7ec48796fd62ec8623443918402b37eae458fe7/docs/PHASE_6G7A_REPORT.md). Design: [`docs/PHASE_6G7A_DESIGN.md`](PHASE_6G7A_DESIGN.md). Artifacts: `logs/load/capacity_6g7a/`. Next: 6G.7B replication relevance (authorized). No Phase 7, no cap raise.

## Gate 6G.7B — Dirty-driven replication fan-out foundation

- Status: **recorded 2026-09-01 — accepted/closed for fan-out scope (do not close all of 6G)**
- Command/test: replication fan-out unit tests; Release capacity ladder idle/distributed/hotspot @64/128/256; `replication_fanout.json`
- Date: 2026-09-01
- Notes: Root `PHASE` was `6G.7B`. Idle Known scan=0; motion scanned/update ≈1.3. Report: [`docs/PHASE_6G7B_REPORT.md`](https://github.com/Arieltetenboim/Purgatory/blob/d7ec48796fd62ec8623443918402b37eae458fe7/docs/PHASE_6G7B_REPORT.md).

## Gate 6G.7C — Relationship / density / budget policy foundation

- Status: **recorded 2026-09-01 — accepted; closes 6G architecture (GREEN)**
- Command/test: replication + policy unit tests; Release hotspot baseline vs selective @64/128/256; `replication_fanout.json` schema 2
- Date: 2026-09-01
- Notes: Root `PHASE` = `6G`. Same protocol; selective ≈3× fewer Updates / ≈½ bytes on hotspot (primarily stranger transform cadence coalesce). Owner checklist (correctness / savings attribution / pressure) in report. **6G = GREEN — architecture closed, production policy tuning deferred.** Report: [`docs/PHASE_6G7C_REPORT.md`](https://github.com/Arieltetenboim/Purgatory/blob/d7ec48796fd62ec8623443918402b37eae458fe7/docs/PHASE_6G7C_REPORT.md). Design: [`docs/PHASE_6G7C_DESIGN.md`](PHASE_6G7C_DESIGN.md). Artifacts: `logs/load/capacity_6g7c/`. Phase 7 not started. No cap raise.

## Gate 7.1 — Capacity instrumentation and work ownership

- Status: **closed 2026-09-01 — complete.** 7.1F harness issuance deferred to **7.3**.
- Command/test: `./scripts/check.ps1` **PASS** 2026-09-01 (`PURGATORY quality gate OK`); Release `scripts/capacity_71_validate.ps1` + longer 384 admission-wall diagnostic via `scripts/capacity_ladder.ps1`; 7.1F `scripts/capacity_71f_ramp.ps1`
- Date: 2026-09-01
- Notes: Root `PHASE` advanced to `7.2` after close. File-schema tick owners + remainder + `unknown_unattributed` default; live UDP `PURGSTAT` not bumped. `dominant_owner` is mean share over 120 samples. CPU raw vs normalized-per-logical. `write_drain` is write/backpressure latency, not QUIC CPU. 384-count run is an **admission-wall diagnostic** (admission stays 256) and **did not fill the wall**; class stayed `unknown_unattributed` (honest). **7.1F:** `connection_ramp.json` on hotspot@384/60s: 384 requested, harness issued **114** attempts (`controller_ticks=114`); attainment 29.7%; statement *“384 were requested, but the harness only created 114 connection attempts within the run window.”* Harness COMPLETE/exit 0 is not attainment. 128/256 30 s cells reached ~62 sessions, not N. Report: [`docs/PHASE_71_REPORT.md`](https://github.com/Arieltetenboim/Purgatory/blob/d7ec48796fd62ec8623443918402b37eae458fe7/docs/PHASE_71_REPORT.md). Artifacts: `logs/load/capacity_71/`. No cap raise. Do not fix harness issuance in 7.2.

## Gate 7.2 — Representative gameplay workload

- Status: **closed 2026-09-01 — complete.** Do not begin 7.3 until instructed.
- Command/test: `cargo fmt --check` + `cargo check` + `cargo clippy --workspace --all-targets --all-features -- -D warnings` + `cargo test --workspace` **PASS**; Release `scripts/capacity_72_validate.ps1` (light@4 / mixed@8 / dense@8)
- Date: 2026-09-01
- Notes: Root `PHASE` remains `7.2`. Protocol **v11** (`ReplicatedKind::Npc`). NPC runtime + Strike/Health/Pulse/lifecycle; `npc_activity` tick leaf; `gameplay_workload.json` file artifact; live UDP `PURGSTAT` schema 3 unchanged. Representative presets canonical for 7.3. Measure only — no ladder optimization, no 7.1F harness fix. Short smokes: mixed/dense dominant_owner `npc_activity`; deaths/respawns 0 (unit-tested). Report: [`docs/PHASE_72_REPORT.md`](https://github.com/Arieltetenboim/Purgatory/blob/d7ec48796fd62ec8623443918402b37eae458fe7/docs/PHASE_72_REPORT.md). Artifacts: `logs/load/capacity_72/`.

## Gate 7.3 — Capacity ladder & bottleneck isolation

- Status: **closed 2026-09-01 — complete.**
- Command/test: Release `scripts/capacity_73a_issuance_proof.ps1` (7.3A); `scripts/capacity_73_ladder.ps1` (lifecycle + player/NPC/activity/dense + soak). Merged summary `logs/load/capacity_73/summary_20260901_213932/phase73_summary_merged.json`.
- Notes: Root `PHASE` = `7.3`. Funnel schema 2; issuance 100% through mixed@128 / dense@64. Envelope ends **before server saturation** (tick util ≤~5.4%, overruns 0). Harness `snapshot_starvation` / portal FAILED recorded separately — not server capacity. Lifecycle proof deaths/respawns > 0. Report: [`docs/PHASE_73_REPORT.md`](https://github.com/Arieltetenboim/Purgatory/blob/d7ec48796fd62ec8623443918402b37eae458fe7/docs/PHASE_73_REPORT.md).

## Gate 7.4 — Network throughput & backpressure

- Status: **closed 2026-09-01 — complete.**
- Command/test: Release `scripts/capacity_74_ladder.ps1` (baseline/budget/cadence/slow/dense/candidate/soak). Summary under `logs/load/capacity_74/summary_*/phase74_summary.json`.
- Notes: Root `PHASE` advanced through 7.4. `network_pressure.json` schema 2 outbound path. Soft budget binds near 1024 on mixed@64; writer queue never filled (depth max 1). Localhost slow-drain did not produce transport saturation. Candidate policy documented (provisional). Report: [`docs/PHASE_74_REPORT.md`](https://github.com/Arieltetenboim/Purgatory/blob/d7ec48796fd62ec8623443918402b37eae458fe7/docs/PHASE_74_REPORT.md).

## Gate 7.5 — CPU / owner scaling & measured optimization

- Status: **closed 2026-09-01 — complete.**
- Command/test: Release `scripts/capacity_75_ladder.ps1` (audit/player/npc/activity/dense/overlap/canonical). `./scripts/check.ps1` **PASS**. Summaries under `logs/load/capacity_75/summary_*/phase75_summary.json`.
- Notes: Root `PHASE` advanced through 7.5. Instant accounting close (enqueue commit + outer glue + begin_tick). Unattributed ~23–25% residual (timer noise). Dominant growth owner `replication_policy`. Peak util ≲11% through mixed@128 / dense@64. **No CPU owner optimization accepted** (headroom). Parallelism verdict: **No**. Report: [`docs/PHASE_75_REPORT.md`](https://github.com/Arieltetenboim/Purgatory/blob/d7ec48796fd62ec8623443918402b37eae458fe7/docs/PHASE_75_REPORT.md).

## Gate 7.6 — Single-server capacity model

- Status: **closed 2026-09-02 — complete.**
- Command/test: `scripts/capacity_76_model.ps1` (fit/validate/project); Release `scripts/capacity_76_falsify.ps1` (4 challenge cells). Artifacts under `logs/load/capacity_76/`.
- Notes: Root `PHASE` advanced through 7.6. Policy ~ scanned_per_tick; npc ~ updates_per_tick; whole-tick holdout MAPE ~22%. Sensitivity: players > overlap > NPC. No production player cap. No redesign. Report: [`docs/PHASE_76_REPORT.md`](https://github.com/Arieltetenboim/Purgatory/blob/d7ec48796fd62ec8623443918402b37eae458fe7/docs/PHASE_76_REPORT.md).

## Gate 7.7 — Scaling architecture decision & readiness

- Status: **closed 2026-09-02 — complete.**
- Command/test: Docs/ADR only — `./scripts/check.ps1`. No capacity ladder required (decision phase; no scaling implementation).
- Notes: Root `PHASE` advanced through 7.7. **Remain single-process** (ADR-0056). Triggers, evolutionary path, ownership, replication-parallelism feasibility, channels/instances readiness, decision matrix, readiness backlog in report. No multithreading/sharding/handoff. Report: [`docs/PHASE_77_REPORT.md`](https://github.com/Arieltetenboim/Purgatory/blob/d7ec48796fd62ec8623443918402b37eae458fe7/docs/PHASE_77_REPORT.md).

## Gate 7.8 — Production performance gate

- Status: **closed 2026-09-02 — complete (YELLOW). Phase 7 complete.**
- Command/test: `./scripts/phase_78_gate.ps1` (unit budget tests + functional/standard/high/dense + 8m soak). Baseline: `logs/load/capacity_78/baseline/baseline.json`. Evidence: `logs/load/capacity_78/gate_20260902_082337/`. `./scripts/check.ps1` **PASS**.
- Notes: Root `PHASE` was `7.8` at gate close. Absolute operational thresholds PASS; WARN = harness snapshot_starvation on N≥32. Soak hotspot@32+NPC completed (~480s). Thresholds: [`scripts/phase_78_thresholds.json`](../scripts/phase_78_thresholds.json). Report: [`docs/PHASE_78_REPORT.md`](PHASE_78_REPORT.md). ADR-0056 unchanged. Do not begin Phase 8 until instructed.

## Gate 7.closeout — Stats UI + weak-client authority audit

- Status: **closed 2026-09-02 — complete.**
- Command/test: `./scripts/check.ps1`; `cargo test -p purgatory-server --lib network::gameplay`; `cargo test -p purgatory-simulation --lib phase6b`; `cargo test -p purgatory-dev-runtime --lib phase78`; Hub Testing → Phase 7 Stats.
- Notes: Root `PHASE` = `7.closeout`. Hub reads `phase78_gate_summary.json` (no metric recompute); HARNESS WARN ≠ SERVER WARN. Authority audit: [`docs/PHASE_7_WEAK_CLIENT_AUTHORITY_AUDIT.md`](PHASE_7_WEAK_CLIENT_AUTHORITY_AUDIT.md). No unresolved mutating OPEN_RISK on exposed paths.

## Gate 8A — Equipment data model

- Status: **closed 2026-09-02 — complete (GREEN).**
- Command/test: `./scripts/check.ps1` **PASS**. `cargo test -p purgatory-simulation --lib equipment` (9); `cargo test -p purgatory-simulation --lib phase8a_tests` (12).
- Notes: Root `PHASE` = `8A`. Optional `EquipmentState` on World entities. Six fixed slots of `Option<ContentId>`. Slot dirty `u8`. Full/delta encode is a measurement codec, not a wire message. Report: [`docs/PHASE_8A_REPORT.md`](https://github.com/Arieltetenboim/Purgatory/blob/d7ec48796fd62ec8623443918402b37eae458fe7/docs/PHASE_8A_REPORT.md).

## Gate 8B — Equipment content schema + validation

- Status: **closed 2026-09-02 — complete (GREEN).**
- Command/test: `./scripts/check.ps1` **PASS**. `cargo test -p purgatory-content --lib` (50). Validator: `equipment=8 defs=15`.
- Notes: Root `PHASE` = `8B`. Gameplay + presentation JSON under `content/shared/equipment/` and `content/shared/equipment_presentation/`. Schema/semantic validation in `purgatory-content`. Protocol **v11** unchanged. Report: [`docs/PHASE_8B_REPORT.md`](https://github.com/Arieltetenboim/Purgatory/blob/d7ec48796fd62ec8623443918402b37eae458fe7/docs/PHASE_8B_REPORT.md).

## Gate 8C — Authoritative equip / unequip flow

- Status: **closed 2026-09-02 — complete (GREEN).**
- Command/test: `./scripts/check.ps1` **PASS**. Focused: `two_clients_converge_on_authoritative_equipment`; `reconnect_reconstructs_remote_equipment_from_baseline` (12 server 8C tests). Validator: `equipment=8 defs=15`.
- Date: 2026-09-02
- Notes: Root `PHASE` = `8C`. Protocol **v12**. Gameplay-only authorize. Slot-delta replication + observer `CommittedRevs.equipment`. Report: [`docs/PHASE_8C_REPORT.md`](https://github.com/Arieltetenboim/Purgatory/blob/d7ec48796fd62ec8623443918402b37eae458fe7/docs/PHASE_8C_REPORT.md).

## Gate 8D — Character presentation bridge

- Status: **closed 2026-09-02 — complete (GREEN).**
- Command/test: `./scripts/check.ps1` **PASS**. Focused: `character_presentation` (15) + skeleton `humanoid_v0_labels` / `skeleton_manifest`. Validator: `equipment=8 defs=15`.
- Date: 2026-09-02
- Notes: Root `PHASE` = `8D`. Protocol **v12** unchanged. Client `CharacterPresentationState` + shared SkeletonInput path. Report: [`docs/PHASE_8D_REPORT.md`](https://github.com/Arieltetenboim/Purgatory/blob/d7ec48796fd62ec8623443918402b37eae458fe7/docs/PHASE_8D_REPORT.md).

## Gate 8E — Equipment attachment composition + debug placeholders

- Status: **closed 2026-09-02 — complete (GREEN).**
- Command/test: `./scripts/check.ps1` **PASS**. Focused: `character_presentation` 8E tests (resolve/compose/hide/cache) + skeleton `presentation_anchors` / placeholder hide. Validator: `equipment=8 defs=15`.
- Date: 2026-09-02
- Notes: Root `PHASE` = `8E`. Protocol **v12** unchanged. Bound attachments + CharacterPresentationSet debug draw. Report: [`docs/PHASE_8E_REPORT.md`](https://github.com/Arieltetenboim/Purgatory/blob/d7ec48796fd62ec8623443918402b37eae458fe7/docs/PHASE_8E_REPORT.md).

## Gate 8F-A — Character presentation draw-order contract

- Status: **closed 2026-09-03 — complete (GREEN).**
- Command/test: `./scripts/check.ps1`. Focused: `character_presentation` 8F-A draw-order tests.
- Date: 2026-09-03
- Notes: Root `PHASE` = `8F.A`. Protocol **v13** unchanged. Semantic layers; attachments follow bone layer. Report: [`docs/PHASE_8F_A_REPORT.md`](https://github.com/Arieltetenboim/Purgatory/blob/d7ec48796fd62ec8623443918402b37eae458fe7/docs/PHASE_8F_A_REPORT.md).

## Gate 8F-B — Front/Back visibility

- Status: **closed 2026-09-03 — complete (GREEN).**
- Command/test: workspace fmt/check/clippy/test **PASS** excluding in-progress `purgatory-animation-lab` (official `./scripts/check.ps1` blocked on that crate's missing `tests.rs` at gate time). Focused: `character_presentation` 8F-B visibility tests.
- Date: 2026-09-03
- Notes: Root `PHASE` = `8F.B`. Protocol **v13** unchanged. Same `PresentationLayer` table; attachments inherit bone-layer visibility. Report: [`docs/PHASE_8F_B_REPORT.md`](https://github.com/Arieltetenboim/Purgatory/blob/d7ec48796fd62ec8623443918402b37eae458fe7/docs/PHASE_8F_B_REPORT.md).

## Gate 8F-C — Activity → PresentationView

- Status: **closed 2026-09-03 — complete (GREEN).**
- Command/test: `./scripts/check.ps1`. Focused: `character_presentation` 8F-C activity→view tests.
- Date: 2026-09-03
- Notes: Root `PHASE` = `8F.C`. Protocol **v13** unchanged. `ClimbBack` → `PresentationView::Back`. Force Back remains draw-only. Report: [`docs/PHASE_8F_C_REPORT.md`](https://github.com/Arieltetenboim/Purgatory/blob/d7ec48796fd62ec8623443918402b37eae458fe7/docs/PHASE_8F_C_REPORT.md).

## Gate 8F-D — ClimbBack animation clip wiring

- Status: **closed 2026-09-04 — complete (GREEN).**
- Command/test: `./scripts/check.ps1`. Focused: `climb_back_clip` + `character_presentation` 8F-D clip-selection tests.
- Date: 2026-09-04
- Notes: Root `PHASE` = `8F.D`. Protocol **v13** unchanged. `ClimbBack` → `climb_back.anim` (not Idle). Missing file fails compile; invalid parse is bind/no-animation. Report: [`docs/PHASE_8F_D_REPORT.md`](https://github.com/Arieltetenboim/Purgatory/blob/d7ec48796fd62ec8623443918402b37eae458fe7/docs/PHASE_8F_D_REPORT.md).

## Gate 8F-E — Equipment Side/Back visual selection

- Status: **closed 2026-09-04 — complete (GREEN).**
- Command/test: `./scripts/check.ps1`. Focused: `character_presentation` 8F-E visual-key tests + content `ViewVisuals::key_for`.
- Date: 2026-09-04
- Notes: Root `PHASE` = `8F.E`. Protocol **v13** unchanged. `PresentationView` selects Side/Back visual keys. Missing Back is omitted, not Side. Report: [`docs/PHASE_8F_E_REPORT.md`](https://github.com/Arieltetenboim/Purgatory/blob/d7ec48796fd62ec8623443918402b37eae458fe7/docs/PHASE_8F_E_REPORT.md).

## Gate 8F-F — 8F closeout / audit

- Status: **closed 2026-09-04 — complete (GREEN).** **8F CLOSE.** Do not start Phase 9.
- Command/test: `./scripts/check.ps1`. Focused: `character_presentation` 8F-F closeout lock tests.
- Date: 2026-09-04
- Notes: Root `PHASE` = `8F`. Protocol **v14** unchanged by 8F. Canonical path audited; identity `playback_activity()` remap removed. Report: [`docs/PHASE_8F_F_REPORT.md`](https://github.com/Arieltetenboim/Purgatory/blob/d7ec48796fd62ec8623443918402b37eae458fe7/docs/PHASE_8F_F_REPORT.md).

## Gate 8.closeout — Phase 8 closeout

- Status: **closed 2026-09-04 — complete (GREEN).** **Phase 8 CLOSE.** Do not start Phase 9.
- Command/test: `./scripts/check.ps1` **PASS**. Focused: ClimbBack duration from authored clip; `cargo test -p purgatory-client` DEV **587** / shipping **523**; clippy `-D warnings` DEV and `--no-default-features`.
- Date: 2026-09-04
- Notes: Root `PHASE` = `8.closeout`. Protocol **v14** unchanged. ClimbBack duration derived from `climb_back.anim` (removed duplicated `CLIMB_BACK_CLIP_DURATION`). Report: [`docs/PHASE_8_CLOSEOUT_REPORT.md`](https://github.com/Arieltetenboim/Purgatory/blob/d7ec48796fd62ec8623443918402b37eae458fe7/docs/PHASE_8_CLOSEOUT_REPORT.md).

## Gate 9A — Ability foundation contracts

- Status: **closed 2026-09-05 — complete (GREEN).**
- Command/test: focused `cargo test -p purgatory-simulation --lib phase9a`; `cargo test -p purgatory-simulation --lib ability::`; `cargo clippy -p purgatory-simulation --all-targets -- -D warnings`.
- Date: 2026-09-05
- Notes: Root `PHASE` was `9A`. Protocol **v14** unchanged. Action Runtime owns ability lifecycle. `AbilityDefinition` + `AbilityEffect::Damage`. Report: [`docs/PHASE_9A_REPORT.md`](https://github.com/Arieltetenboim/Purgatory/blob/d7ec48796fd62ec8623443918402b37eae458fe7/docs/PHASE_9A_REPORT.md).

## Gate 9B — Basic Attack executable path

- Status: **closed 2026-09-05 — complete (GREEN).**
- Command/test: focused `cargo test -p purgatory-simulation --lib phase9a`; `cargo test -p purgatory-simulation --lib phase9b`; `cargo test -p purgatory-simulation --lib ability::`; `cargo test -p purgatory-content --lib pack_loads_basic_strike`; `cargo clippy -p purgatory-simulation -p purgatory-content --all-targets -- -D warnings`.
- Date: 2026-09-05
- Notes: Root `PHASE` was `9B`. Protocol **v14** unchanged. `skill.basic.strike` JSON + Independent activation + forward query at Active. No client/network. Report: [`docs/PHASE_9B_REPORT.md`](https://github.com/Arieltetenboim/Purgatory/blob/d7ec48796fd62ec8623443918402b37eae458fe7/docs/PHASE_9B_REPORT.md).

## Gate 9C — Ability command path

- Status: **closed 2026-09-05 — complete (GREEN).** Do not start 9D until instructed.
- Command/test: focused protocol/simulation/server/client tests plus `cargo clippy -p purgatory-protocol -p purgatory-simulation -p purgatory-server -p purgatory-client --all-targets -- -D warnings`. See [`docs/PHASE_9C_REPORT.md`](https://github.com/Arieltetenboim/Purgatory/blob/d7ec48796fd62ec8623443918402b37eae458fe7/docs/PHASE_9C_REPORT.md).
- Date: 2026-09-05
- Notes: Root `PHASE` was `9C`. Protocol **v15**. Client intent → grant/activation validation → `request_ability`. Live player Health + Basic Strike grant. 7.2 Strike still skips players. Report: [`docs/PHASE_9C_REPORT.md`](https://github.com/Arieltetenboim/Purgatory/blob/d7ec48796fd62ec8623443918402b37eae458fe7/docs/PHASE_9C_REPORT.md).

## Gate 9D — Ability → Character Presentation

- Status: **closed 2026-09-05 — complete (GREEN).** Do not start 9E until instructed.
- Command/test: focused `cargo test -p purgatory-simulation --lib phase9`; server `ability` tests; client Dead/oneshot tests; `cargo clippy -p purgatory-simulation -p purgatory-server -p purgatory-client --all-targets -- -D warnings`.
- Date: 2026-09-05
- Notes: Root `PHASE` = `9D`. Protocol **v15** unchanged. Attack on ability execute; Hurt on damage; Dead from Health. Report: [`docs/PHASE_9D_REPORT.md`](https://github.com/Arieltetenboim/Purgatory/blob/d7ec48796fd62ec8623443918402b37eae458fe7/docs/PHASE_9D_REPORT.md).

## Gate A7.0 — Animation Lab Core (presentation authoring; not a gameplay phase)

- Status: **closed 2026-09-03 — A7.0 complete (GREEN).** Not “A7 complete”. Do not start A7.1.
- Command/test: `./scripts/check.ps1` **PASS** (`PURGATORY quality gate OK`). Focused: `purgatory-animation` 47; `purgatory-animation-lab` 17; Hub launch test `launch_animation_lab_does_not_require_ready` + `kill_all_does_not_stop_animation_lab`.
- Date: 2026-09-03
- Notes: Root `PHASE` remains unchanged. Protocol **v13** unchanged. Standalone eframe lab (`tools/animation_lab`) launched from Hub Content + Dashboard. Visible bottom Timeline / Dope Sheet (A7.0 gap: the sheet was painted with `ui.interact` and did not allocate height, so egui collapsed the panel to the transport strip). New Clip / Open / Save / Save As through A6 parse+serialize. Command/history Undo/Redo is A7.0. Direct manipulation uses an edit transaction. Manual Jump/Fall still required (including client rebuild). Docs: [`CHARACTER_ANIMATION_ROADMAP.md`](CHARACTER_ANIMATION_ROADMAP.md), ADR-0058.

## Gate A7.1 — Animation Lab QoL + Depth/Foreshortening (presentation authoring; not a gameplay phase)

- Status: **closed 2026-09-04 — A7.1 complete (GREEN).** Not “A7 complete”. Do not start A7.2.
- Command/test: `./scripts/check.ps1` **PASS** (`PURGATORY quality gate OK`). Focused: `purgatory-animation` 57; `purgatory-animation-lab` 39.
- Date: 2026-09-04
- Notes: Root `PHASE` remains unchanged. Protocol **v13** unchanged. Copy/paste, multi-select, editor snapping, Facing Left preview, A→B transition preview, authored `depth_angle` (`depth` token) with shared `sample_and_project`. Existing A6 assets without `depth` remain valid. No hot reload. Docs: [`CHARACTER_ANIMATION_ARCHITECTURE.md`](CHARACTER_ANIMATION_ARCHITECTURE.md), [`CHARACTER_ANIMATION_ROADMAP.md`](CHARACTER_ANIMATION_ROADMAP.md).

## Gate D2 — Compact Debug UI (diagnostics track; not a gameplay phase)

- Status: **closed 2026-09-04 — D2 complete.** Do not start D3 until instructed.
- Command/test: `./scripts/check.ps1` **PASS** (`PURGATORY quality gate OK`). Focused: `cargo test -p purgatory-client` (548 passed, 1 ignored). Chrome policy tests in `debug::chrome`; overlay section/collapse tests in `debug::overlay`.
- Date: 2026-09-04
- Notes: Root `PHASE` unchanged. Overlay default tab is Debug (now-state). Exception-driven chrome; persistent warning chips survive overlay close. Duplicate controls assigned a canonical owner. `DebugSnapshot` removed in D3. Manual overlay visual check of idle chrome + warning chips is still required. Docs: [`DIAGNOSTICS_ARCHITECTURE.md`](DIAGNOSTICS_ARCHITECTURE.md), [`DIAGNOSTICS_ROADMAP.md`](DIAGNOSTICS_ROADMAP.md).

## Gate D2.1 — Debug UI regression repair (diagnostics track; not a gameplay phase)

- Status: **closed 2026-09-04 — D2.1 complete.** Do not start D3 until instructed.
- Command/test: `cargo clippy -p purgatory-client --all-targets --all-features -- -D warnings` **PASS**. `cargo test -p purgatory-client debug::` **123 passed**. `cargo test -p purgatory-client internal_size_table` **2 passed**. Full `./scripts/check.ps1` was not green due to pre-existing workspace fmt (8F-E / Animation Lab) unrelated to D2.1.
- Date: 2026-09-04
- Notes: World-gizmo child checkboxes arm the master gate. Reset Player uses replica presence (reanchor) vs local spawn. Display summary shows render-scale → internal size. Manual overlay proof of gizmos / Reset / 150% internal resolution is still required.

## Gate D2.2 — Channel access + Reset semantics (diagnostics track; not a gameplay phase)

- Status: **closed — D2.2 complete.** Do not start D3 until instructed.
- Command/test: `cargo clippy -p purgatory-client --all-targets --all-features -- -D warnings` **PASS**. `cargo test -p purgatory-client debug::` **124 passed**. Full `./scripts/check.ps1` not required to be green here: pre-existing workspace fmt (8F-E / Animation Lab) is unrelated to D2.2.
- Date: 2026-09-04
- Notes: Compact chrome owns Channel `[0]`/`[1]` (`DevSetChannel`). Connected replica-local action is **Reanchor Prediction**. Offline/no replica local entity is **Reset to Spawn**. D1 demand gating unchanged. Connected spawn reset is protocol v14 `DevResetPlayer` (ADR-0059); see follow-up gate below.

## Gate D2.2 follow-up — server-authoritative Reset to Spawn + center toast

- Status: **closed 2026-09-04.** Do not start D4 until instructed. Root `PHASE` unchanged (8F.E).
- Command/test: `cargo test -p purgatory-protocol` **PASS**. `cargo test -p purgatory-server dev_reset_player` **PASS**. `cargo clippy -p purgatory-client -p purgatory-server -p purgatory-protocol --all-targets --all-features -- -D warnings` **PASS**. `cargo test -p purgatory-client debug::` **PASS**. `cargo test -p purgatory-client protocol_version_is_current` **PASS**. Full `./scripts/check.ps1` not required to be green here: pre-existing workspace fmt (8F-E / Animation Lab) is unrelated.
- Date: 2026-09-04
- Notes: Protocol **v14**. DEV `DevResetPlayer` (tag 24). Connected **Reset to Spawn Point** does not mutate the client World. Confirmation is a center-screen ASCII toast (~3s), not a Debug-window chip. Rebuild **both** client and server. Manual proof: connected Reset stays at spawn (no snap-back); toast has no tofu glyph. ADR-0059. Docs: [`PROTOCOL.md`](PROTOCOL.md), [`DIAGNOSTICS_ARCHITECTURE.md`](DIAGNOSTICS_ARCHITECTURE.md).

## Gate D3 — Remove DebugSnapshot adapter (diagnostics track; not a gameplay phase)

- Status: **closed — D3 complete.** Do not start D4 until instructed. Root `PHASE` unchanged (8F.E).
- Command/test: `cargo clippy -p purgatory-client --all-targets --all-features -- -D warnings` **PASS**. `cargo test -p purgatory-client debug::` **125 passed**. Full `./scripts/check.ps1` not required to be green here: pre-existing workspace fmt (8F-E / Animation Lab) is unrelated.
- Date: 2026-09-04
- Notes: Overlay reads `DiagnosticsFrame` domain fields. Flat `DebugSnapshot` / `from_frame` / `pred_error` adapter alias deleted. Domain types remain in `debug/snapshot.rs`. Consumer-demand gating unchanged. No chrome/command/gizmo/protocol change. Manual overlay smoke still required. Docs: [`DIAGNOSTICS_ARCHITECTURE.md`](DIAGNOSTICS_ARCHITECTURE.md), [`DIAGNOSTICS_ROADMAP.md`](DIAGNOSTICS_ROADMAP.md).

## Gate D4 — Compile-time `dev-diagnostics` strip (diagnostics track; not a gameplay phase)

- Status: **closed — D4 complete.** Do not start D5 until instructed. Root `PHASE` unchanged (8F.E).
- Command/test:
  - DEV (default features): `cargo clippy -p purgatory-client --all-targets --all-features -- -D warnings` **PASS**. `cargo test -p purgatory-client` **566 passed**, 1 ignored. `cargo test -p purgatory-client debug::` **125 passed**.
  - Shipping: `cargo clippy -p purgatory-client --no-default-features --all-targets -- -D warnings` **PASS**. `cargo test -p purgatory-client --no-default-features` **503 passed**, 1 ignored.
  - Full `./scripts/check.ps1` not required to be green here: pre-existing workspace fmt (8F-E / Animation Lab) is unrelated.
- Date: 2026-09-04
- Notes: Feature `dev-diagnostics` default on; egui optional. Shipping: no overlay/`DebugCommand`/Connection Frontend; auto-connect once; impairment Off; time scale 1.0; proof/force off. Server DEV-handler strip deferred. ADR-0060. Manual: rebuild default client and confirm overlay; optional shipping smoke with `--no-default-features`.

## Developer Tools — connection probe (tooling, not a gameplay phase)

- Status: recorded with the Developer Tools foundation (ADR-0050). Not a substitute for Gate 6F.
- Command/test: `cargo test -p purgatory-bot-client`; `purgatory-load --probe` is exercised by those tests (parse + fail-when-nothing-listens). Full Ready path is a manual/integration check via `DEV.BAT`.
- Notes: Protocol stays current (`PROTOCOL_VERSION`). Probe login `dev.probe` uses the normal persist/enter path (documented debt). Docs: [`docs/dev-tools/`](dev-tools/README.md).

## Developer Tools — Hub Slice 1 / 1.1 (tooling, not a gameplay phase)

- Status: recorded. Not a 6G gameplay gate and not Phase 7.
- Command/test: `cargo test -p purgatory-dev-runtime` (22 passed, 1 ignored real-process lifetime test run separately and passed). `cargo test -p purgatory-dev-hub` (2 passed). `./scripts/check.ps1` GREEN on 2026-08-31 (including `leave_then_reenter_sends_baseline_again`; that test had been a pre-existing dirty-tree failure in an earlier Hub Slice 1 gate and was **not** changed in this work).
- Notes: ADR-0052. Headless orchestration + provisional eframe application shell. `DEV_HUB.BAT` builds then launches `purgatory-dev-hub.exe` independently. Dedicated server is detached from Hub lifetime; reopen adopts + `--probe` before Ready. Dashboard / Runtime → Server / Logs are live. PowerShell `DEV.BAT` remains the operational fallback. Inventory: [`docs/dev-tools/PARITY.md`](dev-tools/PARITY.md).

## Developer Tools — Hub Slice 2 Runtime Validation (tooling, not a gameplay phase)

- Status: recorded. Not a 6G gameplay gate and not Phase 7.
- Command/test: `cargo test -p purgatory-dev-runtime` (37 passed; 1 ignored real-process lifetime test unchanged). `cargo test -p purgatory-dev-hub` (2 passed). `./scripts/check.ps1` GREEN on 2026-08-31 (including `leave_then_reenter_sends_baseline_again`; replication was not changed).
- Notes: Official RV rebuilds `purgatory-load`, captures `--print-server-env`, restarts a detached load-mode server, waits for existing `--probe` Ready, then runs a session-owned harness. CLI exit is pass/fail. Workspace lock `logs/dev-tools/hub.lock` refuses a second Hub. Cancel kills the harness, not the server. Manual smoke (`--preset smoke`, 20s) and a second-Hub lock check are still required. Inventory: [`docs/dev-tools/PARITY.md`](dev-tools/PARITY.md).

## Developer Tools — Hub launcher parity (Slice 3 + remaining CURRENT capabilities; tooling, not a gameplay phase)

- Status: recorded. Not a 6G gameplay gate and not Phase 7. Editors / `DEV.BAT` switch not started.
- Command/test: `cargo test -p purgatory-dev-runtime --lib` (53 passed). `cargo test -p purgatory-dev-hub` (2 passed). `./scripts/check.ps1` GREEN on 2026-08-31 (tooling-only; gameplay/replication not changed in this work).
- Notes: Bounded `server.log` / `client.log` file tails; LoadJob (compatible Ready vs ExtraEnv restart); clients queue/stagger/Detached/adopt; quality gate visible console; Rebuild skip-locked; Kill All (including workspace cargo by command line); Settings profile + log level for new processes. RV and load refuse each other. Manual acceptance still required (Server log lines, short load, +1 client adopt-after-close, QUALITY GATE console, Kill All, profile/log-level on next Start). Inventory: [`docs/dev-tools/PARITY.md`](dev-tools/PARITY.md).

## Developer Tools — Dashboard redesign (tooling presentation, not a gameplay phase)

- Status: recorded automated gate. Visual/manual resize acceptance still required.
- Command/test: `cargo test -p purgatory-dev-hub` (6 passed, including breakpoint + presentation helpers). `./scripts/check.ps1` GREEN on 2026-08-31.
- Notes: Replaced generic card auto-fit with semantic wide/medium/narrow Dashboard composition; StatusBadge / MetricRow / module frames; Dashboard view-models (`dashboard_model`); state-aware Server metrics/actions; Quick Actions strip; subdued header + Overview sidebar grouping. Runtime ownership unchanged. Docs: [`docs/dev-tools/README.md`](dev-tools/README.md), [`docs/dev-tools/PARITY.md`](dev-tools/PARITY.md).

## Developer Tools — Dashboard design-system visual pass (tooling presentation)

- Status: recorded automated gate. Manual resize Visual QA still required (wide / medium / narrow / min).
- Command/test: `cargo test -p purgatory-dev-hub` (6 passed). `./scripts/check.ps1` GREEN on 2026-09-01.
- Notes: Mockup-aligned palette/tokens; HubCard + btn_primary/ghost/destructive; sidebar active accent + real CONNECTED/job strip; Phase/profile chips; Project 2-col metrics; Attention healthy check; Recent Activity from real ActivityLog only; no System Status host gauges / Customize / profile block. Docs: [`docs/dev-tools/README.md`](dev-tools/README.md).

## Gate 11.closeout — Phase 11 Item Loop closeout

- Status: **closed 2026-09-07 — complete (GREEN).** **Phase 11 CLOSE.** Do not start Phase 12 from this closeout.
- Command/test: No automated workspace validation rerun; this was a documentation/marker closeout and no runtime code changed. Phase 11A–11E were already GREEN.
- Date: 2026-09-07
- Notes: Manual normal client/server proof passed: visible real world Item drop; `E` pickup; owned Inventory Item; DEV selection by real `ItemInstanceId`; equip and sword presentation; equipment-granted attack ability; unequip returning the same Item to Inventory; and removal of the equipment-derived ability. Production Inventory UI, Phase 12 persistence, advanced stacking, trading, currency, and economy remain deferred. Temporary/dev presentation or diagnostics rough edges do not reopen Phase 11. Report: [`docs/PHASE_11_CLOSEOUT_REPORT.md`](https://github.com/Arieltetenboim/Purgatory/blob/d7ec48796fd62ec8623443918402b37eae458fe7/docs/PHASE_11_CLOSEOUT_REPORT.md).

## Gate 12.entry — Character Continuity design entry

- Status: **opened 2026-09-28; design gate open.** `PHASE=12.entry` starts Phase 12 without claiming 12A–12C implementation or persistence acceptance.
- Prerequisites checked against `master` at `e0d54e4`: #87, #88, #89 and #24 are closed; fail-closed load, bounded/coalesced save handoff and first-party numeric content IDs are present. Issue #10 was then the first design gate and has since closed through PR #114.
- Validation for this entry change: documentation and marker consistency plus `git diff --check`; GitHub Quality Gate [run #36406969412](https://github.com/Arieltetenboim/Purgatory/actions/runs/36406969412) on `master` commit `18b5cdf` passed `./scripts/check.sh`. No runtime code changed or manual runtime proof was claimed by the entry.
- Next acceptance: Issue #10 design accepted in PR #114; later product decisions require a revised 12A design before any durable item gameplay claim. See [`PHASE_12_ENTRY.md`](PHASE_12_ENTRY.md).

## Gate 12 design accepted — Issue #10

- Status: **accepted historical design 2026-09-28, superseded for new work by ADR-0069**, not an implementation gate. [`PHASE_12_DURABILITY_CONTRACT.md`](PHASE_12_DURABILITY_CONTRACT.md) and ADR-0068 originally specified character/map ownership, atomic item mutations, pickup eligibility, timed Drop expiry, save/recovery semantics and future Trade compatibility. Under that former rule unexpired map Drops recovered and downtime paused their timers.
- Validation: documentation-only diff and link/marker consistency; no runtime code or wire contract changed. Issue #10 closes on merge; 12A–12C remain unimplemented until their own gates pass.

## Gate 12 revised continuity design — PostgreSQL and ordinary ground reset

- Status: **accepted revised design 2026-09-29**, not an implementation gate. [`PHASE_12_POSTGRESQL_CONTINUITY_CONTRACT.md`](PHASE_12_POSTGRESQL_CONTINUITY_CONTRACT.md) and ADR-0069 replace file-journal/clock/drop-recovery requirements while retaining atomic ownership, retry and fail-closed invariants. Draft PR #116 remains open and unmerged; it cannot be accepted as the new 12A without rework. Current NPC facts and learned grants join their item reward in one commit.
- Acceptance across the future 12A–12C gates: committed character state survives restart without duplicate or retired IDs; ordinary unclaimed ground items disappear after clean shutdown and crash without refunds; restore cannot accept another user's character; concurrent entry permits one active character per user; retry after a lost reply returns the first result. Proof uses failure injection at transaction/acknowledgement, startup cleanup and concurrent pickup points. This row does not claim those tests have passed.
- Documentation validation: `git diff --check` and link/marker review; no database, gameplay or wire code changed by this revision.

## Gate 12A — PostgreSQL foundation (pending review)

- Status: **accepted 2026-09-29** as the storage foundation. Not a Phase 12 exit. Root `PHASE` is now `12.12B` for the lifecycle review. 12C is not started. Draft PR #116 stays unmerged.
- What this gate contains: versioned migration `0001_foundation`, one PostgreSQL transaction for owners plus a durable command key/result, fail-closed v1 file import, and the existing persistence worker as the only caller. Ordinary ground ownership can be retired without refund or id reuse. Startup cleanup, admission fencing, and live Drop/pickup/dialogue are not wired.
- Automated tests that do not need PostgreSQL: persistence domain, import-reader, and restore-only file tests run in `cargo test -p purgatory-persistence`.
- PostgreSQL integration tests, all `#[ignore]`d until `PURGATORY_TEST_DATABASE_URL` points at a dedicated database other than `Purgatory_dev`: `revision_conflict_rolls_the_loser_back`, `same_slot_conflict_rolls_back_the_whole_command`, `retired_ids_survive_reconnect_and_are_not_reused`, `lost_reply_retry_returns_the_committed_result`, `invalid_import_preserves_source_and_writes_no_rows`, `supported_v1_import_preserves_identity_and_invents_nothing`, `ownership_is_isolated_and_restore_does_not_erase_items`, `representative_command_workload_is_measured_not_a_capacity_claim`, `moving_a_non_equippable_item_into_weapon_is_rejected`, `file_writer_is_fenced_before_import_commits`, `marker_write_failure_does_not_commit_import`, `gameplay_save_at_the_command_revision_keeps_its_restore`, `lost_commit_reply_and_later_rule_change_return_the_stored_result`, `retire_and_reward_can_share_a_slot_and_two_items_can_swap`, `distinct_runtime_role_can_commit_and_cannot_create_tables`, `already_open_file_service_cannot_change_source_files_after_cutover`, `later_equal_revision_restore_does_not_replace_the_recorded_one`, `unusable_connection_at_the_commit_reply_stays_unknown_until_retry`. The file-service fence is also covered without a database by `already_open_file_service_does_not_write_after_the_cutover_marker`, which failed before the replace-time marker check (`save_snapshot` returned `Ok(())`) and passes after it.
- Local PostgreSQL was not used. On 2026-09-29, `psql -w -U postgres -d postgres` returned `fe_sendauth: no password supplied`, and `PURGATORY_TEST_DATABASE_URL` is unset. They must not be pointed at `Purgatory_dev`.
- Command: `cargo test -p purgatory-persistence --lib postgres_tests -- --ignored --nocapture --test-threads=1`. The Quality Gate workflow job `PostgreSQL 12A tests` runs this against disposable `postgres:18` database `purgatory_12a_test`. That password is only for the GitHub Actions service. The canonical quality-gate job is unchanged. A failure in the database job fails the workflow.
- CI result, run [36576903301](https://github.com/Arieltetenboim/Purgatory/actions/runs/36576903301), commit `d79c46d`: **14 passed, 1 failed**. `distinct_runtime_role_can_commit_and_cannot_create_tables` panicked at `postgres_tests.rs:909` with `Storage { reason: "db error" }`. The server log was `permission denied for table durable_commands`. The runtime role had `SELECT, INSERT` on that table. The commit path locks the command row with `SELECT FOR UPDATE`, which requires `UPDATE`. The other fourteen tests passed, including the cutover, equal-revision, and lost-reply cases. The workload line from that run was `total_ms=319`, `mean_us=3549` for 90 commits on the GitHub runner debug profile. That is a measurement, not a capacity claim.
- Commit `31840c4` grants `UPDATE` on `durable_commands` only and keeps the server message on unmapped database errors. Rerun [36577834426](https://github.com/Arieltetenboim/Purgatory/actions/runs/36577834426): **15 passed, 0 failed** in 4.77s. Workload line: `total_ms=372`, `mean_us=4143`, same debug profile, not a capacity claim. The canonical quality-gate job on that run also passed. The server log still shows `permission denied for schema` from the runtime role's refused `CREATE`, and the expected `item_live_inventory_slot` unique violation. Both are assertions that passed.
- Commit `bab05da` adds the open-file fence, `restore_revision`, and the closed-connection retry. Run [36580393122](https://github.com/Arieltetenboim/Purgatory/actions/runs/36580393122): **18 passed, 0 failed** in 5.61s. The three new tests passed: `already_open_file_service_cannot_change_source_files_after_cutover`, `later_equal_revision_restore_does_not_replace_the_recorded_one`, `unusable_connection_at_the_commit_reply_stays_unknown_until_retry`. Workload line: `total_ms=457`, `mean_us=5088`, debug profile, not a capacity claim. Both workflow jobs passed. The server log's `permission denied for schema` is the refused `CREATE`.
- Quality gate actually run on 2026-09-29 after the cutover, restore-revision, and lost-reply fixes: `./scripts/check.ps1` **PASS** (`PURGATORY quality gate OK`). `purgatory-persistence` lib tests: 36 passed, 18 ignored. The ignored tests are the PostgreSQL tests above and run in the separate CI job. `already_open_file_service_does_not_write_after_the_cutover_marker` failed before the replace-time marker check and passed after it. An earlier gate on the same day had 35 passed and 15 ignored.
- Import-versus-operation review, still **pending review, not accepted.** The one-time import reads completed development files after the single legacy file server has exited. `SaveHandoff::Accepted` is a queue handoff, not a durable acknowledgement. `PersistenceHandle::shutdown` discards its timeout result, so a queued snapshot can be unwritten; that snapshot was never durable, and a completed `replace_file_recoverable` remains for import. No 12A contract violation was reproduced, and no persistence behavior was changed. The supported threat model is one development file server, then one PostgreSQL server. An unrelated process is not a 12A defect, and the lack of a cross-process lock is not a remaining 12A blocker. After cutover, PostgreSQL is the durable authority. Snapshot shutdown status and live-session revision advancement are mandatory 12B gates. `unusable_connection_at_the_commit_reply_stays_unknown_until_retry` still disconnects only after `COMMIT` succeeds. Recommendation: accept 12A as this storage foundation when review agrees; this row does not mark it accepted.

## Gate 12B — Save/Load and lifecycle (pending review)

- Status: **accepted 2026-09-30** as the save/load lifecycle. Not a Phase 12 exit. Root `PHASE` stays `12.12B`. 12C is not started. Policy and ordering: [`PHASE_12B_LIFECYCLE.md`](PHASE_12B_LIFECYCLE.md), ADR-0071.
- What this gate contains: migration `0002_lifecycle.sql` (character leases, channel generations, ground channel columns). `0001_foundation.sql` is unchanged. `admit` does not replace an unexpired lease. Same-process reconnect removes the character from `World`, awaits the old-generation save, then `supersede`s. A different process stays held until release or expiry. A different character is not silently replaced. Lease generation is checked in the same transaction as each durable mutation or restore save, using `clock_timestamp()` after the row lock. Startup claims channel 0 and refuses to start when that channel is busy. Shutdown returns drained, timed out, or worker closed. `SaveHandoff::Accepted` is not a durable save.
- Policy tests, no database: `lease_and_channel_durations_are_explicit`, `expiry_sql_uses_clock_timestamp_after_the_lock`.
- Gameplay tests, no database: `pending_durable_blocks_detach_and_same_character_reconnect`, `same_process_reconnect_removes_the_old_entity_before_the_new_enter`, `committed_revision_is_visible_on_the_next_snapshot`, `lost_authority_rejects_gameplay_input`. File-mode occupancy remains `character_occupancy_rejects_second_session_and_reconnect_gets_new_entity`.
- PostgreSQL tests, all `#[ignore]`d, same command and disposable database as Gate 12A: `one_user_has_one_live_character_across_connections`, `stale_generation_cannot_renew_release_commit_or_save`, `superseded_generation_rejects_a_command_that_was_waiting_on_the_lock`, `admit_restores_owned_items_facts_and_grants_without_runtime_ids`, `clock_timestamp_moves_while_now_stays_at_transaction_start`, `renewal_extends_a_live_lease_and_a_stale_one_cannot`, `ground_retirement_is_scoped_idempotent_and_does_not_reuse_ids`, `clean_channel_release_keeps_generation_monotonic_and_retires_stamped_ground`, `unscoped_ground_is_retired_before_admission_while_another_channel_is_live`, `process_exit_leaves_a_committed_lease_until_expiry`, `randomized_lease_steps_keep_one_authority`. Server tests without a database: `stalled_lease_renewal_stops_gameplay_before_another_world_takes_input`, `channel_stop_during_admit_does_not_enter_world`, `character_deadline_during_enter_does_not_enter_world`, and the `network::lease_clock` deadline tests.
- Late-admission races, paused clock, before the recheck: `channel_stop_during_admit_does_not_enter_world` panicked with `channel stop during admit still entered World: ok=true entity=Some(EntityId { index: 10, generation: 1 })` after the real channel supervisor had already printed that renewal stopped. `character_deadline_during_enter_does_not_enter_world` panicked with `expired character deadline still entered World: ok=true entity=Some(EntityId { index: 10, generation: 1 })`. After the recheck both tests passed: storage failure, no entity, and stale input. They do not call `lose_authority` directly.
- Deferred flush after the deadline, before the per-write check: `shutdown_timeout_during_deferred_flush_does_not_start_later_writes` returned `TimedOut` while the first deferred write was paused, then printed `PURGATORY channel release failed id=7 generation=1` and panicked with `deferred files after timeout: 200=true 201=true` (`left: 2`, `right: 1`). `shutdown_timeout_during_command_skips_post_command_deferred_flush` returned `TimedOut` while an ordinary save was paused, then panicked with `post-command deferred flush wrote after timeout: 301=true 302=true`. After the check, the first test leaves exactly one of those deferred files, starts no channel release, and stays `TimedOut`. The second test leaves the ordinary save, writes neither deferred snapshot, and starts no channel release.
- Shutdown drain after the deadline, before the check: `shutdown_timeout_during_drain_does_not_start_later_writes` returned `TimedOut` while the first save inside `Shutdown` was paused, then after resume printed `PURGATORY channel release failed id=7 generation=1` and panicked with `a later queued save started after Shutdown timed out`. The earlier stall test still stops the worker before `Shutdown` is entered. After the check, the same test stays `TimedOut`, the paused save can finish, and the later queued save, deferred snapshot, and channel release do not start.
- Shutdown and equipped restore, before the fix: `shutdown_times_out_within_the_total_deadline_while_the_worker_is_stalled` panicked with `shutdown did not finish within 3s while the worker stayed stalled` when the 200ms deadline was already past and the queue was full. `durable_restore_rejects_a_non_equippable_item_in_weapon` and `durable_restore_rejects_an_equippable_item_in_the_wrong_slot` entered `World` (`ok=true entity=Some(EntityId { index: 10, generation: 1 })`). `durable_restore_keeps_valid_equipment` already passed. After the fix, the shutdown child returns `TimedOut` inside the deadline, drops its runtime while the worker is still blocked, and then observes no queued save and a stopped writer. The two bad restores return `GameplayEnterFailure`, leave no entity, and ask the worker to release the unused lease. That release is the file-mode migration error, not a PostgreSQL lease row.
- Actions already in progress, before the stop: with the deadline still in the future, `authority_stops_held_movement_after_character_renewal_rejected` and `authority_stops_held_movement_after_channel_renewal_rejected` moved (`left: 6.5032783`, `right: 6.4766116`) after `authority_lost` was set. Dash continued on the next tick in the character and channel cases, both after a rejected renewal and after the deadline with the stop still queued (`left: 7.076612`, `right: 6.776612`). Basic Strike damage due on that expired tick landed (`left: 5.0`, `right: 10.0`) for both character and channel deadlines. `authority_stops_committed_strike_after_character_deadline` and `authority_stops_file_mode_dash_still_moves` already passed. After the check, the eight failing tests pass: no further movement, no windup damage, committed damage unchanged, and file-mode Dash still moves.
- Deadline enforcement on the simulation thread, before the check: `expired_character_deadline_rejects_input_before_the_stop_message` and `expired_channel_deadline_rejects_input_before_the_stop_message` accepted input (`left: Accept`, `right: Stale`) while the stop message was still queued. `expired_character_deadline_does_not_spawn_before_entry` and `expired_channel_deadline_does_not_spawn_before_entry` spawned `EntityId { index: 10, generation: 1 }`. After the check, those four tests pass with no entity and no movement, and `file_mode_without_a_deadline_still_simulates_input` still moves. World entry now refuses an expired deadline before creating a binding. Removing a binding after `enter_restored` has already returned success remains the cleanup path for authority that ends after that success.
- `process_exit_leaves_a_committed_lease_until_expiry` aborts a child after a committed admit and shows the lease row still held. It does not prove hardware power loss. Expiry and lock-wait tests move the database clock or wait on a lock; they do not sleep for 60 seconds.
- The tests must not be pointed at `Purgatory_dev`. The canonical PostgreSQL job uses the disposable `purgatory_12a_test` database.
- Quality gate actually run on 2026-09-29 after the channel-generation, local-deadline, and unscoped-ground fixes: `./scripts/check.ps1` **PASS** (`PURGATORY quality gate OK`). `purgatory-persistence` lib tests: 38 passed, 29 ignored. `purgatory-server` bin tests: 310 passed, 9 ignored. The ignored persistence tests are the PostgreSQL tests and run in the separate CI job.
- Quality gate actually run on 2026-09-29 after the late-admission recheck: `./scripts/check.ps1` **PASS** (`PURGATORY quality gate OK`). `purgatory-persistence` lib tests: 38 passed, 29 ignored. `purgatory-server` bin tests: 312 passed, 9 ignored. The two new server tests are the late-admission races above.
- Quality gate actually run on 2026-09-29 after simulation-thread deadline enforcement: `./scripts/check.ps1` **PASS** (`PURGATORY quality gate OK`). `purgatory-persistence` lib tests: 38 passed, 29 ignored. `purgatory-server` bin tests: 317 passed, 9 ignored. The five new server tests are the deadline input, entry, and file-mode cases above.
- Quality gate actually run on 2026-09-29 after in-progress action stops: `./scripts/check.ps1` **PASS** (`PURGATORY quality gate OK`). `purgatory-persistence` lib tests: 38 passed, 29 ignored. `purgatory-server` bin tests: 327 passed, 9 ignored. The ten new server tests are the held-movement, Dash, windup, committed-damage, and file-mode Dash cases above.
- Quality gate actually run on 2026-09-29 after the shutdown deadline and equipped-restore checks: `./scripts/check.ps1` **PASS** (`PURGATORY quality gate OK`). `purgatory-persistence` lib tests: 38 passed, 29 ignored. `purgatory-server` bin tests: 331 passed, 9 ignored. The four new server tests are the stalled-shutdown child and the three equipped-restore cases above.
- Quality gate actually run on 2026-09-30 after the inside-`Shutdown` timeout check: `./scripts/check.ps1` **PASS** (`PURGATORY quality gate OK`). `purgatory-persistence` lib tests: 38 passed, 29 ignored. `purgatory-server` bin tests: 332 passed, 9 ignored. The new server test is `shutdown_timeout_during_drain_does_not_start_later_writes`.
- Quality gate actually run on 2026-09-30 after the deferred-flush timeout check: `./scripts/check.ps1` **PASS** (`PURGATORY quality gate OK`). `purgatory-persistence` lib tests: 38 passed, 29 ignored. `purgatory-server` bin tests: 334 passed, 9 ignored. The two new server tests are `shutdown_timeout_during_deferred_flush_does_not_start_later_writes` and `shutdown_timeout_during_command_skips_post_command_deferred_flush`.
- Disposable local `postgres:18` container, database `purgatory_12a_test`, not `Purgatory_dev`, after those checks: the same 29 ignored persistence tests **29 passed, 0 failed** in 17.34s. No SQL changed. `12B_LIFECYCLE admit_us=17330`. Workload line: `total_ms=1562`, `mean_us=17364`, this machine's debug profile, not a capacity claim and not the GitHub runner sample.
- Disposable local `postgres:18` container, database `purgatory_12a_test`, not `Purgatory_dev`, after the inside-`Shutdown` timeout check: the same 29 ignored persistence tests **29 passed, 0 failed** in 17.60s. No SQL changed. `12B_LIFECYCLE admit_us=16623`. Workload line: `total_ms=1534`, `mean_us=17052`, this machine's debug profile, not a capacity claim and not the GitHub runner sample.
- Disposable local `postgres:18` container, database `purgatory_12a_test`, not `Purgatory_dev`, after the deferred-flush timeout check: the same 29 ignored persistence tests **29 passed, 0 failed** in 17.41s. No SQL changed. `12B_LIFECYCLE admit_us=17012`. Workload line: `total_ms=1556`, `mean_us=17294`, this machine's debug profile, not a capacity claim and not the GitHub runner sample.
- Disposable local `postgres:18` container, database `purgatory_12a_test`, not `Purgatory_dev`, after that action stop: the same 29 ignored persistence tests **29 passed, 0 failed** in 17.75s. No SQL changed. `12B_LIFECYCLE admit_us=17293`. Workload line: `total_ms=1487`, `mean_us=16532`, this machine's debug profile, not a capacity claim and not the GitHub runner sample.
- Disposable local `postgres:18` container, database `purgatory_12a_test`, not `Purgatory_dev`, after that enforcement: the same 29 ignored persistence tests **29 passed, 0 failed** in 16.88s. No SQL changed. `12B_LIFECYCLE admit_us=16998`. Workload line: `total_ms=1517`, `mean_us=16855`, this machine's debug profile, not a capacity claim and not the GitHub runner sample.
- Disposable local `postgres:18` container, database `purgatory_12a_test`, not `Purgatory_dev`: the same 29 ignored persistence tests **29 passed, 0 failed** in 18.36s. No SQL changed. `12B_LIFECYCLE admit_us=15712`. Workload line: `total_ms=1488`, `mean_us=16537`, this machine's debug profile, not a capacity claim and not the GitHub runner sample.
- GitHub Actions run [36679598826](https://github.com/Arieltetenboim/Purgatory/actions/runs/36679598826), commit `bb30c5b`: both jobs passed. The quality gate reported `PURGATORY quality gate OK`. `purgatory-persistence` lib tests: 38 passed, 29 ignored. `purgatory-server` bin tests on that Linux runner: 333 passed, 9 ignored. The local Windows gate for the same commit reported 334 server tests; the extra test is `windows_default_is_localappdata_purgatory`. The disposable PostgreSQL job ran 29 ignored persistence tests: **29 passed, 0 failed** in 10.12s. `12B_LIFECYCLE admit_us=6693`. Workload line: `total_ms=532`, `mean_us=5915`, debug profile, not a capacity claim. No SQL changed in that commit.
- GitHub Actions run [36616722639](https://github.com/Arieltetenboim/Purgatory/actions/runs/36616722639), commit `3cba39d`: both jobs passed. The disposable PostgreSQL job ran 29 ignored persistence tests: **29 passed, 0 failed** in 10.70s. `12B_LIFECYCLE admit_us=7004`. Workload line: `total_ms=555`, `mean_us=6176`, debug profile, not a capacity claim. No SQL changed in that commit.
- GitHub Actions run [36605649710](https://github.com/Arieltetenboim/Purgatory/actions/runs/36605649710), commit `af1c19b`: both jobs passed. The disposable PostgreSQL job ran 27 ignored persistence tests: **27 passed, 0 failed** in 6.71s. `12B_LIFECYCLE admit_us=5544`. Workload line: `total_ms=409`, `mean_us=4552`, debug profile, not a capacity claim.
- GitHub Actions run [36610664941](https://github.com/Arieltetenboim/Purgatory/actions/runs/36610664941), commit `58ed5bc`: both jobs passed. The disposable PostgreSQL job ran 29 ignored persistence tests: **29 passed, 0 failed** in 10.50s. `12B_LIFECYCLE admit_us=7165`. Workload line: `total_ms=549`, `mean_us=6103`, debug profile, not a capacity claim. The two tests added in that commit are `clean_channel_release_keeps_generation_monotonic_and_retires_stamped_ground` and `unscoped_ground_is_retired_before_admission_while_another_channel_is_live`. A disposable local `postgres:18` container, not `Purgatory_dev`, had already shown those two failing before the SQL change (`generation reused after clean release: 1 then 1`, and `unscoped ground was not retired before admission`) and then **29 passed, 0 failed**.

## Gate 12C — Gameplay durable commands (accepted 2026-10-01)

- Status: **in review 2026-09-30**. Not accepted. Not a Phase 12 exit. Root `PHASE` is `12.12C`. Notes: [`PHASE_12C_GAMEPLAY.md`](PHASE_12C_GAMEPLAY.md).
- Leased drop, pickup, equip, unequip, and dialogue choices stage one durable command. `World` and the success reply change only after `Ok`. File mode stays immediate. The command key includes the character id and committed revision, not the connection sequence.
- No shipped dialogue choice contains an item change, a fact, and a learned ability together. `postgres_12c_dialogue_choice_commits_item_fact_and_ability_once` composes those three actions on the authored beat id `npc.welcome.traveler_stayed` already has. The stored marker is that beat id.
- Ordinary live ground disappears 200 seconds after it becomes visible. Monster loot is exclusive to the killer until 40 seconds, then open to other players. A player-dropped item belongs to the map and is open to everyone immediately. Ordinary unclaimed ground disappears on shutdown or crash, and its timer is not restored. `manifest_monster_loot` is the tested spawn and eligibility path. Monster death does not call it, because no loot table is authored. One wake inspects at most eight due or deferred items and retires at most that many through the persistence worker. A developer-spawned world item and `manifest_monster_loot` use an id PostgreSQL reserved before the item is visible. Pickup persists that same id. An empty range spawns nothing. The simulation tick does not reserve ids. A developer-spawned world item uses the same 200 second timer. A committed drop that failed to appear in `World` is manifested with its original item-instance id before `DropAccepted`. `postgres_12c_expiry_retires_a_live_drop` still retires one live ground item explicitly. That retire is not fenced by a character-lease generation. It is fenced by the claimed channel generation.
- Failure injection in the server tests is a stale lease generation and a retired content rule. Both reject before the item moves. They do not kill an in-flight SQL statement. The persistence suite still owns the unknown-commit connection cases. A lost gameplay reply is retried with the same command key and applied once.
- A normal client reconnect, restart, and recovery session is still required before a Phase 12 exit. These tests are not that proof.
- Review fixes, still in review, not accepted: despawn removes character-owned item records so the same ids can be restored; equipment replacement uses the incoming item's inventory slot, including a full-inventory swap; a failed `World` apply stays closed and is replaced from the committed character; an unknown commit retries the same command key. The 200 second ground lifetime and 40 second monster-loot window are implemented on the channel clock. Monster death does not spawn loot.
- Further recovery, still in review, not accepted: the same persistence worker replaces a connection that died after `COMMIT` and returns the stored command once; a retry while the database cannot be reached stays an unknown outcome. While a committed character is inconsistent, new input, held movement, Dash, ability activation, and a scheduled ability effect do not land; effects that already landed stay, and control returns only after the committed snapshot is restored or the session is stopped. After restore, a retry of the original Drop, pickup, or equipment sequence receives that committed result again and is not described as rolled back. Logout drops character item ids that are no longer in `World` and keeps a live ground item. The simulation tick still does not call the database. The 200 second ground lifetime and 40 second killer window run on the channel clock. Monster death does not spawn loot.
- `./scripts/check.ps1` on this Windows machine, 2026-09-30: exit 0 in about 206s. `PURGATORY quality gate OK`. `purgatory-persistence` lib tests: **38 passed, 29 ignored**. `purgatory-server` bin tests: **337 passed, 16 ignored** in 2.62s. The 16 ignored tests include the seven `postgres_12c` cases; the default gate does not run them.
- Disposable local `postgres:18` container `purgatory-12c-test`, database `purgatory_12a_test` on `127.0.0.1:5433`, not `Purgatory_dev`. `cargo test -p purgatory-persistence --lib postgres_tests -- --ignored --test-threads=1`: **29 passed, 0 failed** in 18.21s. `12B_LIFECYCLE admit_us=19549`. Workload line: `total_ms=1590`, `mean_us=17673`, this machine's debug profile, not a capacity claim.
- Same disposable database. `cargo test -p purgatory-server --bin purgatory-server postgres_12c -- --ignored --test-threads=1`: **7 passed, 0 failed** in 2.46s. Those seven cover drop/pickup/reclaim and two competing pickups, pickup versus expiry, crash after a committed drop, crash after a committed pickup, a lost reply, equip/unequip, stale lease with two characters under one user, and one dialogue choice that commits an item, a fact, and a learned ability together. The default server binary also includes three non-ignored leased tests: no `World` change before commit, full inventory and a wrong equipment slot, and detach that waits for a pending command.
- Review-fix run, same Windows machine, still in review. `./scripts/check.ps1` exit 0. `PURGATORY quality gate OK`. `purgatory-persistence` lib tests: **38 passed, 29 ignored**. `purgatory-server` bin tests: **340 passed, 20 ignored** in 2.56s. `purgatory-simulation` lib tests: **431 passed**. The 20 ignored server tests include eleven `postgres_12c` cases. Before the fixes, the new assertions failed: logout left the inventory record in `World`; a spare-slot replacement landed in slot 0 instead of the source slot 1; a full inventory returned `InventoryFull`; a failed apply still staged the next mutation; two unknown commits left 0 queued retries.
- Same disposable database after those fixes. Persistence ignored suite: **29 passed, 0 failed** in 18.25s. `12B_LIFECYCLE admit_us=61546`. Workload line: `total_ms=1510`, `mean_us=16787`, this machine's debug profile, not a capacity claim. Server `postgres_12c` ignored tests: **11 passed, 0 failed** in 4.33s. The four added cases are reconnect with inventory and equipment, equipment replacement against database rows, failed apply reconciled from the committed character, and two unknown outcomes resolved by the stored key. Server failure injection still does not kill an in-flight SQL statement.
- Recovery run, same Windows machine, still in review. `./scripts/check.ps1` exit 0 in about 159s. `PURGATORY quality gate OK`. `purgatory-persistence` lib tests: **38 passed, 30 ignored**. `purgatory-server` bin tests: **343 passed, 20 ignored** in 2.49s. `purgatory-simulation` lib tests: **431 passed**. Before the fixes, the same worker's retry returned `commit outcome unknown: the database connection is closed`; movement input stayed `Accept` while the character was inconsistent; a Drop retry after reconcile disappeared with an empty channel; leased logout left item 40000 registered. File mode does not put those ids in the set.
- Same disposable database after that recovery. Persistence ignored suite: **30 passed, 0 failed** in 18.45s. `12B_LIFECYCLE admit_us=16957`. Workload line: `total_ms=1737`, `mean_us=19302`, this machine's debug profile, not a capacity claim. Server `postgres_12c` ignored tests: **11 passed, 0 failed** in 4.21s. The new persistence case is `same_worker_reconnects_after_a_lost_commit_reply`. Server failure injection still does not kill an in-flight SQL statement. The killed connection is after `COMMIT`, inside the persistence worker.
- Unknown-reply and dialogue-resync run, same Windows machine, still in review. `./scripts/check.ps1` exit 0 in about 129s. `PURGATORY quality gate OK`. `purgatory-persistence` lib tests: **38 passed, 30 ignored**. `purgatory-server` bin tests: **345 passed, 21 ignored** in 2.45s. `purgatory-simulation` lib tests: **431 passed**. Before the fixes, movement input stayed `Accept` while an unequip reply was unknown, and resending the restored dialogue choice staged `c93-r2-talk-20001-intro-0`. A disposable `postgres:18` container `purgatory-12c-recovery`, database `purgatory_12a_test` on `127.0.0.1:5433`, not `Purgatory_dev`, then passed 30 ignored persistence tests in 18.03s (`12B_LIFECYCLE admit_us=17280`; workload `total_ms=1546`, `mean_us=17179`, debug profile, not a capacity claim) and 12 ignored server `postgres_12c` tests in 4.31s. The added server case is `postgres_12c_reconciled_dialogue_resend_does_not_mint_again`. Server tests still do not kill an in-flight SQL statement. The simulation tick still does not call the database. No live ground-item expiry duration is chosen. Phase 12C is not accepted, and this is not a Phase 12 exit.
- First-unknown run, same Windows machine, still in review. Test-only commit `8261f49` failed GitHub Actions run [36769949858](https://github.com/Arieltetenboim/Purgatory/actions/runs/36769949858) on the quality gate; the PostgreSQL job passed. Locally, before the submit-task change, `spawn_durable_commits_reports_first_unknown_before_a_blocked_retry` and `spawn_durable_commits_stops_unlanded_strike_after_first_unknown` both timed out at 300ms (`Elapsed(())`). The Dash case first asserted an empty dash because its ability input sequence was already acknowledged; that anchor now follows the movement sequence, and Dash starts before the unknown reply. After the first unknown is delivered before any retry, both tests pass. `./scripts/check.ps1` exit 0 in about 246s. `PURGATORY quality gate OK`. `purgatory-persistence` lib tests: **38 passed, 30 ignored**. `purgatory-server` bin tests: **347 passed, 21 ignored** in 2.76s. `purgatory-simulation` lib tests: **431 passed**. A disposable `postgres:18` container `purgatory-12c-unknown`, database `purgatory_12a_test` on `127.0.0.1:5433`, not `Purgatory_dev`, then passed 30 ignored persistence tests in 26.90s (`12B_LIFECYCLE admit_us=16080`; workload `total_ms=2876`, `mean_us=31960`, debug profile, not a capacity claim) and 12 ignored server `postgres_12c` tests in 6.46s. The container was removed. The 200 second ground lifetime and 40 second killer window are recorded and are not implemented. Phase 12C is not accepted, and this is not a Phase 12 exit.
- Ground-lifetime run, same Windows machine, still in review. `./scripts/check.ps1` exit 0 in about 146s. `PURGATORY quality gate OK`. `purgatory-persistence` lib tests: **38 passed, 31 ignored**. `purgatory-server` bin tests: **353 passed, 23 ignored** in 2.61s. `purgatory-simulation` lib tests: **431 passed**. A durable drop does not expire before its committed manifestation appears. At 200 seconds minus one nanosecond the drop remains, and at 200 seconds with no connected player the channel queues `retire-{item}`. Another character and the former owner can both stage a pickup immediately. Monster loot rejects another character until exactly 40 seconds. One wake removes eight of twenty due runtime drops. An expired channel deadline leaves the drop in place. A waiting pickup blocks expiry, and the committed item stays in inventory. A disposable `postgres:18` container `purgatory-12c-ground`, database `purgatory_12a_test` on `127.0.0.1:5433`, not `Purgatory_dev`, then passed 31 ignored persistence tests in 19.24s (`12B_LIFECYCLE admit_us=16847`; workload `total_ms=1664`, `mean_us=18490`, debug profile, not a capacity claim) and 14 ignored server `postgres_12c` tests in 5.20s. The added cases are `expired_channel_cannot_retire_live_ground`, `postgres_12c_restart_does_not_restore_ground_time`, and `postgres_12c_expiry_cannot_retire_a_character_item`. Monster death does not spawn loot. The container was removed. Phase 12C is not accepted, and this is not a Phase 12 exit.
- Manifestation and wake-bound run, same Windows machine, still in review. Before the fix, `postgres_12c_failed_apply_reconciles_without_a_success_reply` sent `DropAccepted` with no world drop; one wake inspected 64 deferred items; removing one item visited 64 same-deadline entries; a developer-spawned world item remained after 200 seconds. After the fix, that committed item id is visible and timed before `DropAccepted`, then retired at 200 seconds. One wake inspects at most eight deferred items, and those items expire after the pickup reservation ends. Removing one item visits one map entry. A developer-spawned world item expires locally at 200 seconds. `./scripts/check.ps1` exit 0 in about 128s. `PURGATORY quality gate OK`. `purgatory-persistence` lib tests: **38 passed, 31 ignored**. `purgatory-server` bin tests: **356 passed, 23 ignored** in 2.50s. `purgatory-simulation` lib tests: **431 passed**. A disposable `postgres:18` container `purgatory-12c-review`, database `purgatory_12a_test` on `127.0.0.1:5433`, not `Purgatory_dev`, then passed 31 ignored persistence tests in 18.24s (`12B_LIFECYCLE admit_us=17202`; workload `total_ms=1676`, `mean_us=18627`, debug profile, not a capacity claim) and 14 ignored server `postgres_12c` tests in 5.35s. Monster death does not spawn loot. The container was removed. Phase 12C is not accepted, and this is not a Phase 12 exit.
- Admission-wait run, same Windows machine, still in review. GitHub Actions run [36833503044](https://github.com/Arieltetenboim/Purgatory/actions/runs/36833503044) on `e0e090a` passed the PostgreSQL job and failed the quality gate in `channel_stop_during_admit_does_not_enter_world` with `timed out waiting for channel renewal held`. The renewal hold is set by the persistence worker thread. The wait only yielded under paused Tokio time, so it gave up before that thread entered. `channel_renewal_wait_observes_the_worker_thread` reproduced that panic in 0.01s. It is not an admission race. After the wait sleeps 2ms per attempt, both that test and the admission test pass. `./scripts/check.ps1` exit 0 in about 132s. `PURGATORY quality gate OK`. `purgatory-persistence` lib tests: **38 passed, 31 ignored**. `purgatory-server` bin tests: **357 passed, 23 ignored** in 2.63s. `purgatory-simulation` lib tests: **431 passed**. A disposable `postgres:18` container `purgatory-12c-admit`, database `purgatory_12a_test` on `127.0.0.1:5433`, not `Purgatory_dev`, then passed 31 ignored persistence tests in 18.75s (`12B_LIFECYCLE admit_us=18526`; workload `total_ms=1718`, `mean_us=19094`, debug profile, not a capacity claim) and 14 ignored server `postgres_12c` tests in 5.40s. A player drop keeps one item-instance id through ground and pickup. Monster-loot pickup still replaces the runtime id with a newly minted durable id. That allocator is not chosen in this run. Monster death does not spawn loot. The container was removed. Phase 12C is not accepted, and this is not a Phase 12 exit.
- Reserved-id run, same Windows machine, still in review. Before the change, `monster_loot_pickup_replaces_the_visible_id` replaced visible id `3620915472163143681` with `900001`, and `dev_spawned_pickup_replaces_the_visible_id` replaced `933935450194706433` with `900002`. After the change those tests keep the reserved visible id. An empty pool spawns nothing. `simulate_tick_does_not_request_item_ids` does not ask for a range. Pending pickup blocks expiry. Two PostgreSQL connections receive disjoint ranges, a later `place_new` mint is outside both, and a restarted service does not reissue the first range. A reserved pickup retries the same command key, a competing pickup conflicts, a character-owned id is not retired by an empty revision list, a retired visible id cannot be picked up, and an id past the counter is rejected with no row. `./scripts/check.ps1` exit 0 in about 264s. `PURGATORY quality gate OK`. `purgatory-persistence` lib tests: **39 passed, 33 ignored**. `purgatory-server` bin tests: **362 passed, 24 ignored** in 2.44s. `purgatory-simulation` lib tests: **431 passed**. A disposable `postgres:18` container `purgatory-12c-ids`, database `purgatory_12a_test` on `127.0.0.1:5433`, not `Purgatory_dev`, then passed 33 ignored persistence tests in 32.49s (`12B_LIFECYCLE admit_us=26091`; workload `total_ms=3275`, `mean_us=36393`, debug profile, not a capacity claim) and 15 ignored server `postgres_12c` tests in 10.99s. The added cases are `reserved_ids_stay_disjoint_across_connections_and_restarts`, `reserved_pickup_keeps_its_id_against_retry_expiry_and_reuse`, and `postgres_12c_reserved_loot_pickup_keeps_the_visible_id`. Ordinary ground still expires at 200 seconds. Monster loot stays exclusive to the killer for 40 seconds. File mode cannot reserve ids. Monster death does not spawn loot. The container was removed. Phase 12C is not accepted, and this is not a Phase 12 exit.
- Range-authority run, same Windows machine, still in review. Before the check, `another_channels_unused_id_cannot_be_inserted` inserted unused id `2` from channel 1 through channel 2, `unissued_gap_below_the_counter_cannot_be_inserted` inserted unissued id `20` while the counter was already `40`, and `previous_channel_generation_cannot_spend_its_unused_ids` let generation 2 insert id `1` from generation 1. After migration `0003_item_id_reservations.sql`, each of those inserts is rejected and writes no row. The issuing generation can still spend its own id. A later generation receives a disjoint range and can spend that. A restarted connection cannot spend an unused id from the earlier range. `./scripts/check.ps1` exit 0 in about 140s. `PURGATORY quality gate OK`. `purgatory-persistence` lib tests: **39 passed, 36 ignored**. `purgatory-server` bin tests: **362 passed, 24 ignored** in 2.64s. `purgatory-simulation` lib tests: **431 passed**. A disposable `postgres:18` container `purgatory-12c-range`, database `purgatory_12a_test` on `127.0.0.1:5433`, not `Purgatory_dev`, then passed 36 ignored persistence tests in 21.06s (`12B_LIFECYCLE admit_us=17338`; workload `total_ms=1821`, `mean_us=20243`, debug profile, not a capacity claim) and 15 ignored server `postgres_12c` tests in 5.87s. Ordinary ground still expires at 200 seconds. Monster loot stays exclusive to the killer for 40 seconds. Collectible developer spawns require PostgreSQL; file mode cannot reserve an id, so those spawns do not appear. The container was removed. Phase 12C is not accepted, and this is not a Phase 12 exit.
- Fresh-bootstrap run, same Windows machine, still in review. Before the startup change, `fresh_bootstrap_with_legacy_files_does_not_import_or_write` opened the legacy character file (`unknown field items` on `char_0000000000000007.json`), and `restart_preserves_ownership_without_a_local_marker` refused to open because `durable_writer.json` was missing after a committed cutover. After the change, bootstrap creates an empty roster and leaves the legacy directory and marker untouched. A restart without that marker keeps the character and item owner. A second bootstrap does not erase them. A missing URL and a missing deployment id fail closed. A different deployment id and a missing schema fail closed. The same settings reopen a database with no local marker on another directory. `./scripts/check.ps1` exit 0 in about 158s. `PURGATORY quality gate OK`. `purgatory-persistence` lib tests: **40 passed, 41 ignored**. `purgatory-server` bin tests: **362 passed, 24 ignored** in 2.53s. `purgatory-simulation` lib tests: **431 passed**. A disposable `postgres:18` container `purgatory-12c-boot`, database `purgatory_12a_test` on `127.0.0.1:5433`, not `Purgatory_dev`, then passed 41 ignored persistence tests in 24.82s (`12B_LIFECYCLE admit_us=17967`; workload `total_ms=1697`, `mean_us=18857`, debug profile, not a capacity claim) and 15 ignored server `postgres_12c` tests in 6.69s. Ordinary ground still expires at 200 seconds. Monster loot stays exclusive to the killer for 40 seconds. Collectible developer spawns require PostgreSQL. The container was removed. Phase 12C is not accepted, and this is not a Phase 12 exit.

### 12C acceptance and separate Phase 12 exit — 2026-10-01

- PR #121 merged to `master` at `19f19c2` (head `0b45929`). GitHub Quality Gate on that head passed. The last documented `./scripts/check.ps1` and disposable PostgreSQL runs above passed after the same-session revision fix.
- Owner's normal-client observations: authorized and unauthorized entry; map, sword, and HP after reconnect; same state after clean restart; committed HP/map/sword after a forced server-process exit and restart; item actions after HP damage and portal transition in the same session. The crash check began after the HP row was visible in PostgreSQL. No claim is made for queued, uncommitted HP.
- **12C accepted. Phase 12 exit open.** Remaining proof: owner-private baseline/resync and failure visibility, two-character isolation, database recovery/backup rehearsal, and measured-load review against the exit bar. Measured load evidence is recorded in C6 and is not a capacity claim. The cooldown continuity policy is accepted in C7 and implemented for player ability cooldowns in C7R (`PHASE_12_C7R_COOLDOWN_CONTINUITY.md`). See `PHASE_12C_GAMEPLAY.md` and the revised PostgreSQL continuity contract. Historical in-review entries above retain their original test context.
- Phase 12 C4 map and channel continuity, same Windows machine, not a Phase 12 exit. Existing portal and channel unit tests passed. Disposable `postgres:18` container `purgatory-12c-c4`, database `purgatory_12a_test` on `127.0.0.1:5433`, not `Purgatory_dev`, passed the reused durable snapshot, health, dialogue, reconnect, and equipment tests, then `postgres_12c_c4_portal_and_channel_preserve_character_owned_state`. `./scripts/check.ps1` exit 0 in about 245s. `PURGATORY quality gate OK`. `purgatory-persistence` lib tests: **24 passed, 41 ignored**. `purgatory-server` bin tests: **401 passed, 37 ignored** in 2.50s. `purgatory-simulation` lib tests: **440 passed**. See [`PHASE_12_C4_MAP_CHANNEL.md`](PHASE_12_C4_MAP_CHANNEL.md).
- Phase 12 C5 backup and verified restore, same Windows machine, not a Phase 12 exit and not production disaster-recovery certification. Disposable `postgres:18` container `purgatory-12c-c5` on `127.0.0.1:5433`, not `Purgatory_dev`. A `pg_dump` archive restored into a separate disposable database matched the independent expected record for items, equipment, learned abilities, NPC facts, HP, revisions, retired item ids, migration history, and deployment identity. Retry of the acknowledged command keys returned the stored results. Admission of the restored character then committed unequip and re-equip. A backup taken before later acknowledged command `c5-later-ack` restored without that key and was recognized as outdated. Current backup 249 ms, restore 754 ms. `fsync`, `synchronous_commit`, and `full_page_writes` were on; `archive_mode` was off. Server process startup against the restore was skipped because UDP 5001 was held by the existing development server. C0 through C4 suites were not repeated. See [`PHASE_12_C5_BACKUP_RESTORE.md`](PHASE_12_C5_BACKUP_RESTORE.md).
- Phase 12 C6 measured persistence load, same Windows machine, not a Phase 12 exit and not a production capacity claim. Disposable `postgres:18` container `purgatory-12c-c6`, database `purgatory_12a_test` on `127.0.0.1:5433`, not `Purgatory_dev`. Ignored test `postgres_12c_c6_measured_persistence_load` ran ladder steps at 1, 8, and 32 characters with durable equip/unequip, health snapshots, mid-load reconnect, and save-queue pressure. Tick p99 stayed ≤ 486 µs versus the 33.33 ms wall interval; durable p50 was about 24–41 ms in debug profile; queue pressure coalesced (`deferred_latest` bounded by character count); `save_failures=0` after recovery; every acknowledged command key replayed without minting duplicates. Live server/`purgatory-load` PURGSTAT collection was skipped because UDP 5001/5002 were held. C0–C5 suites were not repeated. See [`PHASE_12_C6_MEASURED_LOAD.md`](PHASE_12_C6_MEASURED_LOAD.md).
- Phase 12 C7 cooldown continuity policy, not a Phase 12 exit. Inspected `CooldownTable` ownership, logout despawn cleanup, respawn restoration, and map `transition_entity` retention of the live actor. Authored cooldowns: strike/practice sword 12 ticks (0.40 s), Dash 60 ticks (2.00 s) at 30 Hz. Existing test `respawn_preserves_ability_cooldowns` and `purgatory-simulation` cooldown lib tests passed. Policy acceptance originally deferred persistence; C7R implements it. See [`PHASE_12_C7_COOLDOWN_CONTINUITY.md`](PHASE_12_C7_COOLDOWN_CONTINUITY.md).
- Phase 12 C8 final acceptance evidence, same Windows machine, not a Phase 12 exit and not production readiness. Integration candidate `phase12/c8-final-acceptance` merged C0–C7 onto current `origin/DEV`. Owner development server on UDP 5001/5002 was left running; evidence used `PURGATORY_BIND_PORT=5003` / metrics `5004`, `CARGO_TARGET_DIR=target/c8-evidence`, and disposable `postgres:18` on `127.0.0.1:5433`, not `Purgatory_dev`. Closed gaps: restored-database process startup + admit; live PostgreSQL-backed 2-bot and 4-bot reconnect churn; commit-reply disconnect recovery; inventory failure visibility/reconnect clear; overflow session stop; reconnect `attempt_to_welcome_us` p50 ≈ 70–203 ms versus 2 s Dash cooldown. Final candidate gates: `./scripts/check.ps1` **PASS**; persistence `postgres_tests` ignored **40 passed**; server bin `postgres_12c` ignored **29 passed**; `postgres_startup` + `postgres_c8_live` ignored **3 passed**. See [`PHASE_12_C8_FINAL_ACCEPTANCE.md`](PHASE_12_C8_FINAL_ACCEPTANCE.md).
- Phase 12 C7R character cooldown continuity implementation, same Windows machine, not a Phase 12 exit and no `PHASE` advance. Branch `phase12/c7r-cooldown-continuity` from C8 tip `bd5ca36`. Migration `0005_character_ability_cooldowns.sql`; leased snapshot `ability_cooldowns: Option<Vec<...>>`; capture before logout/despawn; restore unexpired absolute deadlines. Disposable `postgres:18` `purgatory-12c-c8` / `purgatory_12a_test` on `127.0.0.1:5433`, not `Purgatory_dev`: `postgres_12c_c7r_*` ignored filter **7 passed**. See [`PHASE_12_C7R_COOLDOWN_CONTINUITY.md`](PHASE_12_C7R_COOLDOWN_CONTINUITY.md).
- Phase 12 C7R revised Option A admission-time continuity (ADR-0075), same Windows machine, not a Phase 12 exit and no `PHASE` advance. Migration `0006_character_lease_continuity.sql`; `continuity` + `holder_process_id`; process-local `PendingHandoff`; operator crash recovery CLI. Ordinary login cannot authorize crash recovery; foreign process cannot bypass unresolved continuity; expired recovering authority cannot grant gameplay. Disposable `postgres:18` `purgatory-12c-c8` / `purgatory_12a_test` on `127.0.0.1:5433`, not `Purgatory_dev`: `postgres_12c_c7r_*` **15 passed**; persistence ignored **41 passed**. See [`PHASE_12_C7R_COOLDOWN_CONTINUITY.md`](PHASE_12_C7R_COOLDOWN_CONTINUITY.md), [`PHASE_12_OPERATIONAL_RISKS.md`](PHASE_12_OPERATIONAL_RISKS.md), [`SERVER_ADMINISTRATION_ROADMAP.md`](SERVER_ADMINISTRATION_ROADMAP.md).
- Phase 12 C7R final handoff correctness, same Windows machine, not a Phase 12 exit. Closed review gaps: stage cooldowns before final snapshot; require applied outcome before lease release; equal-revision idempotent acks no longer replace cooldown rows; injected snapshot failure + `expire_lease_for_test` still restores remaining cooldowns. Disposable `postgres:18` `purgatory-12c-c8` / `purgatory_12a_test` on `127.0.0.1:5433`: `postgres_12c_c7r_*` **11 passed**. See [`PHASE_12_C7R_COOLDOWN_CONTINUITY.md`](PHASE_12_C7R_COOLDOWN_CONTINUITY.md).
- Phase 12 final closeout (C9) settlement/recovery repairs, same Windows machine, not a Phase 12 exit and no `PHASE` advance. Branch `fix/phase12-final-closeout` from `cc111c2`. Normal-operation pending-handoff retry, capacity fencing, staged settlement boundary proof, truthful shutdown reporting, authority-loss recoverable handoff. Disposable `postgres:18` `purgatory-12c-c8` / `purgatory_12a_test` on `127.0.0.1:5433`, not `Purgatory_dev`: `postgres_12c_c9_*` **4 passed**; `postgres_12c_c7r_*` **15 passed**; content validator OK. See [`PHASE_12_FINAL_CLOSEOUT.md`](PHASE_12_FINAL_CLOSEOUT.md).
- Phase 12 formal acceptance review on the same candidate. Reconfirmed payload isolation: `c3_two_clients_keep_owner_private_state_and_reject_foreign_admission` **PASS**; `postgres_12c_c3_simultaneous_accounts_and_reconnect_stay_isolated` **PASS**; `postgres_c8_live` two-bot live process **PASS**. Native dual-GUI isolation **deferred** (not PASS). Owner accepted engineering closure 2026-12-12; root `PHASE` → `12.closeout`; not production-certified. See [`PHASE_12_FINAL_CLOSEOUT.md`](PHASE_12_FINAL_CLOSEOUT.md).

## Gate Production UI I1 — Inventory window foundation

- Status: **complete (GREEN) 2026-09-14; merge candidate.** This parallel presentation foundation does not reopen Phase 11 and does not start Phase 12.
- Command/test evidence: `cargo test -p purgatory-content --quiet` (80 passed); `cargo test -p purgatory-client ui_panel -- --nocapture` (17 passed); `./scripts/check.sh` GREEN; ignored GPU UI tests (2 passed).
- Manual evidence: owner confirmed the draggable panel/header/close interaction and final compact Inventory layout; the real practice sword appears in the Equipment tab.
- Proven scope: reusable panel/header/close/tabs/slot-grid presentation; category-filtered read-only projection of owner-private authoritative Inventory entries; quantity labels; safe placeholder icon; reserved Gold/Silver footer presentation.
- Deferred/non-authoritative scope: item interaction, bags/capacity policy, currency balances, persistence, shops/trading, and economy. The footer values are presentation placeholders until GitHub Issue #56 establishes an authoritative currency domain.
- Follow-up boundaries: GitHub Issues #51–#57. Issue #52 precedes item interaction; Issue #54 precedes a second production window. These follow-ups do not block merging the current read-only foundation.

## Gate FORGE N10 — NPC Dialogue Runtime

- Status: **N10a-N10f merged; normal-path manual proof accepted 2026-09-12.** PR #43 (N10e) and PR #45 (N10f) are merged into `master`.
- Command/test evidence: `cargo test -p purgatory-content` (74 passed); `cargo test -p purgatory-client --no-default-features` (597 passed, 3 ignored); `cargo test -p purgatory-client` (664 passed, 3 ignored); `cargo test -p purgatory-server` (266 passed, 9 ignored); NPC Lab (48 passed); content validator OK; affected-package Clippy passed; server + bot client check passed. The later repository hygiene pass restored the canonical Linux quality gate; GitHub Quality Gate run #95 completed GREEN on Ubuntu 24.04 with formatting, workspace check, workspace Clippy `-D warnings`, workspace tests, and content validation passing.
- Manual evidence: authored Beat/choice flow, adjacent player/NPC bubbles, per-choice highlighting/hit regions, 1.0-second selected player response, distinct player bubble skin, DEV spawning of allocated Welcome NPCs, local-only facing/animation, multiplayer isolation and the per-player 15-tick reopen guard were accepted in the normal client/server runtime.
- Remaining functional gap: player/target death does not yet close dialogue. This design-contract gap remains explicit follow-up work and is not claimed as passing behavior.
- Contract: [`NPC_DIALOGUE_RUNTIME.md`](NPC_DIALOGUE_RUNTIME.md).

## Later gates

Legacy Gate 7 (client reconciliation / input replay) already shipped as Phase 5.5. Legacy Gates 8–17 follow superseded numbering and are **not** the post-6G sequence.

**Phase 6 architecture is closed** (Gate 6G.7C GREEN). Residual 6B–6F two-client presentation manuals are evidence debt, not 6G reopeners. Official Mixed soak was recorded in Gate 6G.2. Production replication-policy **tuning** is deferred to Phase 7.4; the replication **architecture** is not reopened.

Phase 7 (capacity, parallelism & production scaling) is **7.closeout complete — Phase 7 complete + closeout**. Sub-stage gates (7.1–7.8) are defined in [`docs/PHASE_7_PLAN.md`](PHASE_7_PLAN.md). Canonical regression command: `./scripts/phase_78_gate.ps1`. Closeout: Hub Phase 7 Stats + [`docs/PHASE_7_WEAK_CLIENT_AUTHORITY_AUDIT.md`](PHASE_7_WEAK_CLIENT_AUTHORITY_AUDIT.md). Post-7 **Phase 8** is Character Presentation + Equipment Runtime. **8A** is the equipment data model. **8B** is the equipment content schema. **8C** is authoritative equip/unequip (protocol v12). **8D** is the character presentation bridge. **8E** is attachment composition + debug placeholders. **8F-A** is the Character Presentation draw-order contract. **8F-B** is Front/Back visibility. **8F-C** is activity → PresentationView. **8F-D** is ClimbBack clip wiring. **8F-E** is equipment Side/Back visual keys. **8F-F** is the 8F closeout/audit. **8F is complete + closed.** **Phase 8 closeout complete** ([`docs/PHASE_8_CLOSEOUT_REPORT.md`](https://github.com/Arieltetenboim/Purgatory/blob/d7ec48796fd62ec8623443918402b37eae458fe7/docs/PHASE_8_CLOSEOUT_REPORT.md)). **Phase 9A complete** ([`docs/PHASE_9A_REPORT.md`](https://github.com/Arieltetenboim/Purgatory/blob/d7ec48796fd62ec8623443918402b37eae458fe7/docs/PHASE_9A_REPORT.md)). **Phase 9B complete** ([`docs/PHASE_9B_REPORT.md`](https://github.com/Arieltetenboim/Purgatory/blob/d7ec48796fd62ec8623443918402b37eae458fe7/docs/PHASE_9B_REPORT.md)). Do not begin **9C**. Standing jitter is **closed** (presentation-path fix; quiet-play Δx not observed; owner visual confirmation 2026-09-01). Floor-clip / landing is **closed** (falling extra holds tick Y; owner confirmation 2026-08-31 landing no longer sinks; Y lerp is the jump-smooth follow-up already in tree). Duration overlay (`timeout >= duration`) is **closed** in CLI tests. The previously observed ~128-client load stall is **not** an unresolved server bottleneck; later 6G.7B/C evidence showed cheap replication at 128 and healthy server-side 256 under the validated workload. Higher-load timeouts remain unattributed unless 7.1 classification has exclusive evidence (`simulation_tick` / `server_transport_backpressure` / `harness_client`); otherwise the class is `unknown_unattributed`. 7.1F harness issuance (114/384) is addressed in **7.3A**. A 30-minute soak is **not** required for every Phase 7 sub-stage. Do not invent capacity targets here.

Phase 5 is GREEN; Phase 6.0 / 6A / 6B / 6C / 6D / 6E / 6F / 6G are GREEN (architecture closed).


## Production Frontend R3 — local UI and Character area

- Date: 2026-09-24
- Status: automated pass; manual checks below, with explicit remaining coverage.
- Base: owner-selected R2 commit `3e82fd7e6559ac1584c4b0acc067bcaba9e65a5c`; branch `frontend/production-ui-r3`.
- `cargo test -p purgatory-client frontend`: pass, 27 tests.
- `cargo test -p purgatory-client frontend_runtime`: pass, 11 tests.
- `cargo test -p purgatory-client frontend_scene`: pass, 6 tests.
- `cargo check -p purgatory-client`: pass.
- `cargo check -p purgatory-client --no-default-features`: pass.
- `cargo clippy -p purgatory-client --all-targets --all-features -- -D warnings`: pass.
- `cargo build -p purgatory-client`: pass; used for Windows runtime checks.
- `rustfmt --edition 2024 --check --config skip_children=true apps/client/src/app.rs apps/client/src/assets.rs apps/client/src/debug/mod.rs apps/client/src/debug/overlay.rs apps/client/src/frontend_runtime.rs apps/client/src/frontend_ui.rs apps/client/src/main.rs`: pass.
- `git diff --check`: pass.
- Scope: user-requested client gates only; full workspace gate not run.
- Runtime observed: startup reached production Login, logo and controls rendered without visible egui; click focus, numeric typing, Backspace and Enter worked; stage travel hid controls; channel selection reached three broad Character regions; Occupied selection and two-step Empty/Create worked; creation displayed all four placeholders in the selected region; other slots ignored clicks; Cancel and Escape returned to Browsing without camera movement; Browsing Back returned to Channel with selection retained. Gameplay tick stayed at zero throughout and status stayed Disconnected. Debug overlay still opened independently. Windowed 1280x720 and maximized 1920x1009 constrained layouts were inspected, including resized pointer hits.
- Remaining manual coverage: true fullscreen switching (only exposed by existing Game settings), complete alphabet/length entry through physical keyboard, and a shipping-build runtime launch. Automated tests cover username acceptance/validation/length, viewport layouts and both compile configurations. No live server/gameplay regression session was run.

## Character Creation V1 R4 — local contract and production UI

- Date: 2026-09-24
- Status: automated pass; native rendering/cancel and resulting local creation observed, with remaining manual coverage below.
- Base: required R3 commit `789c0e41e4ae6fa29b34b9db1b93305b4ebe0a54`; branch `frontend/character-creation-r4` (master did not contain R3).
- `cargo test -p purgatory-client frontend`: pass, 32 tests (all 27 R1–R3 tests retained).
- `cargo test -p purgatory-client frontend_runtime`: pass, 14 tests.
- `cargo test -p purgatory-client frontend_scene`: pass, 6 tests.
- `cargo check -p purgatory-client`: pass.
- `cargo check -p purgatory-client --no-default-features`: pass.
- `cargo clippy -p purgatory-client --all-targets --all-features -- -D warnings`: pass after fixing a collapsible-if style warning.
- `cargo test -p purgatory-client renderer::ui::tests`: pass, 4 tests.
- `cargo test -p purgatory-client renderer_repeated_text_preserves_order_and_color -- --ignored`: pass, 1 GPU framebuffer regression test for the shared composition path.
- `cargo build -p purgatory-client`: pass; final binary used for native inspection.
- `rustfmt --edition 2024 --check --config skip_children=true apps/client/src/app.rs apps/client/src/frontend_runtime.rs apps/client/src/frontend_ui.rs apps/client/src/character_presentation/debug_visual.rs apps/client/src/character_presentation/mod.rs apps/client/src/renderer/ui.rs apps/client/src/renderer/gpu.rs apps/client/src/renderer/mod.rs apps/client/src/renderer/text_gpu_tests.rs`: pass.
- `git diff --check`: pass.
- Focused coverage: ASCII alphanumeric 3/12 boundaries and 2/13 rejection; spaces/underscore/dot/punctuation/Unicode rejection; display case preservation; filtered/capped input, click focus, Backspace, Enter validation and repeat suppression; pointer CREATE validation; Empty-only creation; occupied-slot protection; fresh/cancelled/departed drafts; other slots and channel navigation locked; locked-slot clicks preserve name focus; Empty → Occupied with entered name, selection, draft clearing and unchanged Character camera; Browsing Back still reaches Channel; all seven locked DEFAULT appearance rows and undefined attributes; 14 shared base sprite pieces fitted into occupied/creating slots; constrained layouts at 800x600, 1280x720, 1920x1009, 1920x1080 and 2560x1080, with UI scale compensation.
- Native observations: normal Login → Channel → Character navigation; three slot areas; two-step Empty selection/Create; fixed base preview; NAME focus; physical uppercase and numeric input; punctuation ignored; CREATE disabled at two characters, enabled at three; short-name Enter no-op; all seven locked appearance rows and attributes visible; CANCEL and Escape return to Empty Browsing without scene movement; re-entry clears abandoned name. Final build rendered correctly at 1280x720 and maximized 1920x1009. During user interaction, the resulting `fsdfsd` slot was observed Occupied and selected in the unchanged Character scene. Status stayed Disconnected and gameplay tick stayed zero; source review confirms the creation action has no network or persistence path.
- Remaining manual coverage: complete physical alphabet/Unicode/12-character boundary entry, valid focused Enter, Backspace, final locked-slot focus fix, and Browsing Back were covered automatically but not all re-exercised through native input. User interaction took over the final native creation sequence; the agent did not claim to have driven that submission. Shipping configuration was checked, not launched. No packet capture or server session was run.
- Scope: local client-only creation, no authoritative identity, uniqueness, persistence, deletion, appearance choices, attribute definitions, gameplay spawning or Enter World. Fixed preview uses the existing base composer and shared UI texture pipeline; no second renderer or asset root. User-requested client gates only; full workspace tests not run.
## R5B — Pre-game network session / authoritative roster and creation (2026-09-24)

Baseline: `3046c5bf03cc79de8aad8ab03d43332148186b60`. Protocol v32; ADR-0066.
Scoped gates follow the requested R5B command set rather than a full workspace run.

| Exact command | Result |
|---|---|
| `cargo test -p purgatory-protocol --quiet` | 174 passed (96 unit, 3 roster/create, 75 wire golden); historical golden bytes unchanged |
| `cargo test -p purgatory-persistence` | 26 passed |
| `cargo test -p purgatory-client frontend --quiet` | 37 passed |
| `cargo test -p purgatory-client frontend_runtime --quiet` | 17 passed |
| `cargo test -p purgatory-client lifecycle --quiet` | 50 passed |
| `cargo test -p purgatory-client network --quiet` | 29 passed, 1 existing soak ignored |
| `cargo test -p purgatory-server network --quiet` | 280 passed, 9 existing extended soaks ignored |
| `cargo test -p purgatory-bot-client probe --quiet` | 3 passed |
| `cargo check -p purgatory-client` | passed |
| `cargo check -p purgatory-client --no-default-features` | passed |
| `cargo check -p purgatory-server` | passed |
| `cargo check -p purgatory-bot-client` | passed |
| `cargo clippy -p purgatory-protocol --all-targets -- -D warnings` | passed |
| `cargo clippy -p purgatory-client --all-targets --all-features -- -D warnings` | passed |
| `cargo clippy -p purgatory-server --all-targets -- -D warnings` | passed |
| `cargo clippy -p purgatory-bot-client --all-targets -- -D warnings` | passed |
| `cargo build -p purgatory-client -p purgatory-server -p purgatory-bot-client --bins` | passed |
| `rustfmt --edition 2024 --config skip_children=true --check $files` | passed; `$files` is changed Rust paths plus the two new protocol Rust files |
| `git diff --check` | passed |
| `.\target\debug\purgatory-load.exe --probe` | live production server: probe OK on 127.0.0.1:5001 |

New coverage includes empty/full/ordered bounded wire rosters, names-only requests and rejection variants; real QUIC Hello/create/reconnect with persistence and a gameplay owner present but zero players and no replication; same-login concurrent sessions without occupancy; cross-login uniqueness, capacity and invalid-name rejection without disconnect; storage failure preserving roster/allocator and successful restart; real client NetworkHandle readiness/create delivery; frontend pending/rejection/success/reset; stale-attempt filtering; and choosing the created name correctly when another session created first. Historical gameplay integration tests explicitly opt into a `cfg(test)` legacy fixture; production and new frontend tests do not use it.

Native manual evidence used clean `target/r5b-manual-data` as PURGATORY_DATA_DIR: startup remained Login; Continue connected and advanced to ChannelSelect; Channel 1 opened exactly three Empty slots; opening creation kept Connected and tick 0. The on-disk identity remained an empty roster after login and the probe. Manual text injection did not reach the native field, so manual CREATE/pending, visual NameTaken and restart-with-created-character remain unverified. Automated QUIC/worker/frontend tests cover those state and persistence contracts. The test client and server were stopped afterward. No full visual acceptance claim is made.

Remaining boundary: gameplay load bots require the next selected-character entry slice and explicitly report this dependency. R5B adds no Enter World. A transport drop during creation is resolved by fetching the roster on reconnect, not automatic replay.


## R5C selected character entry (2026-09-24)

Focused verification on `frontend/enter-world-r5c`:

- `cargo test -p purgatory-protocol`: 96 unit, 4 character-session, 75 frozen golden tests pass.
- `cargo test -p purgatory-persistence`: 27 pass.
- Client filters: `frontend` 42 pass; `lifecycle` 50 pass; `character_presentation` 129 pass.
- `cargo test -p purgatory-server network`: 281 pass, 9 existing extended soaks ignored.
- `cargo test -p purgatory-bot-client`: 104 pass.
- Client default and no-default-features checks, server and bot checks pass.
- Affected-package all-target/all-feature Clippy with warnings denied passes; touched Rust formatting and diff whitespace checks pass.

The live QUIC entry test checks exact second-roster selection, ownership and occupancy
rejections without losing the pre-game session, same ConnectionId on Welcome,
replication, movement input, disconnect release and subsequent re-entry. The client
network test starts the replication uni after a delayed post-entry Welcome on the
same attempt. Deterministic frontend tests cover one request at full black, continued
black after Welcome, readiness-gated reveal and rejection retry.

Native client exercised through the Developer Hub: Login, Channel 1, occupied roster
selection, Enter World, observed FadeOut, then the revealed playable map. Subsequent
local input moved the character and camera. No frame-by-frame recording was made, so
this does not certify the absence of every possible one-frame flash. Existing Idle
preview changes are retained. A one-bot live connectivity run completed with zero
errors, including empty-roster creation and explicit entry. No full-workspace gate
or extended soak was run for this bounded slice.

## PostgreSQL-only persistence (ADR-0073)

File-backed character storage, legacy import, and `--bootstrap-postgresql` are
not current setup instructions. The default quality gate does not require
PostgreSQL. Ignored persistence tests, including physical create/reset of a
disposable `p12a_db_*` database, require `PURGATORY_TEST_DATABASE_URL` and
must not use `Purgatory_dev`. Normal server startup does not migrate. An
unknown development username is rejected before `FrontendSessionReady`.
`dev.probe` is a readiness probe, not a `dev_users` row. Reset authorizes
deletion only after the current server process reports a drained shutdown
with zero save failures.

- Quality gate actually run on 2026-10-01 after this cut: `./scripts/check.ps1` **PASS** (`PURGATORY quality gate OK`, exit 0, about 196s). Unrelated local map and art edits were set aside for that run and restored afterward. Disposable PostgreSQL suites were not run: `PURGATORY_TEST_DATABASE_URL` is unset. Those ignored tests must not target `Purgatory_dev`. Hub database-panel clicks and a normal-client login were not exercised in this run.
- Quality gate and disposable PostgreSQL actually run on 2026-10-01 after the runtime-role, probe, and Reset fixes: `./scripts/check.ps1` **PASS** (`PURGATORY quality gate OK`, exit 0, about 221s). Disposable suites used a Docker PostgreSQL 18 on `127.0.0.1:5433`, database `purgatory_12a_test`, not `Purgatory_dev`. `cargo test -p purgatory-persistence --lib postgres_tests -- --ignored --test-threads=1`: **37 passed, 0 failed**. `cargo test -p purgatory-server --bin purgatory-server postgres_12c -- --ignored --test-threads=1`: **15 passed, 0 failed**. `disposable_database_create_reset_and_failed_recreate`: **1 passed**. The normal client UI remains the Phase 12 exit check.
- Quality gate and disposable PostgreSQL actually run on 2026-10-01 after the same-session snapshot revision fix: `./scripts/check.ps1` **PASS** (`PURGATORY quality gate OK`, exit 0, about 131s). Unrelated local map edits were set aside for that run and restored afterward. Server bin tests were 364 passed and 28 ignored. Persistence lib tests were 24 passed and 40 ignored. Simulation lib tests were 431 passed. Disposable suites used Docker PostgreSQL 18 container `purgatory-12c-revision` on `127.0.0.1:5433`, database `purgatory_12a_test`, not `Purgatory_dev`. `cargo test -p purgatory-persistence --lib postgres_tests -- --ignored --test-threads=1`: **39 passed, 0 failed** in 48.70s. `cargo test -p purgatory-server --bin purgatory-server postgres_12c -- --ignored --test-threads=1`: **19 passed, 0 failed** in 17.01s, including `postgres_12c_same_session_snapshot_then_equip_and_drop`. `disposable_database_create_reset_and_failed_recreate`: **1 passed** in 2.77s. The process-level startup test was not repeated because UDP 5001 was already held. The container was removed. `Purgatory_dev` was not created, reset, or connected to. Phase 12C remains in review for one same-session client check.

## Phase 13 branch corrective pass (player experience foundation)

- Status: **pass** (automated gate on branch `phase13/player-experience-foundation`; Phase 13 not promoted)
- Date: 2026-12-12
- Command/test: `./scripts/check.ps1` **PASS** (fmt, check, clippy `-D warnings`, workspace tests, mob-lab, item-lab, authoring-chart, content validation)
- Scope recorded: F1–F4 correctness repairs; `player_ui` modularization; obsolete debug Health HUD removal; compact HUD + camera bottom safe area; HP meter animation V1; Skills wrap/`measure_text` layout; Attributes live typography. Evidence notes: [`PHASE_13_PLAYER_EXPERIENCE.md`](PHASE_13_PLAYER_EXPERIENCE.md).
- Manual / runtime still required: native visual check with diagnostics closed (no top-left Health HUD, compact bottom bar, Skills status vs wrapped descriptions, player above HUD on ordinary ground).
- `PHASE` unchanged: `12.closeout`. Human-facing `VERSION` bumped to `12.1.29` on this branch (HUD Art Kit V1 production integration).

