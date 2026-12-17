# H1 harness on one disposable PostgreSQL cluster.
# valid waits 6-9s and must complete at least 10 transfers.
# spam waits 2-4s and must be refused by the 5s cooldown.
# full uses capacity 1. orphan force-kills one channel.
# director restarts the Director across the notice band.
# nine starts nine channels. -From resumes at one scenario.
# The database URL is never printed.
param(
    [ValidateSet('valid', 'spam', 'full', 'orphan', 'director', 'nine')]
    [string]$From = 'valid'
)
$ErrorActionPreference = 'Stop'
$Root = Split-Path -Parent $PSScriptRoot
Set-Location $Root
$script:ClusterStarted = $false

function Stop-H1Cluster {
    if (-not $script:ClusterStarted) {
        return
    }
    & (Join-Path $Root 'scripts\isolated_postgres.ps1') -Action stop
}

$bash = 'C:\Program Files\Git\bin\bash.exe'
$psql = 'C:\Program Files\PostgreSQL\18\bin\psql.exe'
if (-not (Test-Path -LiteralPath $bash)) {
    throw "Git Bash not found at $bash"
}
if (-not (Test-Path -LiteralPath $psql)) {
    throw "psql not found at $psql"
}

$schema = 'p12a_h1_' + (Get-Date -Format 'yyyyMMddHHmmss')
$start = & (Join-Path $Root 'scripts\isolated_postgres.ps1') -Action start
$start | Where-Object { $_ -notlike 'url_file=*' } | ForEach-Object { Write-Output $_ }
$urlLine = @($start | Where-Object { $_ -like 'url_file=*' } | Select-Object -First 1)
if ($urlLine.Count -lt 1) {
    throw 'isolated postgres did not report a url file'
}
$urlFile = $urlLine[0].Substring('url_file='.Length).Trim()
$url = [System.IO.File]::ReadAllText($urlFile).Trim()
if ([string]::IsNullOrWhiteSpace($url)) {
    throw 'isolated postgres url file was empty'
}
$script:ClusterStarted = $true

$env:PURGATORY_DATABASE_URL = $url
$env:PURGATORY_TEST_DATABASE_URL = $url
$env:PURGATORY_DATABASE_SCHEMA = $schema
$env:PURGATORY_DEPLOYMENT_ID = $schema
$env:PSQL = $psql
$env:CARGO_NET_OFFLINE = 'true'

try {
    Write-Output "h1 schema=$schema"
    & $bash -c "python3 scripts/h1_evidence_rules.py --self-test"
    if ($LASTEXITCODE -ne 0) {
        throw "evidence self-test exited $LASTEXITCODE"
    }
    & cargo test --offline -p purgatory-server --test postgres_startup bootstrap_disposable_schema_for_channel_soak -- --ignored --exact
    if ($LASTEXITCODE -ne 0) {
        throw "schema bootstrap exited $LASTEXITCODE"
    }
    $ran = 0
    function Invoke-H1Step([string]$Name, [scriptblock]$Step) {
        $order = @('valid', 'spam', 'full', 'orphan', 'director', 'nine')
        if ([array]::IndexOf($order, $Name) -lt [array]::IndexOf($order, $From)) {
            return
        }
        & $Step
        if ($LASTEXITCODE -ne 0) {
            throw "$Name scenario exited $LASTEXITCODE"
        }
        $script:ran++
    }
    Invoke-H1Step 'valid' { & $bash 'scripts/channel_soak.sh' --scenario valid --hold-min 6s --hold-max 9s --duration 180s --bots 1 --channels 2 --prefix h1 --debug --scratch-database }
    Invoke-H1Step 'spam' { & $bash 'scripts/channel_soak.sh' --scenario spam --hold-min 2s --hold-max 4s --duration 30s --bots 1 --channels 2 --prefix h1s --debug --no-build --scratch-database }
    Invoke-H1Step 'full' { & $bash 'scripts/channel_soak.sh' --scenario full --capacity 1 --hold-min 6s --hold-max 9s --duration 45s --bots 2 --channels 2 --prefix h1f --debug --no-build --scratch-database }
    Invoke-H1Step 'orphan' { & $bash 'scripts/channel_soak.sh' --scenario orphan --hold-min 6s --hold-max 9s --duration 110s --bots 4 --channels 2 --prefix h1k --kill-channel 1 --kill-at 5 --debug --no-build --scratch-database }
    Invoke-H1Step 'director' { & $bash 'scripts/channel_soak.sh' --scenario director --hold-min 6s --hold-max 9s --duration 70s --bots 1 --channels 2 --prefix h1d --restart-director 15 --debug --no-build --scratch-database }
    Invoke-H1Step 'nine' { & $bash 'scripts/channel_soak.sh' --scenario gate --hold-min 6s --hold-max 9s --duration 40s --bots 1 --channels 9 --prefix h1n --debug --no-build --scratch-database }
    if ($script:ran -lt 1) {
        throw "no H1 scenario ran from $From"
    }
    Write-Output 'h1 harness scenarios passed'
}
finally {
    Stop-H1Cluster
    Remove-Item Env:PURGATORY_DATABASE_URL -ErrorAction SilentlyContinue
    Remove-Item Env:PURGATORY_TEST_DATABASE_URL -ErrorAction SilentlyContinue
    Remove-Item Env:PURGATORY_DATABASE_SCHEMA -ErrorAction SilentlyContinue
    Remove-Item Env:PURGATORY_DEPLOYMENT_ID -ErrorAction SilentlyContinue
}
