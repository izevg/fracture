package io.fracture.client.vpn.relay

/**
 * Verifies post-establish egress on the running production Xray instance after TUN establish
 * and `XrayRuntime.start`, before `FractureVpnService` can transition to `CONNECTED`.
 */
internal interface PostEstablishEgressVerifier {
    fun verify(
        configJson: String,
        activeOutbound: String?,
        tunValid: () -> Boolean,
        xrayRunning: () -> Boolean,
        leaseValid: () -> Boolean,
    ): Boolean
}

internal enum class StartGateOutcome {
    CONNECTED,
    ABORTED_ESTABLISH,
    ABORTED_POST_ESTABLISH_LEASE,
    ABORTED_XRAY_START_FAILED,
    ABORTED_POST_START_LEASE,
    ABORTED_POST_ESTABLISH_EGRESS,
    ABORTED_PRE_PUBLISH_OWNERSHIP,
}

internal data class ActiveSessionOwnership(
    val sessionId: String,
    val relayRequired: Boolean,
    val relayLease: Long? = null,
    val relayGeneration: Long? = null,
    val relayAttemptId: Long? = null,
    val relayEpoch: Long? = null,
)

/**
 * Pure coordination primitives for post-establish egress verification, strict ownership-fenced
 * `Lost` callbacks, and sticky-restart / reconnect rebuild notification.
 */
internal object RelayStartGate {
    fun ownsRelayLoss(
        current: ActiveSessionOwnership?,
        lostSessionId: String,
        lostLease: Long,
        lostGeneration: Long,
        lostAttemptId: Long,
    ): Boolean {
        val active = current ?: return false
        if (active.sessionId != lostSessionId) return false
        if (active.relayLease != null && active.relayLease != lostLease) return false
        if (active.relayGeneration != null && active.relayGeneration != lostGeneration) return false
        if (active.relayAttemptId != null && active.relayAttemptId != lostAttemptId) return false
        return true
    }

    /**
     * Executes the multi-stage TUN -> Xray -> post-establish egress -> pre-publish ownership
     * startup gate. Any failure or race invalidation stops and tears down without publishing
     * `CONNECTED`.
     */
    fun <T> runStartPipeline(
        needsRelay: Boolean,
        configJson: String,
        activeOutbound: String?,
        leaseValid: () -> Boolean,
        canPublishConnected: () -> Boolean,
        establishTun: () -> T?,
        closeTun: (T) -> Unit,
        startXray: (T) -> Boolean,
        tunValid: (T) -> Boolean,
        xrayRunning: () -> Boolean,
        egressVerifier: PostEstablishEgressVerifier,
        onTeardown: () -> Unit,
    ): Pair<StartGateOutcome, T?> {
        if (!leaseValid()) {
            onTeardown()
            return StartGateOutcome.ABORTED_POST_ESTABLISH_LEASE to null
        }
        val tun = establishTun() ?: return StartGateOutcome.ABORTED_ESTABLISH to null
        if (!leaseValid()) {
            closeTun(tun)
            onTeardown()
            return StartGateOutcome.ABORTED_POST_ESTABLISH_LEASE to null
        }
        if (!startXray(tun)) {
            closeTun(tun)
            onTeardown()
            return StartGateOutcome.ABORTED_XRAY_START_FAILED to null
        }
        if (!leaseValid() || !canPublishConnected()) {
            closeTun(tun)
            onTeardown()
            return StartGateOutcome.ABORTED_POST_START_LEASE to null
        }
        if (needsRelay) {
            val egressOk = egressVerifier.verify(
                configJson = configJson,
                activeOutbound = activeOutbound,
                tunValid = { tunValid(tun) },
                xrayRunning = xrayRunning,
                leaseValid = { leaseValid() && canPublishConnected() },
            )
            if (!egressOk) {
                closeTun(tun)
                onTeardown()
                return StartGateOutcome.ABORTED_POST_ESTABLISH_EGRESS to null
            }
        }
        if (!leaseValid() || !canPublishConnected()) {
            closeTun(tun)
            onTeardown()
            return StartGateOutcome.ABORTED_PRE_PUBLISH_OWNERSHIP to null
        }
        return StartGateOutcome.CONNECTED to tun
    }
}

/**
 * In-process bridge invoked by `FractureVpnService` on sticky restart or reconnect when a
 * persisted session requires a fresh relay lease before Xray can start.
 */
internal object RelayRebuildBridge {
    @Volatile
    private var listener: ((sessionId: String, desireSeq: Long, reason: String) -> Boolean)? = null

    fun setListener(handler: ((sessionId: String, desireSeq: Long, reason: String) -> Boolean)?) {
        listener = handler
    }

    fun requestRebuild(sessionId: String, desireSeq: Long, reason: String): Boolean =
        listener?.invoke(sessionId, desireSeq, reason) == true
}
