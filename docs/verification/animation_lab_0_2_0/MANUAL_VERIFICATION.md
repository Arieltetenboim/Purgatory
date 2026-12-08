# Animation Lab 0.2.0 — manual verification notes

**Owner acceptance: FAILED.** Mouse rotate/translate did not work; selection blue circle was not an active gizmo. Fixed in **0.2.1**.

Branch: `character/development-master-v1`

## Previous gap (Art Rig × Facing Left)

Automated coverage added/confirmed:

- Art presentation translation round-trip both facings (`viewport::tests::art_presentation_translation_round_trip_both_facings`)
- `present` / `unpresent` + engine-local-from-art-world with rotated parent (`character_presentation`)
- Existing Art Rig pick vs engine joint tests

Live window launched via `cargo run -p purgatory-animation-lab` (title includes **0.2.0**). No Facing Left pick/drag defect found in the remapping path during this pass; authored values remain engine-local.

## Live window evidence

- Process title observed: `PURGATORY Animation Lab 0.2.0`
- Desktop capture: `desktop_capture.png` (shows Select/Rotate/Translate toolbar, Frame/Reset View, shortcut hints, Transform inspector)

## Interaction checklist

Proven by focused automated tests + launched window:

- Select vs transform separation (gizmo-only drag start in code; no joint-drag rotate)
- Angle wrap / fine / snap continuity unit tests
- Art Rig translation pipeline both facings + rotated parent
- No-op / return-to-start / unchanged numeric → no history
- Undo transaction semantics for rotate + translate

Still recommended for owner feel-check in the live window: ring/axis drag under Facing Left at multiple zooms, save/reopen, playback scrub.
