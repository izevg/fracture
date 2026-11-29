$ErrorActionPreference = 'Stop'
$installed = $env:FRACTURE_UPDATE_TRAY
$installer = $env:FRACTURE_UPDATE_PACKAGE
$expected = $env:FRACTURE_UPDATE_DIGEST
$failure = $null

try {
    # A loaded EXE cannot be replaced by MSI. Wait for the tray that initiated this update.
    $tray = Get-Process -Id ([int] $env:FRACTURE_UPDATE_PID) -ErrorAction SilentlyContinue
    if ($null -ne $tray) {
        if (!$tray.WaitForExit(30000)) {
            throw 'Fracture did not close in time for Windows Installer.'
        }
    }

    # Keep writes to the verified archive blocked while UAC and the installer run.
    $package = [IO.File]::Open($installer, 'Open', 'Read', 'Read')
    try {
        $sha = [Security.Cryptography.SHA256]::Create()
        try {
            $digest = [BitConverter]::ToString($sha.ComputeHash($package)).Replace('-', '')
        } finally {
            $sha.Dispose()
        }
        if ($digest -ne $expected) {
            throw 'The downloaded installer failed verification.'
        }

        $run = Start-Process -FilePath $installer -WorkingDirectory ([Environment]::SystemDirectory) -Verb RunAs -Wait -PassThru
        if ($run.ExitCode -eq 3010) {
            $failure = 'Restart Windows to complete the Fracture update.'
        } elseif ($run.ExitCode -ne 0) {
            $failure = "Windows Installer exited with code $($run.ExitCode)."
        }
    } finally {
        $package.Dispose()
    }
} catch {
    $failure = $_.Exception.Message
} finally {
    Remove-Item -LiteralPath $installer -Force -ErrorAction SilentlyContinue
    try {
        [IO.Directory]::Delete([IO.Path]::GetDirectoryName($installer))
    } catch {
        # Cleanup must not interfere with relaunching the tray.
    }
}

try {
    Start-Process -FilePath $installed -WorkingDirectory ([IO.Path]::GetDirectoryName($installed))
} catch {
    $failure = 'Windows could not reopen Fracture. Open it from the Start menu.'
}

if ($null -ne $failure) {
    Add-Type -AssemblyName System.Windows.Forms
    [void] [Windows.Forms.MessageBox]::Show($failure, 'Fracture update')
}
