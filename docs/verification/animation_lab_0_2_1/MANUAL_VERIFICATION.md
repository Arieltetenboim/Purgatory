# Animation Lab 0.2.1 — interaction verification

Root cause of 0.2.0 failure (confirmed):

1. Gizmo hit-test ran at `drag_started` pointer position after egui’s drag threshold, often missing the thin rotate ring / axis handles.
2. Select mode drew a blue circle that looked like an active transform gizmo; Rotate/Translate were not obvious.

Repair: `resolve_gizmo_press` uses press origin; Select draws no transform halo; Rotate/Translate gizmos are labeled and thicker.

## Pointer interaction log

- Layout: **confirmed** via window captures — timeline sits in the central column between left clips and right inspector; Copy Keys / Paste Keys / Copy Pose labels visible.
- Title: `PURGATORY Animation Lab 0.2.1`.
- Automated OS-level mouse driving did **not** reliably switch tools or produce history entries in this environment (focus/hit targeting inconclusive).
- **Owner pointer verification is still required** for: ring rotate, axis/free translate, Facing Left, zoom, Shift/Ctrl/Esc/Undo, pose copy/paste cycle.
- Focused regression unit test: `gizmo_hit_uses_press_origin_not_post_threshold_drag_pos` (+ translate axis press survival).
