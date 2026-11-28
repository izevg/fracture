package io.fracture.client.vpn.relay.recovery

import io.fracture.client.core.RelayRecoveryGrant
import io.fracture.client.core.RelaySessionIntent
import io.fracture.client.core.integralLong
import io.fracture.client.vpn.relay.RelayPrepareOutcome
import java.io.File
import java.util.concurrent.atomic.AtomicLong
import org.json.JSONObject

internal class RelayRecoveryPlan(
    val sessionId: String,
    val requestJson: String,
    val prepareDeadlineMs: Long,
    val leaseDeadlineMs: Long,
) {
    fun canPrepare(nowMs: Long): Boolean = nowMs < prepareDeadlineMs

    fun accepts(ready: RelayPrepareOutcome, generation: Long, nowMs: Long): Boolean =
        ready.generation == generation && ready.lease > 0 &&
            ready.networkEpoch >= 0 && ready.attemptId > 0 &&
            ready.loopbackPort in 1..65_535 && nowMs < leaseDeadlineMs

    fun specFile(dataDir: File): File = File(File(dataDir, "session"), "$sessionId.json")

    fun discardStagedFiles(dataDir: File) {
        val file = specFile(dataDir)
        RelaySessionIntent.invalidateForSpec(file.path)
        runCatching { file.delete() }
    }

    companion object {
        private val sessionIdShape = Regex("[A-Za-z0-9-]{1,64}")

        fun parse(raw: String?): RelayRecoveryPlan? {
            if (raw == null) return null
            return try {
                val obj = JSONObject(raw)
                val sessionId = (obj.opt("sessionId") as? String)?.takeIf(sessionIdShape::matches)
                    ?: return null
                val request = (obj.opt("requestJson") as? String)?.takeIf { it.isNotBlank() }
                    ?: return null
                val prepare = obj.integralLong("prepareDeadlineMs") ?: return null
                val lease = obj.integralLong("leaseDeadlineMs") ?: return null
                if (prepare <= 0L || lease < prepare) return null
                RelayRecoveryPlan(sessionId, request, prepare, lease)
            } catch (_: Exception) {
                null
            }
        }
    }
}

/** Service lifecycle owns the current attempt; zero marks a retired/expired worker. */
internal class RelayRecoveryAttempt(
    val oldSpecPath: String,
    val oldSessionId: String,
    val desireSeq: Long,
    val startId: Int,
    val grant: RelayRecoveryGrant,
) {
    val grantJson: String = grant.toJson().toString()
    private val deadline = AtomicLong(Long.MAX_VALUE)
    var plan: RelayRecoveryPlan? = null
    var ready: RelayPrepareOutcome? = null
    var published: Boolean = false

    fun arm(untilMs: Long): Boolean {
        while (true) {
            val previous = deadline.get()
            if (previous == 0L) return false
            if (deadline.compareAndSet(previous, untilMs)) return true
        }
    }

    fun isLive(nowMs: Long): Boolean = nowMs < deadline.get()

    fun expire(expectedDeadlineMs: Long): Boolean = deadline.compareAndSet(expectedDeadlineMs, 0L)

    fun close() {
        deadline.set(0L)
    }
}
