# Versioning and release branches

## Branches

| Branch | Role |
|---|---|
| `DEV` | Active development line. Always the newest integrated work. Feature and fix branches start from `DEV` and merge back into `DEV`. |
| `master` (PROD) | Latest stable production checkpoint. Advanced only by merging from `DEV` when the owner accepts a stable cut. |

`master` trails `DEV` between stable cuts, so do not assume the two tips match.

Do not develop on `master`. Do not treat `DEVELOPMENT` as a live line; that old checkpoint name is retired in favor of `DEV` / `master`.

Temporary feature, fix, and salvage branches are deleted after their useful work is on `DEV` or explicitly rejected.

## DEV integration gate

This policy governs every feature, fix, improvement, or documentation branch targeting `DEV`. Cursor enforces the agent workflow through `.cursor/rules/60-versioning-and-branches.mdc`; GitHub PRs and CI provide the integration evidence.

### 1. Start and implement

- Inspect branch, commit, working tree and relevant local changes. Preserve unrelated work.
- Fetch current remote `DEV` and create a dedicated task branch from its tip. Do not implement directly on `DEV` or `master`.
- Define one bounded objective, acceptance criteria and affected contracts; use the existing owner and add meaningful regression tests where behavior changes.
- Run the smallest relevant checks first; expand proportionally as specified in [QUALITY.md](QUALITY.md) and [TEST_GATES.md](TEST_GATES.md).

### 2. Prepare the integration candidate

- Fetch remote `DEV` again and integrate its current state into the task branch (use a non-destructive merge by default for shared branches).
- Resolve conflicts deliberately, review the full task diff against current `DEV`, exclude unrelated changes and revalidate affected behavior.
- Record the tested head and base commit SHAs. If either changes, re-evaluate the diff and repeat affected validation; required CI must cover the final integration candidate.
- Before merge, run the canonical repository quality gate (`./scripts/check.ps1` or `./scripts/check.sh`) and require successful CI for both existing Quality Gate jobs: `PURGATORY quality gate` and `PostgreSQL 12A, 12B, and 12C tests`. Do not weaken or bypass checks to get a pass.
- Add applicable content validation, cross-system, protocol/persistence compatibility, migration, runtime/manual, visual and performance checks according to affected contracts. UI, animation, rendering and Lab changes require visual verification where the visible result changes. Automated GREEN alone does not establish those outcomes.

### 3. Document, review and authorize

- Commit and push the task branch; create or update a PR targeting `DEV` using [the PR template](../.github/pull_request_template.md).
- Record objective, root cause/reason, resulting behavior, affected owners/contracts, acceptance criteria, actual test evidence, known limitations, and compatibility/migration implications. Include Persistence Impact when required by the existing persistence/authoring contract.
- Update canonical documentation only when the change alters its owned facts or contracts; record durable architectural decisions in the existing ADR system. Routine task history belongs in Git and the PR, not duplicated reports.
- GREEN means all required acceptance criteria and verification passed. NOT GREEN means a requirement failed or is unmet. BLOCKED means required evidence cannot be obtained. A required skipped/unrun check is not a pass.
- READY FOR MERGE means GREEN, synchronized with current remote `DEV`, reviewed and documented, with no unresolved blocking findings. Explicit owner authorization is still required before merging the reviewed candidate. Material changes invalidate prior approval until reviewed and authorized again.
- Use the PR merge path only; never bypass branch protection, unresolved blocking findings or required CI. Recheck base/head and CI immediately before merge.

### 4. After authorized merge

- Fetch remote `DEV`; verify the PR merge, resulting commit and intended changes. Check post-merge CI and applicable smoke tests. Report pending or failed checks without claiming GREEN.
- Update linked Issues according to verified completion. Delete the task branch only after confirming no useful unintegrated changes remain.
- Report branch/commit, PR and merge status, root cause/reason, changed behavior/files, checks passed/failed/skipped/blocked, documentation and remaining risks.
- Promotion from `DEV` to `master` is a separate stable-cut decision requiring explicit owner approval and release validation.

### GitHub enforcement

Repository administrators should require PRs, successful required checks for both jobs above, up-to-date branches, resolved review conversations, and block force pushes and deletion on `DEV`. Do not require an additional human reviewer unless the owner has arranged one. Do not bypass these protections. If configuration is missing or inaccessible, disclose the gap and enforce the same pre-merge process manually until technical enforcement is active.

## Human-facing version

Root `VERSION` is the single human-facing game version for client and server builds in this workspace.

Current scheme: **`MAJOR.MINOR.PATCH`**.

| Component | Meaning |
|---|---|
| **MAJOR** | Development **Phase** family (Phase 13 → `13`). Owner-approved Phase transitions only. |
| **MINOR** | Sub-phase or scoped capability **milestone** within that Phase (for example a Stage close or named integration milestone). Do not invent a mapping for unapproved stages; do not retrospectively renumber historical evidence. |
| **PATCH** | Progress, fixes, and improvements within the current minor. |

`13.0.0` is the official **baseline** of Phase 13 on `DEV`, not a mark that Phase 13 is complete. Subsequent minors require explicitly scoped milestones. PROD (`master`) stays on its last stable cut until an explicit owner promotion.

`purgatory_common::version()` reads this file. Cargo crate `version = "0.1.0"` fields stay technical SemVer for packages and are independent of the human-facing label. Wire `PROTOCOL_VERSION` and standalone editor versions (for example Animation Lab) are independent of both.

## When to bump `VERSION`

Bump when landing work on `DEV` that changes player-visible or operator-visible behavior, ships a capability milestone, or cuts a stable `master` promotion.

**Bump required**

- New gameplay, presentation, or tooling capability merged as a coherent unit (**MINOR** when it is an explicitly scoped Phase milestone; otherwise **PATCH**)
- Protocol-visible behavior change (usually with `PROTOCOL_VERSION` as well)
- Persistence / identity / authority contract change
- Stable cut from `DEV` → `master` when content differs from the previous PROD label
- Important bug fix that changes observable runtime behavior (**PATCH**)
- Opening a new development Phase (**MAJOR**, explicit owner decision only)

**No bump**

- Comments, docs-only wording, or rule wording with no runtime change
- Test-only or formatting-only changes
- Tiny constant / typo / one-line mechanical edits that do not change behavior players or operators can notice
- Branch housekeeping and deletion

Default increment: **PATCH** for fixes and in-minor progress; **MINOR** for an explicitly scoped Phase milestone; **MAJOR** only with an explicit owner decision to open a new Phase.

Record the new value in root `VERSION`. Update status lines in `README.md` / `docs/ROADMAP.md` when those documents state the current version. Do not scatter duplicate version numbers into Cursor rules.

## Client / server display

The Connection Frontend login screen shows both:

- **Client** — this build’s `VERSION`
- **Server** — this build’s `VERSION` before a live Welcome; after Welcome, the server label carries the running server’s version string

Same-tree Hub launches therefore show matching client and server labels until a mismatched server binary is connected.

## Authoring editor versions

Standalone authoring tools (starting with Animation Lab) carry an **independent** human-facing editor version. That label is not the root game `VERSION` and must not be treated as a historical game release.

| Editor | Source of truth |
|---|---|
| Animation Lab | `tools/animation_lab/VERSION` (`MAJOR.MINOR.PATCH`), shown in the lab window title/chrome; notes in `tools/animation_lab/CHANGELOG.md` |

**First declared Animation Lab version is `0.1.0`.** Current Lab label is tracked in `tools/animation_lab/VERSION` (see product releases in [`CHARACTER_ANIMATION_ROADMAP.md`](CHARACTER_ANIMATION_ROADMAP.md)). Do not invent earlier Lab versions. Reserve **`1.0.0`** for a future explicitly defined maturity milestone.

**Bump the editor version** when landing delivered changes that affect that editor's functionality, UI, behavior, compatibility, or generated output — including relevant shared-dependency changes consumed by the editor.

**Do not bump** for documentation-only corrections (or comments/formatting/tests-only) that do not change editor behavior or output.

Cargo package SemVer for `purgatory-animation-lab` remains independent technical package metadata.
