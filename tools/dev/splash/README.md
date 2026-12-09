# Developer Hub splash assets

Production PNGs used by `tools/dev/hub_splash.ps1` before the Hub binary exists.

Source pack: branch `assets/devhub-splash-pack` (`asset-delivery/devhub-splash/`), restored via `Restore-SplashPack.ps1`. Do not commit transport fragments. Brand wordmark: animated `purgatory_brand_logo.gif` (black keyed per frame; `purgatory_brand_logo.png` / `Graphic/frontend/LOGO.png` are static fallbacks). Runtime text, Activity Sigil overlay, determinate horizontal progress fill (bootstrap milestones + cargo artifacts), and controls are drawn dynamically onto a borderless canvas with PNG alpha. Splash-pack art stays fixed. Missing artwork falls back to a solid charcoal panel.

## Activity Sigil (canonical)

**Name:** Activity Sigil  
**Canonical asset:** `tools/dev/splash/assets/activity_sigil_base.png`  
**Purpose:** Reusable presentation-only activity indicator for PURGATORY tooling and future client surfaces. Not a gameplay, lore, faction, or world object.

### Layers

1. **Static artwork** — `activity_sigil_base.png` (square transparent PNG, fixed center). Never animate position, scale, rotation, aspect, or UVs.
2. **Procedural overlay** — host-drawn arc in the annular channel between the outer frame and the amber/red core. Same center as the static asset.

### Arc geometry (presentation parameters)

Normalized to rendered half-diameter (derived from the asset channel ≈ 0.42–0.60):

| Parameter | Default (launcher) |
|---|---|
| Radius | 0.51 |
| Stroke width | 0.085 |
| Indeterminate span | 78° |
| Revolution | 1.8 s / turn, elapsed-time based, clockwise |
| Direction origin | Top (12 o'clock), advancing clockwise |

Hosts may retune these for readability; they are not engine contracts.

### Presentation modes

| Mode | Behavior |
|---|---|
| **Idle** | Static emblem only (no arc). Documented for future consumers. |
| **Indeterminate** | Smooth rotating illuminated arc. Used by the Dev Hub launcher while bootstrap is active. |
| **Determinate** | Circular fill 0–1 from top, clockwise, from host-owned progress only. Documented; launcher keeps measurable progress on the horizontal trough. |
| **Success** | Stop activity animation; recognizable completion treatment. Documented for future consumers. |
| **Error** | Stop activity animation; recognizable mark that is not color-alone (launcher: center badge + `!`). |

The host owns status. The Activity Sigil only presents it.

### Future consumers

Reuse the same canonical asset path and the static/overlay contract. Each platform implements its own renderer (PowerShell GDI+, Rust client, etc.). Do not require shared executable rendering code, a new crate, or a cross-platform UI framework solely for this component.
