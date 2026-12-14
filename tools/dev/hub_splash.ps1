# PURGATORY Developer Hub graphical bootstrap (WinForms splash).
# Launched by DEV_HUB_GUI.vbs with a hidden PowerShell host.
# Builds purgatory-dev-hub without cargo run, then launches the exe independently.

Set-StrictMode -Version 1
$ErrorActionPreference = "Stop"

if ([Threading.Thread]::CurrentThread.GetApartmentState() -ne "STA") {
    $arg = @(
        "-NoLogo", "-NoProfile", "-STA", "-ExecutionPolicy", "Bypass",
        "-WindowStyle", "Hidden", "-File", $PSCommandPath
    )
    Start-Process -FilePath "powershell.exe" -ArgumentList $arg -WindowStyle Hidden | Out-Null
    exit 0
}

Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
[Windows.Forms.Application]::EnableVisualStyles()

if (-not ("PurgatoryHubSplashNative" -as [type])) {
    Add-Type -TypeDefinition @"
using System;
using System.IO;
using System.Runtime.InteropServices;
public static class PurgatoryHubSplashNative {
    [DllImport("shcore.dll")] public static extern int SetProcessDpiAwareness(int value);
    [DllImport("kernel32.dll", SetLastError = true)]
    public static extern bool LockFileEx(IntPtr hFile, uint dwFlags, uint dwReserved, uint nNumberOfBytesToLockLow, uint nNumberOfBytesToLockHigh, ref OVERLAPPED lpOverlapped);
    [DllImport("kernel32.dll", SetLastError = true)]
    public static extern bool UnlockFileEx(IntPtr hFile, uint dwReserved, uint nNumberOfBytesToUnlockLow, uint nNumberOfBytesToUnlockHigh, ref OVERLAPPED lpOverlapped);
    [DllImport("kernel32.dll", SetLastError = true)]
    public static extern bool CloseHandle(IntPtr hObject);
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

    public enum LockProbeResult { Free, Held, Error }

    public static LockProbeResult ProbeAdvisoryLock(string path, out string detail) {
        detail = null;
        FileStream fs = null;
        try {
            Directory.CreateDirectory(Path.GetDirectoryName(path));
            fs = new FileStream(path, FileMode.OpenOrCreate, FileAccess.ReadWrite, FileShare.ReadWrite);
            OVERLAPPED ov = new OVERLAPPED();
            bool ok = LockFileEx(fs.SafeFileHandle.DangerousGetHandle(), LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY, 0, 1, 0, ref ov);
            if (ok) {
                UnlockFileEx(fs.SafeFileHandle.DangerousGetHandle(), 0, 1, 0, ref ov);
                detail = "lock available";
                return LockProbeResult.Free;
            }
            int err = Marshal.GetLastWin32Error();
            if (err == ERROR_LOCK_VIOLATION || err == ERROR_IO_PENDING) {
                detail = "lock held by another process";
                return LockProbeResult.Held;
            }
            detail = "LockFileEx failed: Win32 " + err;
            return LockProbeResult.Error;
        } catch (Exception ex) {
            detail = ex.Message;
            return LockProbeResult.Error;
        } finally {
            if (fs != null) fs.Dispose();
        }
    }

    public sealed class ExclusiveLock : IDisposable {
        private FileStream _fs;
        private bool _locked;
        public ExclusiveLock(string path) {
            Directory.CreateDirectory(Path.GetDirectoryName(path));
            _fs = new FileStream(path, FileMode.OpenOrCreate, FileAccess.ReadWrite, FileShare.ReadWrite);
            OVERLAPPED ov = new OVERLAPPED();
            _locked = LockFileEx(_fs.SafeFileHandle.DangerousGetHandle(), LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY, 0, 1, 0, ref ov);
            if (!_locked) {
                int err = Marshal.GetLastWin32Error();
                _fs.Dispose();
                _fs = null;
                if (err == ERROR_LOCK_VIOLATION || err == ERROR_IO_PENDING) {
                    throw new InvalidOperationException("BOOTSTRAP_HELD");
                }
                throw new IOException("bootstrap lock failed: Win32 " + err);
            }
        }
        public void Dispose() {
            if (_fs != null) {
                if (_locked) {
                    OVERLAPPED ov = new OVERLAPPED();
                    UnlockFileEx(_fs.SafeFileHandle.DangerousGetHandle(), 0, 1, 0, ref ov);
                    _locked = false;
                }
                _fs.Dispose();
                _fs = null;
            }
        }
    }
}
"@
}

try { [PurgatoryHubSplashNative]::SetProcessDpiAwareness(2) | Out-Null } catch { }

# --- paths ---
$script:DevToolsDir = $PSScriptRoot
$script:Root = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$script:SplashAssetDir = Join-Path $script:DevToolsDir "splash\assets"
$script:LogoGifPath = Join-Path $script:SplashAssetDir "purgatory_brand_logo.gif"
$script:LogoPath = Join-Path $script:SplashAssetDir "purgatory_brand_logo.png"
$script:LogoFallbackPath = Join-Path $script:Root "Graphic\frontend\LOGO.png"
$script:LogoFrames = New-Object System.Collections.Generic.List[Drawing.Bitmap]
$script:LogoFrameIndex = 0
$script:LogDir = Join-Path $script:Root "logs\dev-tools"
$script:HubLockPath = Join-Path $script:LogDir "hub.lock"
$script:BootstrapLockPath = Join-Path $script:LogDir "hub-bootstrap.lock"
$script:BuildLogPath = Join-Path $script:LogDir "hub-bootstrap-build.log"
$script:DbEnvPath = Join-Path $script:Root "config\local\database.env"

$script:Token = [guid]::NewGuid().ToString("N")
$script:ReadyFile = Join-Path $script:LogDir ("hub-ready-" + $script:Token + ".tmp")
$script:FailFile = Join-Path $script:LogDir ("hub-fail-" + $script:Token + ".tmp")

$script:BootstrapLock = $null
$script:OwnedCargo = $null
$script:OwnedHub = $null
$script:AttemptId = 0
$script:Closing = $false
$script:Failed = $false
$script:Stage = "Checking workspace"
$script:Status = "Starting…"
$script:VersionText = ""
$script:ProgressPhase = 0.0
$script:Progress01 = 0.0
$script:CargoArtifacts = 0
$script:Images = @{}
$script:BaseLayer = $null
$script:UiReady = $false
$script:StatusGate = New-Object Object
$script:ShowRetry = $false
$script:ShowViewLog = $false
$script:CancelLabel = "Cancel"
$script:HoverButton = ""
$script:AllowClose = $false
$script:DragOffset = $null
# Activity Sigil animation clock (elapsed-time; not frame-count).
$script:SigilClock = [Diagnostics.Stopwatch]::StartNew()
$script:SigilAngleOverride = $null

# Logical layout (720x480). Panel asset 1200x459 mapped into Panel dest.
# Track measured from loading_panel trough (~x108..1091, y276..310).
$script:Layout = @{
    W = 720
    H = 480
    Sign = [Drawing.Rectangle]::new(18, 4, 250, 188)
    # Brand slot = center of the main hanging plank face (not above it).
    # Plank wood band on canvas ≈ y 82..120 within Sign (18,4,250,188).
    Logo = [Drawing.Rectangle]::new(46, 94, 172, 28)
    Plaque = [Drawing.Rectangle]::new(210, 148, 300, 64)
    Panel = [Drawing.Rectangle]::new(90, 228, 540, 168)
    Stage = [Drawing.RectangleF]::new(212, 248, 392, 30)
    Status = [Drawing.RectangleF]::new(212, 280, 392, 34)
    Track = [Drawing.Rectangle]::new(141, 329, 438, 13)
    # Activity Sigil: cover the loading_panel circular well (asset center ~162,164 → canvas).
    # Diameter sized to hide the baked gold ring without clipping diamond points into stage text.
    SigilCenter = [Drawing.Point]::new(163, 288)
    SigilDiameter = 74
    Footer = [Drawing.Rectangle]::new(0, 396, 720, 84)
    # Exact center of the dark footer band (720x84 → vertical mid ≈ y438).
    Version = [Drawing.RectangleF]::new(0, 422, 720, 28)
    # Actions sit under the identity line, still inside the footer strip.
    Retry = [Drawing.Rectangle]::new(300, 448, 110, 30)
    ViewLog = [Drawing.Rectangle]::new(418, 448, 140, 30)
    Cancel = [Drawing.Rectangle]::new(568, 448, 120, 30)
}

# Presentation-only Activity Sigil arc parameters (normalized to rendered half-diameter).
# Derived from activity_sigil_base.png annular channel (~0.42–0.60 of half-size).
$script:ActivitySigil = @{
    ArcRadiusNorm = 0.51
    ArcStrokeNorm = 0.085
    IndeterminateSpanDeg = 78.0
    RevolutionSeconds = 1.8
    ArcColor = [Drawing.Color]::FromArgb(245, 220, 110)
    ArcGlowColor = [Drawing.Color]::FromArgb(90, 255, 200, 90)
}

New-Item -ItemType Directory -Force -Path $script:LogDir | Out-Null

function Write-SplashLog {
    param([string]$Line)
    try {
        $stamp = (Get-Date).ToString("HH:mm:ss")
        Add-Content -LiteralPath (Join-Path $script:LogDir "hub-bootstrap.log") -Value ("$stamp  $Line") -Encoding UTF8
    } catch { }
}

function Get-WorkspaceIdentityText {
    param([switch]$Compact)
    $version = "?"
    $phase = "?"
    $branch = ""
    try {
        $versionFile = Get-Content -LiteralPath (Join-Path $script:Root "VERSION") -ErrorAction Stop | Select-Object -First 1
        if (-not [string]::IsNullOrWhiteSpace($versionFile)) {
            $version = $versionFile.Trim()
        }
    } catch { }
    if ($version -eq "?") {
        try {
            $toml = Get-Content -LiteralPath (Join-Path $script:Root "Cargo.toml") -Raw -ErrorAction Stop
            if ($toml -match '(?ms)\[workspace\.package\].*?^\s*version\s*=\s*"([^"]+)"') {
                $version = $Matches[1]
            }
        } catch { }
    }
    try {
        $phase = (Get-Content -LiteralPath (Join-Path $script:Root "PHASE") -ErrorAction Stop | Select-Object -First 1).Trim()
    } catch { }
    if ($Compact) {
        return "v$version  ·  Phase $phase"
    }
    try {
        $psi = New-Object System.Diagnostics.ProcessStartInfo
        $psi.FileName = "git"
        $psi.Arguments = "-C `"$($script:Root)`" rev-parse --abbrev-ref HEAD"
        $psi.UseShellExecute = $false
        $psi.RedirectStandardOutput = $true
        $psi.RedirectStandardError = $true
        $psi.CreateNoWindow = $true
        $p = [Diagnostics.Process]::Start($psi)
        $branch = ($p.StandardOutput.ReadToEnd()).Trim()
        $p.WaitForExit(3000) | Out-Null
    } catch { }
    if ([string]::IsNullOrWhiteSpace($branch)) { $branch = "detached" }
    Write-SplashLog ("workspace identity v$version phase=$phase branch=$branch")
    return "v$version  ·  Phase $phase  ·  $branch"
}

function Test-HubLockState {
    $detail = $null
    $result = [PurgatoryHubSplashNative]::ProbeAdvisoryLock($script:HubLockPath, [ref]$detail)
    return @{ Result = [string]$result; Detail = [string]$detail }
}

function Acquire-BootstrapLock {
    try {
        $script:BootstrapLock = New-Object PurgatoryHubSplashNative+ExclusiveLock($script:BootstrapLockPath)
        return $true
    } catch {
        if ("$($_.Exception.Message)" -match "BOOTSTRAP_HELD") {
            return $false
        }
        throw
    }
}

function Release-BootstrapLock {
    if ($null -ne $script:BootstrapLock) {
        try { $script:BootstrapLock.Dispose() } catch { }
        $script:BootstrapLock = $null
    }
}

function Stop-OwnedTree {
    param([System.Diagnostics.Process]$Process)
    if ($null -eq $Process) { return }
    try {
        $procId = $Process.Id
        if ($procId -gt 4) {
            Start-Process -FilePath "taskkill.exe" -ArgumentList @("/PID", "$procId", "/T", "/F") `
                -Wait -WindowStyle Hidden -ErrorAction SilentlyContinue | Out-Null
        }
    } catch { }
    try { if (-not $Process.HasExited) { $Process.Kill() } } catch { }
}

function Stop-CurrentAttemptProcesses {
    if ($null -ne $script:OwnedCargo) {
        Stop-OwnedTree -Process $script:OwnedCargo
        $script:OwnedCargo = $null
    }
    # Do not kill Hub after it has been launched successfully; only kill if still owned pre-ready cancel.
}

function Remove-SignalFiles {
    foreach ($p in @($script:ReadyFile, $script:FailFile)) {
        if ($p -and (Test-Path -LiteralPath $p)) {
            try { Remove-Item -LiteralPath $p -Force -ErrorAction SilentlyContinue } catch { }
        }
    }
}

function Read-TokenFile {
    param([string]$Path, [string]$ExpectedToken)
    if (-not (Test-Path -LiteralPath $Path)) { return $null }
    try {
        $text = [IO.File]::ReadAllText($Path)
        if ([string]::IsNullOrWhiteSpace($text)) { return $null }
        $parts = $text -split "`r?`n", 2
        $tok = ([string]$parts[0]).Trim()
        if ($tok -ne $ExpectedToken) {
            Write-SplashLog "token mismatch file='$tok' expected='$ExpectedToken' path=$Path"
            return $null
        }
        $rest = ""
        if ($parts.Count -gt 1) { $rest = ([string]$parts[1]).Trim() }
        return @{ Token = $tok; Detail = $rest }
    } catch {
        return $null
    }
}

function Find-CargoPath {
    $cmd = Get-Command cargo -ErrorAction SilentlyContinue
    if ($cmd) { return $cmd.Source }
    return $null
}

function Resolve-TargetDirectory {
    param([string]$CargoPath)
    try {
        $psi = New-Object System.Diagnostics.ProcessStartInfo
        $psi.FileName = $CargoPath
        $psi.Arguments = "metadata --format-version 1 --no-deps --manifest-path `"$($script:Root)\Cargo.toml`""
        $psi.WorkingDirectory = $script:Root
        $psi.UseShellExecute = $false
        $psi.RedirectStandardOutput = $true
        $psi.RedirectStandardError = $true
        $psi.CreateNoWindow = $true
        $p = [Diagnostics.Process]::Start($psi)
        $out = $p.StandardOutput.ReadToEnd()
        $p.WaitForExit(60000) | Out-Null
        if ($p.ExitCode -eq 0 -and $out -match '"target_directory"\s*:\s*"([^"]+)"') {
            $td = $Matches[1] -replace '\\/', '\' -replace '/', '\'
            return $td
        }
    } catch {
        Write-SplashLog "cargo metadata failed: $($_.Exception.Message)"
    }
    return (Join-Path $script:Root "target")
}

function Set-Stage {
    param([string]$Stage, [string]$Status = "")
    $script:Stage = $Stage
    if ($Status) { $script:Status = $Status }
    if ($script:UiReady) {
        try { Update-SplashCanvas } catch { }
    }
    [Windows.Forms.Application]::DoEvents()
}

function Reset-BootstrapProgress {
    $script:Progress01 = 0.0
    $script:CargoArtifacts = 0
    $script:ProgressPhase = 0.0
    if ($null -ne $script:SigilClock) {
        $script:SigilClock.Restart()
    }
    $script:SigilAngleOverride = $null
}

function Set-BootstrapProgress {
    param([double]$Value, [switch]$Force)
    $v = [Math]::Max(0.0, [Math]::Min(1.0, $Value))
    if (-not $Force -and ($v + 0.0005) -lt $script:Progress01) { return }
    if ([Math]::Abs($v - $script:Progress01) -lt 0.002 -and -not $Force) { return }
    $script:Progress01 = $v
    if ($script:UiReady) {
        try { Update-SplashCanvas } catch { }
    }
}

function Map-CargoArtifactProgress {
    # Soft asymptotic fill through the build band (12% → ~70%) so incremental
    # rebuilds with few artifacts still advance, without fabricating 100%.
    $n = [double]$script:CargoArtifacts
    return 0.12 + 0.58 * (1.0 - [Math]::Exp(-$n / 5.0))
}

function Show-ErrorState {
    param([string]$Reason)
    $script:Failed = $true
    $script:ShowRetry = $true
    $script:ShowViewLog = $true
    $script:CancelLabel = "Exit"
    $script:VersionText = Get-WorkspaceIdentityText -Compact
    Set-Stage -Stage "Startup failed" -Status $Reason
    Update-SplashCanvas
}

function Hide-ActionButtons {
    $script:ShowRetry = $false
    $script:ShowViewLog = $false
    $script:CancelLabel = "Cancel"
    if ($script:UiReady) {
        $script:VersionText = Get-WorkspaceIdentityText
        Update-SplashCanvas
    }
}

function Load-ImageSafe {
    param([string]$Name)
    $path = Join-Path $script:SplashAssetDir $Name
    if (-not (Test-Path -LiteralPath $path)) { return $null }
    try {
        $img = [Drawing.Image]::FromFile($path)
        $clone = New-Object Drawing.Bitmap $img
        $img.Dispose()
        return $clone
    } catch {
        Write-SplashLog "image load failed ($Name): $($_.Exception.Message)"
        return $null
    }
}

function Convert-LogoFrameKeyed {
    param([Drawing.Image]$Src, [Drawing.Rectangle]$Crop)
    $bmp = New-Object Drawing.Bitmap $Crop.Width, $Crop.Height, ([Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [Drawing.Graphics]::FromImage($bmp)
    try {
        $g.Clear([Drawing.Color]::Transparent)
        $g.DrawImage(
            $Src,
            (New-Object Drawing.Rectangle 0, 0, $Crop.Width, $Crop.Height),
            $Crop.X, $Crop.Y, $Crop.Width, $Crop.Height,
            [Drawing.GraphicsUnit]::Pixel
        )
    } finally {
        $g.Dispose()
    }
    # Key pure black matte only (keep dark-red letter cores).
    for ($y = 0; $y -lt $bmp.Height; $y++) {
        for ($x = 0; $x -lt $bmp.Width; $x++) {
            $c = $bmp.GetPixel($x, $y)
            if ($c.R -le 8 -and $c.G -le 8 -and $c.B -le 8) {
                $bmp.SetPixel($x, $y, [Drawing.Color]::FromArgb(0, 0, 0, 0))
            }
        }
    }
    return $bmp
}

function Get-LogoContentCrop {
    param([Drawing.Image]$Src, [Drawing.Imaging.FrameDimension]$FrameDim, [int]$FrameCount)
    $minx = 99999; $miny = 99999; $maxx = -1; $maxy = -1
    $limit = [Math]::Min($FrameCount, 9)
    for ($i = 0; $i -lt $limit; $i++) {
        $Src.SelectActiveFrame($FrameDim, $i) | Out-Null
        $probe = New-Object Drawing.Bitmap $Src
        try {
            for ($y = 0; $y -lt $probe.Height; $y += 2) {
                for ($x = 0; $x -lt $probe.Width; $x += 2) {
                    $c = $probe.GetPixel($x, $y)
                    if ($c.R -gt 18 -or $c.G -gt 18 -or $c.B -gt 18) {
                        if ($x -lt $minx) { $minx = $x }
                        if ($x -gt $maxx) { $maxx = $x }
                        if ($y -lt $miny) { $miny = $y }
                        if ($y -gt $maxy) { $maxy = $y }
                    }
                }
            }
        } finally {
            $probe.Dispose()
        }
    }
    if ($maxx -lt $minx) {
        return [Drawing.Rectangle]::new(0, 0, $Src.Width, $Src.Height)
    }
    $pad = 6
    $minx = [Math]::Max(0, $minx - $pad)
    $miny = [Math]::Max(0, $miny - $pad)
    $maxx = [Math]::Min($Src.Width - 1, $maxx + $pad)
    $maxy = [Math]::Min($Src.Height - 1, $maxy + $pad)
    return [Drawing.Rectangle]::new($minx, $miny, ($maxx - $minx + 1), ($maxy - $miny + 1))
}

function Load-LogoAnimation {
    $script:LogoFrames.Clear()
    $script:LogoFrameIndex = 0
    try {
        if (Test-Path -LiteralPath $script:LogoGifPath) {
            $src = [Drawing.Image]::FromFile($script:LogoGifPath)
            try {
                $fd = [Drawing.Imaging.FrameDimension]::Time
                $n = 1
                try { $n = [Math]::Max(1, $src.GetFrameCount($fd)) } catch { $n = 1 }
                $crop = Get-LogoContentCrop -Src $src -FrameDim $fd -FrameCount $n
                for ($i = 0; $i -lt $n; $i++) {
                    try { $src.SelectActiveFrame($fd, $i) | Out-Null } catch { }
                    $frame = Convert-LogoFrameKeyed -Src $src -Crop $crop
                    $script:LogoFrames.Add($frame)
                }
                Write-SplashLog ("loaded animated logo frames=$($script:LogoFrames.Count) crop=$($crop.Width)x$($crop.Height) from $($script:LogoGifPath)")
                return
            } finally {
                $src.Dispose()
            }
        }

        $path = $null
        if (Test-Path -LiteralPath $script:LogoPath) {
            $path = $script:LogoPath
        } elseif (Test-Path -LiteralPath $script:LogoFallbackPath) {
            $path = $script:LogoFallbackPath
            Write-SplashLog "using fallback logo $path"
        }
        if (-not $path) {
            Write-SplashLog "missing logo gif/png"
            return
        }
        $src = [Drawing.Image]::FromFile($path)
        try {
            $crop = [Drawing.Rectangle]::new(0, 0, $src.Width, $src.Height)
            $frame = Convert-LogoFrameKeyed -Src $src -Crop $crop
            $script:LogoFrames.Add($frame)
            Write-SplashLog ("loaded static logo " + $path)
        } finally {
            $src.Dispose()
        }
    } catch {
        Write-SplashLog "logo load failed: $($_.Exception.Message)"
    }
}

function Draw-BrandLogo {
    param([Drawing.Graphics]$G)
    if ($script:LogoFrames.Count -le 0) { return }
    $idx = [Math]::Abs([int]$script:LogoFrameIndex) % $script:LogoFrames.Count
    $logo = $script:LogoFrames[$idx]
    if (-not $logo) { return }
    $dest = $script:Layout.Logo
    # Fit inside the plank face; never upscale past the board bounds.
    $scale = [Math]::Min([double]$dest.Width / $logo.Width, [double]$dest.Height / $logo.Height)
    $dw = [Math]::Max(1, [int][Math]::Round($logo.Width * $scale))
    $dh = [Math]::Max(1, [int][Math]::Round($logo.Height * $scale))
    $dx = $dest.X + [int](($dest.Width - $dw) / 2)
    $dy = $dest.Y + [int](($dest.Height - $dh) / 2)
    $G.InterpolationMode = [Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
    $G.PixelOffsetMode = [Drawing.Drawing2D.PixelOffsetMode]::HighQuality
    $G.DrawImage($logo, $dx, $dy, $dw, $dh)
}

function Get-EllipsisText {
    param([Drawing.Graphics]$G, [string]$Text, [Drawing.Font]$Font, [single]$MaxWidth)
    if ([string]::IsNullOrEmpty($Text)) { return "" }
    if ($G.MeasureString($Text, $Font).Width -le $MaxWidth) { return $Text }
    $ellipsis = "…"
    $lo = 0
    $hi = $Text.Length
    while ($lo -lt $hi) {
        $mid = [int](($lo + $hi + 1) / 2)
        $candidate = $Text.Substring(0, $mid).TrimEnd() + $ellipsis
        if ($G.MeasureString($candidate, $Font).Width -le $MaxWidth) { $lo = $mid } else { $hi = $mid - 1 }
    }
    if ($lo -le 0) { return $ellipsis }
    return $Text.Substring(0, $lo).TrimEnd() + $ellipsis
}

function Draw-OutlinedString {
    param(
        [Drawing.Graphics]$G,
        [string]$Text,
        [Drawing.Font]$Font,
        [Drawing.Brush]$Fill,
        [Drawing.RectangleF]$Rect,
        [Drawing.StringFormat]$Format,
        [Drawing.Color]$OutlineColor,
        [single]$PenWidth = 2.2
    )
    $path = New-Object Drawing.Drawing2D.GraphicsPath
    $em = $G.DpiY * $Font.Size / 72.0
    $style = [int]$Font.Style
    $path.AddString($Text, $Font.FontFamily, $style, $em, $Rect, $Format)
    $pen = New-Object Drawing.Pen $OutlineColor, $PenWidth
    $pen.LineJoin = [Drawing.Drawing2D.LineJoin]::Round
    $G.DrawPath($pen, $path)
    $G.FillPath($Fill, $path)
    $pen.Dispose()
    $path.Dispose()
}

function Get-ActivitySigilAngleDeg {
    if ($null -ne $script:SigilAngleOverride) {
        return [double]$script:SigilAngleOverride
    }
    $rev = [double]$script:ActivitySigil.RevolutionSeconds
    if ($rev -le 0.05) { $rev = 1.8 }
    $seconds = [double]$script:SigilClock.Elapsed.TotalSeconds
    return (($seconds / $rev) * 360.0) % 360.0
}

function Draw-ActivitySigil {
    param([Drawing.Graphics]$G)
    $c = $script:Layout.SigilCenter
    $d = [int]$script:Layout.SigilDiameter
    if ($d -lt 16) { return }
    $cx = [single]$c.X
    $cy = [single]$c.Y
    $half = [single]($d / 2.0)
    $dest = [Drawing.Rectangle]::new(
        [int][Math]::Round($cx - $half),
        [int][Math]::Round($cy - $half),
        $d,
        $d
    )

    # Layer 1 — static canonical artwork (pixel-stable; never rotated/scaled dynamically).
    $base = $script:Images["activity_sigil_base.png"]
    if ($base) {
        $G.DrawImage($base, $dest)
    } else {
        # Fallback disc if the asset is missing — still keeps layout readable.
        $disc = New-Object Drawing.SolidBrush ([Drawing.Color]::FromArgb(72, 48, 24))
        $G.FillEllipse($disc, $dest)
        $disc.Dispose()
        $ring = New-Object Drawing.Pen ([Drawing.Color]::FromArgb(200, 160, 80), 2.0)
        $G.DrawEllipse($ring, $dest)
        $ring.Dispose()
    }

    $arcR = $half * [single]$script:ActivitySigil.ArcRadiusNorm
    $stroke = [Math]::Max(2.0, [double]($half * [single]$script:ActivitySigil.ArcStrokeNorm))
    $arcBox = [Drawing.RectangleF]::new($cx - $arcR, $cy - $arcR, $arcR * 2.0, $arcR * 2.0)

    if ($script:Failed) {
        # Error: stop activity arc; mark with shape+glyph (not color alone).
        $warn = New-Object Drawing.SolidBrush ([Drawing.Color]::FromArgb(200, 168, 72, 58))
        $warnR = $half * 0.34
        $G.FillEllipse($warn, $cx - $warnR, $cy - $warnR, $warnR * 2.0, $warnR * 2.0)
        $warn.Dispose()
        $bangFont = New-Object Drawing.Font "Segoe UI", ([Math]::Max(10.0, $half * 0.42)), ([Drawing.FontStyle]::Bold)
        $bangFill = New-Object Drawing.SolidBrush ([Drawing.Color]::FromArgb(250, 240, 220))
        $sf = New-Object Drawing.StringFormat
        $sf.Alignment = [Drawing.StringAlignment]::Center
        $sf.LineAlignment = [Drawing.StringAlignment]::Center
        $bangRect = [Drawing.RectangleF]::new($cx - $half, $cy - $half - 1.0, $half * 2.0, $half * 2.0)
        Draw-OutlinedString -G $G -Text "!" -Font $bangFont -Fill $bangFill -Rect $bangRect -Format $sf `
            -OutlineColor ([Drawing.Color]::FromArgb(40, 16, 10)) -PenWidth 2.0
        $bangFont.Dispose(); $bangFill.Dispose(); $sf.Dispose()
        return
    }

    # Layer 2 — procedural activity overlay (launcher uses Indeterminate).
    # GDI+ DrawArc: 0° = 3 o'clock, clockwise positive. Offset so motion reads from top.
    $spin = [single]((Get-ActivitySigilAngleDeg) - 90.0)
    $span = [single]$script:ActivitySigil.IndeterminateSpanDeg
    $glow = New-Object Drawing.Pen $script:ActivitySigil.ArcGlowColor, ([single]($stroke + 2.4))
    $glow.StartCap = [Drawing.Drawing2D.LineCap]::Round
    $glow.EndCap = [Drawing.Drawing2D.LineCap]::Round
    $G.DrawArc($glow, $arcBox, $spin, $span)
    $glow.Dispose()
    $penArc = New-Object Drawing.Pen $script:ActivitySigil.ArcColor, ([single]$stroke)
    $penArc.StartCap = [Drawing.Drawing2D.LineCap]::Round
    $penArc.EndCap = [Drawing.Drawing2D.LineCap]::Round
    $G.DrawArc($penArc, $arcBox, $spin, $span)
    $penArc.Dispose()
}

function Draw-ProgressFill {
    param([Drawing.Graphics]$G)
    if ($script:Failed) { return }
    $track = $script:Layout.Track
    $insetX = 2
    $insetY = 1
    $inner = [Drawing.Rectangle]::new(
        $track.X + $insetX,
        $track.Y + $insetY,
        [Math]::Max(8, $track.Width - ($insetX * 2)),
        [Math]::Max(5, $track.Height - ($insetY * 2))
    )
    $pct = [Math]::Max(0.0, [Math]::Min(1.0, [double]$script:Progress01))
    $fillW = [int][Math]::Floor($inner.Width * $pct)
    if ($fillW -lt 1) { return }
    $fill = [Drawing.Rectangle]::new([int]$inner.X, [int]$inner.Y, [int]$fillW, [int]$inner.Height)
    $path = New-Object Drawing.Drawing2D.GraphicsPath
    $radius = [Math]::Max(2, [int]($fill.Height / 2))
    $d = $radius * 2
    if ($fill.Width -le $d) {
        $tiny = New-Object Drawing.SolidBrush ([Drawing.Color]::FromArgb(230, 175, 70))
        $G.FillEllipse($tiny, $fill.X, $fill.Y, $fill.Width, $fill.Height)
        $tiny.Dispose()
        $path.Dispose()
    } else {
        $arcRight = ($fill.X + $fill.Width) - $d
        $path.AddArc($fill.X, $fill.Y, $d, $d, 90, 180)
        $path.AddArc($arcRight, $fill.Y, $d, $d, 270, 180)
        $path.CloseFigure()
        $fillBrush = New-Object Drawing.Drawing2D.LinearGradientBrush(
            $fill,
            [Drawing.Color]::FromArgb(235, 185, 80),
            [Drawing.Color]::FromArgb(165, 105, 35),
            0.0
        )
        $G.FillPath($fillBrush, $path)
        $fillBrush.Dispose()
        $hi = New-Object Drawing.Pen ([Drawing.Color]::FromArgb(140, 255, 230, 170), 1.2)
        $G.DrawLine($hi, $fill.X + $radius, $fill.Y + 1, ($fill.X + $fill.Width) - $radius, $fill.Y + 1)
        $hi.Dispose()
        $path.Dispose()
    }

    $pctLabel = ("{0}%" -f [int][Math]::Round($pct * 100.0))
    $pctFont = New-Object Drawing.Font "Segoe UI", 8, ([Drawing.FontStyle]::Bold)
    $pctBrush = New-Object Drawing.SolidBrush ([Drawing.Color]::FromArgb(250, 240, 220))
    $sf = New-Object Drawing.StringFormat
    $sf.Alignment = [Drawing.StringAlignment]::Center
    $sf.LineAlignment = [Drawing.StringAlignment]::Center
    $labelRect = [Drawing.RectangleF]::new(
        [single]$track.X,
        [single]($track.Y - 1),
        [single]$track.Width,
        [single]($track.Height + 2)
    )
    Draw-OutlinedString -G $G -Text $pctLabel -Font $pctFont -Fill $pctBrush -Rect $labelRect -Format $sf `
        -OutlineColor ([Drawing.Color]::FromArgb(40, 22, 10)) -PenWidth 1.4
    $pctFont.Dispose(); $pctBrush.Dispose(); $sf.Dispose()
}

function Draw-ArtButton {
    param(
        [Drawing.Graphics]$G,
        [Drawing.Rectangle]$Rect,
        [string]$NormalKey,
        [string]$HoverKey,
        [string]$Id,
        [string]$Label
    )
    $img = $script:Images[$NormalKey]
    if ($script:HoverButton -eq $Id -and $script:Images[$HoverKey]) {
        $img = $script:Images[$HoverKey]
    }
    if ($img) {
        $G.DrawImage($img, $Rect)
    } else {
        $brush = New-Object Drawing.SolidBrush ([Drawing.Color]::FromArgb(48, 42, 34))
        $G.FillRectangle($brush, $Rect)
        $brush.Dispose()
        $pen = New-Object Drawing.Pen ([Drawing.Color]::FromArgb(120, 96, 60), 1)
        $G.DrawRectangle($pen, $Rect)
        $pen.Dispose()
    }
    # Inset label into usable button face (clear of decorative metal rim).
    $labelRect = [Drawing.RectangleF]::new(
        [single]($Rect.X + 8),
        [single]($Rect.Y + 6),
        [single]($Rect.Width - 16),
        [single]($Rect.Height - 12)
    )
    $fontSize = if ($Label.Length -gt 12) { 10.0 } else { 11.0 }
    $font = New-Object Drawing.Font "Segoe UI", $fontSize, ([Drawing.FontStyle]::Bold)
    $brush = New-Object Drawing.SolidBrush ([Drawing.Color]::FromArgb(250, 240, 220))
    $sf = New-Object Drawing.StringFormat
    $sf.Alignment = [Drawing.StringAlignment]::Center
    $sf.LineAlignment = [Drawing.StringAlignment]::Center
    $sf.Trimming = [Drawing.StringTrimming]::EllipsisCharacter
    $sf.FormatFlags = [Drawing.StringFormatFlags]::NoWrap
    Draw-OutlinedString -G $G -Text $Label -Font $font -Fill $brush -Rect $labelRect -Format $sf `
        -OutlineColor ([Drawing.Color]::FromArgb(40, 20, 12)) -PenWidth 2.0
    $font.Dispose(); $brush.Dispose(); $sf.Dispose()
}

function Get-HitButton {
    param([Drawing.Point]$Pt)
    if ($script:ShowRetry -and $script:Layout.Retry.Contains($Pt)) { return "retry" }
    if ($script:ShowViewLog -and $script:Layout.ViewLog.Contains($Pt)) { return "viewlog" }
    if ($script:Layout.Cancel.Contains($Pt)) { return "cancel" }
    return ""
}

function Invoke-SplashCancelOrExit {
    if ($script:Failed) {
        $script:AllowClose = $true
        $script:Closing = $true
        $script:Form.Close()
        return
    }
    Write-SplashLog "cancel requested for attempt $($script:AttemptId)"
    $script:Status = "Cancelling…"
    Update-SplashCanvas
    if ($null -ne $script:OwnedCargo -and -not $script:OwnedCargo.HasExited) {
        Stop-OwnedTree -Process $script:OwnedCargo
        $script:OwnedCargo = $null
        Show-ErrorState "Build cancelled."
        return
    }
    if ($null -ne $script:OwnedHub -and -not $script:OwnedHub.HasExited) {
        Stop-OwnedTree -Process $script:OwnedHub
        $script:OwnedHub = $null
        Show-ErrorState "Launch cancelled."
        return
    }
    $script:AllowClose = $true
    $script:Closing = $true
    $script:Form.Close()
}

function Ensure-SplashBaseLayer {
    if ($script:BaseLayer) { return }
    $w = $script:Layout.W
    $h = $script:Layout.H
    $bmp = New-Object Drawing.Bitmap $w, $h
    $g = [Drawing.Graphics]::FromImage($bmp)
    try {
        $g.Clear([Drawing.Color]::FromArgb(18, 16, 14))
        $g.SmoothingMode = [Drawing.Drawing2D.SmoothingMode]::HighQuality
        $g.InterpolationMode = [Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
        $g.PixelOffsetMode = [Drawing.Drawing2D.PixelOffsetMode]::HighQuality
        $rect = New-Object Drawing.Rectangle 0, 0, $w, $h
        $bg = $script:Images["dev_hub_splash_background.png"]
        if ($bg) {
            $g.DrawImage($bg, $rect)
        } else {
            $brush = New-Object Drawing.Drawing2D.LinearGradientBrush(
                $rect,
                [Drawing.Color]::FromArgb(34, 30, 26),
                [Drawing.Color]::FromArgb(14, 12, 12),
                90.0
            )
            $g.FillRectangle($brush, $rect)
            $brush.Dispose()
        }

        $sign = $script:Images["title_sign.png"]
        if ($sign) { $g.DrawImage($sign, $script:Layout.Sign) }
        # Brand logo is drawn each frame in Update-SplashCanvas (animated GIF).

        $plaque = $script:Images["developer_hub_plaque.png"]
        if ($plaque) { $g.DrawImage($plaque, $script:Layout.Plaque) }
        $plaqueFont = New-Object Drawing.Font "Segoe UI", 17, ([Drawing.FontStyle]::Bold)
        $plaqueBrush = New-Object Drawing.SolidBrush ([Drawing.Color]::FromArgb(250, 240, 210))
        $sf = New-Object Drawing.StringFormat
        $sf.Alignment = [Drawing.StringAlignment]::Center
        $sf.LineAlignment = [Drawing.StringAlignment]::Center
        # Optically center in wood span to the right of the gear medallion.
        $plaqueTextRect = [Drawing.RectangleF]::new(
            [single]($script:Layout.Plaque.X + 56),
            [single]($script:Layout.Plaque.Y + 2),
            [single]($script:Layout.Plaque.Width - 72),
            [single]($script:Layout.Plaque.Height - 4)
        )
        Draw-OutlinedString -G $g -Text "Developer Hub" -Font $plaqueFont -Fill $plaqueBrush -Rect $plaqueTextRect -Format $sf `
            -OutlineColor ([Drawing.Color]::FromArgb(28, 16, 8)) -PenWidth 2.6
        $plaqueFont.Dispose(); $plaqueBrush.Dispose(); $sf.Dispose()

        $panel = $script:Images["loading_panel.png"]
        if ($panel) {
            $g.DrawImage($panel, $script:Layout.Panel)
        } else {
            $pb = New-Object Drawing.SolidBrush ([Drawing.Color]::FromArgb(210, 190, 155))
            $g.FillRectangle($pb, $script:Layout.Panel)
            $pb.Dispose()
        }

        $footer = $script:Images["footer_strip.png"]
        if ($footer) { $g.DrawImage($footer, $script:Layout.Footer) }
    } finally {
        $g.Dispose()
    }
    $script:BaseLayer = $bmp
}

function Update-SplashCanvas {
    if (-not $script:Canvas -or $script:Canvas.IsDisposed) { return }
    try {
        Ensure-SplashBaseLayer
        $w = $script:Layout.W
        $h = $script:Layout.H
        $bmp = New-Object Drawing.Bitmap $w, $h
        $g = [Drawing.Graphics]::FromImage($bmp)
        try {
            $g.SmoothingMode = [Drawing.Drawing2D.SmoothingMode]::HighQuality
            $g.InterpolationMode = [Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
            $g.PixelOffsetMode = [Drawing.Drawing2D.PixelOffsetMode]::HighQuality
            $g.DrawImage($script:BaseLayer, 0, 0, $w, $h)

            if ($script:LogoFrames.Count -gt 0) {
                Draw-BrandLogo -G $g
            } else {
                $brandFont = New-Object Drawing.Font "Segoe UI", 20.5, ([Drawing.FontStyle]::Bold)
                $brandBrush = New-Object Drawing.SolidBrush ([Drawing.Color]::FromArgb(249, 238, 216))
                $sfBrand = New-Object Drawing.StringFormat
                $sfBrand.Alignment = [Drawing.StringAlignment]::Center
                $sfBrand.LineAlignment = [Drawing.StringAlignment]::Center
                $fallback = [Drawing.RectangleF]::new(
                    [single]$script:Layout.Logo.X,
                    [single]$script:Layout.Logo.Y,
                    [single]$script:Layout.Logo.Width,
                    [single]$script:Layout.Logo.Height
                )
                Draw-OutlinedString -G $g -Text "PURGATORY" -Font $brandFont -Fill $brandBrush -Rect $fallback -Format $sfBrand `
                    -OutlineColor ([Drawing.Color]::FromArgb(35, 22, 12)) -PenWidth 2.8
                $brandFont.Dispose(); $brandBrush.Dispose(); $sfBrand.Dispose()
            }

            Draw-ActivitySigil -G $g

            $stageFont = New-Object Drawing.Font "Segoe UI", 14, ([Drawing.FontStyle]::Bold)
            $statusFont = New-Object Drawing.Font "Segoe UI", 11
            if ($script:Failed) {
                $stageBrush = New-Object Drawing.SolidBrush ([Drawing.Color]::FromArgb(120, 42, 32))
            } else {
                $stageBrush = New-Object Drawing.SolidBrush ([Drawing.Color]::FromArgb(32, 20, 10))
            }
            $statusBrush = New-Object Drawing.SolidBrush ([Drawing.Color]::FromArgb(55, 35, 16))
            $sfLeft = New-Object Drawing.StringFormat
            $sfLeft.Alignment = [Drawing.StringAlignment]::Near
            $sfLeft.LineAlignment = [Drawing.StringAlignment]::Near
            $sfLeft.Trimming = [Drawing.StringTrimming]::EllipsisCharacter
            $sfLeft.FormatFlags = [Drawing.StringFormatFlags]::NoWrap
            $g.DrawString([string]$script:Stage, $stageFont, $stageBrush, $script:Layout.Stage, $sfLeft)
            $statusText = Get-EllipsisText -G $g -Text ([string]$script:Status) -Font $statusFont -MaxWidth $script:Layout.Status.Width
            $g.DrawString($statusText, $statusFont, $statusBrush, $script:Layout.Status, $sfLeft)
            $stageFont.Dispose(); $statusFont.Dispose(); $stageBrush.Dispose(); $statusBrush.Dispose(); $sfLeft.Dispose()

            Draw-ProgressFill -G $g

            if ($script:ShowRetry) {
                Draw-ArtButton -G $g -Rect $script:Layout.Retry -NormalKey "button_primary_normal.png" -HoverKey "button_primary_hover.png" -Id "retry" -Label "Retry"
            }
            if ($script:ShowViewLog) {
                Draw-ArtButton -G $g -Rect $script:Layout.ViewLog -NormalKey "button_primary_normal.png" -HoverKey "button_primary_hover.png" -Id "viewlog" -Label "View Build Log"
            }
            Draw-ArtButton -G $g -Rect $script:Layout.Cancel -NormalKey "button_cancel_normal.png" -HoverKey "button_cancel_hover.png" -Id "cancel" -Label $script:CancelLabel

            # Version/Phase dead-center on the footer art — glyphs only, fully transparent background.
            $footFont = New-Object Drawing.Font "Segoe UI", 11, ([Drawing.FontStyle]::Bold)
            $footBrush = New-Object Drawing.SolidBrush ([Drawing.Color]::FromArgb(255, 248, 232))
            $verRect = $script:Layout.Version
            $verSource = [string]$script:VersionText
            $maxW = $verRect.Width - 80
            if ($g.MeasureString($verSource, $footFont).Width -gt $maxW) {
                $verSource = Get-WorkspaceIdentityText -Compact
            }
            $verText = Get-EllipsisText -G $g -Text $verSource -Font $footFont -MaxWidth ([single]$maxW)
            $sfFoot = New-Object Drawing.StringFormat
            $sfFoot.Alignment = [Drawing.StringAlignment]::Center
            $sfFoot.LineAlignment = [Drawing.StringAlignment]::Center
            $sfFoot.FormatFlags = [Drawing.StringFormatFlags]::NoWrap
            $g.TextRenderingHint = [Drawing.Text.TextRenderingHint]::AntiAliasGridFit
            $g.CompositingMode = [Drawing.Drawing2D.CompositingMode]::SourceOver
            # Path outline only — never FillRectangle behind the identity line.
            Draw-OutlinedString -G $g -Text $verText -Font $footFont -Fill $footBrush -Rect $verRect -Format $sfFoot `
                -OutlineColor ([Drawing.Color]::FromArgb(40, 18, 10)) -PenWidth 1.5
            $footFont.Dispose(); $footBrush.Dispose(); $sfFoot.Dispose()
        } finally {
            $g.Dispose()
        }
        $old = $script:Canvas.Image
        $script:Canvas.Image = $bmp
        if ($old) { $old.Dispose() }
    } catch {
        Write-SplashLog "canvas paint failed: $($_.Exception.Message)"
        Write-SplashLog ("canvas paint at " + $_.InvocationInfo.PositionMessage)
    }
}

function Export-SplashCanvasDump {
    param([string]$Path)
    if ([string]::IsNullOrWhiteSpace($Path)) { return }
    if (-not $script:Canvas -or -not $script:Canvas.Image) { return }
    try {
        $dir = Split-Path -Parent $Path
        if ($dir) { New-Item -ItemType Directory -Force -Path $dir | Out-Null }
        $script:Canvas.Image.Save($Path, [Drawing.Imaging.ImageFormat]::Png)
        Write-SplashLog ("canvas dump written " + $Path)
    } catch {
        Write-SplashLog "canvas dump failed: $($_.Exception.Message)"
    }
}

# --- UI ---
$script:Form = New-Object Windows.Forms.Form
$script:Form.Text = "PURGATORY Developer Hub"
$script:Form.FormBorderStyle = [Windows.Forms.FormBorderStyle]::None
$script:Form.ControlBox = $false
$script:Form.ShowInTaskbar = $true
$script:Form.StartPosition = [Windows.Forms.FormStartPosition]::CenterScreen
$script:Form.ClientSize = New-Object Drawing.Size $script:Layout.W, $script:Layout.H
$script:Form.BackColor = [Drawing.Color]::FromArgb(18, 16, 14)
$script:Form.KeyPreview = $true
$script:Form.TopMost = $false

foreach ($name in @(
    "dev_hub_splash_background.png",
    "title_sign.png",
    "developer_hub_plaque.png",
    "loading_panel.png",
    "activity_sigil_base.png",
    "footer_strip.png",
    "button_primary_normal.png",
    "button_primary_hover.png",
    "button_cancel_normal.png",
    "button_cancel_hover.png"
)) {
    $script:Images[$name] = Load-ImageSafe $name
    if ($script:Images[$name]) {
        Write-SplashLog ("loaded asset " + $name)
    } else {
        Write-SplashLog ("missing asset " + $name)
    }
}
Load-LogoAnimation

$script:Canvas = New-Object Windows.Forms.PictureBox
$script:Canvas.Dock = [Windows.Forms.DockStyle]::Fill
$script:Canvas.SizeMode = [Windows.Forms.PictureBoxSizeMode]::Normal
$script:Canvas.BackColor = [Drawing.Color]::FromArgb(18, 16, 14)
$script:Form.Controls.Add($script:Canvas)

# Hidden labels retained only so Set-Stage can assign without null checks.
$script:StageLabel = New-Object Windows.Forms.Label
$script:StageLabel.Visible = $false
$script:StatusLabel = New-Object Windows.Forms.Label
$script:StatusLabel.Visible = $false
$script:Form.Controls.Add($script:StageLabel)
$script:Form.Controls.Add($script:StatusLabel)

$script:Canvas.Add_MouseMove({
    param($sender, $e)
    if ($null -ne $script:DragOffset) {
        $screen = $script:Form.PointToScreen($e.Location)
        $script:Form.Location = New-Object Drawing.Point ($screen.X - $script:DragOffset.X), ($screen.Y - $script:DragOffset.Y)
        return
    }
    $hit = Get-HitButton -Pt $e.Location
    if ($hit -ne $script:HoverButton) {
        $script:HoverButton = $hit
        if ($hit) { $script:Canvas.Cursor = [Windows.Forms.Cursors]::Hand } else { $script:Canvas.Cursor = [Windows.Forms.Cursors]::Default }
        Update-SplashCanvas
    }
})
$script:Canvas.Add_MouseDown({
    param($sender, $e)
    if ($e.Button -ne [Windows.Forms.MouseButtons]::Left) { return }
    $hit = Get-HitButton -Pt $e.Location
    if ($hit -eq "cancel") {
        Invoke-SplashCancelOrExit
        return
    }
    if ($hit -eq "retry") {
        if ($script:Failed) { Start-BootstrapAttempt }
        return
    }
    if ($hit -eq "viewlog") {
        if (Test-Path -LiteralPath $script:BuildLogPath) {
            Start-Process -FilePath "notepad.exe" -ArgumentList @($script:BuildLogPath) | Out-Null
        } else {
            [Windows.Forms.MessageBox]::Show("No build log yet.", "PURGATORY Developer Hub") | Out-Null
        }
        return
    }
    $script:DragOffset = New-Object Drawing.Point $e.X, $e.Y
})
$script:Canvas.Add_MouseUp({
    $script:DragOffset = $null
})
$script:Canvas.Add_MouseLeave({
    $script:DragOffset = $null
    if ($script:HoverButton) {
        $script:HoverButton = ""
        $script:Canvas.Cursor = [Windows.Forms.Cursors]::Default
        Update-SplashCanvas
    }
})

$script:Form.Add_KeyDown({
    param($sender, $e)
    if ($e.KeyCode -eq [Windows.Forms.Keys]::Escape) {
        Invoke-SplashCancelOrExit
        $e.Handled = $true
    }
})

$script:Timer = New-Object Windows.Forms.Timer
$script:Timer.Interval = 110
$script:Timer.Add_Tick({
    if ($script:Closing) { return }
    try {
        if ($script:LogoFrames.Count -gt 0) {
            $script:LogoFrameIndex++
        }
        # Always repaint: brand GIF + Activity Sigil elapsed-time arc (arc freezes when Failed).
        Update-SplashCanvas
    } catch {
        Write-SplashLog "timer tick failed: $($_.Exception.Message)"
    }
})

$script:Form.Add_FormClosing({
    param($sender, $e)
    if (-not $script:AllowClose -and -not $script:Closing) {
        # No Windows chrome close; route through Cancel/Exit semantics.
        $e.Cancel = $true
        Invoke-SplashCancelOrExit
        return
    }
    $script:Closing = $true
    try { $script:Timer.Stop() } catch { }
    if ($null -ne $script:OwnedCargo -and -not $script:OwnedCargo.HasExited) {
        Stop-OwnedTree -Process $script:OwnedCargo
        $script:OwnedCargo = $null
    }
    if ($null -ne $script:OwnedHub -and -not $script:OwnedHub.HasExited -and -not (Read-TokenFile -Path $script:ReadyFile -ExpectedToken $script:Token)) {
        Stop-OwnedTree -Process $script:OwnedHub
        $script:OwnedHub = $null
    }
    Remove-SignalFiles
    Release-BootstrapLock
})

$script:Form.Add_Shown({
    $script:UiReady = $true
    $script:VersionText = Get-WorkspaceIdentityText
    Update-SplashCanvas
    $script:Timer.Start()
    $preview = $env:PURGATORY_SPLASH_PREVIEW
    $dump = $env:PURGATORY_SPLASH_CANVAS_DUMP
    if ($preview -eq "loading") {
        Set-BootstrapProgress 0.47 -Force
        if ($script:LogoFrames.Count -gt 0) {
            # Prefer a bright mid-animation frame for verification dumps.
            $script:LogoFrameIndex = [Math]::Min(3, ($script:LogoFrames.Count - 1))
        }
        Set-Stage -Stage "Building Developer Hub" -Status "cargo build -p purgatory-dev-hub"
        if ($dump) {
            $dumpDir = Split-Path -Parent $dump
            $dumpBase = [IO.Path]::GetFileNameWithoutExtension($dump)
            $dumpExt = [IO.Path]::GetExtension($dump)
            if (-not $dumpExt) { $dumpExt = ".png" }
            foreach ($ang in @(0, 120, 240)) {
                $script:SigilAngleOverride = [double]$ang
                Update-SplashCanvas
                $anglePath = Join-Path $dumpDir ($dumpBase + "_sigil_" + $ang + $dumpExt)
                Export-SplashCanvasDump -Path $anglePath
            }
            $script:SigilAngleOverride = 40.0
            Update-SplashCanvas
            Export-SplashCanvasDump -Path $dump
            $script:SigilAngleOverride = $null
        } else {
            Update-SplashCanvas
        }
        return
    }
    if ($preview -eq "error") {
        Set-BootstrapProgress 0.0 -Force
        if ($script:LogoFrames.Count -gt 0) {
            $script:LogoFrameIndex = [Math]::Min(3, ($script:LogoFrames.Count - 1))
        }
        Show-ErrorState "Build failed (preview). Open the build log for details."
        Export-SplashCanvasDump -Path $dump
        return
    }
    Start-BootstrapAttempt
})

function Read-BuildLogProgress {
    param([string]$LogPath, [ref]$Offset, [ref]$ExePath)
    if (-not (Test-Path -LiteralPath $LogPath)) { return }
    try {
        $fs = [IO.File]::Open($LogPath, [IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::ReadWrite)
        try {
            if ($Offset.Value -gt $fs.Length) { $Offset.Value = 0 }
            $fs.Seek($Offset.Value, [IO.SeekOrigin]::Begin) | Out-Null
            $sr = New-Object IO.StreamReader($fs, [Text.UTF8Encoding]::new($false), $true, 4096, $true)
            $advanced = $false
            while ($null -ne ($line = $sr.ReadLine())) {
                if ([string]::IsNullOrWhiteSpace($line)) { continue }
                if ($line.StartsWith("{")) {
                    try {
                        $obj = $line | ConvertFrom-Json
                        if ($obj.reason -eq "compiler-artifact") {
                            $script:CargoArtifacts++
                            $advanced = $true
                            if ($obj.target -and $obj.target.name -eq "purgatory-dev-hub" -and $obj.executable) {
                                $ExePath.Value = [string]$obj.executable
                            }
                        }
                        if ($obj.reason -eq "build-finished") {
                            Set-BootstrapProgress 0.72
                        }
                        if ($obj.reason -eq "compiler-message" -and $obj.message -and $obj.message.rendered) {
                            $script:Status = ([string]$obj.message.rendered).Split("`n")[0]
                        }
                    } catch { }
                } else {
                    $script:Status = $line.Substring(0, [Math]::Min(120, $line.Length))
                }
            }
            $Offset.Value = $fs.Position
            $sr.Dispose()
            if ($advanced) {
                Set-BootstrapProgress (Map-CargoArtifactProgress)
            }
        } finally {
            $fs.Dispose()
        }
    } catch { }
}

function Start-CargoBuild {
    param([string]$CargoPath, [int]$Attempt)
    Set-BootstrapProgress 0.12
    Set-Stage -Stage "Building Developer Hub" -Status "cargo build -p purgatory-dev-hub"
    Write-SplashLog "starting cargo build (attempt $Attempt)"
    $outLog = Join-Path $script:LogDir "hub-bootstrap-build.stdout.log"
    $errLog = Join-Path $script:LogDir "hub-bootstrap-build.stderr.log"
    foreach ($p in @($script:BuildLogPath, $outLog, $errLog)) {
        if (Test-Path -LiteralPath $p) {
            Remove-Item -LiteralPath $p -Force -ErrorAction SilentlyContinue
        }
    }
    New-Item -ItemType File -Path $script:BuildLogPath -Force | Out-Null

    $proc = Start-Process -FilePath $CargoPath `
        -ArgumentList @("build", "-p", "purgatory-dev-hub", "--message-format=json") `
        -WorkingDirectory $script:Root `
        -RedirectStandardOutput $outLog `
        -RedirectStandardError $errLog `
        -WindowStyle Hidden `
        -PassThru
    if (-not $proc) { throw "failed to start cargo" }
    $script:OwnedCargo = $proc
    Write-SplashLog "cargo pid $($proc.Id)"

    $offsetOut = 0
    $offsetErr = 0
    $exeFromJson = $null
    while (-not $proc.HasExited) {
        if ($script:Closing -or $Attempt -ne $script:AttemptId) {
            Stop-OwnedTree -Process $proc
            $script:OwnedCargo = $null
            return @{ Ok = $false; Cancelled = $true; Exe = $null }
        }
        Read-BuildLogProgress -LogPath $outLog -Offset ([ref]$offsetOut) -ExePath ([ref]$exeFromJson)
        Read-BuildLogProgress -LogPath $errLog -Offset ([ref]$offsetErr) -ExePath ([ref]$exeFromJson)
        # Mirror into combined build log for "View Build Log".
        try {
            if (Test-Path -LiteralPath $outLog) { Get-Content -LiteralPath $outLog -Tail 5 -ErrorAction SilentlyContinue | Out-Null }
            Copy-Item -LiteralPath $outLog -Destination $script:BuildLogPath -Force -ErrorAction SilentlyContinue
            if (Test-Path -LiteralPath $errLog) {
                Get-Content -LiteralPath $errLog -ErrorAction SilentlyContinue | Add-Content -LiteralPath $script:BuildLogPath -Encoding UTF8 -ErrorAction SilentlyContinue
            }
        } catch { }
        [Windows.Forms.Application]::DoEvents()
        Start-Sleep -Milliseconds 100
    }
    try { $proc.WaitForExit(5000) | Out-Null } catch { }
    Start-Sleep -Milliseconds 150
    Read-BuildLogProgress -LogPath $outLog -Offset ([ref]$offsetOut) -ExePath ([ref]$exeFromJson)
    Read-BuildLogProgress -LogPath $errLog -Offset ([ref]$offsetErr) -ExePath ([ref]$exeFromJson)
    try {
        $combined = @()
        if (Test-Path -LiteralPath $outLog) { $combined += Get-Content -LiteralPath $outLog -ErrorAction SilentlyContinue }
        if (Test-Path -LiteralPath $errLog) { $combined += Get-Content -LiteralPath $errLog -ErrorAction SilentlyContinue }
        $combined | Set-Content -LiteralPath $script:BuildLogPath -Encoding UTF8
    } catch { }
    Update-SplashCanvas

    if ($Attempt -ne $script:AttemptId) {
        return @{ Ok = $false; Cancelled = $true; Exe = $null }
    }

    $exit = 1
    try { $exit = [int]$proc.ExitCode } catch { $exit = 1 }
    $script:OwnedCargo = $null
    Write-SplashLog "cargo exit $exit"
    if ($exit -ne 0) {
        return @{ Ok = $false; Cancelled = $false; Exe = $null; ExitCode = $exit }
    }
    Set-BootstrapProgress 0.75

    $exe = $exeFromJson
    if ([string]::IsNullOrWhiteSpace($exe) -or -not (Test-Path -LiteralPath $exe)) {
        $td = Resolve-TargetDirectory -CargoPath $CargoPath
        $fallback = Join-Path $td "debug\purgatory-dev-hub.exe"
        if (Test-Path -LiteralPath $fallback) { $exe = $fallback }
    }
    if ([string]::IsNullOrWhiteSpace($exe) -or -not (Test-Path -LiteralPath $exe)) {
        return @{ Ok = $false; Cancelled = $false; Exe = $null; ExitCode = 0; MissingExe = $true }
    }
    Write-SplashLog "resolved exe $exe"
    return @{ Ok = $true; Cancelled = $false; Exe = $exe }
}

function Start-HubAndWait {
    param([string]$ExePath, [int]$Attempt)
    Set-BootstrapProgress 0.82
    Set-Stage -Stage "Launching Developer Hub" -Status ([IO.Path]::GetFileName($ExePath))
    Remove-SignalFiles

    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = $ExePath
    $psi.WorkingDirectory = $script:Root
    $psi.UseShellExecute = $false
    $psi.CreateNoWindow = $true
    $psi.EnvironmentVariables["PURGATORY_HUB_BOOTSTRAP_TOKEN"] = $script:Token
    $psi.EnvironmentVariables["PURGATORY_HUB_BOOTSTRAP_READY_FILE"] = $script:ReadyFile
    $psi.EnvironmentVariables["PURGATORY_HUB_BOOTSTRAP_FAIL_FILE"] = $script:FailFile

    $hub = New-Object Diagnostics.Process
    $hub.StartInfo = $psi
    if (-not $hub.Start()) { throw "failed to start Developer Hub" }
    $script:OwnedHub = $hub

    Set-BootstrapProgress 0.88
    Set-Stage -Stage "Initializing workspace" -Status "Waiting for Hub readiness…"
    Write-SplashLog "waiting for ready file $($script:ReadyFile)"
    $deadline = [datetime]::UtcNow.AddMinutes(2)
    $lastPulse = [datetime]::UtcNow
    $waitStart = [datetime]::UtcNow
    while ([datetime]::UtcNow -lt $deadline) {
        if ($script:Closing -or $Attempt -ne $script:AttemptId) {
            return @{ Ok = $false; Cancelled = $true }
        }
        try { $hub.Refresh() } catch { }
        if ($hub.HasExited) {
            $code = 1
            try { $code = [int]$hub.ExitCode } catch { }
            return @{ Ok = $false; Cancelled = $false; PrematureExit = $true; ExitCode = $code }
        }
        $waitFrac = [Math]::Min(1.0, (([datetime]::UtcNow - $waitStart).TotalSeconds / 20.0))
        Set-BootstrapProgress (0.88 + 0.08 * $waitFrac)
        if (Test-Path -LiteralPath $script:ReadyFile) {
            $ready = Read-TokenFile -Path $script:ReadyFile -ExpectedToken $script:Token
            if ($ready) {
                Write-SplashLog "readiness confirmed for token $($script:Token)"
                Set-BootstrapProgress 1.0
                Set-Stage -Stage "Ready" -Status "Developer Hub is ready."
                # Release ownership: Hub continues independently.
                $script:OwnedHub = $null
                Remove-SignalFiles
                return @{ Ok = $true }
            }
        }
        if (Test-Path -LiteralPath $script:FailFile) {
            $fail = Read-TokenFile -Path $script:FailFile -ExpectedToken $script:Token
            if ($fail) {
                $detail = $fail.Detail
                if ([string]::IsNullOrWhiteSpace($detail)) { $detail = "Developer Hub reported startup failure." }
                return @{ Ok = $false; Cancelled = $false; FailReason = $detail }
            }
        }
        if (([datetime]::UtcNow - $lastPulse).TotalSeconds -ge 2) {
            Write-SplashLog "still waiting ready=$(Test-Path -LiteralPath $script:ReadyFile) fail=$(Test-Path -LiteralPath $script:FailFile)"
            $lastPulse = [datetime]::UtcNow
        }
        [Windows.Forms.Application]::DoEvents()
        Start-Sleep -Milliseconds 50
    }
    Write-SplashLog "readiness wait timed out"
    return @{ Ok = $false; Cancelled = $false; Timeout = $true }
}

function Start-BootstrapAttempt {
    $script:AttemptId++
    $attempt = $script:AttemptId
    $script:Failed = $false
    Hide-ActionButtons
    Remove-SignalFiles
    Reset-BootstrapProgress
    # New attempt token so stale ready/fail files cannot succeed a retry.
    $script:Token = [guid]::NewGuid().ToString("N")
    $script:ReadyFile = Join-Path $script:LogDir ("hub-ready-" + $script:Token + ".tmp")
    $script:FailFile = Join-Path $script:LogDir ("hub-fail-" + $script:Token + ".tmp")

    try {
        Set-BootstrapProgress 0.05
        Set-Stage -Stage "Checking workspace" -Status $script:Root

        if (-not (Test-Path -LiteralPath (Join-Path $script:Root "PHASE")) -or -not (Test-Path -LiteralPath (Join-Path $script:Root "Cargo.toml"))) {
            Show-ErrorState "Not a PURGATORY workspace root."
            return
        }

        if (-not (Test-Path -LiteralPath $script:DbEnvPath)) {
            $script:Status = "Missing config\local\database.env (Hub can still open; Check/Start need it)."
            Update-SplashCanvas
        }

        $hubLock = Test-HubLockState
        if ($hubLock.Result -eq "Held") {
            Show-ErrorState "Developer Hub is already open for this workspace."
            $script:ShowRetry = $false
            $script:ShowViewLog = $false
            $script:CancelLabel = "Exit"
            Update-SplashCanvas
            return
        }
        if ($hubLock.Result -eq "Error") {
            Show-ErrorState ("Could not inspect Hub lock: " + $hubLock.Detail)
            return
        }

        $cargo = Find-CargoPath
        if (-not $cargo) {
            Show-ErrorState "cargo was not found on PATH."
            return
        }

        if ($attempt -ne $script:AttemptId) { return }

        $build = Start-CargoBuild -CargoPath $cargo -Attempt $attempt
        if ($attempt -ne $script:AttemptId) { return }
        if ($build.Cancelled) {
            Show-ErrorState "Build cancelled."
            return
        }
        if (-not $build.Ok) {
            if ($build.MissingExe) {
                Show-ErrorState "Build reported success but purgatory-dev-hub.exe was not found."
            } else {
                Show-ErrorState ("Build failed (exit " + $build.ExitCode + "). Open the build log for details.")
            }
            return
        }

        $launch = Start-HubAndWait -ExePath $build.Exe -Attempt $attempt
        if ($attempt -ne $script:AttemptId) { return }
        if ($launch.Cancelled) {
            Show-ErrorState "Launch cancelled."
            return
        }
        if ($launch.PrematureExit) {
            Show-ErrorState ("Developer Hub exited before readiness (exit " + $launch.ExitCode + ").")
            return
        }
        if ($launch.Timeout) {
            Show-ErrorState "Timed out waiting for Developer Hub readiness."
            return
        }
        if (-not $launch.Ok) {
            $reason = $launch.FailReason
            if (-not $reason) { $reason = "Developer Hub startup failed." }
            Show-ErrorState $reason
            return
        }

        $script:AllowClose = $true
        $script:Closing = $true
        $script:Form.Close()
    } catch {
        Write-SplashLog "attempt failed: $($_.Exception.Message)"
        Show-ErrorState $_.Exception.Message
    }
}

# --- main ---
try {
    if (-not (Acquire-BootstrapLock)) {
        [Windows.Forms.MessageBox]::Show(
            "A Developer Hub bootstrap is already running for this workspace.",
            "PURGATORY Developer Hub",
            [Windows.Forms.MessageBoxButtons]::OK,
            [Windows.Forms.MessageBoxIcon]::Information
        ) | Out-Null
        exit 0
    }

    [Windows.Forms.Application]::Run($script:Form)
} catch {
    Write-SplashLog "fatal: $($_.Exception.Message)"
    try {
        [Windows.Forms.MessageBox]::Show(
            $_.Exception.Message,
            "PURGATORY Developer Hub",
            [Windows.Forms.MessageBoxButtons]::OK,
            [Windows.Forms.MessageBoxIcon]::Error
        ) | Out-Null
    } catch { }
    exit 1
} finally {
    Release-BootstrapLock
    Remove-SignalFiles
}
