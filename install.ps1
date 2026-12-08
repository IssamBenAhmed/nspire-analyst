<#
.SYNOPSIS
    Builds and installs the TI-Nspire CX / CX II unified WinFsp USB drive (N:\)
    and SSH-like CLI/MCP controller (`nspire`, `nspire-ctl`) on Windows.
#>
param(
    [string]$DriveLetter = "N:",
    [string]$InstallDir = "$env:LOCALAPPDATA\Programs\nspire-drive",
    [switch]$SkipTask
)

$ErrorActionPreference = "Stop"
Set-Location $PSScriptRoot

$winfspDll = "C:\Program Files (x86)\WinFsp\bin\winfsp-x64.dll"
if (-not (Test-Path $winfspDll)) {
    throw "WinFsp is not installed ($winfspDll not found). Install WinFsp from https://winfsp.dev/rel/ first."
}

if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    throw "Rust / cargo not found in PATH. Install Rustup from https://rustup.rs/ first."
}

Write-Host "[1/4] Building nspire-win and nspire_ctl in release mode..." -ForegroundColor Cyan
cargo build --release -p nspire-win
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
cargo build --release -p nspire-transport --example nspire_ctl
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

Write-Host "[2/4] Installing binaries to $InstallDir..." -ForegroundColor Cyan
New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null

Stop-ScheduledTask -TaskName "TI-Nspire-USB-Drive" -ErrorAction SilentlyContinue
Get-Process -Name "nspire-win" -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
Start-Sleep -Milliseconds 400

Copy-Item -Force ".\target\release\nspire-win.exe" "$InstallDir\nspire-win.exe"
Copy-Item -Force ".\target\release\examples\nspire_ctl.exe" "$InstallDir\nspire-ctl.exe"
Copy-Item -Force "$InstallDir\nspire-ctl.exe" "$InstallDir\nspire.exe"
Copy-Item -Force $winfspDll "$InstallDir\winfsp-x64.dll"

Write-Host "[3/4] Adding $InstallDir to User PATH..." -ForegroundColor Cyan
$userPath = [Environment]::GetEnvironmentVariable("Path", "User")
if (-not ($userPath -split ';' | Where-Object { $_.TrimEnd('\') -ieq $InstallDir.TrimEnd('\') })) {
    $newPath = if ([string]::IsNullOrWhiteSpace($userPath)) { $InstallDir } else { "$userPath;$InstallDir" }
    [Environment]::SetEnvironmentVariable("Path", $newPath, "User")
}

if (-not $SkipTask) {
    $isAdmin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
    if ($isAdmin) {
        Write-Host "[4/4] Registering and starting Scheduled Task 'TI-Nspire-USB-Drive' ($DriveLetter)..." -ForegroundColor Cyan
        $action = New-ScheduledTaskAction -Execute "$InstallDir\nspire-win.exe" -Argument $DriveLetter
        $trigger = New-ScheduledTaskTrigger -AtStartup
        $principal = New-ScheduledTaskPrincipal -UserId "NT AUTHORITY\SYSTEM" -LogonType ServiceAccount -RunLevel Highest
        $settings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -ExecutionTimeLimit ([TimeSpan]::Zero) -RestartCount 3 -RestartInterval (New-TimeSpan -Minutes 1)
        Register-ScheduledTask -TaskName "TI-Nspire-USB-Drive" -Action $action -Trigger $trigger -Principal $principal -Settings $settings -Force | Out-Null
        Start-ScheduledTask -TaskName "TI-Nspire-USB-Drive"
    } else {
        Write-Warning "[4/4] Not running as Administrator: skipping Scheduled Task registration. Re-run this script in an elevated PowerShell to mount $DriveLetter globally at startup, or run '$InstallDir\nspire-win.exe $DriveLetter' manually."
    }
}

Write-Host "Installation complete! Open a new terminal and run 'nspire status'." -ForegroundColor Green
