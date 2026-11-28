package io.fracture.client.vpn.relay.recovery

import io.fracture.client.core.RelayRecoveryGrant
import io.fracture.client.vpn.relay.RelayPrepareOutcome
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class RelayRecoveryAttemptTest {
    @Test
    fun nativePlanRejectsUnsafeSessionIdsAndInexactOrInvertedDeadlines() {
        val invalid = listOf(
            planJson().put("sessionId", "../old"),
            planJson().put("sessionId", "."),
            planJson().put("requestJson", JSONObject()),
            planJson().put("prepareDeadlineMs", "500"),
            planJson().put("leaseDeadlineMs", 499),
        )

        val parsed = invalid.map { RelayRecoveryPlan.parse(it.toString()) }

        parsed.forEach { assertNull(it) }
    }

    @Test
    fun readyOutcomeRequiresTheExactGenerationAndAnUnexpiredLiveLease() {
        val plan = requireNotNull(RelayRecoveryPlan.parse(planJson().toString()))
        val ready = RelayPrepareOutcome(2, 7, 3, 10801, emptyList(), 1)

        val accepted = plan.accepts(ready, 7, 600)
        val stale = plan.accepts(ready, 8, 600)
        val expired = plan.accepts(ready, 7, 900)
        val badPort = plan.accepts(ready.copy(loopbackPort = 0), 7, 600)
        val emptyAttempt = plan.accepts(ready.copy(attemptId = 0), 7, 600)

        assertEquals("recovered-1", plan.sessionId)
        assertTrue(plan.canPrepare(499))
        assertFalse(plan.canPrepare(500))
        assertTrue(accepted)
        assertFalse(stale)
        assertFalse(expired)
        assertFalse(badPort)
        assertFalse(emptyAttempt)
    }

    @Test
    fun oldWatchdogCannotCancelTheNewPhaseAndRetiredAttemptCannotBeRearmed() {
        val grant = RelayRecoveryGrant(
            "a".repeat(64), "b".repeat(64), "c".repeat(64), "d".repeat(64),
            "binding", "e".repeat(64), Long.MAX_VALUE,
        )
        val attempt = RelayRecoveryAttempt("/data/session/previous.json", "previous", 7, 4, grant)
        check(attempt.arm(500))

        val extended = attempt.arm(900)
        val staleTimer = attempt.expire(500)
        val live = attempt.isLive(600)
        val currentTimer = attempt.expire(900)
        val restartedAfterExpiry = attempt.arm(1000)

        assertTrue(extended)
        assertFalse(staleTimer)
        assertTrue(live)
        assertTrue(currentTimer)
        assertFalse(restartedAfterExpiry)
        assertFalse(attempt.isLive(900))
    }

    private fun planJson() = JSONObject()
        .put("sessionId", "recovered-1")
        .put("requestJson", "{}")
        .put("prepareDeadlineMs", 500)
        .put("leaseDeadlineMs", 900)
}
