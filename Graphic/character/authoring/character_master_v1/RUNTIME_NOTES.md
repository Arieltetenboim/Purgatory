# Master V1 runtime probe notes

Branch: `character/development-master-v1`  
Hardware/build: Windows, NVIDIA GeForce RTX 4050 Laptop GPU, Vulkan, debug client test profile  
Capture: `cargo test -p purgatory-client capture_smooth_arm_frames -- --ignored`

## Presentation consolidation / ground alignment

- Development Master V1 is the **default** and only selectable character presentation.
- Retired Full-Body V1 appearances remain in code for shared SmoothChain tests; their exclusive capture shots are no longer maintained.
- `CHARACTER_COLLISION_FOOT_OVERLAP` recalibrated from `0.141` (Full-Body V1) to `0.008` for Master V1 sole ↔ AABB bottom at `1.15×` (tolerance `0.02` wu). Gameplay `PLAYER_HALF_EXTENTS` unchanged.
- Synthetic proof: `master_v1::tests::grounded_sole_aligns_with_collision_aabb_bottom`.

## Anatomical continuity (this pass)

**Proven root cause (torso–pelvis):** `base_torso` and `base_pelvis` shipped as rigid 4-vert quads with single-bone weights (`TORSO` / `PELVIS`). Under torso rotation the lower torso edge orbited the torso joint and separated from the pelvis. Owner = mesh weights / missing waist blend — not bind retarget, hierarchy evaluation, artwork overlap alone, or draw order.

**Fix:** at catalog load, densify `base_torso` into an 8-row strip and assign PELVIS↔TORSO smoothstep weights by art-bind height. Lower rows follow `PELVIS`; upper rows follow `TORSO`. No per-frame translation correction.

**Synthetic proof:** `master_v1::tests::torso_rotation_keeps_waist_on_pelvis` (35° torso twist keeps waist seam/overlap; chest still travels with `TORSO`).

**Numeric seam (art-space wu, torso bottom mid ↔ pelvis top mid):** rigid single-bone torso at 35° ≈ 0.128 with sideways drift; PELVIS-locked lower strip keeps the bind seam (≈ 0.095 vertical overlap distance, no sideways drift). Overlay diagnostic: `runtime_captures/master_torso_35_waist_diag.png` (cyan densified torso, yellow pelvis, red = old rigid outline).

### Interface inspection (Master V1)

| Interface | Method | Status |
|---|---|---|
| Torso–Pelvis | Weighted PELVIS↔TORSO densify | Fixed / covered by unit test + torso capture shots |
| Elbow (near/far) | Package LBS upper↔lower arm | Inspected: multi-bone weights present; 90° volume compression remains expected |
| Knee (near/far) | Package LBS thigh↔shin | Same as elbow |
| Wrist / Ankle | Rigid hand/foot on tip bones | Pivot-owned; small contour discontinuities from package remain |
| Head–Neck / Neck–Torso | Rigid head on `HEAD` (no neck bone) | Hierarchy-owned; not a demonstrated seam defect in this pass |
| Shoulder | Limb mesh vs torso cutout | Overlap/hierarchy; no shared torso–shoulder blend in package |
| Hip | Leg mesh vs pelvis cutout | Overlap/hierarchy; legs do not weight to `PELVIS` |
| Equipment / Paper Doll | — | Contract documented; equipment library not implemented here |

Do **not** read the torso–pelvis fix as full-body robustness. Unverified continuous motion at every interface still needs owner visual review across clips and both facings.

## Acceptance snapshot

- Neutral in-engine frame (`runtime_captures/master_neutral_right.png`) matches the offline mannequin silhouette at game preview scale: all 11 layers present, no missing limb, no stretched head, no broken pivots.
- Idle / walk / jump / attack and left facing all deform; 16-bone retarget drives every layer.
- Torso twist shots (`master_torso_35`, `master_torso_35_left`) exercise the waist blend.
- Existing Full-Body appearances remain selectable and unchanged.

## Cost (single character, 1×)

| Shot | verts | indices | deform_us | prepare_us |
|---|---:|---:|---:|---:|
| master_neutral_right (cold parse) | 1608 | 5580 | ~680 | ~33000 |
| master_neutral_left | 1608 | 5580 | ~590 | ~80 |
| master_elbow_90 | 1608 | 5580 | ~520 | ~70 |
| master_torso_35 | 1608 | 5580 | ~480 | ~50 |
| Full-Body Base reference (compare) | 660 | 3072 | ~150–250 | ~50–100 |

Cold prepare includes one-time `mesh.json` parse. Steady deform remains ~2–3× Full-Body SmoothChain cost at this density. One Master V1 character fits `MAX_MESH_VERTICES=2048`; a second concurrent Master V1 body would exceed the shared mesh budget. Densify adds 12 verts / 12 tris vs the rigid torso quad.

## Deviations vs offline package

- 90° elbow/knee show expected volume compression on continuous limb meshes (offline min signed-area ratio ~0.06 at 90° knee). Not hidden with fade/blur.
- Far-limb placement follows art bind. Engine `BIND_LOWER_ARM_BACK` rest rotation is now 0 (aligned with art); the retired P4.2 +0.50 peek no longer inverts Master V1 retarget deltas for absolute mild bends.
- Small wrist/ankle contour discontinuities from the offline package remain visible.
- Waist is intentionally reweighted beyond the offline rigid torso package so torso twist keeps anatomical contact.
- No multi-character Master V1 soak in this probe (budget note above).
- Dynamic draw-order crossing under depth projection was not re-audited beyond existing clip samples.

## How to select in game

DEV overlay → Skeleton → Character presentation → **DEV Master V1 candidate**.
