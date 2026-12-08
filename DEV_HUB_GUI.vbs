' PURGATORY Developer Hub — silent graphical bootstrap entry.
' No visible CMD/PowerShell console. DEV_HUB.BAT remains the diagnostic fallback.
Option Explicit
Dim sh, root, ps1, cmd
Set sh = CreateObject("WScript.Shell")
root = CreateObject("Scripting.FileSystemObject").GetParentFolderName(WScript.ScriptFullName)
ps1 = root & "\tools\dev\hub_splash.ps1"
cmd = "powershell.exe -NoLogo -NoProfile -STA -ExecutionPolicy Bypass -WindowStyle Hidden -File """ & ps1 & """"
sh.Run cmd, 0, False
