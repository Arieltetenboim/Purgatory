# Developer Hub splash assets

Production PNGs used by `tools/dev/hub_splash.ps1` before the Hub binary exists.

Source pack: branch `assets/devhub-splash-pack` (`asset-delivery/devhub-splash/`), restored via `Restore-SplashPack.ps1`. Do not commit transport fragments. Brand wordmark: animated `purgatory_brand_logo.gif` (black keyed per frame; `purgatory_brand_logo.png` / `Graphic/frontend/LOGO.png` are static fallbacks). Runtime text, state medallion, determinate progress fill (bootstrap milestones + cargo artifacts), and controls are drawn dynamically onto a borderless canvas with PNG alpha. Splash-pack art stays fixed. Missing artwork falls back to a solid charcoal panel.
