# Smoke checks for Hub splash bootstrap helpers (locks, token files, identity).
# Run: powershell -NoProfile -ExecutionPolicy Bypass -File tools/dev/tests/hub_splash_smoke.ps1

Set-StrictMode -Version 1
$ErrorActionPreference = "Stop"

$root = Split-Path -Parent (Split-Path -Parent (Split-Path -Parent $PSScriptRoot))
$logDir = Join-Path $env:TEMP ("purgatory-splash-smoke-" + [guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Force -Path $logDir | Out-Null

Add-Type -TypeDefinition @"
using System;
using System.IO;
using System.Runtime.InteropServices;
public static class SplashSmokeNative {
    [DllImport("kernel32.dll", SetLastError = true)]
    public static extern bool LockFileEx(IntPtr hFile, uint dwFlags, uint dwReserved, uint nNumberOfBytesToLockLow, uint nNumberOfBytesToLockHigh, ref OVERLAPPED lpOverlapped);
    [DllImport("kernel32.dll", SetLastError = true)]
    public static extern bool UnlockFileEx(IntPtr hFile, uint dwReserved, uint nNumberOfBytesToUnlockLow, uint nNumberOfBytesToUnlockHigh, ref OVERLAPPED lpOverlapped);
    [StructLayout(LayoutKind.Sequential)]
    public struct OVERLAPPED {
        public IntPtr Internal;
        public IntPtr InternalHigh;
        public uint Offset;
        public uint OffsetHigh;
        public IntPtr hEvent;
    }
    public const uint LOCKFILE_EXCLUSIVE_LOCK = 0x00000002;
    public const uint LOCKFILE_FAIL_IMMEDIATELY = 0x00000001;
    public const int ERROR_LOCK_VIOLATION = 33;
    public const int ERROR_IO_PENDING = 997;

    public static string Probe(string path) {
        using (var fs = new FileStream(path, FileMode.OpenOrCreate, FileAccess.ReadWrite, FileShare.ReadWrite)) {
            OVERLAPPED ov = new OVERLAPPED();
            bool ok = LockFileEx(fs.SafeFileHandle.DangerousGetHandle(), LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY, 0, 1, 0, ref ov);
            if (ok) {
                UnlockFileEx(fs.SafeFileHandle.DangerousGetHandle(), 0, 1, 0, ref ov);
                return "Free";
            }
            int err = Marshal.GetLastWin32Error();
            if (err == ERROR_LOCK_VIOLATION || err == ERROR_IO_PENDING) return "Held";
            return "Error:" + err;
        }
    }

    public static IDisposable Hold(string path) {
        return new Holder(path);
    }

    sealed class Holder : IDisposable {
        FileStream _fs;
        bool _locked;
        public Holder(string path) {
            _fs = new FileStream(path, FileMode.OpenOrCreate, FileAccess.ReadWrite, FileShare.ReadWrite);
            OVERLAPPED ov = new OVERLAPPED();
            _locked = LockFileEx(_fs.SafeFileHandle.DangerousGetHandle(), LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY, 0, 1, 0, ref ov);
            if (!_locked) throw new IOException("could not hold lock");
        }
        public void Dispose() {
            if (_fs != null) {
                if (_locked) {
                    OVERLAPPED ov = new OVERLAPPED();
                    UnlockFileEx(_fs.SafeFileHandle.DangerousGetHandle(), 0, 1, 0, ref ov);
                }
                _fs.Dispose();
            }
        }
    }
}
"@

$failed = 0
function Assert-True([bool]$Cond, [string]$Msg) {
    if ($Cond) {
        Write-Host "PASS  $Msg"
    } else {
        Write-Host "FAIL  $Msg"
        $script:failed++
    }
}

# Stale lock file (exists, unlocked) must probe Free.
$hubLock = Join-Path $logDir "hub.lock"
Set-Content -LiteralPath $hubLock -Value "" -Encoding ASCII
Assert-True (([SplashSmokeNative]::Probe($hubLock)) -eq "Free") "stale hub.lock probes Free"

# Actively held lock probes Held.
$holder = [SplashSmokeNative]::Hold($hubLock)
Assert-True (([SplashSmokeNative]::Probe($hubLock)) -eq "Held") "held hub.lock probes Held"
$holder.Dispose()
Assert-True (([SplashSmokeNative]::Probe($hubLock)) -eq "Free") "released hub.lock probes Free again"

# Bootstrap lock mutual exclusion.
$boot = Join-Path $logDir "hub-bootstrap.lock"
$a = [SplashSmokeNative]::Hold($boot)
$secondHeld = $false
try {
    $null = [SplashSmokeNative]::Hold($boot)
} catch {
    $secondHeld = $true
}
Assert-True $secondHeld "second bootstrap lock acquisition fails while held"
$a.Dispose()

# Token file validation semantics.
$token = "abc123def"
$ready = Join-Path $logDir "hub-ready-$token.tmp"
Set-Content -LiteralPath $ready -Value "$token`n" -Encoding UTF8
$lines = Get-Content -LiteralPath $ready
Assert-True (([string]$lines[0]).Trim() -eq $token) "ready file first line matches token"
Set-Content -LiteralPath $ready -Value "other-token`n" -Encoding UTF8
$lines2 = Get-Content -LiteralPath $ready
Assert-True (([string]$lines2[0]).Trim() -ne $token) "stale ready token is rejected"

# Premature exit detection pattern: process exit before ready file.
$psi = New-Object System.Diagnostics.ProcessStartInfo
$psi.FileName = "cmd.exe"
$psi.Arguments = "/c exit 7"
$psi.UseShellExecute = $false
$psi.CreateNoWindow = $true
$p = [Diagnostics.Process]::Start($psi)
$p.WaitForExit(5000) | Out-Null
Assert-True ($p.HasExited -and $p.ExitCode -eq 7) "premature process exit is observable immediately"

# Entry points exist.
Assert-True (Test-Path -LiteralPath (Join-Path $root "DEV_HUB_GUI.vbs")) "DEV_HUB_GUI.vbs exists"
Assert-True (Test-Path -LiteralPath (Join-Path $root "tools\dev\hub_splash.ps1")) "hub_splash.ps1 exists"
Assert-True (Test-Path -LiteralPath (Join-Path $root "DEV_HUB.BAT")) "DEV_HUB.BAT diagnostic fallback preserved"
Assert-True (Test-Path -LiteralPath (Join-Path $root "tools\dev\splash\assets\dev_hub_splash_background.png")) "splash background asset present"
Assert-True (Test-Path -LiteralPath (Join-Path $root "tools\dev\splash\assets\purgatory_brand_logo.gif")) "splash brand logo gif present"
Assert-True (Test-Path -LiteralPath (Join-Path $root "tools\dev\splash\assets\purgatory_brand_logo.png")) "splash brand logo png fallback present"

# Canonical Activity Sigil static base: square ARGB with transparent corners.
$sigilPath = Join-Path $root "tools\dev\splash\assets\activity_sigil_base.png"
Assert-True (Test-Path -LiteralPath $sigilPath) "activity_sigil_base.png present"
Add-Type -AssemblyName System.Drawing
$sigil = $null
try {
    $sigil = [Drawing.Bitmap]::FromFile($sigilPath)
    Assert-True ($sigil.Width -eq $sigil.Height) "activity_sigil_base.png is square"
    Assert-True ($sigil.PixelFormat.ToString() -match "Argb") "activity_sigil_base.png is ARGB"
    $corner = $sigil.GetPixel(0, 0)
    Assert-True ($corner.A -eq 0) "activity_sigil_base.png corner alpha is transparent"
    $hubSplash = Get-Content -LiteralPath (Join-Path $root "tools\dev\hub_splash.ps1") -Raw
    Assert-True ($hubSplash -match "Draw-ActivitySigil") "hub_splash draws Activity Sigil"
    Assert-True ($hubSplash -match "RevolutionSeconds\s*=\s*1\.8") "indeterminate revolution is elapsed-time 1.8s"
    Assert-True ($hubSplash -notmatch "Draw-StateMedallion") "legacy procedural medallion removed"
} finally {
    if ($sigil) { $sigil.Dispose() }
}

Remove-Item -LiteralPath $logDir -Recurse -Force -ErrorAction SilentlyContinue

if ($failed -gt 0) {
    Write-Host "hub_splash_smoke: $failed failure(s)"
    exit 1
}
Write-Host "hub_splash_smoke: all checks passed"
exit 0
