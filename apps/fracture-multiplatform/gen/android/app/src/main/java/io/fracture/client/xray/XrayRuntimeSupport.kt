package io.fracture.client.xray

import java.io.File

/**
 * Pure helpers for [XrayRuntime]. Kept separate so JVM unit tests can cover Android VPN
 * startup contracts without libXray / VpnService.
 */
internal object XrayRuntimeSupport {
    /** Temp file for the TestXray preflight; holds secrets, deleted right after the check. */
    const val PREFLIGHT_CONFIG_NAME = "preflight-config.json"
    const val MPH_CACHE_NAME = "mph.cache"

    /**
     * Sentinel written via libXray `setTunFd` after stop so a stale
     * `XRAY_TUN_FD` env value cannot be reused by the next `RunXrayFromJSON`.
     */
    const val TUN_FD_CLEAR = -1

    /**
     * libXray Android TUN is process-global. A second `RunXrayFromJSON` while
     * the previous session is still marked running stacks a second gVisor
     * stack on a recycled fd and aborts the app a few seconds later.
     */
    fun mustStopBeforeStart(sessionActive: Boolean, probeActive: Boolean = false): Boolean =
        sessionActive || probeActive

    /**
     * Whether a probe core still counts as live after a stop. Only a probe that was active
     * and did not report stopped within the wait is still live (libXray is a singleton).
     */
    fun probeActiveAfterStop(wasProbeActive: Boolean, stopTimedOut: Boolean): Boolean =
        wasProbeActive && stopTimedOut

    /**
     * Dialer/listener protect hooks are process-global. Re-registering on every
     * connect stacks gomobile callbacks; leftover hooks then `protect` a
     * destroyed VpnService after disconnect.
     */
    fun shouldRegisterControllers(alreadyRegistered: Boolean): Boolean = !alreadyRegistered

    /**
     * Xray must not share the VpnService PFD fd with Java. `AndroidTun.Close`
     * is a no-op; Java closing the VpnService PFD recycles the fd number while
     * gVisor may still hold it — the next `establish()` reuses that number.
     */
    fun resolveExclusiveTunFd(originalFd: Int, duplicatedFd: Int): Int {
        require(duplicatedFd != originalFd) {
            "Xray TUN fd must be a dup of the VpnService PFD, not the raw fd"
        }
        return duplicatedFd
    }

    /**
     * Process-global runtime ownership. [claim] returns a monotonically increasing token;
     * only the current owner's [release] has effect, so a stale service instance can never
     * stop (or close the TUN fd of) a newer instance's session.
     */
    class OwnerRegistry {
        private var counter = 0L
        private var current = 0L

        @Synchronized
        fun claim(): Long {
            counter += 1
            current = counter
            return current
        }

        @Synchronized
        fun isCurrent(owner: Long): Boolean = owner != 0L && owner == current

        /** Returns true only if [owner] was current (and is now released). */
        @Synchronized
        fun release(owner: Long): Boolean {
            if (!isCurrent(owner)) return false
            current = 0L
            return true
        }
    }

    /** `protect` after unbind / destroy must be a no-op, not a throw. */
    fun protectAllowed(serviceBound: Boolean): Boolean = serviceBound

    /** Remove stale mph cache artifacts so Xray never reads a broken file:// mph.cache. */
    fun clearMphCacheArtifacts(datDir: File) {
        File(datDir, MPH_CACHE_NAME).delete()
    }
}
