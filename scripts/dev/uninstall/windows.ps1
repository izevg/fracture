#Requires -RunAsAdministrator
# DEV-ONLY: uninstall local Windows dev service. See docs/architecture/overview.md for production uninstall.

$ErrorActionPreference = "Stop"

$ServiceName = "FractureService"
$LegacyServiceName = "AccessProxyService"
$BinaryPath = Join-Path $env:ProgramFiles "Fracture\bin\fracture-service.exe"
$ConfigDir = Join-Path $env:ProgramData "Fracture"

function Write-Step([string]$Message) {
    Write-Host ""
    Write-Host "== $Message =="
}

Write-Host "Fracture dev uninstall"
Write-Host "Disables proxy via IPC DisableProxy when the service is running, then stops the service."

$RepoRoot = Split-Path -Parent (Split-Path -Parent (Split-Path -Parent $PSScriptRoot))
$IpcHelperPs1 = Join-Path $RepoRoot "apps\fracture-multiplatform\bundle\windows\ipc-disable-proxy.ps1"
$PipeName = if ($env:FRACTURE_IPC) {
    $env:FRACTURE_IPC
} elseif ($env:ACCESS_PROXY_IPC) {
    $env:ACCESS_PROXY_IPC
} else {
    "\\.\pipe\Fracture"
}

Write-Step "IPC DisableProxy (restore snapshot)"
$IpcOk = $false
if (Test-Path $IpcHelperPs1) {
    try {
        & $IpcHelperPs1
        if ($LASTEXITCODE -eq 0) {
            $IpcOk = $true
        }
    } catch {
        Write-Warning "IPC DisableProxy failed: $_"
    }
} else {
    Write-Host "missing: $IpcHelperPs1"
}

if (-not $IpcOk) {
    Write-Host "IPC DisableProxy skipped or failed; applying WinHTTP reset fallback."
}

Write-Step "reset WinHTTP system proxy"
try {
    netsh winhttp reset proxy | Out-Null
    Write-Host "ok: netsh winhttp reset proxy"
} catch {
    Write-Warning "netsh winhttp reset proxy failed: $_"
}

Write-Step "stop and delete Windows service"
foreach ($Name in @($ServiceName, $LegacyServiceName)) {
    $ExistingService = Get-Service -Name $Name -ErrorAction SilentlyContinue
    if ($ExistingService) {
        sc.exe stop $Name | Out-Null
        Start-Sleep -Seconds 2
        sc.exe delete $Name | Out-Null
        Write-Host "removed: $Name"
    } else {
        Write-Host "not installed: $Name"
    }
}

Write-Step "optional binary removal"
if (Test-Path $BinaryPath) {
    $RemoveBinary = $false
    if ([Console]::IsInputRedirected -eq $false) {
        $Answer = Read-Host "Remove binary $BinaryPath? [y/N]"
        $RemoveBinary = $Answer -match '^[Yy]$'
    } else {
        Write-Host "non-interactive: keeping $BinaryPath"
    }

    if ($RemoveBinary) {
        Remove-Item -Force $BinaryPath
        Write-Host "removed: $BinaryPath"
    } else {
        Write-Host "keep: $BinaryPath"
    }
} else {
    Write-Host "missing: $BinaryPath"
}

Write-Host ""
Write-Host "Kept by default:"
Write-Host "  $ConfigDir\ (config, generated xray config, logs)"
Write-Host ""
Write-Host "Current WinHTTP proxy settings:"
netsh winhttp show proxy
