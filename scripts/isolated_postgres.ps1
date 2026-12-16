# Isolated throwaway PostgreSQL cluster for PURGATORY tests.
# PowerShell 5.1. Does not install a Windows service and does not touch
# the existing PostgreSQL data directory or port 5432.
param(
    [Parameter(Mandatory = $true)]
    [ValidateSet('start', 'status', 'stop')]
    [string]$Action
)

$ErrorActionPreference = 'Stop'
$Bin = 'C:\Program Files\PostgreSQL\18\bin'
$StatePath = Join-Path $env:TEMP 'purgatory-l3-active.txt'
$Database = 'purgatory_l3_isolated'
$DbUser = 'purgatory_l3'
$MarkerName = '.purgatory-isolated-cluster'
$MarkerText = 'purgatory-isolated-l3'

function Fail([string]$Message) {
    Write-Output "isolated_postgres: $Message"
    exit 1
}

function Assert-Safe([string]$Name, [int]$Port, [string]$DataDir) {
    if ($Port -eq 5432) {
        Fail 'refusing port 5432'
    }
    $reserved = @('purgatory_dev', 'postgres', 'template0', 'template1')
    if ($reserved -contains $Name.ToLowerInvariant()) {
        Fail "refusing database name $Name"
    }
    $full = [System.IO.Path]::GetFullPath($DataDir)
    $temp = [System.IO.Path]::GetFullPath($env:TEMP)
    if (-not $full.StartsWith($temp, [System.StringComparison]::OrdinalIgnoreCase)) {
        Fail 'data directory must stay under the user temp folder'
    }
    if ($full -match '\\PostgreSQL\\') {
        Fail 'refusing a path inside a PostgreSQL installation'
    }
}

function Read-State {
    if (-not (Test-Path -LiteralPath $StatePath)) {
        return $null
    }
    $state = @{}
    foreach ($line in Get-Content -LiteralPath $StatePath) {
        $parts = $line -split '=', 2
        if ($parts.Count -eq 2) {
            $state[$parts[0]] = $parts[1]
        }
    }
    return $state
}

function Test-PortFree([int]$Port) {
    $client = New-Object System.Net.Sockets.TcpClient
    try {
        $client.Connect('127.0.0.1', $Port)
        return $false
    } catch {
        return $true
    } finally {
        $client.Dispose()
    }
}

if (-not (Test-Path -LiteralPath (Join-Path $Bin 'initdb.exe'))) {
    Fail 'PostgreSQL 18 bin directory was not found'
}

if ($Action -eq 'status') {
    $state = Read-State
    if ($null -eq $state) {
        Write-Output 'state=absent'
        exit 0
    }
    Assert-Safe $state['database'] ([int]$state['port']) $state['data']
    $status = & (Join-Path $Bin 'pg_ctl.exe') status -D $state['data']
    Write-Output "state_file=$StatePath"
    Write-Output ("port=" + $state['port'])
    Write-Output ("database=" + $state['database'])
    Write-Output ("data=" + $state['data'])
    Write-Output ("url_file=" + (Join-Path $state['data'] 'connection.url'))
    if ($LASTEXITCODE -eq 0) {
        Write-Output 'state=running'
    } else {
        Write-Output 'state=stopped'
    }
    exit 0
}

if ($Action -eq 'stop') {
    $state = Read-State
    if ($null -eq $state) {
        Write-Output 'state=absent'
        exit 0
    }
    Assert-Safe $state['database'] ([int]$state['port']) $state['data']
    $marker = Join-Path $state['data'] $MarkerName
    if (-not (Test-Path -LiteralPath $marker)) {
        Fail 'refusing to delete a data directory this helper did not mark'
    }
    $mark = (Get-Content -LiteralPath $marker -Raw).Trim()
    if ($mark -ne $MarkerText) {
        Fail 'cluster marker does not match this helper'
    }
    $stopOut = Join-Path $env:TEMP 'purgatory-l3-pg-stop.out'
    $stopErr = Join-Path $env:TEMP 'purgatory-l3-pg-stop.err'
    Start-Process -FilePath (Join-Path $Bin 'pg_ctl.exe') -ArgumentList @('stop', '-D', $state['data'], '-m', 'fast', '-w') -Wait -WindowStyle Hidden -RedirectStandardOutput $stopOut -RedirectStandardError $stopErr | Out-Null
    Remove-Item -LiteralPath $state['data'] -Recurse -Force
    Remove-Item -LiteralPath $StatePath -Force
    Write-Output 'state=removed'
    exit 0
}

$existing = Read-State
if ($null -ne $existing) {
    $running = & (Join-Path $Bin 'pg_ctl.exe') status -D $existing['data']
    if ($LASTEXITCODE -eq 0) {
        Write-Output 'state=already-running'
        Write-Output ("port=" + $existing['port'])
        Write-Output ("database=" + $existing['database'])
        Write-Output ("data=" + $existing['data'])
        Write-Output ("url_file=" + (Join-Path $existing['data'] 'connection.url'))
        exit 0
    }
}

$port = 0
foreach ($candidate in 55432..55440) {
    if (Test-PortFree $candidate) {
        $port = $candidate
        break
    }
}
if ($port -eq 0) {
    Fail 'no free loopback port in 55432-55440'
}

$stamp = Get-Date -Format 'yyyyMMddHHmmss'
$data = Join-Path $env:TEMP ("purgatory-l3-pg-" + $stamp)
Assert-Safe $Database $port $data
if (Test-Path -LiteralPath $data) {
    Fail 'the temporary data directory already exists'
}

$rng = New-Object System.Security.Cryptography.RNGCryptoServiceProvider
$bytes = New-Object byte[] 16
$rng.GetBytes($bytes)
$secret = ([System.BitConverter]::ToString($bytes)).Replace('-', '').ToLowerInvariant()
$pwFile = Join-Path $env:TEMP ("purgatory-l3-pw-" + $stamp + ".txt")
try {
    Set-Content -LiteralPath $pwFile -Value $secret -NoNewline -Encoding Ascii
    & (Join-Path $Bin 'initdb.exe') -D $data -U $DbUser -A scram-sha-256 --pwfile=$pwFile --encoding=UTF8 --locale=C --no-sync
    if ($LASTEXITCODE -ne 0) {
        throw 'initdb failed'
    }
    Set-Content -LiteralPath (Join-Path $data $MarkerName) -Value $MarkerText -Encoding Ascii
    $log = Join-Path $data 'server.log'
    # pg_ctl -W does not return on this machine once the server is up, and
    # PowerShell 5.1 splits -ArgumentList on spaces. Start it and do not wait.
    $start = New-Object System.Diagnostics.ProcessStartInfo
    $start.FileName = Join-Path $Bin 'pg_ctl.exe'
    $start.Arguments = "start -D `"$data`" -l `"$log`" -W -o `"-p $port -h 127.0.0.1`""
    $start.UseShellExecute = $false
    $start.CreateNoWindow = $true
    [void][System.Diagnostics.Process]::Start($start)
    $ready = $false
    $deadline = (Get-Date).AddSeconds(30)
    while ((Get-Date) -lt $deadline) {
        & (Join-Path $Bin 'pg_isready.exe') -h 127.0.0.1 -p $port -q | Out-Null
        if ($LASTEXITCODE -eq 0) {
            $ready = $true
            break
        }
        Start-Sleep -Milliseconds 200
    }
    if (-not $ready) {
        throw 'the temporary server did not accept connections'
    }
    $env:PGPASSWORD = $secret
    & (Join-Path $Bin 'createdb.exe') -h 127.0.0.1 -p $port -U $DbUser $Database
    if ($LASTEXITCODE -ne 0) {
        throw 'createdb failed'
    }
    $probe = & (Join-Path $Bin 'psql.exe') -h 127.0.0.1 -p $port -U $DbUser -d $Database -tAc "SELECT current_database() || '|' || inet_server_port();"
    if ($LASTEXITCODE -ne 0) {
        throw 'identity probe failed'
    }
    $fields = ($probe | Out-String).Trim() -split '\|'
    if ($fields.Count -lt 2 -or $fields[0] -ne $Database -or [int]$fields[1] -ne $port) {
        throw 'cluster identity did not match the temporary target'
    }
    $url = "postgres://${DbUser}:${secret}@127.0.0.1:${port}/${Database}"
    Set-Content -LiteralPath (Join-Path $data 'connection.url') -Value $url -NoNewline -Encoding Ascii
    @(
        "data=$data",
        "port=$port",
        "database=$Database",
        "user=$DbUser"
    ) | Set-Content -LiteralPath $StatePath -Encoding Ascii
    Write-Output 'state=running'
    Write-Output "port=$port"
    Write-Output "database=$Database"
    Write-Output "data=$data"
    Write-Output ("url_file=" + (Join-Path $data 'connection.url'))
    Write-Output "current_database=$($fields[0])"
    Write-Output "server_port=$($fields[1])"
} catch {
    $message = $_.Exception.Message
    if ($secret -and $message.Contains($secret)) {
        $message = $message.Replace($secret, '[redacted]')
    }
    Write-Output "isolated_postgres: $message"
    if (Test-Path -LiteralPath $data) {
        $abortOut = Join-Path $env:TEMP 'purgatory-l3-pg-abort.out'
        $abortErr = Join-Path $env:TEMP 'purgatory-l3-pg-abort.err'
        Start-Process -FilePath (Join-Path $Bin 'pg_ctl.exe') -ArgumentList @('stop', '-D', $data, '-m', 'immediate', '-w') -Wait -WindowStyle Hidden -RedirectStandardOutput $abortOut -RedirectStandardError $abortErr | Out-Null
        Remove-Item -LiteralPath $data -Recurse -Force
    }
    exit 1
} finally {
    Remove-Item Env:PGPASSWORD -ErrorAction SilentlyContinue
    if (Test-Path -LiteralPath $pwFile) {
        Remove-Item -LiteralPath $pwFile -Force
    }
}
