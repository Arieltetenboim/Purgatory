# Developer Hub splash assets

Production PNGs used by `tools/dev/hub_splash.ps1` before the Hub binary exists.

Source pack: branch `assets/devhub-splash-pack` (`asset-delivery/devhub-splash/`), restored via `Restore-SplashPack.ps1`. Do not commit transport fragments. Brand slot currently loads `Graphic/frontend/LOGO.png` (black keyed) as a placeholder until a dedicated splash logo is delivered. Runtime text, state medallion, determinate progress fill (bootstrap milestones + cargo artifacts), and controls are drawn dynamically onto a borderless canvas with PNG alpha. Splash-pack art stays fixed. Missing artwork falls back to a solid charcoal panel.
