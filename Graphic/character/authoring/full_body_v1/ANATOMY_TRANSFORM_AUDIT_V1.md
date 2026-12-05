# Anatomical Attachment Transform Audit V1

Date: 2026-12-05  
Branch: `character/art-first-anatomy-v1`  
Inspected commit before audit: `f36e3e7` (VERSION 12.1.2)  
Follows [`ANATOMY_CONNECTIONS_V1.md`](ANATOMY_CONNECTIONS_V1.md). No BIND retune.

## Transform pipeline (verified)

For each rigid piece:

1. Source-art landmark / painted cup mid (PNG opaque geometry)
2. Local pixel → local world offset via pivot:  
   `[(px - pivot_x)/PPU, (pivot_y - py)/PPU] * preview_scale`
3. Bone translation + bone rotation (`WorldPose`)
4. Facing mirror about `ROOT` when `Facing::Left`
5. Painter submission (`DrawQuad` / `MeshSplice.before_quad`)

SmoothChain maps authored opaque midlines → shoulder/elbow/wrist (or hip/knee/ankle) bones with segment-constrained arc mapping. Topology remains 5×33.

**Authoritative calibration:** `manifest.json` → `runtime_fit` (mirrored by `full_body::connect` + `ChainSpec` landmarks). Do not invent a second asset framework.

## Measured errors (12.1.2 → root cause)

| Interface | Current error | Root cause | Correction |
|---|---|---|---|
| Wrist↔hand | Fist-interior pivots; wrist stump on PNG left; bind forearm −90° vs hand bone 0° | Wrong pivot class + missing local bind rotation | Geometric −90° then owner screen nudges on 2048×1152 → bone-local pivots `[20,33]` / `[29,46]`, local rot **−67.5°** / **−77.5°**; tip-then-chain overlap ~7 px |
| Ankle↔foot | Cup mid X≈40 vs lm/pivot X=55 (−15 px); foot drew after chain so opaque painted cup covered shaft | Lateral landmark error + wrong boundary ownership | Pivot `[40,14]` / `[39,14]`; leg ankle lm → opaque mid; foot then chain |
| Hair↔head | Hair canvas top 20 px below head top at equal PPU (`py` 118 vs 138); fringe split used that offset | Unvalidated shared pivot Y; geometric split on wrong alignment | `HAIR` pivot `[126,138]`; crown-aligned silhouette split |
| Diagnostics | Fixed 0.06×0.012 wu bands on joints only | Fabricated widths, no art transform | Joint + transformed cuff lip + measured width + orientation + displacement |
| Boots | Opening mid ≠ authored ankle lm | Same lateral class as bare feet | `[35,10]` / `[32,10]`; legitimate openings, shaft covers via painter |

Complete hair in front of head covers ~48% of lower-face head pixels after crown align — not acceptable. BACK/FRONT split retained with corrected alignment: FRONT = crown+forehead (head-local y≤128) + narrow sideburns; BACK = rear/side volume; lower-face overlap stays BACK (covered by skin).

## Painter-order contract

Rigid tip quad is submitted first; SmoothChain `before_quad` is after that tip so the shaft covers the **painted** hollow cup (dark opaque pixels, not alpha holes).

## Captures

- Audit assemblies: `runtime_captures_v1/audit/`
- Before: `runtime_captures_v1/before_connections/` and prior `full-body-v1/`
- After runtime: regenerate `runtime_captures_v1/full-body-v1/` on owner machine after rebuild

## Remaining limitations

- Far sleeve wrinkles remain provisional source painting.
- Painted cups still need the shaft overlap; no new illustrated cuff fill in this pass.
- Shoulder/pelvis silhouette polish depends on the opaque-midline chain fix; no unexplained offset stack added.
- Owner visual acceptance required before merge to `DEV`.
