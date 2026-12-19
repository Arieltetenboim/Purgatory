# PURGATORY Developer Tools

PURGATORY Developer Tools is the development-side control surface for running, testing, and diagnosing the game. The launcher is one component of that product, not the whole product.

Open it with [`DEV.BAT`](../../DEV.BAT) at the repository root (PowerShell fallback). The normal Rust Developer Hub entry is [`DEV_HUB_GUI.vbs`](../../DEV_HUB_GUI.vbs): a silent WinForms splash builds `purgatory-dev-hub` if needed, starts the executable independently, waits for Hub GUI readiness, then exits without terminating the Hub. [`DEV_HUB.BAT`](../../DEV_HUB.BAT) remains the explicit diagnostic console fallback. The Hub loads git-ignored `config/local/database.env` on startup, including when launched from either entry. See [`POSTGRESQL_LOCAL_RUN.md`](../POSTGRESQL_LOCAL_RUN.md). Do not use `cargo run -p purgatory-dev-hub` as the normal path — that leaves a console and can put the Hub (and a spawned server) in cargo’s job, so closing the shell kills them.

This document describes **what exists now**. Planned editors and later tool areas are labeled PLANNED. Capability inventory and Hub migration slices: [`PARITY.md`](PARITY.md). Architecture: ADR-0050 (foundation) and ADR-0052 (Rust Hub).

See also: [ARCHITECTURE.md](ARCHITECTURE.md), [RUNTIME_LIFECYCLE.md](RUNTIME_LIFECYCLE.md), [ROADMAP.md](ROADMAP.md).

## Purpose

Developer Tools owns local development runtime control:

- build and launch the headless server and native clients
- verify that a launched server is actually connectable
- run the quality gate and load harness
- surface logs, metrics, and failure detail

It is not a production admin console. Authoring tools remain standalone: Animation Lab is a native launched window; Character Lab, NPC Lab, and Mob Lab are launched independently from the Hub (Character Lab is the local browser-based character authoring/conversion tool). The Hub also exposes bounded DEV-authoritative Server Commands, but those are development controls rather than production administration.

## CURRENT

Implemented in this pass:

| Area | Behavior |
|---|---|
| Server lifecycle | Start / Restart / Stop with an explicit state machine. Closing Developer Tools does **not** stop the server. |
| Client lifecycle | Open 1 / 2 / 3 clients; Stop All. Clients wait for **Ready**, not merely a live process. Open Client skips cargo rebuild when any workspace `purgatory-client` is running or the exe is locked (avoids Access Denied); Stop clients first to pick up a new build. |
| Build | Debug/Release. Owned `cargo` process. START rebuilds the server, then launches. Rebuild skips a package while its `.exe` is running (`purgatory-server` / `purgatory-client` / `purgatory-animation-lab`) so cargo does not hit Access Denied. Close Animation Lab first to pick up lab changes. |
| Quality Gate | Visible console running [`scripts/check.ps1`](../../scripts/check.ps1) on Windows. On macOS/Linux the Hub runs [`scripts/check.sh`](../../scripts/check.sh) through `bash` with no console window; output goes to `logs/dev-tools/quality-gate.log` (Logs → Quality Gate). The Dashboard pipeline reads the `HUB_GATE\|...` step markers both scripts print (15 steps, ids must match in `check.sh`, `check.ps1` and `gate_pipeline.rs`). |
| Load testing | Dialog (count, profile, scenario, duration, seed), load-mode server (`PURGATORY_ADMISSION_CAP=256`, metrics `:5002`), owned `purgatory-load` harness with a visible dashboard, Stop Load, analyze last run, open logs/report. |
| Phase 7 Stats | Testing → Phase 7 Stats: read-only Phase 7.8 gate summary from `logs/load/capacity_78/gate_*/phase78_gate_summary.json`. Verdict GREEN/YELLOW/RED/INVALID; HARNESS WARN ≠ SERVER WARN. |
| Runtime Validation | Dialog (`--preset` smoke/mixed/stress/soak/…, optional `--duration` overlay, seed). Forwards the same CLI a headless run uses. Requires Server **Ready**. Always rebuilds `purgatory-load` first, then restarts a clean load-mode server with isolated `PURGATORY_DATA_DIR`. Refuses a second concurrent harness. Live status shows elapsed/duration, real-client count, and portal progress from `live_status.json` (no extra console window; 1 Hz dashboard writeln would ding). Pass/fail is Rust, not PowerShell. Mixed soak keeps a persistent real-QUIC baseline; churn is a separate role; portal bots walk into the activation zone. `--duration` without `--timeout` raises the wall-clock timeout in Rust (not in the GUI). ANALYZE LAST RUN uses a completed artifact (`last_finished.txt`), not an in-progress `current_run` or a future-dated folder. Exit 2 with `unexpected argument` rebuilds `-p purgatory-bot-client --bin purgatory-load`. Other CLI errors are shown as-is (not treated as a stale binary). |
| Metrics | UDP `PURGSTAT` on `127.0.0.1:5002` (operational measurements + Health). |
| Connection probe | `purgatory-load --probe` (Quinn Hello/Welcome using the current protocol contract; `dev.probe` login was introduced in v10). |
| Single-instance | Mutex `Local\PurgatoryDevLauncher`. A second `DEV.BAT` focuses the existing window. |
| Recovery | On open, adopt workspace `target\` server/client/load processes and **verify** before Ready. Duplicate servers for this workspace are stopped. |
| Logging | Colored activity box (green server, cyan client) plus `logs/dev-tools/`. Server/client/probe stdout is shown live. Log rows are selectable with Click, Ctrl+Click, and Shift+Click; Ctrl+C and **Copy Selected** copy the current selection, which is kept across incoming log updates. The ACTIVITY expand control opens a separate resizable log window. Routine log/status/portal lines are silent. Windows dialog sounds still play only for blocking `MessageBox` calls (refusals, failures, already-running). |
| Identity | Workspace Cargo version, root `PHASE`, git short hash (`*` if dirty). |
| Environment | Log level combo applies to **new** processes: `RUST_BACKTRACE=1`, optional `RUST_LOG`, `PURGATORY_NET_LOG`, `PURGATORY_NET_VERBOSE`. |
| Autostart | Starts the server on first show unless a server is already present or `PURGATORY_LAUNCHER_NO_AUTOSTART` is set. |
| Kill All | Workspace-scoped cargo (command line contains this repo root) plus owned server/client/load. |
| Authoring tools | Content launches Animation Lab, Character Lab, NPC Lab, and Mob Lab as standalone tools. Character Lab exports/refreshes the live Humanoid v0 authoring contract and Template V1 before opening. Mob Lab runs in its own visible PowerShell window so closing that window stops its local server. |
| Server Commands | DEV-only selected-player commands use the typed loopback admin path and bounded gameplay handoff. Current authored spawn controls include NPC, Monster, and Item; simulation/server authority remains the owner. The DEV_ADMIN listener opens only in a `purgatory-server` built with the `dev-admin` Cargo feature and only when `PURGATORY_DEV_ADMIN_TOKEN` holds a token of at least 32 bytes. Every connection must send that token as its first line (ADR-0085). The Hub mints one token per channel it starts and sets `PURGATORY_DEV_ADMIN_PORT` to that channel's game port + 2, so the admin plane does not share the Director's port 7790. A reattached channel has no token until the Hub starts it again. Dev* control messages are accepted only with the `dev-commands` feature; a `--no-default-features` server refuses them without disconnecting. DEV NPC and Monster spawns are each capped at 64 live entities, and at 16 per connection (despawned ones free their slot). |
| Authoring template | Content → **Export authoring template** writes [`Graphic/character/HUMANOID_V0_AUTHORING_TEMPLATE.svg`](../../Graphic/character/HUMANOID_V0_AUTHORING_TEMPLATE.svg) from live Humanoid v0 contracts. **Export AI modular reference** writes [`HUMANOID_V0_AI_MODULAR_REFERENCE_V1.svg`](../../Graphic/character/HUMANOID_V0_AI_MODULAR_REFERENCE_V1.svg). **Export Headwear Side master** writes [`Graphic/character/headwear_side/HEADWEAR_SIDE_MASTER_V1.svg`](../../Graphic/character/headwear_side/HEADWEAR_SIDE_MASTER_V1.svg) (empty 2×2 grid + Crown `+`). **Extract Headwear Side cells** crops `HEADWEAR_SIDE_MASTER_V1.png` by grid only. Animation Lab can DEV-load one extracted Headwear Side PNG (`equipment.debug.headwear_proof.a.side`). The game client compile-embeds the four extracted Side cells (`a`–`d`); Player debug overlay selects HEADWEAR 1–4. Photoshop / AI reference files are not filesystem-loaded by the client. |

### Metrics vs Health vs Readiness

These are not synonyms. See [RUNTIME_LIFECYCLE.md](RUNTIME_LIFECYCLE.md).

- **Metrics** — `LoadMetricsV1` numbers (tick timing, clients, admission, work counters).
- **Health** — the metrics UDP responder answers. Subsystems that export metrics are alive.
- **Readiness** — a real Quinn + protocol Hello/Welcome succeeds. The server will accept a client.

### Probe persistence (known debt)

`--probe` sends a readiness Hello for reserved login `dev.probe` with client build prefix `purgatory-probe`. That session can reach `FrontendSessionReady` with an empty roster. It is not a `dev_users` row, and it cannot create or enter a character. The normal client username `dev.probe` is rejected before `FrontendSessionReady`. The probe must track the repository's current `PROTOCOL_VERSION`.

## PLANNED

Not implemented. Do not treat these as present in the UI.

```text
Developer Tools
├── Runtime        CURRENT
├── Testing        CURRENT
├── Diagnostics    CURRENT
├── Content        CURRENT (launches Animation Lab / Character Lab / NPC Lab / Mob Lab; authoring exports remain standalone, not in-Hub editors)
├── Maps           PLANNED (visual editor may be a native tool)
├── NPCs           PLANNED
└── Settings       CURRENT (profile / log level / quality gate / rebuild / Kill All)
```

Map editing and broader dialogue/item authoring remain future work. NPC Lab and Mob Lab already exist as standalone local authoring tools. Server Commands are DEV-only control-plane operations and must not be generalized into a production admin console without a separate design.

## How to run

```text
DEV.BAT
```

PowerShell fallback. Requires: Windows, PowerShell (STA), Rust/`cargo` on PATH for build/start. Python is optional (load-run analyzer).

```text
DEV_HUB_GUI.vbs
```

Silent splash bootstrap (`tools/dev/hub_splash.ps1`). Builds if needed, launches `purgatory-dev-hub.exe` independently, waits for a per-launch readiness signal after Hub GUI presentation, then closes the splash without terminating the Hub or its children. Cancel aborts that attempt: the build or not-yet-ready Hub process is stopped, and the splash stays on Retry instead of opening the Hub. The footer shows root `VERSION`, root `PHASE`, and the git branch. The loading mark is the Activity Sigil (`tools/dev/splash/README.md`). Concurrent bootstraps are refused via `logs/dev-tools/hub-bootstrap.lock`. An actively held `logs/dev-tools/hub.lock` is treated as Hub already running (distinct from a stale lock file).

```text
DEV_HUB.BAT
```

Diagnostic console fallback: builds if needed, launches `purgatory-dev-hub.exe`, then exits. Live pages: Dashboard, Runtime → Server / Clients, Validation, Performance, Logs, Settings, Content (Animation Lab, Character Lab, NPC Lab and Mob Lab launches plus the maintained character authoring exports). World remains a placeholder. Closing the Hub / Kill All does **not** stop Animation Lab. The Hub window is resizable, with a 1280×720 minimum, so 1280×720 and 1920×1080 layouts can be used.

### Hub UI presentation (current)

- **Dashboard** — shared design-system modules (StatusCard / Project / Attention / Quick Actions + real ActivityLog strip). Semantic wide/medium/narrow composition; primary/ghost/destructive buttons; no invented host System Status gauges.
- **Validation & Performance** — live run header + structured `live_status.json` fields, compact `capacity_live.json` strip (tick p99, utilization, dominant owner, saturation class, CPU raw vs normalized-per-logical; owner table behind Show full details), bounded `load.log` tail, `metrics.csv` chart (connected bots / tick mean), completed **Result summary** with **Show full details** expander over `run_summary.json`. Pass/fail remains harness CLI authority. Cancelled is distinct from Failed / OrchestrationFailed.
- **Visual system** — shared parchment cards, wood chrome, 9-slice frames on cards plus the navbar and content pane, textured buttons, status pills, metric tiles, and page headers in `apps/dev_hub` (`theme` + `ui/layout` + `assets`). Artwork lives in `tools/dev/server_lab/assets/`. The brand wordmark is the splash asset `tools/dev/splash/assets/purgatory_brand_logo.png`, composited onto `hub_logo_plaque.png`. Activity uses the canonical Activity Sigil. Phase, version, branch, commit, and build profile sit in the footer as colored chips. Missing artwork falls back to solid walnut/parchment panels and logs a warning. The window is a normal desktop window (not always-on-top) and is resizable from 1280×720.
- Runtime snapshot owns presentation data (`ValidationLiveStatus`, `RunSummaryBrief`, `MetricsSeries`, `load_log_lines`). GUI does not spawn harnesses or decide PASS/FAIL.

Do not use `cargo run -p purgatory-dev-hub` as the operational launch path on Windows.

### macOS / Linux

There is no `.BAT` / `.vbs` launcher; run `cargo run -p purgatory-dev-hub` from the repository root (create `config/local/database.env` first; see [`POSTGRESQL_LOCAL_RUN.md`](../POSTGRESQL_LOCAL_RUN.md)). Differences from Windows:

- Labs and HTML tools: NPC Lab (`server_n6.py`, port 8765), Mob Lab (`server.py`, 8766) and Item Lab (`server.py`, 8767) start as detached `python3` (or `python`) processes with `--port` and `--open`, logging to `logs/dev-tools/{npc-lab,mob-lab,item-lab}.log`. Map Lab starts as `cargo run -p purgatory-map-lab`. Character Lab and Asset Slicer open their HTML file with `open` (`xdg-open` on Linux). If `python3` is not on `PATH` the launch reports an error.
- Logs → **Open logs** uses `open`. Server-ready sound plays through `afplay`. ANALYZE LAST RUN runs `python3` with output in `logs/dev-tools/analyze.log` instead of a `cmd.exe` window.
- Hub-started child processes are made process-group leaders, and stopping one sends `SIGTERM` to its whole group (cargo, rustc and the server), falling back to the single process for an adopted process that is not a group leader.
- Phase 7 Stats gate (`scripts/phase_78_gate.ps1`) is a PowerShell script and needs `pwsh` on `PATH` outside Windows.

Closing the window leaves server/client/load processes running. Use Stop / Stop All / Kill All to terminate them.

Hotkeys: **F5** start or restart server, **F6** queue one client.
