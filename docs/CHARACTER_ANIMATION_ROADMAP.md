# Character animation roadmap

Status: **A0–A6 complete. A7.0 complete. A7.1 complete.** Do **not** start A7.2 until instructed. Root `PHASE` is independent of this track (do not change it here). **8E is complete; do not modify/reopen/extend it.** Not S3, not Slot construction. Do **not** mark global A7 complete.

Architecture: [`CHARACTER_ANIMATION_ARCHITECTURE.md`](CHARACTER_ANIMATION_ARCHITECTURE.md). Skeleton: [`CHARACTER_SKELETON_ARCHITECTURE.md`](CHARACTER_SKELETON_ARCHITECTURE.md), [`HUMANOID_RIG_SPEC.md`](HUMANOID_RIG_SPEC.md). Phase 8 presentation: [`PHASE_8D_REPORT.md`](https://github.com/Arieltetenboim/Purgatory/blob/d7ec48796fd62ec8623443918402b37eae458fe7/docs/PHASE_8D_REPORT.md).

Each slice is a stop boundary. Do not pre-build later slices.

This A-track **is** the animation implementation sequence. It supersedes skeleton-roadmap **S5–S7** as the place where clips, Idle, and Walk are built. Skeleton S3/S4/S8 remain separate.

## Out of all listed slices

Art, sprites, atlases, Character Lab, IK, mesh deformation, physics bones, Slot/draw-order animation, events / notify **dispatch**, root motion, Bezier/easing, additive animation, upper/lower-body masking, complex state machines, equipment attachment animation, production combat clips, server-side animation sampling, protocol bone or facing messages. **8E is complete; do not modify/reopen/extend it.**

Hub **launch** of Animation Lab is A7.0. The lab is not the game client Skeleton tab.

## Slices

### A0 — Documents / contracts — **complete**

### A1 — One bone / minimal keyframes — **complete**

### A2 — Clock + looping — **complete**

### A3 — Semantic activity → per-character playback — **complete**

### A4 — Jump/Fall + minimal transition smoothing — **complete**

### A5 — Attack/Hurt one-shot presentation — **complete**

### A6 — Data-driven `.anim` assets + Walk prototype — **complete**

Validated A6 v1 assets under `content/shared/animations/dev/`. Runtime still `include_str!`s those files. Markers are parsed, not dispatched. `root` is not keyed.

### A7.0 — Animation Lab Core — **complete**

Standalone eframe **Animation Lab** launched from Developer Hub (Content + Dashboard). Authors A6 `.anim` through parse / `AnimationClip::try_new` / `sample` / `evaluate`. New Clip, Open, Save, Save As. Visible bottom Timeline / Dope Sheet (time 0→duration, authored tracks, keys, playhead, reserved marker row). Direct rotation via an **edit transaction**. Command/history Undo/Redo + jump-to-history-point (promoted into A7.0; not deferred to A7.1). Fixed 0.01s key-time grid as a document rule. Authoring policy: `root` non-keyable; `tx`/`ty` add only on `pelvis` / `torso` / `head`. No notify dispatch. No hot reload (client rebuild to see in-game).

### A7.1 — Authoring QoL + Depth/Foreshortening — **complete**

Copy/paste (Ctrl+C/V) and Copy Pose / Paste Pose. Multi-select (Ctrl, Shift range, box select) with batch move/delete. Editor snapping (grid / existing key / marker; 0.01s storage unchanged). Facing Left preview (no asset rewrite). A→B transition preview (no state machine). Authored `depth_angle` channel (`depth` token) with shared `sample_and_project` runtime path. Clipboard / snap / mirror / transition / selection are editor state only.

Stop. Do not start A7.2 automatically.

### A7.2 — Curves + better interpolation — **not started**

Bezier / curve editor. Do not start from A7.1.

### Notify Runtime — **not started**

Dispatch reserved marker data. Not A7.1. After A7.2.

## Future pointers (not scheduled here)

| Topic | Owner when it happens |
|---|---|
| One-leg / Walk polish beyond A6 | Character Presentation + this runtime |
| Data-driven clips under `/assets` | Presentation assets; format unset |
| Many-instance cost | Measure; record in [`PERFORMANCE_BUDGETS.md`](PERFORMANCE_BUDGETS.md) |
| Combat hit frames / events | Gameplay + presentation (not clip-driven authority) |
| Paper Doll sprite foreshortening | Presentation; reuse authored `depth_angle` |

## Dependency sketch

```text
A0 docs/contracts          ← complete
A1 one bone sample + placeholder visual  ← complete
A2 clock + loop            ← complete
A3 semantic Idle/Move per-character playback  ← complete
A4 Jump/Fall + transition blend  ← complete
A5 Attack/Hurt one-shot presentation  ← complete
A6 .anim assets + Walk prototype  ← complete
A7.0 Animation Lab Core    ← complete
A7.1 Authoring QoL + depth ← complete
A7.2 Curves + interpolation
Notify Runtime
```

## Quality gate

A7.0 recorded: `./scripts/check.ps1` GREEN 2026-09-03. A7.1 recorded: `./scripts/check.ps1` (see [`TEST_GATES.md`](TEST_GATES.md) Gate A7.1). Visual Jump/Fall / depth motion after Save + client rebuild still needs owner confirmation. Do not start A7.2.

Animation Lab editor version is independent of the root game `VERSION`. Current declared label: **`0.4.3`** (`tools/animation_lab/VERSION`; policy in [`VERSIONING.md`](VERSIONING.md); changelog [`tools/animation_lab/CHANGELOG.md`](../tools/animation_lab/CHANGELOG.md)).

## Animation Lab product releases

Provisional product release targets for the standalone Animation Lab editor. These are **not** commitments to fixed scope or delivery dates, and they are **not** A-track slice boundaries (A7.2 Curves remains separately gated). Do not change root `PHASE` for editor-only work.

| Version | Development milestone | Status |
|---|---|---|
| 0.1.0 | Master V1 integration, shared presentation, Engine/Art Rig, anatomical alignment, independent editor versioning | **Verified** |
| 0.2.0 | Precision Authoring: Select/Rotate/Translate gizmos, numeric inspector, precision modifiers, Undo/Redo hardening, viewport navigation | **Shipped; owner acceptance failed** (mouse gizmo drag) |
| 0.2.1 | Interaction regression: press-origin gizmo capture, unambiguous gizmos, timeline layout between side panels, copy/paste discoverability | **Shipped** (owner pointer feel-check still recommended) |
| 0.3.0 | Timeline Authoring (partial): Paste Reversed | **Shipped** (early progress; full milestone in 0.4.0) |
| 0.4.0 | Timeline Authoring: Dope Sheet expansion, multi-keyframe editing polish, Auto Key, Copy/Paste Pose polish, Paste Reversed | **Shipped** |
| 0.4.1 | Timeline layout polish: full-width timeline under side columns, wrapped ASCII-safe toolbar | **Shipped** |
| 0.4.2 | Timeline toolbar icons: owner SVG pack wired into egui ImageButtons | **Shipped** |
| 0.4.3 | Show Sword preview overlay (Practice Sword on grip attachment) | **Shipped** |
| 0.5.0 | Motion Refinement: Onion Skin, loop/seam tools, improved interpolation controls | Planned |
| 0.6.0 | Advanced Authoring: Graph Editor, reusable pose library | Planned |
| Future | Inverse Kinematics, Paper Doll integration, advanced constraints where justified | Planned |
| 1.0.0 | Production-ready authoring milestone; maturity criteria to be defined explicitly | Planned |

### 0.1.0 — Master V1 + dual rig — **verified**

- **Objective:** Ship a Hub-launched Lab that authors A6 `.anim` with Master V1 Character preview and dual Engine/Art Rig overlays.
- **Planned capabilities:** Shared `purgatory-character-presentation` paint; Art Rig pick with engine-local writes; Facing Left preview; independent `tools/animation_lab/VERSION`.
- **Status:** Verified on `character/development-master-v1` (editor `0.1.0`).
- **Dependencies / limitations:** Runtime still consumes baked A6 assets; no hot reload; A7.2 curves not started.

### 0.2.0 — Precision Authoring — **shipped; owner acceptance failed**

- **Objective:** Make bone selection and transformation distinct, predictable viewport tools with precision editing and reliable history.
- **Planned capabilities:** Select / Rotate / Translate tools + gizmos; Shift fine / Ctrl snap; Esc cancel; numeric Transform inspector; viewport zoom/pan/frame; no-op transforms create neither keys nor undo entries; Art Rig translation through camera → facing → scale → retarget → parent inverse.
- **Status:** Shipped as editor `0.2.0`. Owner manual verification **failed**: mouse rotate/translate did not work; selection halo was mistaken for an active gizmo. Numeric inspector worked.
- **Dependencies / limitations:** Interaction repaired in 0.2.1.

### 0.2.1 — Interaction regression & layout — **verified**

- **Objective:** Restore real pointer gizmo manipulation and keep the timeline usable between side panels.
- **Planned capabilities:** Press-origin gizmo hit-test; unambiguous Rotate/Translate gizmos vs Select; central viewport+timeline column; stacked Channel Time/Value; discoverable copy/paste labels.
- **Status:** Editor `0.2.1`.
- **Dependencies / limitations:** Still requires owner feel-check of drag under Facing Left at multiple zooms.

### 0.3.0 — Timeline Authoring (partial) — **shipped**

- **Objective:** Begin multi-keyframe timeline workflows.
- **Delivered:** **Paste Reversed** (temporal reverse of clipboard selection).
- **Status:** Editor label `0.3.0`. Full Timeline Authoring milestone completed in `0.4.0`.

### 0.4.0 — Timeline Authoring — **shipped**

- **Objective:** Strengthen multi-keyframe timeline workflows into a predictable skeletal authoring workspace.
- **Delivered:** Dope Sheet track filters / collapse / sticky labels; multi-key selection and group timing; timeline zoom/pan/frame/prev-next; Auto Key ON/OFF with explicit Set Key; Copy Keys / Pose / Bone Pose / Paste / Paste Reversed; focused regression tests.
- **Status:** Editor label `0.4.0`. Distinguishes delivered version from earlier `0.3.0` partial progress.
- **Dependencies / limitations:** Builds on 0.2.1 tools; keep distinct from A7.2 Bezier curve editor unless explicitly merged by owner decision. Owner pointer feel-check of timeline zoom/pan and Auto Key OFF still recommended.

### 0.4.1 — Timeline layout polish — **shipped**

- **Objective:** Stop the right inspector from covering timeline controls; make dense toolbar text readable.
- **Delivered:** Manual upper-band side columns + full-width timeline beneath; wrapped ASCII-safe action groups with tooltips; column/timeline resize handles.
- **Status:** Editor label `0.4.1`.
- **Dependencies / limitations:** Icon-only toolbar delivered in `0.4.2`.

### 0.4.2 — Timeline toolbar icons — **shipped**

- **Objective:** Replace dense timeline action text with the owner-approved SVG icon pack.
- **Delivered:** Assets under `tools/animation_lab/assets/icons/`; `resvg` rasterization in `tools/animation_lab/src/icons.rs`; icon buttons with tooltips for playback / keys / clipboard / select / frame; track filters remain text.
- **Status:** Editor label `0.4.2`. Brief: [`docs/verification/animation_lab_icons/ICON_BRIEF.md`](verification/animation_lab_icons/ICON_BRIEF.md).
- **Dependencies / limitations:** Live Lab visual smoke of the icon toolbar remains useful after merge to `DEV`.

### 0.4.3 — Show Sword preview — **shipped**

- **Objective:** Author and visually validate combat clips with the equipped Practice Sword in the Lab preview.
- **Delivered:** Preview-only **Show Sword** toggle; Lab-local `practice_sword_proof` compose on `HAND_FRONT ∘ ANCHOR_GRIP` using client paper-doll artwork/calibration; draw after body/before skeleton overlays; Facing Left via shared `to_screen` mirror.
- **Status:** Editor label `0.4.3`.
- **Dependencies / limitations:** Preview-only; no equipment browser, combat, or `.anim` serialization. Owner visual smoke of Idle/Attack + Facing Left still recommended.

### 0.5.0 — Motion Refinement — **planned**

- **Objective:** Improve motion continuity and loop authoring.
- **Planned capabilities:** Onion Skin; loop/seam tools; improved interpolation controls (still short of a full graph editor).
- **Status:** Planned.
- **Dependencies / limitations:** May overlap A7.2 curve work; owner must choose sequencing.

### 0.6.0 — Advanced Authoring — **planned**

- **Objective:** Professional curve and pose reuse workflows.
- **Planned capabilities:** Graph Editor; reusable pose library.
- **Status:** Planned.
- **Dependencies / limitations:** Requires stable 0.4/0.5 timeline foundations.

### Future — **planned**

- **Objective:** Optional advanced posing systems when justified by content needs.
- **Planned capabilities:** IK; Paper Doll mesh bridge; advanced constraints.
- **Status:** Planned / not scheduled.
- **Dependencies / limitations:** Must not silently expand runtime animation contracts.

### 1.0.0 — Production-ready — **planned**

- **Objective:** Explicit maturity milestone for production character animation authoring.
- **Planned capabilities:** To be defined when approaching readiness (stability, content pipeline, documentation, acceptance suite).
- **Status:** Reserved label per [`VERSIONING.md`](VERSIONING.md).
- **Dependencies / limitations:** Criteria must be written before the bump.
