#Requires -Version 5.1
# Production helper: IPC DisableProxy before MSI install/uninstall service removal.

param(
    [string]$PipeName = ""
)

$ErrorActionPreference = "Stop"

if ([string]::IsNullOrWhiteSpace($PipeName)) {
    $PipeName = if ($env:FRACTURE_IPC) {
        $env:FRACTURE_IPC
    } elseif ($env:ACCESS_PROXY_IPC) {
        $env:ACCESS_PROXY_IPC
    } else {
        "Fracture"
    }
}

if ($PipeName -match '\\pipe\\([^\\]+)$') {
    $PipeName = $Matches[1]
}

$CommandJson = '{"command":"disable_proxy"}'
$Body = [System.Text.Encoding]::UTF8.GetBytes($CommandJson)
$LengthPrefix = [BitConverter]::GetBytes([uint32]$Body.Length)
if ([BitConverter]::IsLittleEndian) {
    [Array]::Reverse($LengthPrefix)
}

Write-Host "IPC endpoint: \\.\pipe\$PipeName"

try {
    $Pipe = New-Object System.IO.Pipes.NamedPipeClientStream(
        ".",
        $PipeName,
        [System.IO.Pipes.PipeDirection]::InOut,
        [System.IO.Pipes.PipeOptions]::None
    )
    $Pipe.Connect(5000)
    $Stream = New-Object System.IO.BinaryWriter($Pipe)
    $Stream.Write($LengthPrefix)
    $Stream.Write($Body)
    $Stream.Flush()

    $Reader = New-Object System.IO.BinaryReader($Pipe)
    $Header = $Reader.ReadBytes(4)
    if ($Header.Length -ne 4) {
        Write-Error "IPC response header too short"
    }
    if ([BitConverter]::IsLittleEndian) {
        [Array]::Reverse($Header)
    }
    $Length = [BitConverter]::ToUInt32($Header, 0)
    $Payload = $Reader.ReadBytes([int]$Length)
    $Response = [System.Text.Encoding]::UTF8.GetString($Payload) | ConvertFrom-Json

    if ($Response.response -eq "ok") {
        Write-Host "IPC DisableProxy: ok"
        exit 0
    }

    if ($Response.response -eq "error") {
        Write-Error "IPC DisableProxy error: $($Response.error.user_message)"
    }

    Write-Error "IPC DisableProxy unexpected response: $($Response | ConvertTo-Json -Compress)"
} catch {
    Write-Warning "IPC DisableProxy skipped or failed: $_"
    exit 0
}
