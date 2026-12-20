# Builds a distributable Windows x64 package for OneText:
#   dist\OneText-0.2.0-windows-x86_64.zip  (contains onetext.exe + embedded icon + 1-click Install-OneText.cmd)

$ErrorActionPreference = "Stop"
$RootDir = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)
$Version = "0.2.0"
$DistDir = Join-Path $RootDir "dist"
$StageDir = Join-Path $DistDir "OneText-$Version-windows-x86_64"

Push-Location $RootDir
try {
    Write-Host "==> Building OneText Windows x64 release binary..."
    cargo build --release
} finally {
    Pop-Location
}

if (Test-Path $StageDir) { Remove-Item -Recurse -Force $StageDir }
New-Item -ItemType Directory -Force -Path $StageDir | Out-Null

Copy-Item (Join-Path $RootDir "target\release\onetext.exe") (Join-Path $StageDir "onetext.exe")
Copy-Item (Join-Path $RootDir "assets\icons\onetext.ico") (Join-Path $StageDir "onetext.ico")

$InstallCmd = @'
@echo off
chcp 65001 >nul
echo Installing OneText desktop and Start Menu shortcuts...
"%~dp0onetext.exe" --install-desktop
echo.
echo Done! You can now launch OneText from your Desktop or Start Menu.
pause
'@
Set-Content -Path (Join-Path $StageDir "Install-OneText.cmd") -Value $InstallCmd -Encoding UTF8

$ZipPath = Join-Path $DistDir "OneText-$Version-windows-x86_64.zip"
if (Test-Path $ZipPath) { Remove-Item -Force $ZipPath }
Compress-Archive -Path $StageDir -DestinationPath $ZipPath
Remove-Item -Recurse -Force $StageDir

Write-Host "✓ Packaged Windows bundle: $ZipPath"
