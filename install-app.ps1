# Puts PotatoDeck into Voicemeeter's folder, or takes it out again. Called by install.bat and uninstall.bat.
# Two files are added: PotatoDeck.exe and potatodeck_embed.dll. Voicemeeter's own files are not changed.
param(
    [string]$Folder = "",
    [switch]$Remove,
    [switch]$NoShortcuts,
    # Set when the script starts itself again as administrator: only the part that needs it.
    [switch]$FilesOnly
)
$ErrorActionPreference = "Stop"
$ours = @("PotatoDeck.exe", "potatodeck_embed.dll")
$menuLink = Join-Path $env:ProgramData "Microsoft\Windows\Start Menu\Programs\PotatoDeck.lnk"

if (-not $Folder) {
    $Folder = @(${env:ProgramFiles(x86)}, $env:ProgramFiles) | ForEach-Object { Join-Path $_ "VB\Voicemeeter" } |
        Where-Object { Test-Path (Join-Path $_ "voicemeeter8x64.exe") } | Select-Object -First 1
}
if (-not $Folder -or -not (Test-Path (Join-Path $Folder "voicemeeter8x64.exe"))) {
    Write-Host " [X] Voicemeeter Potato (voicemeeter8x64.exe) was not found."
    exit 1
}

function New-Link([string]$path) {
    $link = (New-Object -ComObject WScript.Shell).CreateShortcut($path)
    $link.TargetPath = Join-Path $Folder "PotatoDeck.exe"
    $link.WorkingDirectory = $Folder
    $link.IconLocation = (Join-Path $Folder "voicemeeter8x64.exe") + ",0"
    $link.Description = "Voicemeeter Potato with PotatoDeck"
    $link.Save()
}

function Set-Files {
    if ($Remove) {
        foreach ($name in $ours) { Remove-Item (Join-Path $Folder $name) -Force -ErrorAction Ignore }
        if (-not $NoShortcuts) { Remove-Item $menuLink -Force -ErrorAction Ignore }
        if ($ours | Where-Object { Test-Path (Join-Path $Folder $_) }) { throw "a file is in use" }
    } else {
        foreach ($name in $ours) { Copy-Item (Join-Path $PSScriptRoot $name) (Join-Path $Folder $name) -Force }
        if (-not $NoShortcuts) { New-Link $menuLink }
    }
}

if ($FilesOnly) {
    try { Set-Files; exit 0 } catch { exit 1 }
}

# The interface cannot be replaced while Voicemeeter has it loaded.
$dll = Join-Path $Folder "potatodeck_embed.dll"
if (Test-Path $dll) {
    foreach ($process in Get-Process voicemeeter8x64 -ErrorAction Ignore) {
        if ($process.Modules | Where-Object { $_.FileName -eq $dll }) {
            Write-Host " [X] PotatoDeck is running. Close Voicemeeter (Menu - Shut Down Voicemeeter), then run this again."
            exit 1
        }
    }
}

if (-not $Remove) {
    foreach ($name in $ours) {
        if (-not (Test-Path (Join-Path $PSScriptRoot $name))) { Write-Host " [X] $name is missing. Run install.bat."; exit 1 }
    }
}

try { Set-Files } catch {
    # Voicemeeter's folder belongs to the administrator: Windows asks once.
    Write-Host " Windows asks for permission to write into Voicemeeter's folder..."
    $call = "-NoProfile -ExecutionPolicy Bypass -File `"$PSCommandPath`" -Folder `"$Folder`" -FilesOnly"
    if ($Remove) { $call += " -Remove" }
    if ($NoShortcuts) { $call += " -NoShortcuts" }
    try { $code = (Start-Process powershell.exe $call -Verb RunAs -Wait -PassThru -WindowStyle Hidden).ExitCode } catch { $code = 1 }
    if ($code -ne 0) { Write-Host " [X] The files in Voicemeeter's folder could not be changed."; exit 1 }
}

$desktop = Join-Path ([Environment]::GetFolderPath("Desktop")) "PotatoDeck.lnk"
if ($Remove) {
    if (-not $NoShortcuts) { Remove-Item $desktop -Force -ErrorAction Ignore }
    Write-Host " PotatoDeck was taken out of Voicemeeter's folder. Your settings are still in Documents\PotatoDeck."
    exit 0
}

# The look from an older version, which kept its settings in this folder. What is there already stays.
$data = Join-Path ([Environment]::GetFolderPath("MyDocuments")) "PotatoDeck"
New-Item -ItemType Directory -Force $data | Out-Null
$old = @(Get-ChildItem $PSScriptRoot -File | Where-Object { $_.Name -match '^potatodeck_(embed|theme\d)\.cfg$' })
if (-not (Test-Path (Join-Path $data "potatodeck_embed.cfg"))) {
    foreach ($file in $old) {
        $to = Join-Path $data $file.Name
        if (-not (Test-Path $to)) { Copy-Item $file.FullName $to }
    }
}
if (-not $NoShortcuts) { New-Link $desktop }
Write-Host " PotatoDeck.exe is in $Folder"
exit 0
