# Developer Hub splash assets

Production PNGs used by `tools/dev/hub_splash.ps1` before the Hub binary exists.

Source pack: branch `assets/devhub-splash-pack` (`asset-delivery/devhub-splash/`), restored via `Restore-SplashPack.ps1`. Do not commit transport fragments. Runtime text, state medallion, progress fill, and controls are drawn dynamically onto a borderless canvas with PNG alpha (no WinForms button chrome). Art assets stay fixed; polish is placement/typography/contrast only. Missing artwork falls back to a solid charcoal panel.
