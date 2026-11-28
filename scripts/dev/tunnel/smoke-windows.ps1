#Requires -Version 5.1
# BE-12: Windows admin tunnel smoke.
#
# Full (installed service, admin):
#   .\scripts\dev\tunnel\smoke-windows.ps1 -Server <egress-ip> [-Scenario all]
# CI:
#   .\scripts\dev\tunnel\smoke-windows.ps1 -CiRoutesOnly
#Requires -RunAsAdministrator

[CmdletBinding()]
param(
    [string]$Server = "",
    [ValidateSet("all", "connect", "crash", "stop", "switch")]
    [string]$Scenario = "all",
    [switch]$CiRoutesOnly,
    [int]$WaitAfterKillSeconds = 10
)

$ErrorActionPreference = "Stop"
$Root = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path
$Work = Join-Path $env:TEMP ("fracture-be12-win-" + [guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Path $Work | Out-Null
$script:XrayProcess = $null
$script:InitialService = $null   # $null = no Fracture service; else the initial Status string
$script:IpcTouched = $false
$script:ServicePid = 0

function Write-Log {
    param([string]$Message)
    Write-Host "be12-windows: $Message"
}

function Get-PipeName {
    $endpoint = $env:FRACTURE_IPC
    if (-not $endpoint) { $endpoint = $env:ACCESS_PROXY_IPC }
    if (-not $endpoint) { return "Fracture" }
    if ($endpoint -match '\\pipe\\([^\\]+)$') { return $Matches[1] }
    return $endpoint
}

function Send-Ipc {
    param(
        [Parameter(Mandatory = $true)][string]$CommandJson
    )
    $pipeName = Get-PipeName
    $body = [System.Text.Encoding]::UTF8.GetBytes($CommandJson)
    $lengthPrefix = [BitConverter]::GetBytes([uint32]$body.Length)
    if ([BitConverter]::IsLittleEndian) { [Array]::Reverse($lengthPrefix) }

    $pipe = New-Object System.IO.Pipes.NamedPipeClientStream(
        ".",
        $pipeName,
        [System.IO.Pipes.PipeDirection]::InOut,
        [System.IO.Pipes.PipeOptions]::None
    )
    try {
        $pipe.Connect(8000)
        $writer = New-Object System.IO.BinaryWriter($pipe)
        $writer.Write($lengthPrefix)
        $writer.Write($body)
        $writer.Flush()
        $reader = New-Object System.IO.BinaryReader($pipe)
        $header = $reader.ReadBytes(4)
        if ($header.Length -ne 4) { throw "IPC response header too short" }
        if ([BitConverter]::IsLittleEndian) { [Array]::Reverse($header) }
        $length = [BitConverter]::ToUInt32($header, 0)
        $payload = $reader.ReadBytes([int]$length)
        return ([System.Text.Encoding]::UTF8.GetString($payload) | ConvertFrom-Json)
    }
    finally {
        $pipe.Dispose()
    }
}

function Invoke-IpcOk {
    param([string]$CommandJson)
    $response = Send-Ipc -CommandJson $CommandJson
    if ($response.response -eq "ok" -or $response.response -eq "status") {
        return $response
    }
    throw "IPC failed: $($response | ConvertTo-Json -Compress)"
}

function Save-NetSnapshot {
    param([string]$Path)
    $routes = Get-NetRoute | Sort-Object DestinationPrefix, NextHop, InterfaceAlias |
        Select-Object DestinationPrefix, NextHop, InterfaceAlias, RouteMetric |
        ConvertTo-Json -Depth 4
    $dns = Get-DnsClientServerAddress |
        Sort-Object InterfaceAlias, AddressFamily |
        Select-Object InterfaceAlias, AddressFamily, ServerAddresses |
        ConvertTo-Json -Depth 4
    @(
        "### Get-NetRoute"
        $routes
        "### Get-DnsClientServerAddress"
        $dns
    ) | Set-Content -Path $Path -Encoding utf8
}

function Assert-SnapshotEqual {
    param([string]$Before, [string]$After, [string]$Label)
    $diff = Compare-Object (Get-Content $Before) (Get-Content $After)
    if ($diff) {
        Write-Host "----- unified-style diff after $Label -----"
        $diff | ForEach-Object {
            if ($_.SideIndicator -eq "<=") { Write-Host ("- " + $_.InputObject) }
            elseif ($_.SideIndicator -eq "=>") { Write-Host ("+ " + $_.InputObject) }
        }
        throw "route/DNS snapshot mismatch after $Label"
    }
    Write-Log "snapshot match after $Label"
}

function Find-Xray {
    if ($env:FRACTURE_XRAY -and (Test-Path $env:FRACTURE_XRAY)) {
        return $env:FRACTURE_XRAY
    }
    $found = Get-ChildItem -Path (Join-Path $Root "target\xray") -Recurse -Filter "xray.exe" -ErrorAction SilentlyContinue |
        Select-Object -First 1
    if ($found) { return $found.FullName }
    $cmd = Get-Command xray.exe -ErrorAction SilentlyContinue
    if ($cmd) { return $cmd.Source }
    return $null
}

function Find-TunnelRoutes {
    $candidates = @(
        (Join-Path $Root "target\debug\examples\tunnel_routes.exe"),
        (Join-Path $Root "target\release\examples\tunnel_routes.exe")
    )
    foreach ($candidate in $candidates) {
        if (Test-Path $candidate) { return $candidate }
    }
    Push-Location $Root
    try {
        cargo build -p proxy-os --example tunnel_routes
    }
    finally {
        Pop-Location
    }
    $built = Join-Path $Root "target\debug\examples\tunnel_routes.exe"
    if (-not (Test-Path $built)) { throw "tunnel_routes example missing after build" }
    return $built
}

function Get-AdapterNames {
    Get-NetAdapter | Select-Object -ExpandProperty Name
}

function Wait-NewAdapter {
    param([string[]]$Before)
    for ($i = 0; $i -lt 40; $i++) {
        $now = @(Get-AdapterNames)
        $created = $now | Where-Object { $Before -notcontains $_ }
        if ($created) { return ($created | Select-Object -First 1) }
        Start-Sleep -Milliseconds 250
    }
    return $null
}

function Assert-Egress {
    $seen = (curl.exe --noproxy "*" --max-time 20 -fsS https://ifconfig.me).Trim()
    if (-not $seen) { throw "ifconfig.me returned empty" }
    if ($seen -ne $Server) {
        throw "egress IP '$seen' != configured server '$Server'"
    }
    Write-Log "egress $seen matches -Server"
}

function Invoke-NativeQuiet {
    param(
        [Parameter(Mandatory = $true)][string]$File,
        [Parameter(Mandatory = $true)][string[]]$NativeArgs
    )
    # PS 5.1 wraps native stderr as ErrorRecord; do not let 2>$null throw.
    $prev = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    try {
        $null = & $File @NativeArgs 2>&1
        return $LASTEXITCODE
    }
    finally {
        $ErrorActionPreference = $prev
    }
}

# Kill a PID only if it is still the expected image (Get-Process -Id + path match).
function Stop-RecordedProcess {
    param([int]$ProcessId, [string]$ExpectedLeaf)
    if ($ProcessId -le 0) { return }
    $proc = Get-Process -Id $ProcessId -ErrorAction SilentlyContinue
    if (-not $proc) { return }
    $path = $null
    try { $path = $proc.Path } catch { }
    if ($path -and ((Split-Path $path -Leaf) -ieq $ExpectedLeaf)) {
        Stop-Process -Id $ProcessId -Force -ErrorAction SilentlyContinue
    }
    else {
        Write-Log "skip pid ${ProcessId}: path '$path' is not $ExpectedLeaf (exited or PID reused)"
    }
}

function Get-FractureServicePid {
    $svc = Get-CimInstance Win32_Service -Filter "Name='Fracture'" -ErrorAction SilentlyContinue
    if ($svc -and $svc.ProcessId) { return [int]$svc.ProcessId }
    return 0
}

# xray.exe children of the recorded service PID only.
function Get-RecordedXrayPids {
    param([int]$ParentPid)
    if ($ParentPid -le 0) { return @() }
    @(Get-CimInstance Win32_Process -Filter "ParentProcessId=$ParentPid AND Name='xray.exe'" -ErrorAction SilentlyContinue |
        ForEach-Object { [int]$_.ProcessId })
}

function Restore-FractureServiceState {
    $now = Get-Service -Name "Fracture" -ErrorAction SilentlyContinue
    if ($null -eq $script:InitialService -or -not $now) { return }
    if ([string]$now.Status -eq $script:InitialService) { return }
    Write-Log "restoring Fracture service $($now.Status) -> $($script:InitialService)"
    try {
        if ($script:InitialService -eq "Running") { Start-Service -Name "Fracture" }
        elseif ($script:InitialService -eq "Stopped") { Stop-Service -Name "Fracture" -Force }
    }
    catch { Write-Log "service restore failed: $_" }
}

function Restore-IfNeeded {
    $snap = Join-Path $Work "tunnel-snapshot.json"
    $bin = Join-Path $Root "target\debug\examples\tunnel_routes.exe"
    if ((Test-Path $snap) -and (Test-Path $bin)) {
        Invoke-NativeQuiet -File $bin -NativeArgs @("restore", "--snapshot", $snap) | Out-Null
    }
}

function Wait-FractureService {
    for ($i = 0; $i -lt 40; $i++) {
        try {
            Invoke-IpcOk -CommandJson '{"command":"get_status"}' | Out-Null
            return
        }
        catch {
            Start-Sleep -Milliseconds 250
        }
    }
    throw "Fracture service did not accept IPC after restart"
}

function Restart-FractureService {
    $svc = Get-Service -Name "Fracture" -ErrorAction SilentlyContinue
    if ($svc) {
        if ($svc.Status -ne "Running") {
            Start-Service -Name "Fracture"
        }
        Wait-FractureService
        return
    }
    Write-Log "no Fracture service to restart (standalone process path)"
}

function Invoke-CiRoutesOnly {
    $xray = Find-Xray
    if (-not $xray) { throw "xray.exe not found; build with ./build/xray/build.sh" }
    $bin = Find-TunnelRoutes
    $hold = Join-Path $Work "tun-hold.json"
    @'
{
  "log": { "loglevel": "warning" },
  "inbounds": [
    {
      "tag": "tun-hold",
      "protocol": "tun",
      "settings": { "name": "fracture-ci", "MTU": 1500 }
    }
  ],
  "outbounds": [{ "protocol": "blackhole", "tag": "block" }]
}
'@ | Set-Content -Path $hold -Encoding utf8

    $beforeIfaces = @(Get-AdapterNames)
    $script:XrayProcess = Start-Process -FilePath $xray -ArgumentList @("run", "-c", $hold) -PassThru -WindowStyle Hidden
    $tun = Wait-NewAdapter -Before $beforeIfaces
    if (-not $tun) { throw "xray did not create a wintun adapter (is wintun.dll staged?)" }
    Write-Log "xray created adapter $tun"

    $before = Join-Path $Work "before.txt"
    $after = Join-Path $Work "after.txt"
    $snap = Join-Path $Work "tunnel-snapshot.json"
    Save-NetSnapshot -Path $before
    $applyRc = Invoke-NativeQuiet -File $bin -NativeArgs @("apply", "--tun", $tun, "--server", "203.0.113.5", "--snapshot", $snap)
    if ($applyRc -ne 0) { throw "tunnel_routes apply failed" }
    $restoreRc = Invoke-NativeQuiet -File $bin -NativeArgs @("restore", "--snapshot", $snap)
    if ($restoreRc -ne 0) { throw "tunnel_routes restore failed" }
    Save-NetSnapshot -Path $after
    if ($script:XrayProcess -and -not $script:XrayProcess.HasExited) {
        Stop-RecordedProcess -ProcessId $script:XrayProcess.Id -ExpectedLeaf "xray.exe"
    }
    Assert-SnapshotEqual -Before $before -After $after -Label "ci-routes-only restore"
}

function Invoke-Scenario {
    param([string]$Name)
    $before = Join-Path $Work "before.txt"
    Write-Log "scenario $Name : connect"
    $script:IpcTouched = $true
    Invoke-IpcOk -CommandJson '{"command":"connect","mode":"tunnel"}' | Out-Null
    $script:ServicePid = Get-FractureServicePid
    Assert-Egress
    switch ($Name) {
        "connect" {
            Invoke-IpcOk -CommandJson '{"command":"disconnect"}' | Out-Null
            Start-Sleep -Seconds 2
        }
        "crash" {
            $xrayPids = @(Get-RecordedXrayPids -ParentPid $script:ServicePid)
            if ($xrayPids.Count -eq 0) { throw "no xray child of service pid $($script:ServicePid) to kill" }
            foreach ($xp in $xrayPids) { Stop-RecordedProcess -ProcessId $xp -ExpectedLeaf "xray.exe" }
            Start-Sleep -Seconds $WaitAfterKillSeconds
        }
        "stop" {
            $svc = Get-Service -Name "Fracture" -ErrorAction SilentlyContinue
            if ($svc) { Stop-Service -Name "Fracture" -Force }
            else { Stop-RecordedProcess -ProcessId $script:ServicePid -ExpectedLeaf "fracture-service.exe" }
            for ($i = 0; $i -lt 24; $i++) {
                $state = Get-Service -Name "Fracture" -ErrorAction SilentlyContinue
                if (-not $state -or $state.Status -eq "Stopped") { break }
                Start-Sleep -Milliseconds 250
            }
        }
        "switch" {
            if ([Environment]::UserInteractive) {
                Read-Host "be12-windows: switch Wi-Fi/Ethernet now, then press Enter"
            }
            else {
                Write-Log "SKIP network-switch: non-interactive. Record in docs/development/manual-testing.md"
            }
            try { Invoke-IpcOk -CommandJson '{"command":"disconnect"}' | Out-Null } catch { }
        }
    }
    $after = Join-Path $Work ("after-" + $Name + ".txt")
    Save-NetSnapshot -Path $after
    Write-Host "----- diff after $Name -----"
    Compare-Object (Get-Content $before) (Get-Content $after) | ForEach-Object { $_ }
    Assert-SnapshotEqual -Before $before -After $after -Label $Name
    if ($Name -eq "stop") {
        Restart-FractureService
    }
}

try {
    if ($CiRoutesOnly) {
        Invoke-CiRoutesOnly
    }
    else {
        if (-not $Server) { throw "-Server <egress-ip> is required for full smoke" }
        $initial = Get-Service -Name "Fracture" -ErrorAction SilentlyContinue
        if ($initial) { $script:InitialService = [string]$initial.Status }
        Write-Log "initial service state: $($script:InitialService)"
        Save-NetSnapshot -Path (Join-Path $Work "before.txt")
        $names = if ($Scenario -eq "all") { @("connect", "crash", "switch", "stop") } else { @($Scenario) }
        foreach ($name in $names) { Invoke-Scenario -Name $name }
    }
    Write-Log "PASS"
}
finally {
    # Every exit path: our own xray, best-effort disconnect, service state, routes.
    if ($script:XrayProcess -and -not $script:XrayProcess.HasExited) {
        Stop-RecordedProcess -ProcessId $script:XrayProcess.Id -ExpectedLeaf "xray.exe"
    }
    if ($script:IpcTouched) {
        try { Invoke-IpcOk -CommandJson '{"command":"disconnect"}' | Out-Null } catch { }
    }
    Restore-FractureServiceState
    Restore-IfNeeded
}
