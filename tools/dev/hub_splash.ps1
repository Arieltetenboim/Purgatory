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
$script:LogoPath = Join-Path $script:Root "Graphic\frontend\LOGO.png"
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
$script:Images = @{}
$script:BaseLayer = $null
$script:UiReady = $false
$script:StatusGate = New-Object Object

New-Item -ItemType Directory -Force -Path $script:LogDir | Out-Null

function Write-SplashLog {
    param([string]$Line)
    try {
        $stamp = (Get-Date).ToString("HH:mm:ss")
        Add-Content -LiteralPath (Join-Path $script:LogDir "hub-bootstrap.log") -Value ("$stamp  $Line") -Encoding UTF8
    } catch { }
}

function Get-WorkspaceIdentityText {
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
        try {
            $script:StageLabel.Text = $Stage
            $script:StatusLabel.Text = $script:Status
            Update-SplashCanvas
        } catch { }
    }
    [Windows.Forms.Application]::DoEvents()
}

function Show-ErrorState {
    param([string]$Reason)
    $script:Failed = $true
    Set-Stage -Stage "Startup failed" -Status $Reason
    if ($script:UiReady) {
        $script:BtnPrimary.Visible = $true
        $script:BtnPrimary.Text = "Retry"
        $script:BtnSecondary.Visible = $true
        $script:BtnSecondary.Text = "View Build Log"
        $script:BtnCancel.Visible = $true
        $script:BtnCancel.Text = "Exit"
        $script:BtnCancel.Enabled = $true
    }
}

function Hide-ActionButtons {
    if (-not $script:UiReady) { return }
    $script:BtnPrimary.Visible = $false
    $script:BtnSecondary.Visible = $false
    $script:BtnCancel.Text = "Cancel"
    $script:BtnCancel.Visible = $true
    $script:BtnCancel.Enabled = $true
}

function Load-ImageSafe {
    param([string]$Name)
    $path = Join-Path $script:SplashAssetDir $Name
    if (-not (Test-Path -LiteralPath $path)) { return $null }
    try {
        # Clone bitmap so the file handle is not held.
        $img = [Drawing.Image]::FromFile($path)
        $clone = New-Object Drawing.Bitmap $img
        $img.Dispose()
        return $clone
    } catch {
        Write-SplashLog "image load failed ($Name): $($_.Exception.Message)"
        return $null
    }
}

function New-ImageButton {
    param($Parent, [string]$NormalKey, [string]$HoverKey, [int]$X, [int]$Y, [int]$W, [int]$H, [string]$Text, [scriptblock]$OnClick)
    $btn = New-Object Windows.Forms.Button
    $btn.Location = New-Object Drawing.Point $X, $Y
    $btn.Size = New-Object Drawing.Size $W, $H
    $btn.FlatStyle = [Windows.Forms.FlatStyle]::Flat
    $btn.FlatAppearance.BorderSize = 0
    $btn.FlatAppearance.MouseDownBackColor = [Drawing.Color]::FromArgb(40, 34, 28)
    $btn.FlatAppearance.MouseOverBackColor = [Drawing.Color]::FromArgb(50, 42, 34)
    $btn.BackColor = [Drawing.Color]::FromArgb(36, 30, 24)
    $btn.ForeColor = [Drawing.Color]::FromArgb(235, 228, 210)
    $btn.Font = New-Object Drawing.Font "Segoe UI", 9.5, ([Drawing.FontStyle]::Bold)
    $btn.Text = $Text
    $btn.Cursor = [Windows.Forms.Cursors]::Hand
    $btn.TabStop = $true
    $normal = $script:Images[$NormalKey]
    $hover = $script:Images[$HoverKey]
    if ($normal) {
        $btn.BackgroundImage = $normal
        $btn.BackgroundImageLayout = [Windows.Forms.ImageLayout]::Stretch
        $btn.TextAlign = [Drawing.ContentAlignment]::MiddleCenter
    } else {
        $btn.FlatAppearance.BorderSize = 1
        $btn.FlatAppearance.BorderColor = [Drawing.Color]::FromArgb(120, 96, 60)
    }
    $btn.Add_MouseEnter({
        if ($hover -and $this.Enabled) { $this.BackgroundImage = $hover }
    }.GetNewClosure())
    $btn.Add_MouseLeave({
        if ($normal) { $this.BackgroundImage = $normal }
    }.GetNewClosure())
    $btn.Add_Click($OnClick)
    $Parent.Controls.Add($btn)
    $btn.BringToFront()
    return $btn
}

function Ensure-SplashBaseLayer {
    if ($script:BaseLayer) { return }
    $w = 720
    $h = 480
    $bmp = New-Object Drawing.Bitmap $w, $h
    $g = [Drawing.Graphics]::FromImage($bmp)
    try {
        $g.Clear([Drawing.Color]::FromArgb(18, 16, 14))
        $g.SmoothingMode = [Drawing.Drawing2D.SmoothingMode]::HighQuality
        $g.InterpolationMode = [Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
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
        $pen = New-Object Drawing.Pen ([Drawing.Color]::FromArgb(90, 70, 45), 2)
        $g.DrawRectangle($pen, 1, 1, $w - 3, $h - 3)
        $pen.Dispose()
        $sign = $script:Images["title_sign.png"]
        if ($sign) { $g.DrawImage($sign, 18, 8, 250, 188) }
        if ($script:LogoImage) {
            $g.DrawImage($script:LogoImage, 70, 48, 140, 56)
        } else {
            $font = New-Object Drawing.Font "Segoe UI", 16, ([Drawing.FontStyle]::Bold)
            $brush = New-Object Drawing.SolidBrush ([Drawing.Color]::FromArgb(235, 220, 190))
            $g.DrawString("PURGATORY", $font, $brush, 78, 58)
            $font.Dispose(); $brush.Dispose()
        }
        $plaque = $script:Images["developer_hub_plaque.png"]
        if ($plaque) { $g.DrawImage($plaque, 210, 150, 300, 64) }
        $plaqueFont = New-Object Drawing.Font "Segoe UI", 14, ([Drawing.FontStyle]::Bold)
        $plaqueBrush = New-Object Drawing.SolidBrush ([Drawing.Color]::FromArgb(40, 28, 16))
        $sf = New-Object Drawing.StringFormat
        $sf.Alignment = [Drawing.StringAlignment]::Center
        $sf.LineAlignment = [Drawing.StringAlignment]::Center
        $g.DrawString("Developer Hub", $plaqueFont, $plaqueBrush, (New-Object Drawing.RectangleF 210, 150, 300, 64), $sf)
        $plaqueFont.Dispose(); $plaqueBrush.Dispose(); $sf.Dispose()
        $panel = $script:Images["loading_panel.png"]
        if ($panel) {
            $g.DrawImage($panel, 90, 230, 540, 160)
        } else {
            $pb = New-Object Drawing.SolidBrush ([Drawing.Color]::FromArgb(210, 190, 155))
            $g.FillRectangle($pb, 90, 230, 540, 160)
            $pb.Dispose()
        }
        $footer = $script:Images["footer_strip.png"]
        if ($footer) { $g.DrawImage($footer, 0, 400, 720, 80) }
    } finally {
        $g.Dispose()
    }
    $script:BaseLayer = $bmp
}

function Update-SplashCanvas {
    if (-not $script:Canvas -or $script:Canvas.IsDisposed) { return }
    try {
        Ensure-SplashBaseLayer
        $w = 720
        $h = 480
        $bmp = New-Object Drawing.Bitmap $w, $h
        $g = [Drawing.Graphics]::FromImage($bmp)
        try {
            $g.DrawImage($script:BaseLayer, 0, 0, $w, $h)
            $stageFont = New-Object Drawing.Font "Segoe UI", 12, ([Drawing.FontStyle]::Bold)
            $statusFont = New-Object Drawing.Font "Segoe UI", 9
            $dark = New-Object Drawing.SolidBrush ([Drawing.Color]::FromArgb(45, 32, 18))
            $muted = New-Object Drawing.SolidBrush ([Drawing.Color]::FromArgb(90, 70, 45))
            $g.DrawString([string]$script:Stage, $stageFont, $dark, 175, 268)
            $g.DrawString([string]$script:Status, $statusFont, $muted, 175, 295)
            $stageFont.Dispose(); $statusFont.Dispose(); $dark.Dispose(); $muted.Dispose()

            $track = New-Object Drawing.Rectangle 140, 345, 430, 16
            $trackBrush = New-Object Drawing.SolidBrush ([Drawing.Color]::FromArgb(60, 40, 25))
            $g.FillRectangle($trackBrush, $track)
            $trackBrush.Dispose()
            if (-not $script:Failed) {
                $pulse = [Math]::Abs([Math]::Sin($script:ProgressPhase))
                $fillW = [int](90 + (140 * $pulse))
                $x = $track.X + [int](($track.Width - $fillW) * (([Math]::Sin($script:ProgressPhase * 0.7) + 1) * 0.5))
                $fill = New-Object Drawing.Rectangle $x, ($track.Y + 2), $fillW, ($track.Height - 4)
                $fillBrush = New-Object Drawing.SolidBrush ([Drawing.Color]::FromArgb(180, 130, 55))
                $g.FillRectangle($fillBrush, $fill)
                $fillBrush.Dispose()
            }

            $footFont = New-Object Drawing.Font "Segoe UI", 8.5
            $footBrush = New-Object Drawing.SolidBrush ([Drawing.Color]::FromArgb(200, 190, 170))
            $g.DrawString([string]$script:VersionText, $footFont, $footBrush, 24, 448)
            $footFont.Dispose(); $footBrush.Dispose()
        } finally {
            $g.Dispose()
        }
        $old = $script:Canvas.Image
        $script:Canvas.Image = $bmp
        if ($old) { $old.Dispose() }
    } catch {
        Write-SplashLog "canvas paint failed: $($_.Exception.Message)"
    }
}

# --- UI ---
$script:Form = New-Object Windows.Forms.Form
$script:Form.Text = "PURGATORY Developer Hub"
$script:Form.FormBorderStyle = [Windows.Forms.FormBorderStyle]::FixedDialog
$script:Form.MaximizeBox = $false
$script:Form.MinimizeBox = $false
$script:Form.StartPosition = [Windows.Forms.FormStartPosition]::CenterScreen
$script:Form.ClientSize = New-Object Drawing.Size 720, 480
$script:Form.BackColor = [Drawing.Color]::FromArgb(18, 16, 14)
$script:Form.KeyPreview = $true

foreach ($name in @(
    "dev_hub_splash_background.png",
    "title_sign.png",
    "developer_hub_plaque.png",
    "loading_panel.png",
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
$script:LogoImage = $null
if (Test-Path -LiteralPath $script:LogoPath) {
    try {
        $img = [Drawing.Image]::FromFile($script:LogoPath)
        $script:LogoImage = New-Object Drawing.Bitmap $img
        $img.Dispose()
        Write-SplashLog "loaded logo"
    } catch {
        Write-SplashLog "logo load failed: $($_.Exception.Message)"
    }
}

$script:Canvas = New-Object Windows.Forms.PictureBox
$script:Canvas.Dock = [Windows.Forms.DockStyle]::Fill
$script:Canvas.SizeMode = [Windows.Forms.PictureBoxSizeMode]::Normal
$script:Form.Controls.Add($script:Canvas)
$script:Canvas.SendToBack()

$script:StageLabel = New-Object Windows.Forms.Label
$script:StageLabel.Visible = $false
$script:StatusLabel = New-Object Windows.Forms.Label
$script:StatusLabel.Visible = $false
$script:Form.Controls.Add($script:StageLabel)
$script:Form.Controls.Add($script:StatusLabel)

$script:BtnPrimary = New-ImageButton $script:Form "button_primary_normal.png" "button_primary_hover.png" 150 402 150 40 "Retry" {
    if (-not $script:Failed) { return }
    Start-BootstrapAttempt
}
$script:BtnSecondary = New-ImageButton $script:Form "button_primary_normal.png" "button_primary_hover.png" 310 402 170 40 "View Build Log" {
    if (Test-Path -LiteralPath $script:BuildLogPath) {
        Start-Process -FilePath "notepad.exe" -ArgumentList @($script:BuildLogPath) | Out-Null
    } else {
        [Windows.Forms.MessageBox]::Show("No build log yet.", "PURGATORY Developer Hub") | Out-Null
    }
}
$script:BtnCancel = New-ImageButton $script:Form "button_cancel_normal.png" "button_cancel_hover.png" 490 402 140 40 "Cancel" {
    if ($script:Failed) {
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
        # Cancel before readiness: terminate only this attempt's Hub process.
        Stop-OwnedTree -Process $script:OwnedHub
        $script:OwnedHub = $null
        Show-ErrorState "Launch cancelled."
        return
    }
    $script:Closing = $true
    $script:Form.Close()
}
$script:BtnPrimary.Visible = $false
$script:BtnSecondary.Visible = $false

$script:Timer = New-Object Windows.Forms.Timer
$script:Timer.Interval = 200
$script:Timer.Add_Tick({
    if ($script:Closing) { return }
    try {
        if (-not $script:Failed) {
            $script:ProgressPhase += 0.25
            Update-SplashCanvas
        }
    } catch {
        Write-SplashLog "timer tick failed: $($_.Exception.Message)"
    }
})

$script:Form.Add_FormClosing({
    param($sender, $e)
    $script:Closing = $true
    try { $script:Timer.Stop() } catch { }
    # Cancel in-flight owned cargo only. Never kill an already-ready Hub or servers.
    if ($null -ne $script:OwnedCargo -and -not $script:OwnedCargo.HasExited) {
        Stop-OwnedTree -Process $script:OwnedCargo
        $script:OwnedCargo = $null
    }
    if ($null -ne $script:OwnedHub -and -not $script:OwnedHub.HasExited -and -not (Read-TokenFile -Path $script:ReadyFile -ExpectedToken $script:Token)) {
        # Hub launched but not yet ready — cancel ownership for this attempt only.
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
            while ($null -ne ($line = $sr.ReadLine())) {
                if ([string]::IsNullOrWhiteSpace($line)) { continue }
                if ($line.StartsWith("{")) {
                    try {
                        $obj = $line | ConvertFrom-Json
                        if ($obj.reason -eq "compiler-artifact" -and $obj.target -and $obj.target.name -eq "purgatory-dev-hub" -and $obj.executable) {
                            $ExePath.Value = [string]$obj.executable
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
        } finally {
            $fs.Dispose()
        }
    } catch { }
}

function Start-CargoBuild {
    param([string]$CargoPath, [int]$Attempt)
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

    Set-Stage -Stage "Initializing workspace" -Status "Waiting for Hub readiness…"
    Write-SplashLog "waiting for ready file $($script:ReadyFile)"
    $deadline = [datetime]::UtcNow.AddMinutes(2)
    $lastPulse = [datetime]::UtcNow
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
        if (Test-Path -LiteralPath $script:ReadyFile) {
            $ready = Read-TokenFile -Path $script:ReadyFile -ExpectedToken $script:Token
            if ($ready) {
                Write-SplashLog "readiness confirmed for token $($script:Token)"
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
    # New attempt token so stale ready/fail files cannot succeed a retry.
    $script:Token = [guid]::NewGuid().ToString("N")
    $script:ReadyFile = Join-Path $script:LogDir ("hub-ready-" + $script:Token + ".tmp")
    $script:FailFile = Join-Path $script:LogDir ("hub-fail-" + $script:Token + ".tmp")

    try {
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
            $script:BtnPrimary.Visible = $false
            $script:BtnSecondary.Visible = $false
            $script:BtnCancel.Text = "Exit"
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
