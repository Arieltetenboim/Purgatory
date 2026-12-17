# H1: two real-process scenarios on one disposable PostgreSQL cluster.
# valid waits 6-9s (outside the 5s cooldown) and must complete at least 10
# transfers. spam waits 2-4s and must be refused by that cooldown. The
# cooldown refusal stays a failure in valid. Neither scenario force-kills
# the world; --kill-channel remains the crash path inside channel_soak.sh.
# The database URL is never printed.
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
    & $bash 'scripts/channel_soak.sh' --scenario valid --hold-min 6s --hold-max 9s --duration 180s --bots 1 --channels 2 --prefix h1 --debug --scratch-database
    if ($LASTEXITCODE -ne 0) {
        throw "valid scenario exited $LASTEXITCODE"
    }
    & $bash 'scripts/channel_soak.sh' --scenario spam --hold-min 2s --hold-max 4s --duration 30s --bots 1 --channels 2 --prefix h1s --debug --no-build --scratch-database
    if ($LASTEXITCODE -ne 0) {
        throw "spam scenario exited $LASTEXITCODE"
    }
    & $bash 'scripts/channel_soak.sh' --scenario full --capacity 1 --hold-min 6s --hold-max 9s --duration 45s --bots 2 --channels 2 --prefix h1f --debug --no-build --scratch-database
    if ($LASTEXITCODE -ne 0) {
        throw "full scenario exited $LASTEXITCODE"
    }
    & $bash 'scripts/channel_soak.sh' --scenario orphan --hold-min 6s --hold-max 9s --duration 110s --bots 4 --channels 2 --prefix h1k --kill-channel 1 --kill-at 5 --debug --no-build --scratch-database
    if ($LASTEXITCODE -ne 0) {
        throw "orphan scenario exited $LASTEXITCODE"
    }
    & $bash 'scripts/channel_soak.sh' --scenario director --hold-min 6s --hold-max 9s --duration 70s --bots 1 --channels 2 --prefix h1d --restart-director 15 --debug --no-build --scratch-database
    if ($LASTEXITCODE -ne 0) {
        throw "director scenario exited $LASTEXITCODE"
    }
    & $bash 'scripts/channel_soak.sh' --scenario gate --hold-min 6s --hold-max 9s --duration 40s --bots 1 --channels 9 --prefix h1n --debug --no-build --scratch-database
    if ($LASTEXITCODE -ne 0) {
        throw "nine-channel scenario exited $LASTEXITCODE"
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
