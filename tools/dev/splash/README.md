# Developer Hub splash assets

Production PNGs used by `tools/dev/hub_splash.ps1` before the Hub binary exists.

Source pack: branch `assets/devhub-splash-pack` (`asset-delivery/devhub-splash/`), restored via `Restore-SplashPack.ps1`. Do not commit transport fragments. Brand wordmark: animated `purgatory_brand_logo.gif` (black keyed per frame; `purgatory_brand_logo.png` / `Graphic/frontend/LOGO.png` are static fallbacks). Runtime text, the Activity Sigil overlay, the horizontal progress fill, and controls are drawn dynamically onto a borderless canvas with PNG alpha (no WinForms button chrome). Splash-pack art stays fixed. Missing artwork falls back to a solid charcoal panel.

## Identity line

The footer reads `v<VERSION> · Phase <PHASE> · <git branch>`.

- `VERSION` and `PHASE` are the first lines of those files at the workspace root. The branch name does not replace `PHASE`. On `phase13/player-experience-foundation`, `PHASE` stays `12.closeout` until that phase is promoted.
- The branch is `git rev-parse --abbrev-ref HEAD`, or `detached` when that fails.
- Pure formatting lives in `splash_logic.ps1` (`Format-WorkspaceIdentityText`). Phase and branch are always present.

## Horizontal progress

The trough is determinate when `cargo tree -p purgatory-dev-hub --edges normal,build` returns a package count. Each JSON `compiler-artifact` counts a package once. The shown percent is `min(99, completed * 100 / total)` until `build-finished`, then 100. If the tree cannot be counted, the trough stays an indeterminate pulse and no percent is drawn.

## Activity Sigil (canonical)

**Name:** Activity Sigil  
**Canonical asset:** `tools/dev/splash/assets/activity_sigil_base.png`  
**Purpose:** Reusable presentation-only activity indicator for PURGATORY tooling and future client surfaces. Not a gameplay, lore, faction, or world object.

The host owns status. The Activity Sigil only presents it. Do not add a shared renderer crate or a cross-platform UI framework for this component. Each host draws it itself (today: PowerShell GDI+ in `hub_splash.ps1`; a future Rust client would do the same with this asset and these parameters).

### Layers

1. **Static artwork** — `activity_sigil_base.png` (square transparent PNG, fixed center). Never animate position, scale, rotation, aspect, or UVs.
2. **Procedural overlay** — host-drawn arc in the annular channel between the outer frame and the amber/red core. Same center as the static asset.

Launcher placement: center `(163, 288)`, diameter `74`, covering the circular well on `loading_panel.png`.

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
| **Indeterminate** | Smooth rotating illuminated arc. The Dev Hub launcher uses this while bootstrap is active. |
| **Determinate** | Circular fill 0–1 from the top, clockwise, from host-owned progress only. Documented for a future client. The launcher keeps measurable progress on the horizontal trough. |
| **Success** | Stop the activity animation; recognizable completion treatment. Documented for future consumers. The launcher closes the splash when the Hub signals ready. |
| **Error** | Stop the activity animation and draw a mark that is not color alone. The launcher draws a center badge plus `!` on build failure and after Cancel. |

### Launcher wiring

- Bootstrap in progress: Indeterminate arc.
- `Failed` (build error, launch error, or Cancel): Error mark. Cancel invalidates the in-flight attempt, stops the owned cargo or not-yet-ready Hub process, and leaves the splash on Retry. It does not start `purgatory-dev-hub.exe` after that.
- Decisions shared with tests: `tools/dev/splash/splash_logic.ps1`.
