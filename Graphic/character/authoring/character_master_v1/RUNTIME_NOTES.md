# Master V1 runtime probe notes

Branch: `character/development-master-v1`  
Hardware/build: Windows, NVIDIA GeForce RTX 4050 Laptop GPU, Vulkan, debug client test profile  
Capture: `cargo test -p purgatory-client capture_smooth_arm_frames -- --ignored`

## Acceptance snapshot

- Neutral in-engine frame (`runtime_captures/master_neutral_right.png`) matches the offline mannequin silhouette at game preview scale: all 11 layers present, no missing limb, no stretched head, no broken pivots.
- Idle / walk / jump / attack and left facing all deform; 16-bone retarget drives every layer.
- Existing Full-Body appearances remain selectable and unchanged.

## Cost (single character, 1×)

| Shot | verts | indices | deform_us | prepare_us |
|---|---:|---:|---:|---:|
| master_neutral_right (cold parse) | 1596 | 5544 | 430 | 16379 |
| master_neutral_left | 1596 | 5544 | 413 | 50 |
| master_elbow_90 | 1596 | 5544 | 333 | 54 |
| master_walk_right | 1596 | 5544 | 309 | 38 |
| Full-Body Base reference (compare) | 660 | 3072 | ~120–150 | ~30–45 |

Cold prepare includes one-time `mesh.json` parse. Steady deform is ~2–3× Full-Body SmoothChain cost at this density. One Master V1 character fits `MAX_MESH_VERTICES=2048`; a second concurrent Master V1 body would exceed the shared mesh budget.

## Deviations vs offline package

- 90° elbow/knee show expected volume compression on continuous limb meshes (offline min signed-area ratio ~0.06 at 90° knee). Not hidden with fade/blur.
- Far-limb placement follows art bind (no engine far-forearm +0.50 rad rest twist on the candidate).
- Small wrist/ankle contour discontinuities from the offline package remain visible.
- No multi-character Master V1 soak in this probe (budget note above).
- Dynamic draw-order crossing under depth projection was not re-audited beyond existing clip samples.

## How to select in game

DEV overlay → Skeleton → Character presentation → **DEV Master V1 candidate**.
