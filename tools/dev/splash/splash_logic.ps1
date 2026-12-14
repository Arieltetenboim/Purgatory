# Pure splash decisions shared by tools/dev/hub_splash.ps1 and the smoke test.
# No WinForms, no process starts. Dot-source this file; do not execute the splash UI.

Set-StrictMode -Version 1

function Format-WorkspaceIdentityText {
    param([string]$Version, [string]$Phase, [string]$Branch)
    if ([string]::IsNullOrWhiteSpace($Version)) { $Version = "?" }
    if ([string]::IsNullOrWhiteSpace($Phase)) { $Phase = "?" }
    if ([string]::IsNullOrWhiteSpace($Branch)) { $Branch = "detached" }
    return "v$Version  ·  Phase $Phase  ·  $Branch"
}

function Get-CompilePercent {
    param(
        [int]$Completed,
        [int]$Total,
        [bool]$Finished
    )
    if ($Finished) { return 100 }
    if ($Total -le 0) { return -1 }
    if ($Completed -lt 0) { $Completed = 0 }
    $pct = [int][Math]::Floor((100.0 * $Completed) / [double]$Total)
    if ($pct -lt 0) { return 0 }
    if ($pct -gt 99) { return 99 }
    return $pct
}

function Get-CargoTreePackageNames {
    param([string[]]$Lines)
    $set = New-Object 'System.Collections.Generic.HashSet[string]'
    if ($null -ne $Lines) {
        foreach ($line in $Lines) {
            if ($null -eq $line) { continue }
            $t = ([string]$line).Trim()
            if ($t.Length -eq 0) { continue }
            $t = [regex]::Replace($t, '\s+\(\*\)$', '')
            if ($t -match '^(?<name>\S+)\s+v?\d') {
                [void]$set.Add($Matches['name'])
            }
        }
    }
    foreach ($name in $set) {
        Write-Output $name
    }
}

function Get-CompilerArtifactPackageName {
    param([string]$PackageId)
    if ([string]::IsNullOrWhiteSpace($PackageId)) { return $null }
    if ($PackageId -match '^(?<name>.+?)\s+\d+\.') {
        return $Matches['name']
    }
    return $null
}

function Test-SplashAttemptLive {
    param(
        [bool]$Cancelled,
        [bool]$Closing,
        [int]$Attempt,
        [int]$CurrentAttempt
    )
    if ($Cancelled -or $Closing) { return $false }
    if ($Attempt -ne $CurrentAttempt) { return $false }
    return $true
}

function Test-SplashBuildSucceeded {
    param(
        [bool]$Cancelled,
        [bool]$Closing,
        [int]$Attempt,
        [int]$CurrentAttempt,
        [int]$ExitCode
    )
    if (-not (Test-SplashAttemptLive -Cancelled $Cancelled -Closing $Closing -Attempt $Attempt -CurrentAttempt $CurrentAttempt)) {
        return $false
    }
    return ($ExitCode -eq 0)
}
