# Art-First Anatomy V1 — Measurement Comparison

Date: 2026-12-04  
Branch: `character/art-first-anatomy-v1`  
PPU (manifest): **600** px / presentation unit

## Sources

| Source | Role |
|---|---|
| `reference/approved_clothed_chibi_beside_mannequin.png` | Owner-approved clothed proportions and silhouette |
| `authoring/full_body_v1/owner_modular_source.png` | Identity, clothing, hair, equipment |
| `authoring/full_body_v1/full_body_connections_v1.png` | Connected anatomical body + bare feet |
| `authoring/full_body_v1/manifest.json` | Crop rectangles and per-asset landmarks |

## Observable vs inferred

Directly observable (crop-local landmarks in `manifest.json`):

- Head size (190×180), neck landmark on head and torso
- Shoulder near/far on torso, waist on torso/pelvis
- Hip near/far on pelvis
- Arm shoulder / elbow / wrist (near and far)
- Leg hip / knee / ankle (near and far)
- Hand and foot wrist/ankle pivots

Inferred / occluded:

- Exact cervical length under the jaw (partially covered by head mass)
- Far-limb depth foreshortening magnitude (3/4 projection)
- Internal joint centers under soft overlapping paint (landmarks are painted joint centers, not bone medulla)

Perspective: authored RIGHT three-quarter. Near limbs sit slightly toward −X; far limbs toward +X. Far arm shows inner elbow intentionally.

## Segment lengths (art, near side)

| Segment | Source | px | wu @ 600 |
|---|---|---:|---:|
| Head height | `base_head` | 180 | 0.3000 |
| Head width | `base_head` | 190 | 0.3167 |
| Torso neck→waist | `base_torso` | 155 | 0.2583 |
| Shoulder width | torso landmarks | 107 | 0.1783 |
| Pelvis height | `base_pelvis` | 100 | 0.1667 |
| Hip width | pelvis landmarks | 61 | 0.1017 |
| Upper arm (shoulder→elbow) | `arm_near` | 73.7 | 0.1228 |
| Forearm (elbow→wrist) | `arm_near` | 79.5 | 0.1325 |
| Thigh (hip→knee) | `leg_near` | 84.0 | 0.1400 |
| Shin (knee→ankle) | `leg_near` | 100.0 | 0.1667 |
| Hand (near) | `hand_near` | 93×82 | 0.155×0.137 |
| Foot (near) | `foot_near` | 114×108 | 0.190×0.180 |

Assembled modular silhouette (left figure, opaque bbox): ≈268×600 px (sheet space; not a second PPU).

## Current Humanoid v0 bind (before)

| Bind | Local T | Length used as |
|---|---|---|
| `BIND_PELVIS` | (0, 0.42) | root→pelvis height |
| `BIND_TORSO` | (0, 0.23) | pelvis→torso |
| `BIND_HEAD` | (0, 0.20) | torso→head |
| `BIND_LOWER_ARM_*` | (0, −0.22) | upper-arm span |
| `BIND_HAND_*` | (0, −0.10) | forearm span |
| `BIND_LOWER_LEG_*` | (0, −0.20) | thigh span |
| `BIND_FOOT_*` | (0, −0.18) | shin span |
| Shoulder X | −0.10 / +0.08 | near/far |
| Hip X | −0.06 / +0.04 | near/far |

Plant check (before): hip≈0.38, knee≈0.18, ankle≈0.00 under bind.

## Comparison (art − before)

| Quantity | Art wu | Before wu | Delta | Notes |
|---|---:|---:|---:|---|
| Upper arm | 0.123 | 0.220 | −0.097 | Arms too long on prior rig |
| Forearm | 0.133 | 0.100 | +0.033 | Forearm was short vs art |
| Thigh | 0.140 | 0.200 | −0.060 | Legs too long |
| Shin | 0.167 | 0.180 | −0.013 | Close |
| Shoulder width | 0.178 | 0.180 | −0.002 | Already close |
| Hip width | 0.102 | 0.100 | +0.002 | Already close |
| Plant height (hip_off+thigh+shin) | 0.347 | 0.420 | −0.073 | Prior pelvis too tall for art legs |

Root cause supported by measurement: prior bind was a readable temporary mannequin, not the approved chibi proportions. Stretching short art limbs onto long bones produced structural mismatch that per-sprite offsets cannot honestly fix.

## Dependency inspection (before retune)

- Animation clips primarily key **rotations**. Unkeyed bones keep bind translations → limb length retune takes effect.
- Standing locomotion keys absolute `pelvis.ty` ≈ 0.40 (`a3_idle`, `a3_move`, bounce in `a3_run`, etc.). Those values must track the new plant height.
- `ANCHOR_CROWN` / `ANCHOR_CHEST` derive from `BIND_HEAD` → update with head bind.
- `SLOT_REST_WEAPON` / `ANCHOR_GRIP` unchanged (hand-local).
- `CHARACTER_COLLISION_FOOT_OVERLAP` is presentation-only sole calibration; recalibrate after plant height + foot art fit.
- Gameplay collision AABB remains `PLAYER_HALF_EXTENTS` — not resized.

## Target bind (after)

Art lengths at manifest PPU with feet planted:

| Bind | Local T |
|---|---|
| `BIND_PELVIS` | (0, 0.37) |
| `BIND_TORSO` | (0, 0.20) |
| `BIND_HEAD` | (0, 0.20) |
| `BIND_UPPER_ARM_FRONT` | (−0.09, 0.06) |
| `BIND_LOWER_ARM_FRONT` | (0, −0.123) |
| `BIND_HAND_FRONT` | (0, −0.132) |
| `BIND_UPPER_ARM_BACK` | (0.09, 0.06) |
| `BIND_LOWER_ARM_BACK` | (0, −0.123) rot +0.50 |
| `BIND_HAND_BACK` | (0, −0.132) |
| `BIND_UPPER_LEG_FRONT` | (−0.05, −0.06) |
| `BIND_LOWER_LEG_FRONT` | (0, −0.140) |
| `BIND_FOOT_FRONT` | (0, −0.167) |
| `BIND_UPPER_LEG_BACK` | (0.05, −0.06) |
| `BIND_LOWER_LEG_BACK` | (0, −0.140) |
| `BIND_FOOT_BACK` | (0, −0.167) |

Topology, bone identities, and slots remain frozen.

Retune diagnosis and fit notes: [`ANATOMY_RETUNE_V1.md`](ANATOMY_RETUNE_V1.md).  
Connection convention and asset fitting: [`ANATOMY_CONNECTIONS_V1.md`](ANATOMY_CONNECTIONS_V1.md).
