$ErrorActionPreference = "Stop"
& node (Join-Path $PSScriptRoot "quality-gates.mjs") @args
exit $LASTEXITCODE
