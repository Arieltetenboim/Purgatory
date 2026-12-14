# Requires: cargo, rustfmt, clippy
# Fails on the first failing command.
# HUB_GATE markers are a small stable contract consumed by Developer Hub UI.

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$ProjectRoot = Split-Path -Parent $PSScriptRoot
Set-Location -LiteralPath $ProjectRoot

function Invoke-GateStep {
    param(
        [Parameter(Mandatory = $true)]
        [string]$Id,
        [Parameter(Mandatory = $true)]
        [string]$Label,
        [Parameter(Mandatory = $true)]
        [string]$FilePath,
        [Parameter(Mandatory = $true)]
        [string[]]$ArgumentList
    )

    Write-Host "HUB_GATE|START|$Id|$Label"
    Write-Host ">> $FilePath $($ArgumentList -join ' ')"
    & $FilePath @ArgumentList
    if ($LASTEXITCODE -ne 0) {
        Write-Host "HUB_GATE|FAIL|$Id|$Label|exit=$LASTEXITCODE"
        exit $LASTEXITCODE
    }
    Write-Host "HUB_GATE|PASS|$Id|$Label"
}

$cargo = Get-Command cargo -ErrorAction Stop
$python = Get-Command py -ErrorAction SilentlyContinue
$pythonArgs = @("-3")
if ($null -eq $python) {
    $python = Get-Command python -ErrorAction Stop
    $pythonArgs = @()
}

Invoke-GateStep -Id "fmt" -Label "Format" -FilePath $cargo.Source -ArgumentList @("fmt", "--all", "--", "--check")
Invoke-GateStep -Id "check" -Label "Cargo Check" -FilePath $cargo.Source -ArgumentList @("check", "--locked", "--workspace")
Invoke-GateStep -Id "clippy" -Label "Clippy" -FilePath $cargo.Source -ArgumentList @("clippy", "--locked", "--workspace", "--all-targets", "--all-features", "--", "-D", "warnings")
Invoke-GateStep -Id "tests" -Label "Workspace Tests" -FilePath $cargo.Source -ArgumentList @("test", "--locked", "--workspace")
# Shipping builds drop the developer features (ADR-0060, ADR-0085). The
# shipping client is linted with warnings denied (all targets); its tests are
# not run (see scripts/check.sh).
Invoke-GateStep -Id "client-shipping" -Label "Shipping Client" -FilePath $cargo.Source -ArgumentList @("clippy", "--locked", "-p", "purgatory-client", "--no-default-features", "--all-targets", "--", "-D", "warnings")
Invoke-GateStep -Id "server-shipping" -Label "Shipping Server" -FilePath $cargo.Source -ArgumentList @("clippy", "--locked", "-p", "purgatory-server", "--no-default-features", "--all-targets", "--", "-D", "warnings")
Invoke-GateStep -Id "server-shipping-tests" -Label "Shipping Server Tests" -FilePath $cargo.Source -ArgumentList @("test", "--locked", "-p", "purgatory-server", "--no-default-features")
# Phase 2 (ADR-0079/0080): no development login, certificate or skip-verify in shipping builds.
Invoke-GateStep -Id "shipping-markers" -Label "Shipping Markers" -FilePath $python.Source -ArgumentList ($pythonArgs + @("scripts/check_shipping_markers.py"))
Invoke-GateStep -Id "mob-lab" -Label "Mob Lab Tests" -FilePath $python.Source -ArgumentList ($pythonArgs + @("-m", "unittest", "discover", "-s", ".\tools\mob_lab", "-p", "test_*.py"))
Invoke-GateStep -Id "item-lab" -Label "Item Lab Tests" -FilePath $python.Source -ArgumentList ($pythonArgs + @("-m", "unittest", "discover", "-s", ".\tools\item_lab", "-p", "test_*.py"))
Invoke-GateStep -Id "npc-lab" -Label "NPC Lab Tests" -FilePath $python.Source -ArgumentList ($pythonArgs + @("-m", "unittest", "discover", "-s", ".\tools\npc_lab", "-p", "test_*.py"))
Invoke-GateStep -Id "load-analyzer" -Label "Load Analyzer Test" -FilePath $python.Source -ArgumentList ($pythonArgs + @("-m", "unittest", "discover", "-s", ".\tools", "-p", "test_analyze_load_run.py"))
$node = Get-Command node -ErrorAction Stop
Invoke-GateStep -Id "authoring-chart" -Label "Shared drop chart" -FilePath $node.Source -ArgumentList @("tools/test_authoring_chart.mjs")
Invoke-GateStep -Id "asset-slicer" -Label "Asset Slicer Test" -FilePath $node.Source -ArgumentList @("tools/asset_slicer/asset_slicer_runtime.test.js")
Invoke-GateStep -Id "content" -Label "Content Validation" -FilePath $cargo.Source -ArgumentList @("run", "--locked", "-p", "purgatory-content-validator", "-q")

Write-Host "HUB_GATE|DONE|quality|Quality Gate"
Write-Host "PURGATORY quality gate OK"
