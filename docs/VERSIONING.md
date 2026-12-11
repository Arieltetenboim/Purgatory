# Versioning and release branches

## Branches

| Branch | Role |
|---|---|
| `DEV` | Active development line. Always the newest integrated work. Feature and fix branches start from `DEV` and merge back into `DEV`. |
| `master` (PROD) | Latest stable production checkpoint. Advanced only by merging from `DEV` when the owner accepts a stable cut. |

`master` moves only on a deliberate stable cut, so it normally lags `DEV`. Do not assume the two tips are equal; compare them with `git` when it matters.

Do not develop on `master`. Do not treat `DEVELOPMENT` as a live line; that old checkpoint name is retired in favor of `DEV` / `master`.

Temporary feature, fix, and salvage branches are deleted after their useful work is on `DEV` or explicitly rejected.

## Human-facing version

Root `VERSION` is the single human-facing game version for client and server builds in this workspace.

Current scheme: **`MAJOR.MINOR.PATCH`** (example: `12.0.0`).

- **MAJOR** — product era / phase family (Phase 12 → `12`).
- **MINOR** — accepted capability bundle or milestone on that era.
- **PATCH** — stable-cut polish, important fixes, or small accepted increments that still deserve a visible bump.

`purgatory_common::version()` reads this file. Cargo crate `version = "0.1.0"` fields stay technical SemVer for packages and are independent of the human-facing label. Wire `PROTOCOL_VERSION` is independent of both.

## When to bump `VERSION`

Bump when landing work on `DEV` that changes player-visible or operator-visible behavior, ships a capability milestone, or cuts a stable `master` promotion.

**Bump required**

- New gameplay, presentation, or tooling capability merged as a coherent unit
- Protocol-visible behavior change (usually with `PROTOCOL_VERSION` as well)
- Persistence / identity / authority contract change
- Stable cut from `DEV` → `master` when content differs from the previous PROD label
- Important bugfix that changes observable runtime behavior

**No bump**

- Comments, docs-only wording, or rule wording with no runtime change
- Test-only or formatting-only changes
- Tiny constant / typo / one-line mechanical edits that do not change behavior players or operators can notice
- Branch housekeeping and deletion

Default increment: **PATCH** for fixes and small accepted increments; **MINOR** for a capability bundle; **MAJOR** only with an explicit owner decision to open a new era.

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
