# Animation Lab changelog

Independent editor version for `purgatory-animation-lab`. See `docs/VERSIONING.md` (Authoring editor versions). This track is separate from the root game `VERSION`.

Product release roadmap (provisional targets): [`docs/CHARACTER_ANIMATION_ROADMAP.md`](../../docs/CHARACTER_ANIMATION_ROADMAP.md) — Animation Lab product releases.

## 0.4.3

Show Sword preview overlay for combat animation authoring.

- Preview-only **Show Sword** toggle (default OFF) draws the Practice Sword paper-doll on `HAND_FRONT ∘ ANCHOR_GRIP`
- Reuses client artwork/calibration (`equipment.debug.practice_sword.side`); does not dirty the `.anim` document
- Facing Left mirrors sword corners through the same preview camera path as other Lab overlays

## 0.4.2

Timeline toolbar icons from the owner-approved SVG pack.

- Load `tools/animation_lab/assets/icons/*.svg` via `resvg` into egui textures
- Replace dense ASCII timeline action buttons with icon buttons; tooltips keep labels and shortcuts
- Track filters remain text labels (excluded from the icon pack)
- Docs: `docs/verification/animation_lab_icons/ICON_BRIEF.md` updated for integration status

## 0.4.1

Timeline layout and toolbar readability repair.

- Manual window layout: files / preview / inspector only in the upper band; Timeline is a true full-width strip beneath (fixes inspector covering the dope sheet)
- Reorganize timeline actions into wrapped groups (Playback, Keys, Clipboard, Select/Tracks, Snap) with clearer labels and tooltips
- Replace symbol glyphs that rendered as empty boxes (`Prev/Next`, `*`-key marks, `[+/-]` collapse) with ASCII-safe labels
- Drag handles to resize side columns and timeline height

## 0.4.0

Timeline Authoring milestone complete.

- **Dope Sheet**: track filters (Animated / All / Selected), bone expand/collapse, authored-key channel markers, sticky channel labels during time zoom/pan
- **Keyframe selection**: single / Ctrl-toggle / Shift-range / Ctrl-box, Select All visible (Ctrl+A), clear selection on empty click; selection never mutates the document
- **Keyframe manipulation**: group drag with preserved relative timing, timeline snap, duplicate (Ctrl+D), copy/paste/delete, undo as one transaction; collisions refuse atomically
- **Timeline navigation**: horizontal zoom (wheel about pointer/playhead), Alt-drag pan, Frame All / Frame Selected, prev/next key (`,` / `.`), independent of viewport zoom and clip duration
- **Auto Key**: visible ON/OFF toggle; ON upserts on committed transforms; OFF previews via pending overrides until Set Key / Set Bone Keys; scrub/play/Esc discards pending; no parallel evaluator
- **Pose ops**: Copy Keys / Paste Keys / Copy Pose / Copy Bone Pose / Paste Pose / Paste Reversed (preserved from 0.3.0)

## 0.3.0

Early timeline-authoring progress (milestone completed in 0.4.0).

- **Paste Reversed**: paste clipboard with relative times flipped (`D − t`); values/channels/bones preserved; original clipboard unchanged; one undo entry; explicit errors on duration overflow / key collapse

## 0.2.1

Interaction regression repair and layout fixes after failed owner acceptance of 0.2.0.

- Capture gizmo handles at pointer-down / press origin (not post-threshold drag position)
- Make Select highlight distinct from Rotate/Translate gizmos; prompt to switch tools
- Keep timeline in the central column between side panels (no inspector overlap)
- Stack Channel Time / Value vertically; clearer Copy/Paste Keys/Pose labels and shortcuts

## 0.2.0

Precision Authoring Controls. **Owner manual acceptance failed** (viewport rotate/translate did not respond to mouse; selection halo looked like an active gizmo). Superseded by 0.2.1 for interaction.

- Select / Rotate / Translate viewport tools with toolbar + Q / W / E shortcuts
- Screen-space rotation ring and translate axis/free gizmos; only gizmo handles start transforms
- Shift fine adjustment and Ctrl 5° angle snap during drags (no retroactive rescale)
- Escape cancel; no-op / return-to-start drags create neither keys nor undo entries
- Transform inspector (degrees / tx / ty) with bind resets; authored vs evaluated labels
- Viewport wheel zoom, MMB / Alt+LMB pan, Frame Character / Reset View
- Full Art Rig translation pipeline (camera → facing → scale → retarget → parent inverse)
- Permanent Animation Lab product release roadmap section (0.1.0–1.0.0 + Future)

## 0.1.0

First declared Animation Lab editor version. Reflects current development maturity (A7.0–A7.1 authoring loop plus Master V1 Character preview).

- Standalone Hub-launched eframe authoring for A6 `.anim` assets
- Timeline / dope sheet, direct joint rotation, Undo/Redo
- A7.1 QoL: copy/paste, multi-select, snaps, facing preview, A→B transition preview, `depth_angle`
- Shared Master V1 Character paint via `purgatory-character-presentation`
- Dual Engine Rig / Art Rig overlays; Art Rig picking matches displayed presentation joints while authored transforms stay engine-local
