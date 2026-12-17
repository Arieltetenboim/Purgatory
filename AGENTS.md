# AGENTS

This repository is **PURGATORY**: a custom-built native 2D side-scrolling MMORPG (Rust Cargo workspace: headless server, native client, shared crates, tools). Server-authoritative. Custom engine — not Unreal, Unity, Godot, or Bevy.

Repository **code and documentation** are authoritative. Do not invent project facts.

**MMO overhaul handoff:** on `feat/mmo-overhaul`, [`docs/PURGATORY_MMO_OVERHAUL_PLAN.md`](docs/PURGATORY_MMO_OVERHAUL_PLAN.md) is the authoritative plan. Read its §3 (how to work on this branch) before any overhaul task, take tasks from §6 one at a time, and stop on the triggers in §3.10. The L tasks (§6.L) may be taken freely; starting any §6.4–6.9 or §6.C task needs explicit owner instruction (`.cursor/rules/50-phase-boundaries.mdc`).

Permanent project rules: [`.cursor/rules/`](.cursor/rules/). Follow them. Do not copy them here.

Scoped workflows: [`.cursor/skills/`](.cursor/skills/) (`purgatory-implement`, `purgatory-review`).

## Documents (consult when relevant)

- `PURGATORY_CURSOR_MASTER_EXECUTION_PLAN.md` — master execution specification
- `docs/PURGATORY_PROJECT_CONTEXT.md` — durable development/AI reasoning doctrine; current repo evidence still wins
- `README.md` — workspace map, current status, how to run
- `docs/ARCHITECTURE.md` — structural rules and ownership
- `docs/DECISIONS.md` — Architecture Decision Records
- `docs/PROTOCOL.md` — wire protocol
- `docs/ROADMAP.md` — current phase order and status. Its approved scope supersedes historical stage numbering in the master plan.
- For Phase 13 read `docs/PHASE_13_ENTRY.md` and only the relevant rows of `docs/PHASE_13_ACCEPTANCE.md`. Keep Phase 14 mechanics separate from existing window behavior.
- `docs/TEST_GATES.md` — verification gates
- `docs/QUALITY.md` — repository quality policy
- `docs/PERFORMANCE_BUDGETS.md` — living performance budgets
- `docs/CONTENT_PIPELINE.md` — content authoring boundary
- `docs/MMO_OVERHAUL_PROGRESS.md` — MMO overhaul status and open questions; plan in `docs/PURGATORY_MMO_OVERHAUL_PLAN.md`, review in `docs/PURGATORY_REVIEW_2026-12-11.md`
- `docs/PERSISTENCE_AND_AUTHORING_CONTRACT.md` — saving rules for authored content and durable gameplay state
- `docs/MULTIPLAYER_ENGINEERING_STANDARDS.md` — multiplayer ownership, failure, and verification expectations from Phase 12 and Phase 13
- `docs/DIAGNOSTICS_ARCHITECTURE.md` — client debug/diagnostics split (D-track)
- root `PHASE` — current phase marker
- root `VERSION` / `docs/VERSIONING.md` — human-facing version and DEV/PROD branch policy

## Working expectations

- Inspect existing implementation, callers, and tests before modifying them.
- Honor the requested phase/sub-phase boundary. Do not start the next phase until instructed.
- Respect the project-defined quality gate (`./scripts/check.ps1` or `./scripts/check.sh`). Compiling is not completion.
- Changes that write authored content or durable gameplay state follow `docs/PERSISTENCE_AND_AUTHORING_CONTRACT.md` and include a Persistence Impact note. Do not copy that contract here.
- Surface architectural uncertainty rather than silently resolving it.


## Branch policy

- Start independent tasks on dedicated branches from current remote `DEV`; never implement directly on `DEV` or `master`.
- `DEV` is the newest verified integration line. Follow the mandatory [DEV integration gate](docs/VERSIONING.md#dev-integration-gate) and `.cursor/rules/60-versioning-and-branches.mdc`: synchronize, review, verify, document in a PR, obtain explicit owner merge authorization, and verify after merge.
- `master` is PROD. Only stable cuts from `DEV` advance it. The two tips may differ.
- Root `VERSION` is human-facing `MAJOR.MINOR.PATCH` (MAJOR = development Phase; see `docs/VERSIONING.md`). Bump it for meaningful code capability or observable fixes, not for trivial one-line or docs-only edits.
- Delete temporary feature/fix/salvage branches after their useful work is on `DEV` or intentionally rejected/superseded.
- Before deleting a divergent branch, prove its unique semantic changes are either present on `DEV` or intentionally rejected/superseded.
