#Requires -RunAsAdministrator
# DEV-ONLY: local Windows service install for developers. Not a production user install path.
# Production: MSI/WiX — see docs/architecture/overview.md

$ErrorActionPreference = "Stop"

$ServiceName = "FractureService"
$DisplayName = "Fracture Service"
$LegacyServiceName = "AccessProxyService"
$Port = 12334
$PipeName = "\\.\pipe\Fracture"

$RepoRoot = Split-Path -Parent (Split-Path -Parent (Split-Path -Parent $PSScriptRoot))
$InstallDir = Join-Path $env:ProgramFiles "Fracture\bin"
$BinaryName = "fracture-service.exe"
$BinaryPath = Join-Path $InstallDir $BinaryName
$ConfigDir = Join-Path $env:ProgramData "Fracture"
$ConfigFile = Join-Path $ConfigDir "config.toml"
$LogsDir = Join-Path $ConfigDir "logs"

function Write-Step([string]$Message) {
    Write-Host ""
    Write-Host "== $Message =="
}

Write-Step "remove legacy Access Proxy service (if present)"
$LegacyService = Get-Service -Name $LegacyServiceName -ErrorAction SilentlyContinue
if ($LegacyService) {
    Write-Host "stop and delete legacy service: $LegacyServiceName"
    sc.exe stop $LegacyServiceName | Out-Null
    Start-Sleep -Seconds 2
    sc.exe delete $LegacyServiceName | Out-Null
    Start-Sleep -Seconds 1
}

$LegacyBinaryPath = Join-Path $env:ProgramFiles "AccessProxy\bin\access-proxy-service.exe"
if (Test-Path $LegacyBinaryPath) {
    Remove-Item -Force $LegacyBinaryPath
    Write-Host "removed legacy binary: $LegacyBinaryPath"
}

Write-Step "preflight"
if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    Write-Error "cargo not found on PATH. Install Rust: https://rustup.rs/"
}

Write-Step "build release binary"
Push-Location $RepoRoot
try {
    cargo build --release -p proxy-service
} finally {
    Pop-Location
}

$BuiltBinary = Join-Path $RepoRoot "target\release\fracture-service.exe"
if (-not (Test-Path $BuiltBinary)) {
    Write-Error "Expected binary at $BuiltBinary"
}

Write-Step "directories"
New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
New-Item -ItemType Directory -Force -Path $ConfigDir | Out-Null
New-Item -ItemType Directory -Force -Path $LogsDir | Out-Null

Write-Step "install binary"
Copy-Item -Force $BuiltBinary $BinaryPath
Write-Host "install: $BinaryPath"
Write-Host "note: place xray.exe in the same directory for engine resolution, or set FRACTURE_XRAY in the service environment."

if (-not (Test-Path $ConfigFile)) {
    Write-Step "default config"
    @"
local_port = $Port
managed_network_services = ["Wi-Fi"]
manage_winhttp = false
"@ | Set-Content -Encoding UTF8 $ConfigFile
    Write-Host "write: $ConfigFile"
} else {
    Write-Host "keep: $ConfigFile"
}

Write-Step "Windows service registration"
$BinPathArg = "`"$BinaryPath`" --service"
$ExistingService = Get-Service -Name $ServiceName -ErrorAction SilentlyContinue
if ($ExistingService) {
    Write-Host "remove existing service registration"
    sc.exe stop $ServiceName | Out-Null
    Start-Sleep -Seconds 2
    sc.exe delete $ServiceName | Out-Null
    Start-Sleep -Seconds 1
}

sc.exe create $ServiceName binPath= $BinPathArg start= auto DisplayName= $DisplayName | Out-Null
sc.exe description $ServiceName "Fracture system service: Xray engine lifecycle, IPC, and OS proxy management." | Out-Null

Write-Step "start service"
sc.exe start $ServiceName | Out-Null
Start-Sleep -Seconds 2

Write-Step "status"
sc.exe query $ServiceName
Write-Host ""
Write-Host "Installed Fracture dev service."
Write-Host ""
Write-Host "Paths:"
Write-Host "  binary:  $BinaryPath"
Write-Host "  config:  $ConfigFile"
Write-Host "  logs:    $LogsDir\"
Write-Host "  IPC:     $PipeName"
Write-Host "  service: $ServiceName"
Write-Host ""
Write-Host "Console mode (dev): $BinaryPath"
Write-Host "Service mode:       $BinaryPath --service"
Write-Host ""
Write-Host "Uninstall: $($RepoRoot)\scripts\dev\uninstall\windows.ps1"
