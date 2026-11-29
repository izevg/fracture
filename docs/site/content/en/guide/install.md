+++
title = "Install Fracture"
description = "Choose an installer for your platform and start the background service."
weight = 10
+++

Download the package and `SHA256SUMS` from the same [GitHub release](https://github.com/izevg/fracture/releases/latest).

## macOS

1. On Apple Silicon, open the `macos-arm64.dmg` and drag **Fracture.app** into **Applications**. Close a running Fracture window and quit the tray app before replacing a previous version.
2. Open Fracture. If Gatekeeper blocks this ad-hoc-signed release, use **System Settings → Privacy & Security → Open Anyway** after the first launch attempt. [Apple instructions](https://support.apple.com/en-us/102445)

For Gatekeeper to accept downloaded builds without manual approval, the publisher needs a **Developer ID Application** signature and Apple notarization. Fracture's update signature authenticates the download. Gatekeeper checks whether macOS can launch the installed app. [Developer ID and notarization](https://developer.apple.com/macos/distribution)
3. For the official DMG, you can also remove the quarantine flag from the installed app and open it from Terminal.

   ```bash
   xattr -dr com.apple.quarantine "/Applications/Fracture.app"
   open "/Applications/Fracture.app"
   ```

4. If the setup wizard asks for the background service, select **Install service**, approve the macOS administrator prompt, and select **Retry connection**. If macOS requests background-item approval, open **General → Login Items** from the wizard.
5. Import a profile and try **Proxy** first if another VPN is active.

To check the DMG, run `shasum -a 256 path/to/the.dmg` and compare the result with the release's `SHA256SUMS`.

## Windows

Run the x64 EXE installer, accept the service installation prompt, and open Fracture. The release also provides the same service-aware MSI for managed installs. Release installers are currently unsigned.

## Linux

Install the amd64 DEB or RPM for your distribution. Each package installs the service. The AppImage requires the matching service from DEB or RPM. Use the setup screen to confirm that the service is reachable. [Linux package guide](https://github.com/izevg/fracture/blob/main/docs/packaging/linux.md)

## Android

Install the signed arm64 APK and grant the Android VPN permission when Fracture prompts for it. The AAB is for app-store distribution. Use the APK when installing directly from GitHub.

Continue with [Connection setup]({{< relref "client" >}}).
