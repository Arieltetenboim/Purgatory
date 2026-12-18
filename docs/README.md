# PURGATORY docs — current authority

Use the [roadmap](ROADMAP.md) on the branch you are reviewing. [Historical documents](HISTORY.md) are indexed by their preserved revision.

This directory contains both current contracts and historical development evidence.
Do not treat every old Phase report as a statement about current `master`.

## Current snapshot

- Root [`PHASE`](../PHASE) and [`VERSION`](../VERSION) describe the integrated revision.
- Phase 12 is formally closed for engineering; production readiness remains unverified ([final closeout](PHASE_12_FINAL_CLOSEOUT.md)).
- [Phase 13](PHASE_13_ENTRY.md) is active. World entry, presence, window interaction and basic chat precede Phase 14 character systems. Native acceptance of #159 remains open.
- PostgreSQL is the only game database.
- Item Lab V1, Mob Lab drop authoring, and runtime monster loot are integrated.
- The two CI jobs that regressed on 2026-10-03 were traced to tests depending on editable authored content. PR #127 isolated those fixtures; both canonical Quality and PostgreSQL jobs passed in run `37142280327`. The remaining Item Lab closure evidence is manual and stays explicit in [the Item Lab closeout audit](ITEM_LAB_CLOSEOUT_2026-10-03.md).

## Read these for “what is true now”

1. Root [`PHASE`](../PHASE) — exact gameplay-phase marker.
2. Root [`README.md`](../README.md) — short current project entry point.
3. [`ROADMAP.md`](ROADMAP.md) — current development sequence and open gates.
3b. [`VERSIONING.md`](VERSIONING.md) — `DEV` / `master` (PROD) branches and human-facing `VERSION` bumps.
4. [`ARCHITECTURE.md`](ARCHITECTURE.md) — current architecture.
5. [`DECISIONS.md`](DECISIONS.md) — accepted Architecture Decision Records (ADRs).
6. [`QUALITY.md`](QUALITY.md) — repository quality, testing, ownership, and refactoring policy.
7. [`TEST_GATES.md`](TEST_GATES.md) — validation evidence. Older entries keep the status that was true when they were recorded.
8. [`PERSISTENCE_AND_AUTHORING_CONTRACT.md`](PERSISTENCE_AND_AUTHORING_CONTRACT.md) — current saving/authoring boundary.
9. [`PHASE_12_POSTGRESQL_CONTINUITY_CONTRACT.md`](PHASE_12_POSTGRESQL_CONTINUITY_CONTRACT.md) and [`PHASE_12_FINAL_CLOSEOUT.md`](PHASE_12_FINAL_CLOSEOUT.md) — accepted continuity foundation and deferred verification.
9a. [`PHASE_13_ENTRY.md`](PHASE_13_ENTRY.md) — official active phase scope, evidence and acceptance boundary.
9b. [World entry](PHASE_13_2_WORLD_ENTRY.md) — service boundaries and recovery contracts.
9c. [Acceptance matrix](PHASE_13_ACCEPTANCE.md) — observable checks and evidence for the integrated candidate.
9d. [Phase 14 character design](PHASE_13_CHARACTER_SYSTEMS.md) — preserved design decisions and unresolved formulas.
10. [`WIKI.md`](WIKI.md) — compact orientation only; it deliberately does not replace the sources above.
11. [`MMO_OVERHAUL_PROGRESS.md`](MMO_OVERHAUL_PROGRESS.md) — MMO overhaul on `feat/mmo-overhaul`: phase status, gate results, open questions. The plan it follows is [`PURGATORY_MMO_OVERHAUL_PLAN.md`](PURGATORY_MMO_OVERHAUL_PLAN.md) (dated status note at the top; the text below it is the 2026-12-11 plan) and the review behind it is [`PURGATORY_REVIEW_2026-12-11.md`](PURGATORY_REVIEW_2026-12-11.md); both are dated reference documents.

An **ADR (Architecture Decision Record)** records an important architectural decision and its rationale.

## Historical/reference documents

Phase reports, old plans, acceptance matrices, archived branch material, and dated research documents are evidence of what was implemented, tested, or believed at that time. They are intentionally **not rewritten** to pretend later decisions were already known.

Examples include:

- `PHASE_*_REPORT.md`
- older `PHASE_*_PLAN.md` documents
- dated verification/acceptance records
- [Archived branch material](HISTORY.md#branch-archive)
- the root `PURGATORY_CURSOR_MASTER_EXECUTION_PLAN.md`

When historical text conflicts with the current snapshot, current code/tests and the canonical documents above win.

## Evidence order

For a current claim, prefer:

1. reproducible runtime behavior
2. current tests
3. current code
4. current canonical docs / ADRs
5. recent relevant Git history
6. historical reports
7. conversation memory or assumptions

If a fact cannot be established from those sources, report it as unknown rather than filling the gap.

## Documentation update rule

- Update current-state documents when behavior or policy changes.
- Preserve historical reports unless correcting an actual factual/typographical error in that historical record.
- Do not copy the same mutable status into many files.
- Put durable architecture in `ARCHITECTURE.md` / `DECISIONS.md`, current sequencing in `ROADMAP.md`, and test evidence in `TEST_GATES.md`.
- Keep this index and `WIKI.md` small.

## Salvage note (PRs #128 / #129 — not merged)

Still-true practices carried onto the integration line without merging those PRs:

- **Carried from #128 intent:** keep current authority separate from historical phase prose; prefer live `PHASE` / `VERSION` / `PROTOCOL.md` over hardcoded markers in orientation pages; evidence order above; Item Lab closeout remains manual/explicit.
- **Already present before salvage:** `ARCHITECTURE.md` current-state banner; this index’s evidence order and historical/reference rule; Phase 13 status on `ROADMAP.md` / root `PHASE`.
- **Dropped from #128:** hardcoded `12.12C` / `0.12.A` / protocol-at-time-of-writing rewrites (they were already stale).
- **Rejected in the original #129 review:** mass deletion of `docs/` into the GitHub Wiki and compatibility-redirect-only tree. Repository docs remain the durable source of truth; `WIKI.md` stays a compact orientation pointer.
