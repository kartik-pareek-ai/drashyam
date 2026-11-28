# drashyam one-line installer for Windows (PowerShell)
# Usage:  irm https://raw.githubusercontent.com/kartikkparik/drashyam/main/install.ps1 | iex

$ErrorActionPreference = 'Stop'

$Repo   = if ($env:DRASHYAM_REPO) { $env:DRASHYAM_REPO } else { 'kartikkparik/drashyam' }
$Dir    = if ($env:DRASHYAM_INSTALL_DIR) { $env:DRASHYAM_INSTALL_DIR } else { "$env:LOCALAPPDATA\Programs\drashyam" }
$Arch   = if ([Environment]::Is64BitOperatingSystem) { 'x86_64' } else { 'x86' }
$Asset  = "drashyam-windows-${Arch}.zip"
$Base   = "https://github.com/$Repo/releases/latest/download"

Write-Host "→ installing $Asset to $Dir"
New-Item -ItemType Directory -Force -Path $Dir | Out-Null
$Tmp = Join-Path $env:TEMP ("drashyam-" + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Force -Path $Tmp | Out-Null

try {
    $Zip = Join-Path $Tmp 'drashyam.zip'
    Invoke-WebRequest -Uri "$Base/$Asset" -OutFile $Zip -UseBasicParsing
    Expand-Archive -Path $Zip -DestinationPath $Tmp -Force

    $Bin = Get-ChildItem -Path $Tmp -Recurse -Filter 'drashyam.exe' | Select-Object -First 1
    if (-not $Bin) { throw 'drashyam.exe not found in archive' }
    Copy-Item $Bin.FullName (Join-Path $Dir 'drashyam.exe') -Force
} finally {
    Remove-Item -Recurse -Force $Tmp -ErrorAction SilentlyContinue
}

# Add to user PATH if missing.
$userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
if ($userPath -notlike "*$Dir*") {
    [Environment]::SetEnvironmentVariable('Path', "$userPath;$Dir", 'User')
    Write-Host "→ added $Dir to user PATH (restart terminal to pick it up)"
}

Write-Host "✓ installed: $Dir\drashyam.exe"
Write-Host 'run: drashyam'
