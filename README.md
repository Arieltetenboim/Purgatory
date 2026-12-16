# PURGATORY

Custom-built native 2D side-scrolling MMORPG in Rust.

Built from scratch around a server-authoritative simulation, native desktop client, QUIC networking, shared content, persistence, animation, and development tooling.

> **MMO overhaul handoff (branch `feat/mmo-overhaul`):** start with [`docs/PURGATORY_MMO_OVERHAUL_PLAN.md`](docs/PURGATORY_MMO_OVERHAUL_PLAN.md), the authoritative plan with status, numbered tasks and owner questions; evidence is in [`docs/MMO_OVERHAUL_PROGRESS.md`](docs/MMO_OVERHAUL_PROGRESS.md). The L tasks in the plan may be taken freely; starting a Phase 4–9 or content-track task needs explicit owner instruction.

This README is intentionally small. It is the project entry point, not the project history. The documentation authority/index is [`docs/README.md`](docs/README.md), and the compact project orientation is [`docs/WIKI.md`](docs/WIKI.md).

## Current

- **Version:** `13.1.1` (root [`VERSION`](VERSION); Phase 13. `13.0.0` remains the DEV baseline, not Phase 13 completion; see [`docs/VERSIONING.md`](docs/VERSIONING.md))
- **Branches:** `DEV` = newest development; `master` = PROD stable cut at `12.0.0` until a later owner-authorized promotion (see [`VERSIONING.md`](docs/VERSIONING.md))
- **Phase:** Phase 13 — Player Experience & Character Systems Foundation **Active** on `DEV` ([scope and acceptance](docs/PHASE_13_ENTRY.md), [#145](https://github.com/Arieltetenboim/Purgatory/issues/145)). PR #159 integrated the existing 13A–13G foundation and corrective F1–F4; native acceptance remains open. Character attributes, modifiers, combat formulas and skills are the next design/implementation scope ([design record](docs/PHASE_13_CHARACTER_SYSTEMS.md)). Phase 14 UI foundation is a candidate follow-up, not active.
- **FORGE M:** M4 implementation is merged; GitHub Issue #75 remains open for the recorded manual two-Monster visual smoke and final M4/M5 closeout evidence
- **FORGE N:** NPC authoring/runtime N10a-N10f complete and merged
- **Character Lab:** Hub launch, Humanoid v0 contract export, Template V1 (2048×2048) import/validation/conversion, and the current visual-pack/atlas path are present
- **Character presentation:** Master V1 + Animation Lab editor `0.4.3` (Timeline Authoring + icon toolbar) integrated on `DEV`
- **Production client UI:** Inventory foundation, player-facing Settings, and the Glyphon production-text foundation are merged
- **Main gameplay:** Phase 12 Character Continuity engineering-closed ([final closeout](docs/PHASE_12_FINAL_CLOSEOUT.md)); [lifecycle](docs/PHASE_12B_LIFECYCLE.md), [gameplay](docs/PHASE_12C_GAMEPLAY.md), [PostgreSQL contract](docs/PHASE_12_POSTGRESQL_CONTINUITY_CONTRACT.md). Native dual-GUI isolation and production ops remain deferred.
- **Item Lab V1:** merged with Mob Lab drop authoring and runtime loot. The owner's practice-sword smoke works after icon import. PR #127 isolated the editable-content test fixtures; both the canonical Quality and PostgreSQL CI jobs passed on the repair. Full Item Lab acceptance remains open only for the remaining recorded manual smoke/chooser evidence. See [the current audit](docs/ITEM_LAB_CLOSEOUT_2026-10-03.md).
- **Dash / learned ability:** authoritative Dash + NPC `GrantAbility` integration restored; Shift activates Dash after it has been granted
- **Protocol:** v38 (authoritative: [`docs/PROTOCOL.md`](docs/PROTOCOL.md#version); independent of root `VERSION`)
- **Simulation:** server authoritative
- **Client:** native `winit` + `wgpu`
- **Networking:** QUIC via Quinn
- **Language:** Rust stable, edition 2024

The root [`PHASE`](PHASE) file is the exact gameplay-phase marker. Parallel FORGE/tooling work does not move it unless explicitly promoted into the main gameplay sequence.

## Run

### Normal development

```text
DEV_HUB_GUI.vbs
```

Silent graphical splash bootstrap for the Developer Hub (build, then independent launch). No visible CMD/PowerShell console.

Diagnostic console fallback:

```text
DEV_HUB.BAT
```

The Developer Hub is the normal development entry point for server/client lifecycle, validation, load tools, rebuilds, and standalone authoring-tool launch.

Fallback developer shell:

```text
DEV.BAT
```

### macOS

Windows is the primary host. macOS (Apple silicon) works for building, running and the quality gate (the CI macOS job is still non-blocking). The `.BAT` / `.vbs` launchers are Windows-only, so run everything with `cargo` and `python3`.

- Toolchain: install `rustup` (for example `brew install rustup`), then run `rustup show` in the repository root; it installs the channel and components from [`rust-toolchain.toml`](rust-toolchain.toml).
- PostgreSQL: `brew install postgresql@18`, then follow the macOS notes in [`docs/POSTGRESQL_LOCAL_RUN.md`](docs/POSTGRESQL_LOCAL_RUN.md).
- Run the pieces from the repository root:

```bash
cargo run -p purgatory-server
cargo run -p purgatory-client
cargo run -p purgatory-dev-hub
```

- Python labs (Mob Lab, Item Lab, NPC Lab) run with `python3 tools/<lab>/server.py --root . --port <port> --open`. Ports: NPC Lab 8765, Mob Lab 8766, Item Lab 8767. Item Lab has no `--root` option, and NPC Lab's current entry point is `tools/npc_lab/server_n6.py`; see each lab's README. Developer Hub starts them for you (it needs `python3` on `PATH`).
- Quality gate: `./scripts/check.sh`.

### Direct client

```powershell
cargo run -p purgatory-client
```

In a local game, open the DEV overlay with the backquote key. Under **Skeleton → View**, select a **Full-body** appearance and enable live calibration. Adjust rigid attachment pivots and rotations in the same panel. Open **Layer calibration** to show, hide, or reorder body and equipment layers per appearance. Hair is hidden by default and can be previewed in Cloth and Armored. The JSON export includes changed pivots, draw orders, and visibility. Live edits reset when the client closes.

### Direct server

```powershell
cargo run -p purgatory-server
```

The server listens on `127.0.0.1:5001` by default. Bootstrap the empty database once before the first start.

### Local world with several channels (macOS / Linux)

```bash
scripts/start_world.sh --channels 3 [--release] [--no-auth]
```

Starts the World Director (`127.0.0.1:7790`), channels 1..N (channel N on `127.0.0.1:5001 + 10*(N-1)`) and, when `PURGATORY_AUTH_SIGNING_KEY_FILE` is set, the account service. It needs the same database settings as a single server (database migrated to `0008_channel_leases`). Stop it with Ctrl-C or SIGTERM. In game, `C` opens Attributes; channel change is under Settings (`PURGATORY_CLIENT_CHANNELS`, default 1 — set to N when Hub starts N channel processes). Channel settings: `PURGATORY_CHANNEL_ID`, `PURGATORY_CHANNEL_NAME`, `PURGATORY_CHANNEL_PUBLIC_ADDR`, `PURGATORY_CHANNEL_SERVER_NAME`, `PURGATORY_CHANNEL_CAPACITY`, `PURGATORY_DIRECTOR_URL`, `PURGATORY_DIRECTOR_SERVICE_TOKEN`, `PURGATORY_DIRECTOR_PUBLIC_KEYS` (the last two are required with the URL); Director: `PURGATORY_DIRECTOR_BIND`, `PURGATORY_DIRECTOR_SIGNING_KEY_FILE`, `PURGATORY_DIRECTOR_KEY_ID`, `PURGATORY_DIRECTOR_SERVICE_TOKEN`; auth: `PURGATORY_AUTH_DIRECTOR_URL`. See ADR-0081..0083 in [`docs/DECISIONS.md`](docs/DECISIONS.md). `scripts/channel_soak.sh --scratch-database` runs the Phase 3 channel-change soak with its item ledger against a scratch database (see the script header).

To run the current Phase 12 gameplay with the local PostgreSQL database,
follow [the Windows database runbook](docs/POSTGRESQL_LOCAL_RUN.md). It covers
the chosen fresh development start, role permissions, connection settings,
Developer Hub, and pgAdmin verification. [Moving the database to a dedicated
host](docs/POSTGRESQL_HOST_MOVE.md) has a separate procedure.

FORGE W1.3A Map Lab can be launched directly with:

```powershell
cargo run -p purgatory-map-lab
```

It previews the shared compiler's canonical Tiled map output; the game client
does not parse TMX/TSX at runtime.

## Project map

Entries are Cargo workspace members except those marked **non-Cargo** (Python or browser/JS tools launched by Developer Hub or scripts; see the `members` list in [`Cargo.toml`](Cargo.toml)).

| Path | Role |
|---|---|
| `apps/client` | Native game client |
| `apps/server` | Headless authoritative server |
| `apps/auth` | Account service: register, login, refresh, signed session tokens (ADR-0079) |
| `apps/world_director` | World Director: channel list, channel change lease moves and tickets (ADR-0081) |
| `apps/dev_hub` | Developer Hub |
| `crates/common` | Shared primitives |
| `crates/simulation` | Authoritative gameplay simulation |
| `crates/protocol` | Client/server protocol |
| `crates/content` | Content definitions |
| `crates/persistence` | Character and account persistence |
| `crates/auth_token` | Ed25519 session token and channel ticket format, signing and verification |
| `crates/world_link` | Director link message types and client |
| `crates/skeleton` | Character skeleton and pose math |
| `crates/animation` | Animation runtime |
| `crates/character_presentation` | Shared Master V1 retarget and CPU skinning (client and Animation Lab) |
| `crates/dev_runtime` | Developer Hub orchestration |
| `tools/animation_lab` | Animation authoring/debug tool |
| `tools/map_lab` | Visual map compilation/calibration tool |
| `tools/Character part lab` | Character Lab authoring/conversion tool (**non-Cargo**: browser HTML/JS) |
| `tools/asset_slicer` | Asset slicing helper (**non-Cargo**: browser HTML/JS) |
| `tools/mob_lab` | Monster authoring / creature-manifest tool (**non-Cargo**: Python) |
| `tools/item_lab` | Item presentation, metadata, icons, and drop-source inspection (**non-Cargo**: Python) |
| `tools/npc_lab` | NPC authoring/test tool (**non-Cargo**: Python) |
| `tools/bot_client` | Headless load-testing client |
| `tools/content_validator` | Content validation |

## Development notes

- Default client builds include development diagnostics and the in-window debug overlay.
- **Backquote / `~`** toggles the debug overlay.
- The client starts on the Connection Frontend and does not auto-connect in normal development builds.
- Default local server address: `127.0.0.1:5001`.
- Game persistence is PostgreSQL only. There is no file-backed character database and no import of old `identity.json` or `char_*.json` saves. The Windows procedure is [`docs/POSTGRESQL_LOCAL_RUN.md`](docs/POSTGRESQL_LOCAL_RUN.md).
- Developer Hub creates the local `Purgatory_dev` database, asks for the first development username, then Start Server. The normal client enters that username and reaches an empty character roster. An unknown username is rejected before a session is admitted. This username is a development allowlist, not a password.
- Normal server startup only connects to an already initialized database. It does not create, reset, or migrate it. A missing URL, missing database, wrong deployment identity, or failed connection stops startup.
- Moving the database to another host keeps the committed rows when that database is already initialized. See [`docs/POSTGRESQL_HOST_MOVE.md`](docs/POSTGRESQL_HOST_MOVE.md). Do not copy development characters into a released database.
- `Graphic/` is not a general runtime asset scan. Visual assets are integrated deliberately through the relevant runtime paths.

### Core controls

| Input | Action |
|---|---|
| `A` / Left | Move left |
| `D` / Right | Move right |
| `S` / Down | Hold down |
| Space | Jump |
| Down + Jump | Drop through OneWay platform |
| `E` | Generic interact |
| Up Arrow | Activate portal |
| `J` | Basic Strike |
| Left / Right Shift | Dash (when granted) |
| `~` | Toggle debug overlay |

## Branch & version policy

Authoritative detail: [`docs/VERSIONING.md`](docs/VERSIONING.md) and ADR-0074.

- `DEV` is the active development branch. Start feature/fix work from `DEV` and merge back into `DEV`.
- `master` is PROD: the latest stable cut, advanced only by merging from `DEV` when accepted.
- `master` trails `DEV` between stable cuts; it is not assumed to match `DEV`.
- Root `VERSION` is the human-facing `MAJOR.MINOR.PATCH` label (currently `13.1.1`), shared by client and server builds. **MAJOR** = development Phase; **MINOR** = scoped Phase milestone; **PATCH** = in-minor progress/fixes. Phase 13’s DEV baseline remains `13.0.0`.
- Bump `VERSION` for capability merges, contract changes, important observable fixes, and PROD cuts — not for docs-only, formatting-only, or one-line mechanical edits. Opening a new Phase (**MAJOR**) needs an explicit owner decision.
- Feature/fix/salvage branches are temporary. Delete them after useful work is on `DEV` or explicitly rejected.
- Cargo package `version` fields remain technical SemVer (`0.1.0`) and stay independent of the human-facing label. Wire `PROTOCOL_VERSION` and Animation Lab `tools/animation_lab/VERSION` are independent of both.


Select a local quality gate by topic. For example, run `./scripts/check.ps1 character` for character presentation or `./scripts/check.sh character-lab` for Character Lab. Use `--list` for all topics, `--plan` to preview a selection, and `full` for integration. The Developer Hub exposes the same profiles under **Quality Gate**. See [Test gates](docs/TEST_GATES.md) for coverage and prerequisites.

## Important docs

| Document | Purpose |
|---|---|
| [`PHASE`](PHASE) | Exact current gameplay phase |
| [`docs/ROADMAP.md`](docs/ROADMAP.md) | Development roadmap and active parallel tracks |
| [`docs/PURGATORY_PROJECT_CONTEXT.md`](docs/PURGATORY_PROJECT_CONTEXT.md) | Durable AI/development reasoning doctrine; never a substitute for current repo evidence |
| [`docs/PROJECT_ENGINEERING_NOTES.md`](docs/PROJECT_ENGINEERING_NOTES.md) | Engineering context, manual observations, rejected hypotheses, tool constraints and deferred polish |
| [`docs/QUALITY.md`](docs/QUALITY.md) | Repository quality, ownership and refactoring policy |
| [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) | System architecture |
| [`docs/MULTIPLAYER_ENGINEERING_STANDARDS.md`](docs/MULTIPLAYER_ENGINEERING_STANDARDS.md) | Multiplayer ownership, failure, and verification expectations |
| [`docs/DECISIONS.md`](docs/DECISIONS.md) | Architecture Decision Records (ADRs) and frozen decisions |
| [`docs/PROTOCOL.md`](docs/PROTOCOL.md) | Network protocol contract |
| [`docs/TEST_GATES.md`](docs/TEST_GATES.md) | Validation and test gates |
| [`docs/PERFORMANCE_BUDGETS.md`](docs/PERFORMANCE_BUDGETS.md) | Performance budgets |
| [`docs/CONTENT_PIPELINE.md`](docs/CONTENT_PIPELINE.md) | Content pipeline |
| [`docs/POSTGRESQL_LOCAL_RUN.md`](docs/POSTGRESQL_LOCAL_RUN.md) | Local PostgreSQL setup, first run, and pgAdmin checks |
| [`docs/POSTGRESQL_HOST_MOVE.md`](docs/POSTGRESQL_HOST_MOVE.md) | Planned move to a dedicated or managed database host |
| [`docs/NPC_DIALOGUE_RUNTIME.md`](docs/NPC_DIALOGUE_RUNTIME.md) | Current NPC dialogue runtime, ownership and operation |
| [`docs/CHARACTER_ANIMATION_ARCHITECTURE.md`](docs/CHARACTER_ANIMATION_ARCHITECTURE.md) | Character animation architecture |
| [`docs/dev-tools/README.md`](docs/dev-tools/README.md) | Developer tooling details |

## Requirements

- Rust stable via `rustup` — see [`rust-toolchain.toml`](rust-toolchain.toml)
- `rustfmt`
- `clippy`
- Windows is the primary development host; macOS also works (see [macOS](#macos))

---

**Rule of thumb:** if information is historical, phase-specific, architectural, or operationally detailed, it belongs in `docs/`, not in this README.
