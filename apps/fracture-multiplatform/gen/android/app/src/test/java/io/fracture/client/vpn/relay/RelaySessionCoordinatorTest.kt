package io.fracture.client.vpn.relay

import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicLong
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class RelaySessionCoordinatorTest {
    private fun RelaySessionCoordinator.registerFor(
        sessionId: String,
        generation: Long,
        prepareMs: Long,
        leaseMs: Long,
        callback: (RelayPrepareCompletion) -> Unit,
    ) {
        val now = System.nanoTime() / 1_000_000L
        registerPending(sessionId, generation, now + prepareMs, now + leaseMs, callback)
    }

    private class FakeRelayRuntimeOps : RelayRuntimeOps {
        private val nextLease = AtomicLong(10L)
        val startedRequests = mutableListOf<String>()
        val stoppedLeases = mutableListOf<Long>()
        var lastCallback: ((String) -> Unit)? = null

        override fun isAvailable(): Boolean = true

        override fun prepare(
            requestJson: String,
            hooks: RelayHooksDelegate,
            onEvent: (String) -> Unit,
        ): Long {
            startedRequests.add(requestJson)
            lastCallback = onEvent
            return nextLease.incrementAndGet()
        }

        override fun stop(lease: Long) {
            stoppedLeases.add(lease)
        }
    }

    @Test
    fun prepareResolvesReadyWithLoopbackPortAndInjectsEpoch() {
        val ops = FakeRelayRuntimeOps()
        val coordinator = RelaySessionCoordinator(ops)
        val hooks = RelaySocketProtector()
        hooks.tracker.onNetworkUpdated(100L, hasInternet = true, notVpn = true, validated = true)
        val epoch = hooks.tracker.currentEpoch()

        val executor = Executors.newSingleThreadScheduledExecutor()
        try {
            var outcome: RelayPrepareCompletion? = null
            coordinator.registerFor("sess-1", 1L, 5000L, 60_000L) { outcome = it }
            // Must NOT mark sessionId as relay-required before Ready arrives.
            assertFalse(coordinator.requiresActiveLease("sess-1"))

            coordinator.startPending(
                sessionId = "sess-1",
                generation = 1L,
                requestJson = """{"version":1,"generation":1,"network_epoch":0,"binding_id":"vk-edge","provider":"vk_turn","wire_version":1,"parameters":{},"deadline_ms":5000}""",
                hooks = hooks,
                timeoutExecutor = executor,
                onLateLost = { _, _, _, _ -> },
            )

            val sent = JSONObject(ops.startedRequests.single())
            assertEquals(epoch, sent.getLong("network_epoch"))
            assertFalse(coordinator.requiresActiveLease("sess-1"))

            ops.lastCallback?.invoke(
                """{"version":1,"lease":11,"generation":1,"network_epoch":$epoch,"kind":"ready","loopback_port":43210,"physical_endpoints":["1.2.3.4:443"]}""",
            )
            assertTrue(outcome is RelayPrepareCompletion.Ready)
            val ready = (outcome as RelayPrepareCompletion.Ready).outcome
            assertEquals(11L, ready.lease)
            assertEquals(43210, ready.loopbackPort)
            assertTrue(coordinator.requiresActiveLease("sess-1"))
            assertTrue(coordinator.isActiveForSession("sess-1", hooks))
        } finally {
            executor.shutdownNow()
        }
    }

    @Test
    fun firstPhysicalNetworkDoesNotCancelAnUnboundPrepare() {
        val ops = FakeRelayRuntimeOps()
        val coordinator = RelaySessionCoordinator(ops)
        val hooks = RelaySocketProtector()
        val executor = Executors.newSingleThreadScheduledExecutor()
        try {
            var outcome: RelayPrepareCompletion? = null
            coordinator.registerFor("cold-start", 1L, 5000L, 60_000L) { outcome = it }

            hooks.tracker.onNetworkUpdated(100L, hasInternet = true, notVpn = true, validated = true)
            val firstEpoch = hooks.tracker.currentEpoch()
            coordinator.onNetworkEpochChanged(firstEpoch)
            coordinator.startPending(
                "cold-start",
                1L,
                """{"version":1,"generation":1,"network_epoch":0}""",
                hooks,
                executor,
            ) { _, _, _, _ -> }
            coordinator.onNetworkEpochChanged(firstEpoch - 1)
            ops.lastCallback?.invoke(
                """{"version":1,"lease":11,"generation":1,"network_epoch":$firstEpoch,"kind":"ready","loopback_port":43210}""",
            )

            assertEquals(firstEpoch, JSONObject(ops.startedRequests.single()).getLong("network_epoch"))
            assertTrue(outcome is RelayPrepareCompletion.Ready)
            assertTrue(coordinator.isActiveForSession("cold-start", hooks))
        } finally {
            executor.shutdownNow()
        }
    }

    @Test
    fun failedPrepareNeverTaintsSessionIdForDirectFallback() {
        val ops = FakeRelayRuntimeOps()
        val coordinator = RelaySessionCoordinator(ops)
        val hooks = RelaySocketProtector()
        hooks.tracker.onNetworkUpdated(100L, hasInternet = true, notVpn = true, validated = true)

        val executor = Executors.newSingleThreadScheduledExecutor()
        try {
            var outcome: RelayPrepareCompletion? = null
            coordinator.registerFor("sess-fail", 1L, 5000L, 60_000L) { outcome = it }
            coordinator.startPending(
                sessionId = "sess-fail",
                generation = 1L,
                requestJson = """{"version":1,"generation":1,"network_epoch":0}""",
                hooks = hooks,
                timeoutExecutor = executor,
            ) { _, _, _, _ -> }

            ops.lastCallback?.invoke(
                """{"version":1,"lease":11,"generation":1,"network_epoch":1,"kind":"failed","error_kind":"bootstrap_unavailable"}""",
            )
            assertTrue(outcome is RelayPrepareCompletion.Failed)
            assertFalse(coordinator.requiresActiveLease("sess-fail"))
            assertTrue(ops.stoppedLeases.contains(11L))
        } finally {
            executor.shutdownNow()
        }
    }

    @Test
    fun staleGenerationReadyReleasesLeaseWithoutDisruptingNewSession() {
        val ops = FakeRelayRuntimeOps()
        val coordinator = RelaySessionCoordinator(ops)
        val hooks = RelaySocketProtector()
        hooks.tracker.onNetworkUpdated(100L, hasInternet = true, notVpn = true, validated = true)
        val epoch = hooks.tracker.currentEpoch()

        val executor = Executors.newSingleThreadScheduledExecutor()
        try {
            var firstOutcome: RelayPrepareCompletion? = null
            var secondOutcome: RelayPrepareCompletion? = null

            coordinator.registerFor("sess-1", 1L, 5000L, 60_000L) { firstOutcome = it }
            coordinator.startPending(
                "sess-1",
                1L,
                """{"version":1,"generation":1,"network_epoch":0}""",
                hooks,
                executor,
            ) { _, _, _, _ -> }
            val firstCb = ops.lastCallback

            // Supersede with generation 2 before generation 1 becomes ready.
            coordinator.registerFor("sess-2", 2L, 5000L, 60_000L) { secondOutcome = it }
            coordinator.startPending(
                "sess-2",
                2L,
                """{"version":1,"generation":2,"network_epoch":0}""",
                hooks,
                executor,
            ) { _, _, _, _ -> }

            assertTrue(firstOutcome is RelayPrepareCompletion.Failed)
            assertEquals("canceled", (firstOutcome as RelayPrepareCompletion.Failed).code)

            // Late ready from generation 1 must be stopped immediately and not bind sess-1.
            firstCb?.invoke(
                """{"version":1,"lease":11,"generation":1,"network_epoch":$epoch,"kind":"ready","loopback_port":40001}""",
            )
            assertTrue(ops.stoppedLeases.contains(11L))
            assertEquals(null, secondOutcome)
            assertFalse(coordinator.requiresActiveLease("sess-1"))
            assertFalse(coordinator.isActiveForSession("sess-1", hooks))
        } finally {
            executor.shutdownNow()
        }
    }

    @Test
    fun networkEpochChangeBeforeAndAfterReadyStopsLeaseWithTypedReason() {
        val ops = FakeRelayRuntimeOps()
        val coordinator = RelaySessionCoordinator(ops)
        val hooks = RelaySocketProtector()
        hooks.tracker.onNetworkUpdated(100L, hasInternet = true, notVpn = true, validated = true)
        val initialEpoch = hooks.tracker.currentEpoch()

        val executor = Executors.newSingleThreadScheduledExecutor()
        try {
            var outcome: RelayPrepareCompletion? = null
            coordinator.registerFor("sess-1", 1L, 5000L, 60_000L) { outcome = it }
            coordinator.startPending(
                "sess-1",
                1L,
                """{"version":1,"generation":1,"network_epoch":0}""",
                hooks,
                executor,
            ) { _, _, _, _ -> }

            hooks.tracker.onNetworkLost(100L)
            ops.lastCallback?.invoke(
                """{"version":1,"lease":11,"generation":1,"network_epoch":$initialEpoch,"kind":"ready","loopback_port":43210}""",
            )

            assertTrue(outcome is RelayPrepareCompletion.Failed)
            assertEquals("network_changed", (outcome as RelayPrepareCompletion.Failed).code)
            assertTrue(ops.stoppedLeases.contains(11L))
            assertFalse(coordinator.isActiveForSession("sess-1", hooks))

            // Active lease also stops when epoch changes post-Ready.
            hooks.tracker.onNetworkUpdated(200L, hasInternet = true, notVpn = true, validated = true)
            val epoch2 = hooks.tracker.currentEpoch()
            var lostReason: RelayLossReason? = null
            coordinator.registerFor("sess-2", 2L, 5000L, 60_000L) {}
            coordinator.startPending(
                "sess-2",
                2L,
                """{"version":1,"generation":2,"network_epoch":0}""",
                hooks,
                executor,
            ) { _, _, _, reason -> lostReason = reason }
            ops.lastCallback?.invoke(
                """{"version":1,"lease":12,"generation":2,"network_epoch":$epoch2,"kind":"ready","loopback_port":43211}""",
            )
            assertTrue(coordinator.isActiveForSession("sess-2", hooks))

            hooks.tracker.onNetworkLost(200L)
            coordinator.onNetworkEpochChanged(hooks.tracker.currentEpoch())
            assertEquals(RelayLossReason.NETWORK_CHANGED, lostReason)
            assertTrue(ops.stoppedLeases.contains(12L))
            assertEquals(RelayLossReason.NETWORK_CHANGED, coordinator.getStatusSnapshot(consumeLoss = true).lastLoss?.reason)
            assertEquals(null, coordinator.getStatusSnapshot(consumeLoss = false).lastLoss)
        } finally {
            executor.shutdownNow()
        }
    }

    @Test
    fun singleExpiryWatchdogStopsActiveLeaseAndEmitsLeaseExpired() {
        val ops = FakeRelayRuntimeOps()
        val coordinator = RelaySessionCoordinator(ops)
        val hooks = RelaySocketProtector()
        hooks.tracker.onNetworkUpdated(100L, hasInternet = true, notVpn = true, validated = true)
        val epoch = hooks.tracker.currentEpoch()

        val executor = Executors.newSingleThreadScheduledExecutor()
        try {
            val expiredLatch = CountDownLatch(1)
            var capturedReason: RelayLossReason? = null
            coordinator.registerFor("sess-exp", 5L, 5000L, 40L) {}
            coordinator.startPending(
                "sess-exp",
                5L,
                """{"version":1,"generation":5,"network_epoch":0}""",
                hooks,
                executor,
            ) { _, _, _, reason ->
                capturedReason = reason
                expiredLatch.countDown()
            }

            ops.lastCallback?.invoke(
                """{"version":1,"lease":11,"generation":5,"network_epoch":$epoch,"kind":"ready","loopback_port":43210}""",
            )
            assertTrue(expiredLatch.await(2, TimeUnit.SECONDS))
            assertEquals(RelayLossReason.LEASE_EXPIRED, capturedReason)
            assertTrue(ops.stoppedLeases.contains(11L))
            assertFalse(coordinator.isActiveForSession("sess-exp", hooks))
        assertEquals(
                RelayLossReason.LEASE_EXPIRED,
                coordinator.getStatusSnapshot(consumeLoss = false).lastLoss?.reason,
            )
        } finally {
            executor.shutdownNow()
        }
    }

    @Test
    fun earlySynchronousReadyInsidePrepareStaysActiveAndDoesNotKillOwnLease() {
        class EarlyReadyOps : RelayRuntimeOps {
            private val nextLease = AtomicLong(10L)
            val stoppedLeases = mutableListOf<Long>()
            var epoch = 1L

            override fun isAvailable(): Boolean = true

            override fun prepare(
                requestJson: String,
                hooks: RelayHooksDelegate,
                onEvent: (String) -> Unit,
            ): Long {
                val lease = nextLease.incrementAndGet()
                onEvent(
                    """{"version":1,"lease":$lease,"generation":7,"network_epoch":$epoch,"kind":"ready","loopback_port":12345}""",
                )
                return lease
            }

            override fun stop(lease: Long) {
                stoppedLeases.add(lease)
            }
        }

        val ops = EarlyReadyOps()
        val coordinator = RelaySessionCoordinator(ops)
        val hooks = RelaySocketProtector()
        hooks.tracker.onNetworkUpdated(1L, hasInternet = true, notVpn = true, validated = true)
        ops.epoch = hooks.tracker.currentEpoch()

        val executor = Executors.newSingleThreadScheduledExecutor()
        try {
            var outcome: RelayPrepareCompletion? = null
            coordinator.registerFor("early-ready", 7L, 5000L, 60_000L) { outcome = it }
            coordinator.startPending("early-ready", 7L, "{}", hooks, executor) { _, _, _, _ -> }

            assertTrue(outcome is RelayPrepareCompletion.Ready)
            assertTrue(coordinator.isActiveForSessionAndLease("early-ready", 11L, hooks))
            assertTrue(ops.stoppedLeases.isEmpty())
        } finally {
            executor.shutdownNow()
        }
    }

    @Test
    fun sameGenerationRetryRejectsLateReadyFromPreviousAttempt() {
        val ops = FakeRelayRuntimeOps()
        val coordinator = RelaySessionCoordinator(ops)
        val hooks = RelaySocketProtector()
        hooks.tracker.onNetworkUpdated(1L, hasInternet = true, notVpn = true, validated = true)
        val epoch = hooks.tracker.currentEpoch()

        val executor = Executors.newSingleThreadScheduledExecutor()
        try {
            var outcome: RelayPrepareCompletion? = null
            coordinator.registerFor("same-generation", 7L, 5000L, 60_000L) { outcome = it }
            coordinator.startPending("same-generation", 7L, "{}", hooks, executor) { _, _, _, _ -> }
            val oldCallback = ops.lastCallback!!

            coordinator.failPending("same-generation", 7L, "deadline_exceeded", "fixture")

            coordinator.registerFor("same-generation", 7L, 5000L, 60_000L) { outcome = it }
            coordinator.startPending("same-generation", 7L, "{}", hooks, executor) { _, _, _, _ -> }
            val newCallback = ops.lastCallback!!

            // Stale callback from attempt 1 (same generation=7) must be rejected and lease 11 stopped.
            oldCallback.invoke(
                """{"version":1,"lease":11,"generation":7,"network_epoch":$epoch,"kind":"ready","loopback_port":12345}""",
            )
            assertTrue(ops.stoppedLeases.contains(11L))
            assertFalse(coordinator.isActiveForSessionAndLease("same-generation", 11L, hooks))

            newCallback.invoke(
                """{"version":1,"lease":12,"generation":7,"network_epoch":$epoch,"kind":"ready","loopback_port":12346}""",
            )
            assertTrue(outcome is RelayPrepareCompletion.Ready)
            assertEquals(12L, (outcome as RelayPrepareCompletion.Ready).outcome.lease)
            assertTrue(coordinator.isActiveForSessionAndLease("same-generation", 12L, hooks))
        } finally {
            executor.shutdownNow()
        }
    }

    @Test
    fun unstartedPendingTimesOutEvenIfForegroundStartNeverRuns() {
        val ops = FakeRelayRuntimeOps()
        val coordinator = RelaySessionCoordinator(ops)
        val latch = CountDownLatch(1)
        var outcome: RelayPrepareCompletion? = null
        coordinator.registerFor("fg-dropped", 9L, 60L, 60_000L) {
            outcome = it
            latch.countDown()
        }
        assertTrue(latch.await(2, TimeUnit.SECONDS))
        assertTrue(outcome is RelayPrepareCompletion.Failed)
        assertEquals("deadline_exceeded", (outcome as RelayPrepareCompletion.Failed).code)
    }

    @Test
    fun earlySynchronousWrongLeaseReadyIsRejectedWithoutStoppingNativeLease() {
        class MismatchedEarlyReadyOps : RelayRuntimeOps {
            val stopped = mutableListOf<Long>()
            var epoch = 1L
            var callback: ((String) -> Unit)? = null

            override fun isAvailable(): Boolean = true

            override fun prepare(
                requestJson: String,
                hooks: RelayHooksDelegate,
                onEvent: (String) -> Unit,
            ): Long {
                callback = onEvent
                // Native bug / spoofed callback emits lease=12 while prepare returns lease=11.
                onEvent(
                    """{"version":1,"lease":12,"generation":7,"network_epoch":$epoch,"kind":"ready","loopback_port":12345}""",
                )
                return 11L
            }

            override fun stop(lease: Long) {
                stopped.add(lease)
            }
        }

        val ops = MismatchedEarlyReadyOps()
        val coordinator = RelaySessionCoordinator(ops)
        val hooks = RelaySocketProtector()
        hooks.tracker.onNetworkUpdated(1L, hasInternet = true, notVpn = true, validated = true)
        ops.epoch = hooks.tracker.currentEpoch()

        val executor = Executors.newSingleThreadScheduledExecutor()
        try {
            var outcome: RelayPrepareCompletion? = null
            coordinator.registerFor("early-mismatch", 7L, 5000L, 60_000L) { outcome = it }
            coordinator.startPending("early-mismatch", 7L, "{}", hooks, executor) { _, _, _, _ -> }

            assertFalse(coordinator.isActiveForSessionAndLease("early-mismatch", 12L, hooks))
            assertFalse(coordinator.isActiveForSessionAndLease("early-mismatch", 11L, hooks))
            assertEquals(null, outcome)
            assertEquals(listOf(12L), ops.stopped)
        } finally {
            executor.shutdownNow()
        }
    }

    @Test
    fun duplicateReadyIsIdempotentAndDoesNotKillActiveLease() {
        val ops = FakeRelayRuntimeOps()
        val coordinator = RelaySessionCoordinator(ops)
        val hooks = RelaySocketProtector()
        hooks.tracker.onNetworkUpdated(1L, hasInternet = true, notVpn = true, validated = true)
        val epoch = hooks.tracker.currentEpoch()

        val executor = Executors.newSingleThreadScheduledExecutor()
        try {
            var outcome: RelayPrepareCompletion? = null
            coordinator.registerFor("dup-ready", 7L, 5000L, 60_000L) { outcome = it }
            coordinator.startPending("dup-ready", 7L, "{}", hooks, executor) { _, _, _, _ -> }

            val frame = """{"version":1,"lease":11,"generation":7,"network_epoch":$epoch,"kind":"ready","loopback_port":12345}"""
            ops.lastCallback?.invoke(frame)
            ops.lastCallback?.invoke(frame)

            assertTrue(outcome is RelayPrepareCompletion.Ready)
            assertTrue(coordinator.isActiveForSessionAndLease("dup-ready", 11L, hooks))
            assertTrue(ops.stoppedLeases.isEmpty())
        } finally {
            executor.shutdownNow()
        }
    }

    @Test
    fun expiredPrepareWindowCannotDispatchNativeRelay() {
        val clock = AtomicLong(1_000L)
        val ops = FakeRelayRuntimeOps()
        val coordinator = RelaySessionCoordinator(ops) { clock.get() }
        val hooks = RelaySocketProtector()
        hooks.tracker.onNetworkUpdated(1L, hasInternet = true, notVpn = true, validated = true)
        val executor = Executors.newSingleThreadScheduledExecutor()
        try {
            var outcome: RelayPrepareCompletion? = null
            coordinator.registerPending("delayed-service", 7L, 6_000L, 61_000L) { outcome = it }

            clock.set(6_000L)
            coordinator.startPending("delayed-service", 7L, "{}", hooks, executor) { _, _, _, _ -> }

            assertTrue(ops.startedRequests.isEmpty())
            assertEquals("deadline_exceeded", (outcome as? RelayPrepareCompletion.Failed)?.code)
        } finally {
            executor.shutdownNow()
        }
    }

    @Test
    fun nativeGetsOnlyTheRemainingPrepareTimeAndLateReadyIsRejected() {
        val clock = AtomicLong(1_000L)
        val ops = FakeRelayRuntimeOps()
        val coordinator = RelaySessionCoordinator(ops) { clock.get() }
        val hooks = RelaySocketProtector()
        hooks.tracker.onNetworkUpdated(1L, hasInternet = true, notVpn = true, validated = true)
        val epoch = hooks.tracker.currentEpoch()
        val executor = Executors.newSingleThreadScheduledExecutor()
        try {
            var outcome: RelayPrepareCompletion? = null
            coordinator.registerPending("late-ready", 7L, 6_000L, 61_000L) { outcome = it }

            clock.set(5_500L)
            coordinator.startPending("late-ready", 7L, """{"deadline_ms":5000}""", hooks, executor) { _, _, _, _ -> }
            clock.set(6_000L)
            ops.lastCallback?.invoke(
                """{"version":1,"lease":11,"generation":7,"network_epoch":$epoch,"kind":"ready","loopback_port":43210}""",
            )

            assertEquals(500L, JSONObject(ops.startedRequests.single()).getLong("deadline_ms"))
            assertEquals("deadline_exceeded", (outcome as? RelayPrepareCompletion.Failed)?.code)
            assertFalse(coordinator.isActiveForSession("late-ready", hooks))
            assertEquals(listOf(11L), ops.stoppedLeases)
        } finally {
            executor.shutdownNow()
        }
    }

    @Test
    fun singleImmutableDeadlineRejectsLateReadyAndCapsActiveLifetime() {
        val fakeClock = AtomicLong(1_000L)
        val ops = FakeRelayRuntimeOps()
        val coordinator = RelaySessionCoordinator(ops) { fakeClock.get() }
        val hooks = RelaySocketProtector()
        hooks.tracker.onNetworkUpdated(1L, hasInternet = true, notVpn = true, validated = true)
        val epoch = hooks.tracker.currentEpoch()

        val executor = Executors.newSingleThreadScheduledExecutor()
        try {
            // Case 1: Ready arrives past the registered immutable deadline (500ms TTL, checked at +650ms).
            var expiredOutcome: RelayPrepareCompletion? = null
            coordinator.registerPending("imm-late", 7L, 6_000L, 1_500L) { expiredOutcome = it }
            coordinator.startPending("imm-late", 7L, "{}", hooks, executor) { _, _, _, _ -> }
            fakeClock.set(1_650L)
            ops.lastCallback?.invoke(
                """{"version":1,"lease":11,"generation":7,"network_epoch":$epoch,"kind":"ready","loopback_port":12345}""",
            )
            assertTrue(expiredOutcome is RelayPrepareCompletion.Failed)
            assertFalse(coordinator.isActiveForSession("imm-late", hooks))
            assertTrue(ops.stoppedLeases.contains(11L))

            // Case 2: Slow prepare takes 600ms out of 1000ms TTL -> Ready active only for remaining 400ms.
            fakeClock.set(5_000L)
            var activeOutcome: RelayPrepareCompletion? = null
            coordinator.registerPending("imm-remaining", 8L, 10_000L, 6_000L) { activeOutcome = it }
            coordinator.startPending("imm-remaining", 8L, "{}", hooks, executor) { _, _, _, _ -> }
            fakeClock.set(5_600L)
            ops.lastCallback?.invoke(
                """{"version":1,"lease":12,"generation":8,"network_epoch":$epoch,"kind":"ready","loopback_port":12346}""",
            )
            assertTrue(activeOutcome is RelayPrepareCompletion.Ready)
            assertTrue(coordinator.isActiveForSessionAndLease("imm-remaining", 12L, hooks))
            fakeClock.set(5_999L)
            assertTrue(coordinator.isActiveForSessionAndLease("imm-remaining", 12L, hooks))
            fakeClock.set(6_000L)
            assertFalse(coordinator.isActiveForSessionAndLease("imm-remaining", 12L, hooks))
        } finally {
            executor.shutdownNow()
        }
    }

    @Test
    fun mismatchedLeaseFailedEventLeavesPendingReturnedLeaseIntact() {
        val ops = FakeRelayRuntimeOps()
        val coordinator = RelaySessionCoordinator(ops)
        val hooks = RelaySocketProtector()
        hooks.tracker.onNetworkUpdated(1L, hasInternet = true, notVpn = true, validated = true)
        val epoch = hooks.tracker.currentEpoch()

        val executor = Executors.newSingleThreadScheduledExecutor()
        try {
            var outcome: RelayPrepareCompletion? = null
            coordinator.registerFor("wrong-fail", 7L, 5000L, 60_000L) { outcome = it }
            coordinator.startPending("wrong-fail", 7L, "{}", hooks, executor) { _, _, _, _ -> }

            // Terminal frame for lease=12 must NOT fail pending attempt holding lease=11.
            ops.lastCallback?.invoke(
                """{"version":1,"lease":12,"generation":7,"network_epoch":$epoch,"kind":"failed","error_kind":"transport_lost"}""",
            )
            assertEquals(null, outcome)
            assertEquals(listOf(12L), ops.stoppedLeases)

            // Valid Ready for returned lease=11 still completes normally.
            ops.lastCallback?.invoke(
                """{"version":1,"lease":11,"generation":7,"network_epoch":$epoch,"kind":"ready","loopback_port":12345}""",
            )
            assertTrue(outcome is RelayPrepareCompletion.Ready)
            assertTrue(coordinator.isActiveForSessionAndLease("wrong-fail", 11L, hooks))
        } finally {
            executor.shutdownNow()
        }
    }
    @Test
    fun terminal_frames_from_another_epoch_cannot_clear_pending_or_active_lease() {
        val ops = FakeRelayRuntimeOps()
        val coordinator = RelaySessionCoordinator(ops)
        val hooks = RelaySocketProtector()
        hooks.tracker.onNetworkUpdated(1L, hasInternet = true, notVpn = true, validated = true)
        val epoch = hooks.tracker.currentEpoch()
        val otherEpoch = epoch + 1L
        val executor = Executors.newSingleThreadScheduledExecutor()
        try {
            var outcome: RelayPrepareCompletion? = null
            coordinator.registerFor("stale-epoch", 7L, 5000L, 60_000L) { outcome = it }
            coordinator.startPending("stale-epoch", 7L, "{}", hooks, executor) { _, _, _, _ -> }

            ops.lastCallback?.invoke(
                """{"version":1,"lease":11,"generation":7,"network_epoch":$otherEpoch,"kind":"failed"}""",
            )
            assertEquals(null, outcome)
            ops.lastCallback?.invoke(
                """{"version":1,"lease":11,"generation":7,"network_epoch":$epoch,"kind":"ready","loopback_port":12345}""",
            )
            ops.lastCallback?.invoke(
                """{"version":1,"lease":11,"generation":7,"network_epoch":$otherEpoch,"kind":"lost"}""",
            )

            assertTrue(outcome is RelayPrepareCompletion.Ready)
            assertTrue(coordinator.isActiveForSessionAndLease("stale-epoch", 11L, hooks))
            assertTrue(ops.stoppedLeases.isEmpty())
            ops.lastCallback?.invoke(
                """{"version":1,"lease":11,"generation":7,"network_epoch":$epoch,"kind":"lost"}""",
            )
            assertFalse(coordinator.isActiveForSessionAndLease("stale-epoch", 11L, hooks))
            assertEquals(listOf(11L), ops.stoppedLeases)
        } finally {
            executor.shutdownNow()
        }
    }

}
