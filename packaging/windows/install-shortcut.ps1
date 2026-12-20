param(
    [string]$BinaryPath = "$PSScriptRoot\..\..\target\release\onetext.exe",
    [string]$IconPath = "$PSScriptRoot\..\..\assets\icons\onetext.ico"
)

$ResolvedBin = (Resolve-Path $BinaryPath).Path
$ResolvedIcon = (Resolve-Path $IconPath).Path
$WshShell = New-Object -ComObject WScript.Shell

foreach ($Dir in @(
    [Environment]::GetFolderPath("Programs"),
    [Environment]::GetFolderPath("Desktop")
)) {
    $Shortcut = $WshShell.CreateShortcut((Join-Path $Dir "OneText.lnk"))
    $Shortcut.TargetPath = $ResolvedBin
    $Shortcut.IconLocation = "$ResolvedIcon,0"
    $Shortcut.Description = "OneText - Native GPU Code & Markdown Editor"
    $Shortcut.Save()
}

Write-Host "Installed OneText Start Menu and Desktop shortcuts with icon: $ResolvedIcon"
