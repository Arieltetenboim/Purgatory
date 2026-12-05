# Art-Driven Rig Retune V1

Date: 2026-12-05  
Branch: `character/art-first-anatomy-v1`  
Canonical art: `manifest.json` landmarks at **600** px/wu; approved clothed/mannequin reference remains visual truth.

## Diagnosis (per discontinuity)

| Site | Class | Evidence | Fix |
|---|---|---|---|
| Hands / feet / head vs limbs | **Scale mismatch** | SmoothChain used PPU 600; rigid tips used 480 (1.25× oversized) | One shared `PPU = 600` for chain + rigid + core |
| Neck | **Skeletal spacing** | Torso neck landmark +0.140 wu; head neck −0.065 wu; prior `BIND_HEAD` 0.10 left ~0.105 wu gap | `BIND_HEAD = 0.20` |
| Shoulder sockets | **Skeletal spacing** | Torso `shoulder_*` at +0.057 wu; prior bind Y 0.10 floated sockets | `BIND_UPPER_ARM_*.ty = 0.06` |
| Waist | **Skeletal spacing** | Waist landmarks kiss at pelvis→torso ≈ 0.203; prior 0.22 left a paint gap; non-uniform 360/400 Y PPU was compensating | `BIND_TORSO = 0.20`; drop core Y stretch |
| Hips | **Attachment pivot / spacing** | Pelvis `hip_*` at −0.063 wu; prior −0.04 | `BIND_UPPER_LEG_*.ty = −0.06` |
| Wrist / ankle cuffs | **Insufficient overlap** | `CHAIN_CUFF_KEEP = 0.85` shortened authored cuffs under resized tips | `CHAIN_CUFF_KEEP = 1.0` |
| Source-art boundary | **None for this pass** | Crop rectangles and pixels unchanged | Preserved |

Not used: arbitrary per-sprite positional offsets.

## Plant / clips / collision presentation

- Plant: `0.06 + 0.140 + 0.167 = 0.367` → `BIND_PELVIS.ty = 0.37`
- Standing and pose `pelvis.ty` keys shifted +0.02 for compatibility only
- `CHARACTER_COLLISION_FOOT_OVERLAP` → `0.141` (sole shrinks with PPU 600; gameplay AABB unchanged)

## SmoothChain

All four limbs still use the shared `smooth_chain` 5×33 kernel (pre-bend unwrap + smoothstep mid-joint). No deformation-quality regression intended.

## Appearances

Base fit established first under unified scale + corrected binds. Cloth and Armored reuse the same pivots/PPU (equipment must not hide Base defects).

## Captures

- Before (pre-retune): `runtime_captures_v1/before_retune/`
- After: `runtime_captures_v1/` plus `target/anatomy_captures/full-body-v1/` including skeleton overlays and controlled elbow/knee flexion
