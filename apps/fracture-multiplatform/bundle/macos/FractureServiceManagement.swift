import Foundation
import ServiceManagement

private let daemonPlistName = "io.fracture.service.plist"

/// 0 not_registered, 1 enabled, 2 requires_approval, 3 not_found, -1 unknown
@_cdecl("fracture_sma_status")
public func fracture_sma_status() -> Int32 {
    guard #available(macOS 13.0, *) else {
        return -1
    }

    let service = SMAppService.daemon(plistName: daemonPlistName)
    switch service.status {
    case .notRegistered:
        return 0
    case .enabled:
        return 1
    case .requiresApproval:
        return 2
    case .notFound:
        return 3
    @unknown default:
        return -1
    }
}

/// 0 ok, 1 requires_approval after register attempt, -1 error
@_cdecl("fracture_sma_register")
public func fracture_sma_register() -> Int32 {
    guard #available(macOS 13.0, *) else {
        return -1
    }

    let service = SMAppService.daemon(plistName: daemonPlistName)
    do {
        try service.register()
        switch service.status {
        case .requiresApproval:
            return 1
        case .enabled:
            return 0
        default:
            return 0
        }
    } catch {
        return -1
    }
}

/// 0 ok, -1 error
@_cdecl("fracture_sma_unregister")
public func fracture_sma_unregister() -> Int32 {
    guard #available(macOS 13.0, *) else {
        return -1
    }

    let service = SMAppService.daemon(plistName: daemonPlistName)
    do {
        try service.unregister()
        return 0
    } catch {
        return -1
    }
}
