package io.fracture.client.xray

import android.content.Context
import android.net.VpnService
import android.os.ParcelFileDescriptor
import android.os.SystemClock
import android.util.Log
import io.fracture.client.core.XraySessionSpec
import io.fracture.client.vpn.VpnLifecycleSequencer
import io.fracture.client.vpn.VpnTunBootstrap
import io.fracture.client.vpn.store.VpnLogStore
import io.fracture.client.vpn.store.VpnStatusStore
import java.io.File
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicLong

class XrayRuntimeException(
    val statusState: String,
    message: String,
    cause: Throwable? = null,
) : Exception(message, cause)

/** Probe core refused; [code] is the typed reject code Rust maps (see AndroidVpnPlugin header). */
class ProbeRejectedException(val code: String, message: String) : Exception(message)

object XrayRuntime {
    private const val TAG = "XrayRuntime"

    private const val STOP_POLL_TIMEOUT_MS = 3_000L
    private const val STOP_POLL_STEP_MS = 50L
    private const val MAX_BARRIER_ATTEMPTS = 2

    const val PROBE_REJECT_SESSION_ACTIVE = "probe_session_active"
    const val PROBE_REJECT_ALREADY_RUNNING = "probe_already_running"
    const val PROBE_REJECT_STOP_REQUESTED = "probe_stop_requested"

    private val sessionLock = Any()

    @Volatile
    private var boundVpnService: VpnService? = null

    @Volatile
    private var controllersRegistered = false

    @Volatile
    private var sessionActive = false

    /** A probe core (no TUN, no VpnService) runs in libXray. Guarded by [sessionLock]. */
    @Volatile
    private var probeActive = false

    private val owners = XrayRuntimeSupport.OwnerRegistry()

    /**
     * Serial executor for probe-core commands. The session lifecycle executor belongs to a
     * [io.fracture.client.FractureVpnService] instance that does not exist before Connect, so
     * probe and session ordering is enforced where both meet: [sessionLock] plus
     * [VpnLifecycleSequencer.probeStartAction] and the session START fd barrier.
     */
    private val probeExecutor = Executors.newSingleThreadExecutor { runnable ->
        Thread(runnable, "fracture-probe-lifecycle").apply { isDaemon = true }
    }

    internal fun submitProbe(block: () -> Unit) {
        probeExecutor.execute(block)
    }

    /**
     * Counts `stopProbeCore` requests at the moment they arrive (caller thread, before the
     * command is queued behind earlier probe work). A start captures the value when it is
     * enqueued; a larger value when it runs means a Disconnect asked for a stop in between.
     */
    private val probeStopRequests = AtomicLong(0)

    internal fun probeStopEpoch(): Long = probeStopRequests.get()

    internal fun noteProbeStopRequested() {
        probeStopRequests.incrementAndGet()
    }

    @Volatile
    private var ownedTunFd: ParcelFileDescriptor? = null

    fun isAvailable(): Boolean = LibXrayFacade.isAvailable()

    /** Bundled libXray core version string, or null when AAR/API is unavailable. */
    fun getBundledXrayVersion(): String? {
        if (!isAvailable()) return null
        return try {
            LibXrayFacade.version()
        } catch (_: Exception) {
            null
        }
    }

    fun bindVpnService(service: VpnService) {
        boundVpnService = service
    }

    fun unbindVpnService(service: VpnService) {
        if (boundVpnService === service) {
            boundVpnService = null
        }
    }

    /**
     * Starts xray and returns the owner token; pass it to [stop]. Claiming a new token
     * invalidates the previous owner, whose [stop] becomes a no-op.
     */
    internal fun start(context: Context, tunInterface: ParcelFileDescriptor, spec: XraySessionSpec): Long {
        if (!isAvailable()) {
            throw XrayRuntimeException(
                VpnStatusStore.State.XRAY_RUNTIME_MISSING,
                "libXray AAR is not bundled. Place libXray.aar in app/libs/ and rebuild.",
            )
        }

        val datDir = ensureDatDir(context)
        XrayRuntimeSupport.clearMphCacheArtifacts(datDir)
        val errorLogPath = VpnLogStore.xrayErrorLogFile(context).absolutePath
        // Preflight first: an invalid config must not claim ownership, dup the TUN fd or
        // disturb a leftover session.
        preflight(datDir, XraySessionSpec.withErrorLogPath(spec.preflightConfigJson, errorLogPath))

        val leftoverActive = synchronized(sessionLock) {
            XrayRuntimeSupport.mustStopBeforeStart(sessionActive, probeActive) || ownedTunFd != null
        }
        if (leftoverActive) {
            Log.i(TAG, "Stopping leftover Xray session before restart (fd barrier)")
            stopSession()
        }
        val owner = owners.claim()

        var startFailure: Throwable? = null
        var barrierAttempts = 0
        while (true) {
            var barrierViolated = false
            synchronized(sessionLock) {
                // Re-check under the lock that starts the core: a probe core (or a session
                // fd) may have appeared since the barrier above ran without this lock.
                if (XrayRuntimeSupport.mustStopBeforeStart(sessionActive, probeActive) || ownedTunFd != null) {
                    barrierViolated = true
                    return@synchronized
                }
                try {
                    registerProtectControllers()

                    val exclusiveTun = duplicateTunForXray(tunInterface)
                    ownedTunFd = exclusiveTun

                    LibXrayFacade.setTunFd(exclusiveTun.fd)
                    LibXrayFacade.run(
                        datDir.absolutePath,
                        XraySessionSpec.withErrorLogPath(spec.configJson, errorLogPath),
                    )?.let { error ->
                        throw XrayRuntimeException(
                            VpnStatusStore.State.ERROR,
                            "Xray failed to start: $error",
                        )
                    }
                    sessionActive = true
                } catch (error: Throwable) {
                    requestStopLocked()
                    startFailure = error
                }
            }
            if (!barrierViolated) break
            if (++barrierAttempts > MAX_BARRIER_ATTEMPTS) {
                owners.release(owner)
                throw XrayRuntimeException(
                    VpnStatusStore.State.ERROR,
                    "A previous Xray core did not stop before start",
                )
            }
            Log.i(TAG, "Stopping Xray core that appeared during start (fd barrier)")
            stopSession()
        }

        val failure = startFailure ?: return owner
        waitUntilStopped(STOP_POLL_TIMEOUT_MS, STOP_POLL_STEP_MS)
        synchronized(sessionLock) {
            closeOwnedTunLocked()
            sessionActive = false
            owners.release(owner)
        }
        if (failure is XrayRuntimeException) {
            throw failure
        }
        throw XrayRuntimeException(
            VpnStatusStore.State.ERROR,
            failure.message ?: "Unexpected Xray startup failure",
            failure,
        )
    }

    /**
     * Starts the short-lived probe core (canon.connect-carousel C5): no TUN fd, no protect
     * hook (there is no VpnService tunnel to bypass before the session), the config is Rust's.
     * Rejects with [ProbeRejectedException] while a session core exists or is starting.
     * Call on the probe executor only; [storeState] is the current status-store state.
     */
    internal fun startProbe(
        context: Context,
        configJson: String,
        storeState: String,
        stopRequestedSinceEnqueue: Boolean = false,
    ) {
        if (!isAvailable()) {
            throw XrayRuntimeException(
                VpnStatusStore.State.XRAY_RUNTIME_MISSING,
                "libXray AAR is not bundled. Place libXray.aar in app/libs/ and rebuild.",
            )
        }
        val datDir = ensureDatDir(context)
        var failure: Throwable? = null
        synchronized(sessionLock) {
            when (
                VpnLifecycleSequencer.probeStartAction(
                    state = storeState,
                    runtimeSessionBusy = sessionActive || ownedTunFd != null,
                    probeActive = probeActive,
                    stopRequested = stopRequestedSinceEnqueue,
                )
            ) {
                VpnLifecycleSequencer.ProbeAction.REJECT_SESSION_ACTIVE ->
                    throw ProbeRejectedException(PROBE_REJECT_SESSION_ACTIVE, "A VPN session is active")
                VpnLifecycleSequencer.ProbeAction.REJECT_STOP_REQUESTED ->
                    throw ProbeRejectedException(PROBE_REJECT_STOP_REQUESTED, "A stop was requested")
                VpnLifecycleSequencer.ProbeAction.REJECT_ALREADY_RUNNING ->
                    throw ProbeRejectedException(PROBE_REJECT_ALREADY_RUNNING, "A probe core is already running")
                VpnLifecycleSequencer.ProbeAction.ACCEPT_PROBE -> Unit
            }
            try {
                XrayRuntimeSupport.clearMphCacheArtifacts(datDir)
                // A stale XRAY_TUN_FD from an earlier session must not give the probe core a TUN.
                LibXrayFacade.setTunFd(XrayRuntimeSupport.TUN_FD_CLEAR)
                LibXrayFacade.run(datDir.absolutePath, configJson)?.let { error ->
                    // libXray's message can embed config fragments (hosts, ids): never carry it.
                    Log.w(TAG, "Probe core failed to start (libXray rejected the config)")
                    throw XrayRuntimeException(VpnStatusStore.State.ERROR, "Probe core failed to start")
                }
                probeActive = true
            } catch (error: Throwable) {
                requestStopLocked()
                failure = error
            }
        }
        failure?.let { error ->
            waitUntilStopped(STOP_POLL_TIMEOUT_MS, STOP_POLL_STEP_MS)
            throw error as? XrayRuntimeException ?: XrayRuntimeException(
                VpnStatusStore.State.ERROR,
                error.message ?: "Unexpected probe core failure",
                error,
            )
        }
    }

    /** Stops the probe core and waits for libXray to report stopped. Idempotent. */
    internal fun stopProbe() {
        if (!isAvailable()) {
            probeActive = false
            return
        }
        val wasActive = synchronized(sessionLock) {
            val active = probeActive
            if (active) requestStopLocked()
            active
        }
        val stopped = !wasActive || waitUntilStopped(STOP_POLL_TIMEOUT_MS, STOP_POLL_STEP_MS)
        // A core that outlived the wait is still live in the libXray singleton: keep counting
        // it so the session-start barrier stops it instead of starting a second core.
        synchronized(sessionLock) {
            probeActive = XrayRuntimeSupport.probeActiveAfterStop(wasActive, stopTimedOut = !stopped)
        }
    }

    /** TestXray over a TUN-free copy of the config; the temp file holds secrets, so always removed. */
    private fun preflight(datDir: File, preflightConfigJson: String) {
        val file = File(datDir, XrayRuntimeSupport.PREFLIGHT_CONFIG_NAME)
        try {
            file.writeText(preflightConfigJson)
            LibXrayFacade.testConfig(datDir.absolutePath, file.absolutePath)?.let { error ->
                throw XrayRuntimeException(
                    VpnStatusStore.State.ERROR,
                    "Xray config rejected: $error",
                )
            }
        } finally {
            file.delete()
        }
    }

    fun isRunning(): Boolean {
        if (!isAvailable()) return sessionActive
        return try {
            LibXrayFacade.isRunning()
        } catch (_: Exception) {
            sessionActive
        }
    }

    /** No-op unless [owner] is the current owner (a newer instance may own the runtime). */
    fun stop(owner: Long) {
        if (!owners.isCurrent(owner)) {
            Log.i(TAG, "Ignoring Xray stop from stale owner=$owner")
            return
        }
        stopSession()
        owners.release(owner)
    }

    private fun stopSession() {
        if (!isAvailable()) {
            synchronized(sessionLock) {
                closeOwnedTunLocked()
                sessionActive = false
            }
            return
        }
        synchronized(sessionLock) {
            requestStopLocked()
        }
        val stopped = waitUntilStopped(STOP_POLL_TIMEOUT_MS, STOP_POLL_STEP_MS)
        synchronized(sessionLock) {
            closeOwnedTunLocked()
            sessionActive = false
            // requestStopLocked stopped whichever core was running, probe included; a core
            // that outlived the wait stays counted for the start barrier.
            probeActive = XrayRuntimeSupport.probeActiveAfterStop(probeActive, stopTimedOut = !stopped)
        }
    }

    private fun requestStopLocked() {
        try {
            LibXrayFacade.stop()
        } catch (_: Exception) {
            // Best-effort shutdown; service teardown continues regardless.
        }
        try {
            LibXrayFacade.setTunFd(XrayRuntimeSupport.TUN_FD_CLEAR)
        } catch (_: Exception) {
            // Env clear is best-effort; next start overwrites the fd anyway.
        }
    }

    /**
     * Keeps the TUN fd open until Go reports stopped or the budget elapses. An interrupt
     * never ends the wait early (closing the fd under a live Go dup caused the SIGSEGV);
     * it is re-asserted after the loop. Returns false and logs at error level on budget expiry.
     */
    private fun waitUntilStopped(timeoutMs: Long, stepMs: Long): Boolean {
        val deadline = SystemClock.uptimeMillis() + timeoutMs
        var interrupted = false
        try {
            while (isRunning()) {
                if (SystemClock.uptimeMillis() >= deadline) {
                    Log.e(TAG, "Xray still running after ${timeoutMs}ms; closing TUN fd anyway")
                    return false
                }
                try {
                    Thread.sleep(stepMs)
                } catch (_: InterruptedException) {
                    interrupted = true
                }
            }
            return true
        } finally {
            if (interrupted) {
                Thread.currentThread().interrupt()
            }
        }
    }

    private fun closeOwnedTunLocked() {
        try {
            ownedTunFd?.close()
        } catch (_: Exception) {
            // Exclusive dup close must not block VpnService teardown.
        }
        ownedTunFd = null
    }

    private fun duplicateTunForXray(tunInterface: ParcelFileDescriptor): ParcelFileDescriptor {
        val duplicated = try {
            tunInterface.dup()
        } catch (error: Exception) {
            throw XrayRuntimeException(
                VpnStatusStore.State.ERROR,
                "Failed to duplicate TUN fd for libXray",
                error,
            )
        }
        try {
            XrayRuntimeSupport.resolveExclusiveTunFd(tunInterface.fd, duplicated.fd)
            return duplicated
        } catch (error: Exception) {
            try {
                duplicated.close()
            } catch (_: Exception) {
            }
            throw XrayRuntimeException(
                VpnStatusStore.State.ERROR,
                error.message ?: "TUN fd was not duplicated for libXray",
                error,
            )
        }
    }

    /**
     * Registers [VpnService.protect] for libXray dial/listen sockets.
     *
     * Critical for Android TUN: without protect, outbound dials (and some DNS UDP
     * sockets) are captured by the tunnel and routed through the proxy that cannot
     * come up until the subscription host resolves — classic DNS chicken-and-egg.
     * Complements [VpnTunBootstrap] `addDisallowedApplication` for the VPN process.
     * Hooks are registered once per process — stacking them on reconnect crashes.
     */
    private fun registerProtectControllers() {
        if (boundVpnService == null) {
            throw XrayRuntimeException(
                VpnStatusStore.State.ERROR,
                "VpnService is not bound; cannot protect Xray sockets",
            )
        }
        if (!XrayRuntimeSupport.shouldRegisterControllers(controllersRegistered)) {
            return
        }
        LibXrayFacade.registerProtect { fd ->
            if (!XrayRuntimeSupport.protectAllowed(boundVpnService != null)) {
                return@registerProtect false
            }
            val service = boundVpnService ?: return@registerProtect false
            try {
                service.protect(fd.toInt()).also { protected ->
                    if (!protected) Log.w(TAG, "VpnService.protect failed for fd=$fd")
                }
            } catch (error: Exception) {
                Log.w(TAG, "VpnService.protect threw for fd=$fd", error)
                false
            }
        }
        controllersRegistered = true
    }

    private fun ensureDatDir(context: Context): File {
        val datDir = File(context.filesDir, "xray")
        if (!datDir.exists()) {
            datDir.mkdirs()
        }

        return datDir
    }
}
