package io.fracture.client.vpn.relay

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class RelayStartGateTest {
    @Test
    fun leaseLossDuringXrayStartupAbortsBeforeConnectedAndTearsDown() {
        var leaseHealthy = true
        var closedTun = false
        var tornDown = false

        val (outcome, tun) = RelayStartGate.runStartPipeline(
            needsRelay = true,
            configJson = """{"metrics":{"listen":"127.0.0.1:12434"}}""",
            activeOutbound = "proxy-1",
            leaseValid = { leaseHealthy },
            canPublishConnected = { true },
            establishTun = { "tun-1" },
            closeTun = { closedTun = true },
            startXray = {
                // Simulate coordinator clearing lease while production XrayRuntime.start is running.
                leaseHealthy = false
                true
            },
            tunValid = { true },
            xrayRunning = { true },
            egressVerifier = object : PostEstablishEgressVerifier {
                override fun verify(
                    configJson: String,
                    activeOutbound: String?,
                    tunValid: () -> Boolean,
                    xrayRunning: () -> Boolean,
                    leaseValid: () -> Boolean,
                ): Boolean = true
            },
            onTeardown = { tornDown = true },
        )

        assertEquals(StartGateOutcome.ABORTED_POST_START_LEASE, outcome)
        assertNull(tun)
        assertTrue(closedTun)
        assertTrue(tornDown)
    }

    @Test
    fun failingPostEstablishEgressAbortsBeforeConnectedEvenAfterSocksProbeSucceeded() {
        var closedTun = false
        var tornDown = false

        val (outcome, tun) = RelayStartGate.runStartPipeline(
            needsRelay = true,
            configJson = """{"metrics":{"listen":"127.0.0.1:12434"}}""",
            activeOutbound = "proxy-1",
            leaseValid = { true },
            canPublishConnected = { true },
            establishTun = { "tun-2" },
            closeTun = { closedTun = true },
            startXray = { true },
            tunValid = { true },
            xrayRunning = { true },
            egressVerifier = object : PostEstablishEgressVerifier {
                override fun verify(
                    configJson: String,
                    activeOutbound: String?,
                    tunValid: () -> Boolean,
                    xrayRunning: () -> Boolean,
                    leaseValid: () -> Boolean,
                ): Boolean = false
            },
            onTeardown = { tornDown = true },
        )

        assertEquals(StartGateOutcome.ABORTED_POST_ESTABLISH_EGRESS, outcome)
        assertNull(tun)
        assertTrue(closedTun)
        assertTrue(tornDown)
    }

    @Test
    fun ownershipFenceEnforcesExactIdentityAndAttempt() {
        val current = ActiveSessionOwnership(
            sessionId = "sid-current",
            relayRequired = true,
            relayLease = 15L,
            relayGeneration = 4L,
            relayAttemptId = 9L,
            relayEpoch = 2L,
        )
        assertTrue(RelayStartGate.ownsRelayLoss(current, "sid-current", 15L, 4L, 9L))
        assertFalse(RelayStartGate.ownsRelayLoss(current, "sid-old", 15L, 4L, 9L))
        assertFalse(RelayStartGate.ownsRelayLoss(current, "sid-current", 14L, 4L, 9L))
        assertFalse(RelayStartGate.ownsRelayLoss(current, "sid-current", 15L, 3L, 9L))
        assertFalse(RelayStartGate.ownsRelayLoss(current, "sid-current", 15L, 4L, 8L))
    }

    @Test
    fun relayRebuildBridgeDeliversStickyRestartRequestsWhenListenerAttached() {
        val requests = mutableListOf<Triple<String, Long, String>>()
        RelayRebuildBridge.setListener { sid, seq, reason ->
            requests.add(Triple(sid, seq, reason))
            true
        }
        try {
            assertTrue(RelayRebuildBridge.requestRebuild("sid-relay", 42L, "sticky_restart"))
            assertEquals(listOf(Triple("sid-relay", 42L, "sticky_restart")), requests)
        } finally {
            RelayRebuildBridge.setListener(null)
        }
        assertFalse(RelayRebuildBridge.requestRebuild("sid-relay", 42L, "sticky_restart"))
    }
}
