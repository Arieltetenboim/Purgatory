# Animation Lab 0.4.0 — Timeline Authoring verification

## Environment

- Branch: `character/development-master-v1`
- Editor label: **0.4.0** (window title observed: `PURGATORY Animation Lab 0.4.0`)
- Launch: `cargo run -p purgatory-animation-lab --release`

## Screenshots

- `lab_timeline_overview.png` — three-column layout; Auto Key ON; timeline tools; empty dope sheet prompt
- `lab_timeline_controls.png` — cropped timeline toolbar (filters, Frame All/Sel, pose ops, snap)

## Automated coverage (session / document)

Executed via `cargo test -p purgatory-animation-lab --lib`:

- Multi-key selection non-mutating (`select_all_visible_and_clear_selection_are_non_mutating`)
- Group move relative timing + collision atomicity
- Auto Key ON writes / OFF pending until Set Key; scrub discards pending
- Duplicate selection single history entry
- Copy bone pose scope
- Prev/next key + frame extent
- Track filter / collapse
- Paste Reversed breathing example (existing + overflow)

Temporary synthetic clips only — production `.anim` assets not overwritten.

## Pointer / GUI interaction

Performed:

- Lab process started; title and chrome show `0.4.0`
- Window screenshot captured with Auto Key, Set Key, track filters, Frame All/Sel, Copy/Paste/Paste Reversed visible in the central timeline column

Not claimed from screenshots alone (owner feel-check still recommended):

- Live marquee / group-drag feel under zoomed timeline
- Wheel zoom centered on pointer vs playhead
- Alt-drag timeline pan
- Gizmo edit with Auto Key OFF → uncommitted badge → Set Key
- Save / reopen / play of a newly authored temp clip inside the GUI

## Result

Automated gate for the lab package: GREEN. Full workspace `./scripts/check.ps1` recorded in the implementation report.
