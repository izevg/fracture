package io.fracture.client.vpn.relay

import android.os.SystemClock
import java.util.concurrent.Executors
import java.util.concurrent.ScheduledExecutorService
import java.util.concurrent.ScheduledFuture
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicLong
import org.json.JSONObject

internal interface RelayRuntimeOps {
    fun isAvailable(): Boolean

    fun prepare(
        requestJson: String,
        hooks: RelayHooksDelegate,
        onEvent: (String) -> Unit,
    ): Long

    fun stop(lease: Long)
}

internal object FacadeRelayRuntimeOps : RelayRuntimeOps {
    override fun isAvailable(): Boolean = RelayMobileFacade.isAvailable()

    override fun prepare(
        requestJson: String,
        hooks: RelayHooksDelegate,
        onEvent: (String) -> Unit,
    ): Long = RelayMobileFacade.prepare(requestJson, hooks, onEvent)

    override fun stop(lease: Long) = RelayMobileFacade.stop(lease)
}

internal enum class RelayLossReason(val wireName: String) {
    NETWORK_CHANGED("network_changed"),
    LEASE_EXPIRED("lease_expired"),
    TRANSPORT_LOST("transport_lost"),
    BOOTSTRAP_UNAVAILABLE("bootstrap_unavailable"),
    DNS_FAILED("dns_failed"),
    PEER_INCOMPATIBLE("peer_incompatible"),
    ENDPOINT_BLOCKED("endpoint_blocked"),
    WITHDRAWN("withdrawn"),
    PERMISSION_REVOKED("permission_revoked"),
    DEADLINE_EXCEEDED("deadline_exceeded"),
    CANCELED("canceled"),
    INTERNAL_ERROR("internal_error"),
    ;

    companion object {
        fun fromWireName(raw: String?): RelayLossReason? =
            raw?.trim()?.let { candidate -> entries.firstOrNull { it.wireName == candidate } }

        fun fromGoErrorKind(errorKind: String?): RelayLossReason =
            when (errorKind?.trim()) {
                "bootstrap_unavailable" -> BOOTSTRAP_UNAVAILABLE
                "dns_failed" -> DNS_FAILED
                "peer_incompatible" -> PEER_INCOMPATIBLE
                "endpoint_blocked" -> ENDPOINT_BLOCKED
                "deadline_exceeded" -> DEADLINE_EXCEEDED
                "canceled" -> CANCELED
                "internal_error" -> INTERNAL_ERROR
                else -> TRANSPORT_LOST
            }
    }
}

internal data class RelayLossRecord(
    val sessionId: String,
    val generation: Long,
    val lease: Long,
    val attemptId: Long,
    val reason: RelayLossReason,
)

internal data class RelayStatusSnapshot(
    val active: Boolean,
    val sessionId: String?,
    val lease: Long?,
    val networkEpoch: Long?,
    val lastLoss: RelayLossRecord?,
)

internal data class RelayPrepareOutcome(
    val lease: Long,
    val generation: Long,
    val networkEpoch: Long,
    val loopbackPort: Int,
    val physicalEndpoints: List<String>,
    val attemptId: Long = 0L,
)

internal sealed class RelayPrepareCompletion {
    data class Ready(val outcome: RelayPrepareOutcome) : RelayPrepareCompletion()
    data class Failed(val code: String, val message: String) : RelayPrepareCompletion()
}

/**
 * Coordinates the two-phase `adapters/relay/mobile` lease lifecycle across Tauri plugin commands
 * and [io.fracture.client.FractureVpnService]. Enforces a single immutable `effectiveDeadlineMs`
 * from registration through prepare/ready/active checks, buffers early synchronous events until
 * the native-returned lease is known, treats duplicate Ready frames idempotently, and isolates
 * callbacks strictly by `(attemptId, generation, lease, networkEpoch)`.
 */
internal class RelaySessionCoordinator(
    private val ops: RelayRuntimeOps,
    private val clockMs: () -> Long,
) {
    @JvmOverloads
    constructor(ops: RelayRuntimeOps = FacadeRelayRuntimeOps) : this(
        ops,
        { System.nanoTime() / 1_000_000L },
    )

    companion object {
        val shared = RelaySessionCoordinator(FacadeRelayRuntimeOps, SystemClock::elapsedRealtime)

        private fun nativePrepareRequest(requestJson: String, epoch: Long, remainingMs: Long): String {
            val obj = JSONObject(requestJson)
            obj.put("network_epoch", epoch)
            obj.put("deadline_ms", remainingMs)
            return obj.toString()
        }
    }

    private data class Deadlines(val prepareMs: Long, val leaseMs: Long) {
        val pendingUntilMs: Long get() = minOf(prepareMs, leaseMs)

        fun timeout(): RelayPrepareCompletion.Failed =
            if (leaseMs <= prepareMs) {
                RelayPrepareCompletion.Failed(RelayLossReason.LEASE_EXPIRED.wireName, "Relay binding deadline exceeded")
            } else {
                RelayPrepareCompletion.Failed(RelayLossReason.DEADLINE_EXCEEDED.wireName, "Relay prepare timed out")
            }
    }

    private data class PendingPrepare(
        val attemptId: Long,
        val sessionId: String,
        val generation: Long,
        // Captured when the service dispatches native Prepare, after its initial network election.
        val expectedEpoch: Long?,
        val deadlines: Deadlines,
        val callback: (RelayPrepareCompletion) -> Unit,
        var lease: Long = 0L,
        var timeoutFuture: ScheduledFuture<*>? = null,
        var timeoutExecutor: ScheduledExecutorService? = null,
        var completed: Boolean = false,
        var preparingInNative: Boolean = false,
        var onLateLostAttempt: ((String, Long, Long, Long, RelayLossReason) -> Unit)? = null,
        val earlyEvents: MutableList<RelayPrepareEvent> = mutableListOf(),
    )

    private data class ActiveLease(
        val attemptId: Long,
        val sessionId: String,
        val generation: Long,
        val lease: Long,
        val networkEpoch: Long,
        val loopbackPort: Int,
        val effectiveDeadlineMs: Long,
        var expiryFuture: ScheduledFuture<*>? = null,
        val onLateLostAttempt: (String, Long, Long, Long, RelayLossReason) -> Unit,
    )

    private val lock = Any()
    private val attemptCounter = AtomicLong(0L)
    private val fallbackTimeoutExecutor: ScheduledExecutorService =
        Executors.newSingleThreadScheduledExecutor { runnable ->
            Thread(runnable, "fracture-relay-watchdog").apply { isDaemon = true }
        }
    private var pending: PendingPrepare? = null
    private var active: ActiveLease? = null
    private val readyRelaySessionIds = ArrayDeque<String>()
    private var lastLoss: RelayLossRecord? = null

    fun isRuntimeAvailable(): Boolean = ops.isAvailable()

    /**
     * Registers a pending relay preparation from [io.fracture.client.plugin.AndroidVpnPlugin] and
     * immediately arms its deadline timeout so even a dropped/foreground-rejected start never hangs
     * Rust. Any prior pending or active lease is superseded cleanly outside [lock].
     */
    fun registerPending(
        sessionId: String,
        generation: Long,
        prepareDeadlineMs: Long,
        leaseDeadlineMs: Long,
        callback: (RelayPrepareCompletion) -> Unit,
    ): Boolean {
        val deadlines = Deadlines(prepareDeadlineMs, leaseDeadlineMs)
        val pendingWaitMs = deadlines.pendingUntilMs - clockMs()
        if (pendingWaitMs <= 0L) {
            callback(deadlines.timeout())
            return false
        }
        val attemptId = attemptCounter.incrementAndGet()
        val leasesToStop = mutableListOf<Long>()
        var supersededPending: PendingPrepare? = null

        synchronized(lock) {
            pending?.let { prev ->
                if (!prev.completed) {
                    prev.completed = true
                    prev.timeoutFuture?.cancel(false)
                    if (prev.lease > 0L) leasesToStop.add(prev.lease)
                    prev.earlyEvents.forEach { ev -> if (ev.lease > 0L) leasesToStop.add(ev.lease) }
                    supersededPending = prev
                }
            }
            active?.let { prev ->
                prev.expiryFuture?.cancel(false)
                if (prev.lease > 0L) leasesToStop.add(prev.lease)
                active = null
            }
            lastLoss = null

            val timeout = deadlines.timeout()
            val timeoutFuture = try {
                fallbackTimeoutExecutor.schedule(
                    { failAttempt(attemptId, timeout.code, timeout.message) },
                    (deadlines.pendingUntilMs - clockMs()).coerceAtLeast(0L),
                    TimeUnit.MILLISECONDS,
                )
            } catch (_: Exception) {
                null
            }
            pending = PendingPrepare(
                attemptId = attemptId,
                sessionId = sessionId,
                generation = generation,
                expectedEpoch = null,
                deadlines = deadlines,
                callback = callback,
                timeoutFuture = timeoutFuture,
                timeoutExecutor = fallbackTimeoutExecutor,
            )
        }
        supersededPending?.callback?.invoke(
            RelayPrepareCompletion.Failed("canceled", "Relay prepare superseded"),
        )
        leasesToStop.distinct().forEach { stopLeaseBestEffort(it) }
        return true
    }

    /**
     * Backward-compatible overload retaining the 4-argument `onLateLost` signature while delegating
     * to [startPendingWithAttempt].
     */
    fun startPending(
        sessionId: String,
        generation: Long,
        requestJson: String,
        hooks: RelaySocketProtector,
        timeoutExecutor: ScheduledExecutorService,
        onLateLost: (String, Long, Long, RelayLossReason) -> Unit,
    ) {
        startPendingWithAttempt(
            sessionId = sessionId,
            generation = generation,
            requestJson = requestJson,
            hooks = hooks,
            timeoutExecutor = timeoutExecutor,
        ) { sid, lease, gen, _, reason -> onLateLost(sid, lease, gen, reason) }
    }

    /**
     * Starts `ops.prepare(...)` using an active physical-network [RelaySocketProtector].
     * Buffers synchronous early callbacks until the native return lease is known, then validates
     * buffered and async events strictly against `returnedLease`, `attemptId`, `generation`, and
     * `effectiveDeadlineMs`.
     */
    fun startPendingWithAttempt(
        sessionId: String,
        generation: Long,
        requestJson: String,
        hooks: RelaySocketProtector,
        timeoutExecutor: ScheduledExecutorService,
        onLateLostAttempt: (String, Long, Long, Long, RelayLossReason) -> Unit,
    ) {
        val capturedEpoch = hooks.tracker.currentEpoch()
        val capturedAttemptId: Long
        val deadlines: Deadlines
        synchronized(lock) {
            val current = pending
            if (current == null || current.completed || current.sessionId != sessionId || current.generation != generation) {
                return
            }
            capturedAttemptId = current.attemptId
            deadlines = current.deadlines
            pending = current.copy(
                expectedEpoch = capturedEpoch,
                timeoutExecutor = timeoutExecutor,
                onLateLostAttempt = onLateLostAttempt,
                preparingInNative = true,
            )
        }

        if (!hooks.tracker.isEpochCurrent(capturedEpoch)) {
            failAttempt(
                capturedAttemptId,
                RelayLossReason.NETWORK_CHANGED.wireName,
                "No active physical network for relay preparation",
            )
            return
        }

        val remaining = deadlines.pendingUntilMs - clockMs()
        if (remaining <= 0L) {
            val timeout = deadlines.timeout()
            failAttempt(capturedAttemptId, timeout.code, timeout.message)
            return
        }
        val patchedRequest = try {
            nativePrepareRequest(requestJson, capturedEpoch, remaining)
        } catch (_: Exception) {
            synchronized(lock) {
                pending?.takeIf { it.attemptId == capturedAttemptId }?.preparingInNative = false
            }
            failAttempt(capturedAttemptId, "invalid_request", "Invalid relay request JSON")
            return
        }

        val lease = try {
            ops.prepare(patchedRequest, hooks) { rawEvent ->
                handleRawEvent(rawEvent, capturedAttemptId, hooks)
            }
        } catch (error: Exception) {
            val earlyLeases = mutableListOf<Long>()
            synchronized(lock) {
                pending?.takeIf { it.attemptId == capturedAttemptId }?.let { current ->
                    current.preparingInNative = false
                    current.earlyEvents.forEach { ev -> if (ev.lease > 0L) earlyLeases.add(ev.lease) }
                    current.earlyEvents.clear()
                }
            }
            earlyLeases.distinct().forEach { stopLeaseBestEffort(it) }
            failAttempt(
                capturedAttemptId,
                "relay_prepare_failed",
                error.message ?: "Relay prepare failed",
            )
            return
        }

        if (lease <= 0L) {
            val earlyLeases = mutableListOf<Long>()
            synchronized(lock) {
                pending?.takeIf { it.attemptId == capturedAttemptId }?.let { current ->
                    current.preparingInNative = false
                    current.earlyEvents.forEach { ev -> if (ev.lease > 0L) earlyLeases.add(ev.lease) }
                    current.earlyEvents.clear()
                }
            }
            earlyLeases.distinct().forEach { stopLeaseBestEffort(it) }
            failAttempt(capturedAttemptId, "internal_error", "Relay prepare returned invalid lease")
            return
        }

        val staleLeasesToStop = mutableListOf<Long>()
        val bufferedEvents = mutableListOf<RelayPrepareEvent>()
        synchronized(lock) {
            val current = pending
            if (current == null || current.completed || current.attemptId != capturedAttemptId) {
                staleLeasesToStop.add(lease)
                current?.earlyEvents?.forEach { ev -> if (ev.lease > 0L) staleLeasesToStop.add(ev.lease) }
                current?.earlyEvents?.clear()
            } else {
                current.lease = lease
                current.preparingInNative = false
                bufferedEvents.addAll(current.earlyEvents)
                current.earlyEvents.clear()
            }
        }

        staleLeasesToStop.distinct().forEach { stopLeaseBestEffort(it) }
        bufferedEvents.forEach { ev -> dispatchParsedEvent(ev, capturedAttemptId, hooks) }
    }

    internal fun handleRawEvent(rawJson: String, attemptId: Long, hooks: RelaySocketProtector) {
        val event = RelayPrepareEvent.parse(rawJson) ?: return
        val shouldBuffer = synchronized(lock) {
            val current = pending
            if (current != null && !current.completed && current.attemptId == attemptId && current.preparingInNative) {
                current.earlyEvents.add(event)
                true
            } else {
                false
            }
        }
        if (shouldBuffer) return
        dispatchParsedEvent(event, attemptId, hooks)
    }

    private fun dispatchParsedEvent(
        event: RelayPrepareEvent,
        attemptId: Long,
        hooks: RelaySocketProtector,
    ) {
        when (event.kind) {
            "ready" -> handleReadyEvent(event, attemptId, hooks)
            "failed", "lost", "stopped" -> handleTerminalEvent(event, attemptId)
        }
    }

    private fun handleReadyEvent(
        event: RelayPrepareEvent,
        attemptId: Long,
        hooks: RelaySocketProtector,
    ) {
        val port = event.loopbackPort
        if (port == null || event.lease <= 0L) {
            val canFailPending = synchronized(lock) {
                val current = pending
                current != null && !current.completed && current.attemptId == attemptId &&
                    (current.lease <= 0L || current.lease == event.lease || event.lease <= 0L)
            }
            if (event.lease > 0L) stopLeaseIfUnowned(event.lease)
            if (canFailPending) {
                failAttempt(
                    attemptId,
                    "internal_error",
                    "Relay ready event missing loopback_port",
                )
            }
            return
        }

        var staleLeaseToStop = 0L
        var completion: Pair<(RelayPrepareCompletion) -> Unit, RelayPrepareCompletion>? = null
        synchronized(lock) {
            val live = active
            if (
                live != null &&
                live.attemptId == attemptId &&
                live.generation == event.generation &&
                live.lease == event.lease &&
                live.networkEpoch == event.networkEpoch
            ) {
                // Exact duplicate Ready for the already-active lease is an idempotent no-op.
                return
            }

            val current = pending
            if (
                current == null ||
                current.completed ||
                current.attemptId != attemptId ||
                current.generation != event.generation ||
                current.lease <= 0L ||
                current.lease != event.lease
            ) {
                // Only stop event.lease if it does not belong to current live or legitimately pending owner.
                if (event.lease != live?.lease && event.lease != current?.lease) {
                    staleLeaseToStop = event.lease
                }
            } else if (!hooks.tracker.isEpochCurrent(event.networkEpoch) || event.networkEpoch != current.expectedEpoch) {
                current.completed = true
                current.timeoutFuture?.cancel(false)
                staleLeaseToStop = event.lease
                pending = null
                completion = current.callback to RelayPrepareCompletion.Failed(
                    RelayLossReason.NETWORK_CHANGED.wireName,
                    "Physical network changed during relay preparation",
                )
            } else {
                val now = clockMs()
                val remainingMs = current.deadlines.leaseMs - now
                if (now >= current.deadlines.pendingUntilMs) {
                    current.completed = true
                    current.timeoutFuture?.cancel(false)
                    staleLeaseToStop = event.lease
                    pending = null
                    completion = current.callback to current.deadlines.timeout()
                } else {
                    current.completed = true
                    current.timeoutFuture?.cancel(false)
                    current.lease = event.lease
                    pending = null

                    if (!readyRelaySessionIds.contains(current.sessionId)) {
                        if (readyRelaySessionIds.size >= 16) readyRelaySessionIds.removeFirst()
                        readyRelaySessionIds.addLast(current.sessionId)
                    }

                    val lateLostCb = current.onLateLostAttempt ?: { _, _, _, _, _ -> }
                    val exec = current.timeoutExecutor ?: fallbackTimeoutExecutor
                    val sid = current.sessionId
                    val gen = current.generation
                    val leaseId = event.lease
                    val expiryFuture = try {
                        exec.schedule({ handleLeaseExpired(attemptId, sid, gen, leaseId) }, remainingMs, TimeUnit.MILLISECONDS)
                    } catch (_: Exception) {
                        null
                    }

                    active = ActiveLease(
                        attemptId = attemptId,
                        sessionId = current.sessionId,
                        generation = current.generation,
                        lease = event.lease,
                        networkEpoch = event.networkEpoch,
                        loopbackPort = port,
                        effectiveDeadlineMs = current.deadlines.leaseMs,
                        expiryFuture = expiryFuture,
                        onLateLostAttempt = lateLostCb,
                    )
                    completion = current.callback to RelayPrepareCompletion.Ready(
                        RelayPrepareOutcome(
                            lease = event.lease,
                            generation = event.generation,
                            networkEpoch = event.networkEpoch,
                            loopbackPort = port,
                            physicalEndpoints = event.physicalEndpoints,
                            attemptId = attemptId,
                        ),
                    )
                }
            }
        }

        if (staleLeaseToStop > 0L) {
            stopLeaseBestEffort(staleLeaseToStop)
        }
        completion?.let { (cb, value) -> cb(value) }
    }

    private fun handleLeaseExpired(attemptId: Long, sessionId: String, generation: Long, lease: Long) {
        var expiredCb: ((String, Long, Long, Long, RelayLossReason) -> Unit)? = null
        synchronized(lock) {
            val live = active ?: return
            if (live.attemptId == attemptId && live.sessionId == sessionId && live.generation == generation && live.lease == lease) {
                active = null
                lastLoss = RelayLossRecord(sessionId, generation, lease, attemptId, RelayLossReason.LEASE_EXPIRED)
                expiredCb = live.onLateLostAttempt
            }
        }
        if (expiredCb != null) {
            stopLeaseBestEffort(lease)
            expiredCb?.invoke(sessionId, lease, generation, attemptId, RelayLossReason.LEASE_EXPIRED)
        }
    }

    /**
     * Enforces single-epoch invariant whenever Android updates or loses physical network:
     * any pending or active lease from an older epoch is stopped immediately.
     */
    fun onNetworkEpochChanged(currentEpoch: Long) {
        val leasesToStop = mutableListOf<Long>()
        var pendingFail: Pair<(RelayPrepareCompletion) -> Unit, RelayPrepareCompletion.Failed>? = null
        var lateLostNotify: (() -> Unit)? = null

        synchronized(lock) {
            pending?.let { current ->
                val expectedEpoch = current.expectedEpoch
                if (!current.completed && expectedEpoch != null && expectedEpoch < currentEpoch) {
                    current.completed = true
                    current.timeoutFuture?.cancel(false)
                    if (current.lease > 0L) leasesToStop.add(current.lease)
                    pending = null
                    pendingFail = current.callback to RelayPrepareCompletion.Failed(
                        RelayLossReason.NETWORK_CHANGED.wireName,
                        "Physical network changed",
                    )
                }
            }
            active?.let { live ->
                if (live.networkEpoch < currentEpoch) {
                    live.expiryFuture?.cancel(false)
                    if (live.lease > 0L) leasesToStop.add(live.lease)
                    active = null
                    lastLoss = RelayLossRecord(
                        live.sessionId,
                        live.generation,
                        live.lease,
                        live.attemptId,
                        RelayLossReason.NETWORK_CHANGED,
                    )
                    val sid = live.sessionId
                    val gen = live.generation
                    val l = live.lease
                    val att = live.attemptId
                    val cb = live.onLateLostAttempt
                    lateLostNotify = { cb(sid, l, gen, att, RelayLossReason.NETWORK_CHANGED) }
                }
            }
        }

        leasesToStop.distinct().forEach { stopLeaseBestEffort(it) }
        pendingFail?.let { (cb, err) -> cb(err) }
        lateLostNotify?.invoke()
    }

    private fun handleTerminalEvent(event: RelayPrepareEvent, attemptId: Long) {
        var leaseToStop = 0L
        var pendingFailure: Pair<(RelayPrepareCompletion) -> Unit, RelayPrepareCompletion.Failed>? = null
        var lateLostNotify: (() -> Unit)? = null

        synchronized(lock) {
            val current = pending
            val live = active
            if (
                current != null &&
                !current.completed &&
                current.attemptId == attemptId &&
                current.generation == event.generation &&
                current.expectedEpoch == event.networkEpoch
            ) {
                if (current.lease <= 0L || event.lease == current.lease) {
                    current.completed = true
                    current.timeoutFuture?.cancel(false)
                    leaseToStop = if (event.lease > 0L) event.lease else current.lease
                    pending = null
                    pendingFailure = current.callback to RelayPrepareCompletion.Failed(
                        event.errorKind ?: "relay_prepare_failed",
                        event.lastPhase?.let { "Relay failed during $it" } ?: "Relay failed",
                    )
                } else if (event.lease > 0L && event.lease != live?.lease) {
                    // Mismatched-lease terminal frame (e.g. failed(12) while holding returned lease 11)
                    // stops 12 ONLY and never cancels pending 11 or strips its owner.
                    leaseToStop = event.lease
                }
            } else if (
                live != null &&
                live.attemptId == attemptId &&
                live.generation == event.generation &&
                live.networkEpoch == event.networkEpoch &&
                live.lease == event.lease
            ) {
                live.expiryFuture?.cancel(false)
                leaseToStop = live.lease
                active = null
                val reason = RelayLossReason.fromGoErrorKind(event.errorKind)
                lastLoss = RelayLossRecord(live.sessionId, live.generation, live.lease, live.attemptId, reason)
                val sid = live.sessionId
                val gen = live.generation
                val lease = live.lease
                val att = live.attemptId
                val cb = live.onLateLostAttempt
                lateLostNotify = { cb(sid, lease, gen, att, reason) }
            } else if (event.lease > 0L && event.lease != current?.lease && event.lease != live?.lease) {
                leaseToStop = event.lease
            }
        }

        if (leaseToStop > 0L) {
            stopLeaseBestEffort(leaseToStop)
        }
        pendingFailure?.let { (cb, err) -> cb(err) }
        lateLostNotify?.invoke()
    }

    fun failPending(sessionId: String, generation: Long, code: String, message: String) {
        var leaseToStop = 0L
        var callback: ((RelayPrepareCompletion) -> Unit)? = null
        synchronized(lock) {
            val current = pending
            if (current != null && !current.completed && current.sessionId == sessionId && current.generation == generation) {
                current.completed = true
                current.timeoutFuture?.cancel(false)
                leaseToStop = current.lease
                pending = null
                callback = current.callback
            }
        }
        if (leaseToStop > 0L) {
            stopLeaseBestEffort(leaseToStop)
        }
        callback?.invoke(RelayPrepareCompletion.Failed(code, message))
    }

    private fun failAttempt(attemptId: Long, code: String, message: String) {
        var leaseToStop = 0L
        var callback: ((RelayPrepareCompletion) -> Unit)? = null
        synchronized(lock) {
            val current = pending
            if (current != null && !current.completed && current.attemptId == attemptId) {
                current.completed = true
                current.timeoutFuture?.cancel(false)
                leaseToStop = current.lease
                pending = null
                callback = current.callback
            }
        }
        if (leaseToStop > 0L) {
            stopLeaseBestEffort(leaseToStop)
        }
        callback?.invoke(RelayPrepareCompletion.Failed(code, message))
    }

    fun stopSession(
        sessionId: String? = null,
        explicitLease: Long? = null,
        lossReason: String? = null,
    ) {
        val leasesToStop = mutableListOf<Long>()
        var cancelledCallback: ((RelayPrepareCompletion) -> Unit)? = null
        val mappedReason = RelayLossReason.fromWireName(lossReason)

        synchronized(lock) {
            pending?.let { current ->
                val matches = sessionId == null || current.sessionId == sessionId ||
                    (explicitLease != null && explicitLease > 0L && current.lease == explicitLease)
                if (matches && !current.completed) {
                    current.completed = true
                    current.timeoutFuture?.cancel(false)
                    if (current.lease > 0L) leasesToStop.add(current.lease)
                    cancelledCallback = current.callback
                    pending = null
                }
            }
            active?.let { live ->
                val matches = sessionId == null || live.sessionId == sessionId ||
                    (explicitLease != null && explicitLease > 0L && live.lease == explicitLease)
                if (matches) {
                    live.expiryFuture?.cancel(false)
                    if (live.lease > 0L) leasesToStop.add(live.lease)
                    if (mappedReason != null) {
                        lastLoss = RelayLossRecord(live.sessionId, live.generation, live.lease, live.attemptId, mappedReason)
                    }
                    active = null
                }
            }
            if (
                explicitLease != null &&
                explicitLease > 0L &&
                !leasesToStop.contains(explicitLease) &&
                explicitLease != active?.lease &&
                explicitLease != pending?.lease
            ) {
                leasesToStop.add(explicitLease)
            }
        }

        cancelledCallback?.invoke(RelayPrepareCompletion.Failed("canceled", "Relay stopped"))
        leasesToStop.distinct().forEach { stopLeaseBestEffort(it) }
    }

    fun markRevoked() {
        stopSession(lossReason = RelayLossReason.PERMISSION_REVOKED.wireName)
    }

    fun stopAll() = stopSession(sessionId = null, explicitLease = null, lossReason = null)

    fun getStatusSnapshot(consumeLoss: Boolean): RelayStatusSnapshot = synchronized(lock) {
        val snapshot = RelayStatusSnapshot(
            active = active != null,
            sessionId = active?.sessionId,
            lease = active?.lease,
            networkEpoch = active?.networkEpoch,
            lastLoss = lastLoss,
        )
        if (consumeLoss) {
            lastLoss = null
        }
        snapshot
    }

    fun requiresActiveLease(sessionId: String): Boolean = synchronized(lock) {
        readyRelaySessionIds.contains(sessionId)
    }

    fun isActiveForSession(sessionId: String, hooks: RelaySocketProtector): Boolean = synchronized(lock) {
        val live = active ?: return@synchronized false
        live.sessionId == sessionId &&
            live.lease > 0L &&
            clockMs() < live.effectiveDeadlineMs &&
            hooks.tracker.isEpochCurrent(live.networkEpoch)
    }

    fun isActiveForSessionAndLease(
        sessionId: String,
        expectedLease: Long,
        hooks: RelaySocketProtector,
        expectedGeneration: Long? = null,
        expectedAttemptId: Long? = null,
    ): Boolean = synchronized(lock) {
        val live = active ?: return@synchronized false
        live.sessionId == sessionId &&
            live.lease == expectedLease &&
            live.lease > 0L &&
            (expectedGeneration == null || live.generation == expectedGeneration) &&
            (expectedAttemptId == null || live.attemptId == expectedAttemptId) &&
            clockMs() < live.effectiveDeadlineMs &&
            hooks.tracker.isEpochCurrent(live.networkEpoch)
    }

    fun hasActiveOrPending(): Boolean = synchronized(lock) {
        active != null || (pending != null && pending?.completed == false)
    }

    private fun stopLeaseIfUnowned(lease: Long) {
        val unowned = synchronized(lock) {
            lease != active?.lease && lease != pending?.lease
        }
        if (unowned) {
            stopLeaseBestEffort(lease)
        }
    }

    private fun stopLeaseBestEffort(lease: Long) {
        try {
            ops.stop(lease)
        } catch (_: Exception) {
            // Stop must be idempotent and never abort service teardown.
        }
    }
}
