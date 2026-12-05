# Anatomical Connections V1

Date: 2026-12-05  
Branch: `character/art-first-anatomy-v1`  
Follows [`ANATOMY_RETUNE_V1.md`](ANATOMY_RETUNE_V1.md). No second general bind retune.

## Connection convention

Shared owner: `apps/client/src/character_presentation/full_body.rs` (`connect` module) + SmoothChain landmarks in `manifest.json`.

| Field | Meaning |
|---|---|
| Parent landmark | SmoothChain shoulder/hip, elbow/knee, wrist/ankle rows |
| Child pivot | Rigid tip pivot in art pixels at PPU 600 |
| Local orientation | Child follows evaluated tip-bone rotation |
| Connection width | Opaque span at the parent tip row vs child cuff row |
| Overlap | Child pivot Y deepened past painted hollow openings so the chain shaft covers the tip cup |
| Boundary ownership | Outer silhouette: limb shaft; tip opening: covered, not faded |

## Diagnosed causes and fixes

| Site | Class | Measurement / evidence | Fix |
|---|---|---|---|
| Wrist↔hand | Insufficient overlap + hollow cuff art | Hand first opaque row ~7px wide; arm tip ~13px; pivot Y=10 left hollow cup exposed | `HAND_*` pivot Y → 24/26 |
| Ankle↔foot | Same | Foot cup at y≈4–10; leg tip tapers to 1px | `FOOT_*` pivot Y → 28; boots 24–26 |
| Bracer | Wrong pivot/bone pairing | Wrist landmark pinned to **elbow** bone → piece sat on upper arm | `BRACER` pivot `[34,10]` on `LOWER_ARM_FRONT` |
| SmoothChain landmarks | Global arc remap | `s/authored_total*posed_total` drifts mid/end when segment ratios differ | Segment-constrained mapping in `smooth_chain.rs` |
| Hair | Geometric fringe cut | Front 2401 px fragments; crown exposed | Head-silhouette split; front ~5882 px forehead locks |
| Vest↔trousers | Coverage gap | Weak vertical overlap at waist | Vest/trousers/chest/belt pivots deepened toward waist |

## SmoothChain landmark alignment

Mapping is per polyline segment (tip / upper / mid / lower / cuff). Shoulder/hip, elbow/knee, and wrist/ankle authored rows land on the posed joints. Mid-joint smoothstep half-width scales with the local posed mid span.

## Full-body diagnostics

When Full Body ≠ Legacy, the overlay exposes:

- Limb target (near/far arm/leg)
- Joint inspect + play/pause loop (selected limb only)
- Attachment landmarks, connection boundaries, isolate limb, wireframe, depth sample

Arm-only weighted-prototype controls remain for Legacy mode.

## Captures

Before (prior retune): `runtime_captures_v1/before_retune/`  
After connections pass: `runtime_captures_v1/full-body-v1/` (regenerated)

## Remaining artwork limits

- Far sleeve shading/wrinkles remain provisional in the source painting.
- Tip cups are painted openings; overlap covers them but does not invent new cuff pixels.
- If a tip still reads hollow at owner acceptance, the required correction is new illustrated cuff fill on that specific PNG — not procedural blur.
