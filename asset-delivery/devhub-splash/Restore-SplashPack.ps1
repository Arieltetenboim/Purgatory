param([string]$Destination = (Join-Path $PSScriptRoot 'extracted'))
$ErrorActionPreference = 'Stop'
$parts = @(Get-ChildItem -LiteralPath (Join-Path $PSScriptRoot 'parts') -Filter '*.bin' -File | Sort-Object Name)
if ($parts.Count -ne 20) { throw 'Expected 20 archive parts' }
$zip = Join-Path $PSScriptRoot 'Purgatory-Splash-Pack.zip'
$out = [System.IO.File]::Create($zip)
try {
  foreach ($part in $parts) {
    $inputStream = [System.IO.File]::OpenRead($part.FullName)
    try { $inputStream.CopyTo($out) } finally { $inputStream.Dispose() }
  }
} finally { $out.Dispose() }
if ((Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash.ToLowerInvariant() -ne '0ad67a86698a2dd1b14409ff7fbe5a472eb498540aa83854338eae90e66396f0') { throw 'Archive checksum mismatch' }
Expand-Archive -LiteralPath $zip -DestinationPath $Destination
Write-Host "Verified and extracted to $Destination"
