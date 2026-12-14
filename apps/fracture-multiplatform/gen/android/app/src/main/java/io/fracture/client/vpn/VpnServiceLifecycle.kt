package io.fracture.client.vpn

import io.fracture.client.FractureVpnService
import io.fracture.client.vpn.store.VpnStatusStore
import io.fracture.client.xray.XrayRuntimeSupport

/**
 * VpnService start/stop ownership rules. Extracted so the disconnect→reconnect
 * race can be tested without instantiating [FractureVpnService].
 */
internal object VpnServiceLifecycle {
    /**
     * A START may establish only if no newer OFF (by desire seq) reached the service.
     * Seq 0 = legacy/unknown caller: never superseded.
     */
    fun shouldEstablish(startDesireSeq: Long, latestStopSeq: Long, destroyRequested: Boolean): Boolean {
        if (destroyRequested) return false
        return startDesireSeq == 0L || startDesireSeq > latestStopSeq
    }

    /**
     * Destroy cleanup is decided only from THIS instance's state: an own TUN or a held
     * [XrayRuntimeSupport.OwnerRegistry] token. The process-global xray state belongs to a
     * newer service instance and must never trigger teardown here. Metrics are cleared under
     * the same condition.
     */
    fun shouldCleanupTunnelOnDestroy(hasTun: Boolean, holdsRuntimeOwner: Boolean): Boolean {
        return hasTun || holdsRuntimeOwner
    }

    /**
     * Status the final destroy task writes, or null for no write. A queued system revoke
     * keeps REVOKED; it is never overwritten with DISCONNECTED.
     */
    fun destroyStatusAfter(revokePending: Boolean, state: String): String? {
        if (revokePending) return VpnStatusStore.State.REVOKED
        return if (VpnLifecycleSequencer.canStop(state) || VpnLifecycleSequencer.isTeardownState(state)) {
            VpnStatusStore.State.DISCONNECTED
        } else {
            null
        }
    }

    /** A revoke that reaches destroy first still clears the user's reconnect desire. */
    fun shouldClearDesireOnDestroy(revokePending: Boolean): Boolean = revokePending

    /**
     * `stopForeground` after a stop task is skipped only while a START is still pending
     * (enqueued, not yet retired or started). Rejected STARTs are retired, so they never pin it.
     */
    fun shouldRemoveForegroundAfterStop(hasPendingStarts: Boolean): Boolean = !hasPendingStarts

    /**
     * `stopSelfResult` stops the service only for the newest delivered startId. With no START
     * pending use that id; otherwise the caller's own id (a later START will finish).
     */
    fun stopSelfId(hasPendingStarts: Boolean, latestDeliveredStartId: Int, stopStartId: Int): Int {
        return if (hasPendingStarts) stopStartId else latestDeliveredStartId
    }

    /** A START that did not become a session must finish the stop nobody else will finish. */
    fun shouldFinishAfterRejectedStart(hasPendingStarts: Boolean, hasSession: Boolean): Boolean {
        return !hasPendingStarts && !hasSession
    }

    /** Tasks after executor shutdown / onDestroy unbind are no-ops. */
    fun shouldRunLifecycleTask(executorShutdown: Boolean, destroyed: Boolean): Boolean {
        return !executorShutdown && !destroyed
    }

    /** A sampler tick reschedules only while its captured generation is current. */
    fun shouldRescheduleMetricsTick(currentGeneration: Long, capturedGeneration: Long): Boolean {
        return currentGeneration == capturedGeneration
    }

    enum class NetworkLossAction {
        /** Active TUN or CONNECTED session: tear down, invalidate session, and arm watchdog. */
        TEARDOWN_AND_RECONNECT,
        /** Already RECONNECTING with no TUN: cancel delayed retry without invalidating watchdog. */
        CANCEL_RETRY_KEEP_WATCHDOG,
        /** Idle/stopped/error state with no TUN: ignore callback. */
        IGNORE,
    }

    /**
     * Decides how [FractureVpnService] reacts to a network-loss callback so a duplicate
     * `onLost` during `RECONNECTING` never invalidates the armed reconnect timeout watchdog.
     */
    fun networkLossAction(hasTun: Boolean, state: String): NetworkLossAction {
        if (hasTun || state == VpnStatusStore.State.CONNECTED) {
            return NetworkLossAction.TEARDOWN_AND_RECONNECT
        }
        if (state == VpnStatusStore.State.RECONNECTING) {
            return NetworkLossAction.CANCEL_RETRY_KEEP_WATCHDOG
        }
        return NetworkLossAction.IGNORE
    }
}

/**
 * Tracks START intents enqueued on main and retired on the lifecycle executor, plus the
 * newest startId delivered to `onStartCommand` (any action). Thread-safe, Android-free.
 */
internal class PendingStartTracker {
    private val pending = HashSet<Int>()
    private var latestDelivered = 0

    @Synchronized
    fun onDelivered(startId: Int) {
        if (startId > latestDelivered) latestDelivered = startId
    }

    @Synchronized
    fun enqueueStart(startId: Int) {
        pending.add(startId)
    }

    /** Idempotent: a START is retired when it starts a session or is rejected/skipped. */
    @Synchronized
    fun retireStart(startId: Int) {
        pending.remove(startId)
    }

    @Synchronized
    fun hasPendingStarts(): Boolean = pending.isNotEmpty()

    @Synchronized
    fun latestDelivered(): Int = latestDelivered
}

/**
 * Tracks a single active delayed callback (reconnect retry or watchdog timeout) so an
 * already-queued callback that was cancelled or superseded before running on the
 * lifecycle executor is deterministically ignored.
 */
internal class ScheduledCallbackSlot<T : Any> {
    private var current: T? = null

    fun isArmed(): Boolean = current != null

    fun arm(token: T): T? {
        val previous = current
        current = token
        return previous
    }

    fun cancel(): T? {
        val previous = current
        current = null
        return previous
    }

    fun claim(token: T): Boolean {
        if (current !== token) {
            return false
        }
        current = null
        return true
    }
}

/**
 * Schedules one cancellable delayed callback dispatched onto the lifecycle executor.
 * Shared by both reconnect retry and reconnect timeout watchdog in [FractureVpnService]
 * so the post-cancel / supersession race is owned and verified in one place.
 */
internal class ReconnectScheduler(
    private val postDelayed: (Runnable, Long) -> Unit,
    private val removeCallbacks: (Runnable) -> Unit,
    private val dispatchOnLifecycle: (() -> Unit) -> Unit,
) {
    private val slot = ScheduledCallbackSlot<Runnable>()

    fun isArmed(): Boolean = slot.isArmed()

    fun schedule(delayMs: Long, action: () -> Unit) {
        val runnable = object : Runnable {
            override fun run() {
                dispatchOnLifecycle {
                    if (!slot.claim(this)) {
                        return@dispatchOnLifecycle
                    }
                    action()
                }
            }
        }
        slot.arm(runnable)?.let(removeCallbacks)
        postDelayed(runnable, delayMs)
    }

    fun cancel() {
        slot.cancel()?.let(removeCallbacks)
    }
}
