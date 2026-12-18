# Isolated throwaway PostgreSQL cluster for PURGATORY tests.
# PowerShell 5.1. Does not install a Windows service and does not touch
# the existing PostgreSQL data directory or port 5432.
param(
    [Parameter(Mandatory = $true)]
    [ValidateSet('start', 'status', 'stop', 'down', 'up')]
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
            $state[$parts[0].Trim()] = $parts[1].Trim()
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

function Get-PostmasterPid([string]$data) {
    $pidFile = Join-Path $data 'postmaster.pid'
    if (-not (Test-Path -LiteralPath $pidFile)) {
        return 0
    }
    $line = Get-Content -LiteralPath $pidFile -TotalCount 1
    $value = 0
    [void][int]::TryParse(([string]$line).Trim(), [ref]$value)
    return $value
}

function Test-ProcessAlive([int]$procId) {
    if ($procId -le 0) {
        return $false
    }
    return $null -ne (Get-Process -Id $procId -ErrorAction SilentlyContinue)
}

function Invoke-BoundedPgCtl([string]$arguments, [int]$timeoutMs) {
    $proc = Start-HelperPgCtl $arguments
    if (-not $proc.WaitForExit($timeoutMs)) {
        return $false
    }
    return ($proc.ExitCode -eq 0)
}

function Get-ProcessIdentity([int]$procId) {
    if ($procId -le 0) {
        return $null
    }
    $proc = Get-CimInstance Win32_Process -Filter ("ProcessId=" + $procId) -ErrorAction SilentlyContinue
    if ($null -eq $proc) {
        return $null
    }
    return [pscustomobject]@{
        Pid = [int]$proc.ProcessId
        Name = [string]$proc.Name
        Path = [string]$proc.ExecutablePath
        Created = $proc.CreationDate
    }
}

function Test-SameProcess($identity) {
    if ($null -eq $identity) {
        return $false
    }
    $proc = Get-CimInstance Win32_Process -Filter ("ProcessId=" + $identity.Pid) -ErrorAction SilentlyContinue
    if ($null -eq $proc) {
        return $false
    }
    if ([string]$proc.Name -ne $identity.Name) {
        return $false
    }
    if ([string]$proc.ExecutablePath -ne $identity.Path) {
        return $false
    }
    if ($null -eq $identity.Created -or $null -eq $proc.CreationDate) {
        return $false
    }
    return ($identity.Created.ToUniversalTime().Ticks -eq $proc.CreationDate.ToUniversalTime().Ticks)
}

function Test-LivePostmasterFile([string]$data) {
    $procId = Get-PostmasterPid $data
    if ($procId -le 0) {
        return $false
    }
    $proc = Get-CimInstance Win32_Process -Filter ("ProcessId=" + $procId) -ErrorAction SilentlyContinue
    if ($null -eq $proc) {
        return $false
    }
    return ([string]$proc.Name -eq 'postgres.exe')
}

function Test-PortAccepting([int]$port) {
    & (Join-Path $Bin 'pg_isready.exe') -h 127.0.0.1 -p $port -t 1 -q | Out-Null
    return ($LASTEXITCODE -eq 0)
}

function Start-HelperPgCtl([string]$arguments) {
    $info = New-Object System.Diagnostics.ProcessStartInfo
    $info.FileName = Join-Path $Bin 'pg_ctl.exe'
    $info.Arguments = $arguments
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.RedirectStandardOutput = $true
    $info.RedirectStandardError = $true
    $proc = New-Object System.Diagnostics.Process
    $proc.StartInfo = $info
    [void]$proc.Start()
    $null = $proc.BeginOutputReadLine()
    $null = $proc.BeginErrorReadLine()
    return $proc
}

# pg_ctl stop exits 1 when the PID file is already gone. That is not a
# running server. Shutdown is the recorded postgres process ending, the
# port refusing connections, and the PID file not naming a live postgres.
function Stop-RecordedPostmaster([string]$data, [int]$port, [int]$timeoutMs) {
    $owned = Get-PostmasterPid $data
    $identity = Get-ProcessIdentity $owned
    $pg = Start-HelperPgCtl ("stop -D `"" + $data + "`" -m fast -w")
    $deadline = [DateTime]::UtcNow.AddMilliseconds($timeoutMs)
    $same = $false
    $accepting = $false
    $down = $false
    while ($true) {
        $same = Test-SameProcess $identity
        $accepting = Test-PortAccepting $port
        $livePid = Test-LivePostmasterFile $data
        $down = ((-not $same) -and (-not $accepting) -and (-not $livePid))
        if ($down -or ([DateTime]::UtcNow -ge $deadline)) {
            break
        }
        Start-Sleep -Milliseconds 200
    }
    $pgExit = 'running'
    if ($pg.HasExited) {
        try {
            $null = $pg.WaitForExit()
            $pgExit = [string]$pg.ExitCode
        } catch {
            $pgExit = 'unreadable'
        }
    } else {
        try { $pg.Kill() } catch {}
        try { $null = $pg.WaitForExit(2000) } catch {}
    }
    return [pscustomobject]@{
        Down = [bool]$down
        Pid = $owned
        Alive = [bool]$same
        Accepting = [bool]$accepting
        PgExit = $pgExit
    }
}

function Write-StopTimeout($result) {
    Write-Output 'state=stop-timeout'
    Write-Output ("postmaster_pid=" + $result.Pid)
    Write-Output ("postmaster_alive=" + $result.Alive)
    Write-Output ("accepting=" + $result.Accepting)
    Write-Output ("pg_ctl_exit=" + $result.PgExit)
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
    $result = Stop-RecordedPostmaster $state['data'] ([int]$state['port']) 20000
    if (-not $result.Down) {
        Write-StopTimeout $result
        exit 1
    }
    Remove-Item -LiteralPath $state['data'] -Recurse -Force
    Remove-Item -LiteralPath $StatePath -Force
    Write-Output 'state=removed'
    Write-Output ("postmaster_pid=" + $result.Pid)
    exit 0
}

if ($Action -eq 'down' -or $Action -eq 'up') {
    $state = Read-State
    if ($null -eq $state) {
        Fail 'no isolated cluster is recorded'
    }
    Assert-Safe $state['database'] ([int]$state['port']) $state['data']
    $marker = Join-Path $state['data'] $MarkerName
    if (-not (Test-Path -LiteralPath $marker)) {
        Fail 'refusing to control a data directory this helper did not mark'
    }
    $mark = (Get-Content -LiteralPath $marker -Raw).Trim()
    if ($mark -ne $MarkerText) {
        Fail 'cluster marker does not match this helper'
    }
    if ($Action -eq 'down') {
        $result = Stop-RecordedPostmaster $state['data'] ([int]$state['port']) 20000
        if (-not $result.Down) {
            Write-StopTimeout $result
            exit 1
        }
        Write-Output 'state=down'
        Write-Output ("postmaster_pid=" + $result.Pid)
        Write-Output ("data=" + $state['data'])
        exit 0
    }
    $port = [int]$state['port']
    $data = $state['data']
    $log = Join-Path $data 'server.log'
    $start = New-Object System.Diagnostics.ProcessStartInfo
    $start.FileName = Join-Path $Bin 'pg_ctl.exe'
    $start.Arguments = "start -D `"$data`" -l `"$log`" -W -o `"-p $port -h 127.0.0.1`""
    $start.UseShellExecute = $false
    $start.CreateNoWindow = $true
    $start.RedirectStandardOutput = $true
    $start.RedirectStandardError = $true
    $launcher = New-Object System.Diagnostics.Process
    $launcher.StartInfo = $start
    [void]$launcher.Start()
    $null = $launcher.BeginOutputReadLine()
    $null = $launcher.BeginErrorReadLine()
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
        Fail 'the isolated server did not accept connections again'
    }
    $urlPath = Join-Path $data 'connection.url'
    $url = (Get-Content -LiteralPath $urlPath -Raw).Trim()
    $userAndSecret = $url.Substring('postgres://'.Length).Split('@')[0]
    $secret = $userAndSecret.Substring($userAndSecret.IndexOf(':') + 1)
    $env:PGPASSWORD = $secret
    $probe = & (Join-Path $Bin 'psql.exe') -h 127.0.0.1 -p $port -U $DbUser -d $Database -tAc "SELECT current_database() || '|' || inet_server_port();"
    Remove-Item Env:PGPASSWORD -ErrorAction SilentlyContinue
    if ($LASTEXITCODE -ne 0) {
        Fail 'identity probe failed after restart'
    }
    $fields = ($probe | Out-String).Trim() -split '\|'
    if ($fields.Count -lt 2 -or $fields[0] -ne $Database -or [int]$fields[1] -ne $port) {
        Fail 'cluster identity did not match after restart'
    }
    $postmaster = Get-PostmasterPid $data
    [System.IO.File]::WriteAllLines($StatePath, [string[]]@(
        "data=$data",
        "port=$port",
        "database=$Database",
        "user=$DbUser",
        "postmaster_pid=$postmaster"
    ))
    Write-Output 'state=running'
    Write-Output "port=$port"
    Write-Output ("postmaster_pid=" + $postmaster)
    Write-Output ("current_database=" + $fields[0])
    Write-Output ("server_port=" + $fields[1])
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
    Add-Content -LiteralPath (Join-Path $data 'postgresql.conf') -Value @"
port = $port
listen_addresses = '127.0.0.1'
"@ -Encoding Ascii
    $log = Join-Path $data 'server.log'
    # pg_ctl -W does not return on this machine once the server is up, and
    # PowerShell 5.1 splits -ArgumentList on spaces. Start it and do not wait.
    $start = New-Object System.Diagnostics.ProcessStartInfo
    $start.FileName = Join-Path $Bin 'pg_ctl.exe'
    $start.Arguments = "start -D `"$data`" -l `"$log`" -W -o `"-p $port -h 127.0.0.1`""
    $start.UseShellExecute = $false
    $start.CreateNoWindow = $true
    $start.RedirectStandardOutput = $true
    $start.RedirectStandardError = $true
    $launcher = New-Object System.Diagnostics.Process
    $launcher.StartInfo = $start
    [void]$launcher.Start()
    $null = $launcher.BeginOutputReadLine()
    $null = $launcher.BeginErrorReadLine()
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
    $postmaster = Get-PostmasterPid $data
    @(
        "data=$data",
        "port=$port",
        "database=$Database",
        "user=$DbUser",
        "postmaster_pid=$postmaster"
    ) | Set-Content -LiteralPath $StatePath -Encoding Ascii
    Write-Output 'state=running'
    Write-Output "port=$port"
    Write-Output "database=$Database"
    Write-Output "data=$data"
    Write-Output ("url_file=" + (Join-Path $data 'connection.url'))
    Write-Output "current_database=$($fields[0])"
    Write-Output "server_port=$($fields[1])"
    Write-Output "postmaster_pid=$postmaster"
} catch {
    $message = $_.Exception.Message
    if ($secret -and $message.Contains($secret)) {
        $message = $message.Replace($secret, '[redacted]')
    }
    Write-Output "isolated_postgres: $message"
    & (Join-Path $Bin 'pg_isready.exe') -h 127.0.0.1 -p $port -q | Out-Null
    if ($LASTEXITCODE -eq 0) {
        Write-Output 'cluster left running because it is accepting connections'
        exit 1
    }
    if (Test-Path -LiteralPath $data) {
        $owned = Get-PostmasterPid $data
        $null = Invoke-BoundedPgCtl ("stop -D `"" + $data + "`" -m immediate -w") 20000
        if (Test-ProcessAlive $owned) {
            Write-Output 'cluster left in place because its postmaster is still running'
            exit 1
        }
        Remove-Item -LiteralPath $data -Recurse -Force
    }
    exit 1
} finally {
    Remove-Item Env:PGPASSWORD -ErrorAction SilentlyContinue
    if (Test-Path -LiteralPath $pwFile) {
        Remove-Item -LiteralPath $pwFile -Force
    }
}
