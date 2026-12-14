package io.fracture.client.vpn

import io.fracture.client.vpn.store.VpnStatusStore
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * Disconnect → reconnect crash contract.
 *
 * Falsifies: user disconnect calls stopSelf(), onDestroy later tears down the
 * second ACTION_START (startGeneration++ / Xray stop / close TUN) and the app
 * aborts a few seconds after the second connect.
 */
class VpnServiceLifecycleTest {
    @Test
    fun startSupersededByNewerOff_doesNotEstablish() {
        // START seq 1, then OFF seq 2 reached the service before the START task ran.
        assertFalse(VpnServiceLifecycle.shouldEstablish(1L, latestStopSeq = 2L, destroyRequested = false))
        // OFF seq 2 then ON seq 3: the newer START establishes.
        assertTrue(VpnServiceLifecycle.shouldEstablish(3L, latestStopSeq = 2L, destroyRequested = false))
        // No OFF seen.
        assertTrue(VpnServiceLifecycle.shouldEstablish(1L, latestStopSeq = 0L, destroyRequested = false))
    }

    @Test
    fun startAfterDestroyRequested_doesNotEstablish() {
        assertFalse(VpnServiceLifecycle.shouldEstablish(5L, latestStopSeq = 0L, destroyRequested = true))
    }

    @Test
    fun giveUpAfterRejectedStart_removesForegroundAndStops() {
        val pending = PendingStartTracker()
        // START 1 becomes the session; START 2 is rejected (session exists); STOP 3 follows.
        pending.onDelivered(1); pending.enqueueStart(1)
        pending.onDelivered(2); pending.enqueueStart(2)
        pending.retireStart(1) // started
        pending.retireStart(2) // rejected: retired on the executor
        pending.onDelivered(3) // user STOP
        assertFalse(pending.hasPendingStarts())
        assertTrue(VpnServiceLifecycle.shouldRemoveForegroundAfterStop(pending.hasPendingStarts()))
        assertEquals(3, VpnServiceLifecycle.stopSelfId(pending.hasPendingStarts(), pending.latestDelivered(), stopStartId = 1))
    }

    @Test
    fun pendingStart_keepsForegroundUntilRetired() {
        val pending = PendingStartTracker()
        pending.onDelivered(1); pending.enqueueStart(1)
        pending.onDelivered(2); pending.enqueueStart(2)
        pending.retireStart(1)
        assertTrue(pending.hasPendingStarts())
        assertFalse(VpnServiceLifecycle.shouldRemoveForegroundAfterStop(pending.hasPendingStarts()))
        assertEquals(1, VpnServiceLifecycle.stopSelfId(true, pending.latestDelivered(), stopStartId = 1))
    }

    @Test
    fun rejectedStartWithNoSessionAndNoPending_finishesStop() {
        assertTrue(VpnServiceLifecycle.shouldFinishAfterRejectedStart(hasPendingStarts = false, hasSession = false))
        assertFalse(VpnServiceLifecycle.shouldFinishAfterRejectedStart(hasPendingStarts = false, hasSession = true))
        assertFalse(VpnServiceLifecycle.shouldFinishAfterRejectedStart(hasPendingStarts = true, hasSession = false))
    }

    @Test
    fun revokeQueuedBeforeDestroy_keepsRevokedAndClearsDesire() {
        assertEquals(
            VpnStatusStore.State.REVOKED,
            VpnServiceLifecycle.destroyStatusAfter(revokePending = true, state = VpnStatusStore.State.CONNECTED),
        )
        assertEquals(
            VpnStatusStore.State.REVOKED,
            VpnServiceLifecycle.destroyStatusAfter(revokePending = true, state = VpnStatusStore.State.REVOKED),
        )
        assertEquals(
            VpnStatusStore.State.DISCONNECTED,
            VpnServiceLifecycle.destroyStatusAfter(revokePending = false, state = VpnStatusStore.State.CONNECTED),
        )
        assertNull(VpnServiceLifecycle.destroyStatusAfter(revokePending = false, state = VpnStatusStore.State.DISCONNECTED))
        assertTrue(VpnServiceLifecycle.shouldClearDesireOnDestroy(revokePending = true))
        assertFalse(VpnServiceLifecycle.shouldClearDesireOnDestroy(revokePending = false))
    }

    @Test
    fun destroyCleanup_ignoresForeignRuntime() {
        // Global xray running (a newer instance) is not an input at all.
        assertFalse(VpnServiceLifecycle.shouldCleanupTunnelOnDestroy(hasTun = false, holdsRuntimeOwner = false))
        assertTrue(VpnServiceLifecycle.shouldCleanupTunnelOnDestroy(hasTun = true, holdsRuntimeOwner = false))
        assertTrue(VpnServiceLifecycle.shouldCleanupTunnelOnDestroy(hasTun = false, holdsRuntimeOwner = true))
    }

    @Test
    fun metricsTick_throwingTickKeepsChainAlive_viaGenerationOnly() {
        // The chain continues while the generation is current, regardless of tick outcome.
        assertTrue(VpnServiceLifecycle.shouldRescheduleMetricsTick(7L, 7L))
        assertFalse(VpnServiceLifecycle.shouldRescheduleMetricsTick(8L, 7L))
    }

    @Test
    fun lifecycleTask_isNoOpAfterDestroyOrShutdown() {
        assertFalse(VpnServiceLifecycle.shouldRunLifecycleTask(executorShutdown = true, destroyed = false))
        assertFalse(VpnServiceLifecycle.shouldRunLifecycleTask(executorShutdown = false, destroyed = true))
        assertTrue(VpnServiceLifecycle.shouldRunLifecycleTask(executorShutdown = false, destroyed = false))
    }

    @Test
    fun duplicateNetworkLossDuringReconnecting_preservesWatchdogInsteadOfInvalidating() {
        val action = VpnServiceLifecycle.networkLossAction(
            hasTun = false,
            state = VpnStatusStore.State.RECONNECTING,
        )

        assertEquals(VpnServiceLifecycle.NetworkLossAction.CANCEL_RETRY_KEEP_WATCHDOG, action)
    }

    @Test
    fun networkLossWhileConnected_triggersTeardownAndReconnect() {
        val action = VpnServiceLifecycle.networkLossAction(
            hasTun = true,
            state = VpnStatusStore.State.CONNECTED,
        )

        assertEquals(VpnServiceLifecycle.NetworkLossAction.TEARDOWN_AND_RECONNECT, action)
    }

    @Test
    fun networkLossWhileDisconnectedWithoutTun_isIgnored() {
        val action = VpnServiceLifecycle.networkLossAction(
            hasTun = false,
            state = VpnStatusStore.State.DISCONNECTED,
        )

        assertEquals(VpnServiceLifecycle.NetworkLossAction.IGNORE, action)
    }

    @Test
    fun scheduledCallbackSlot_rejectsQueuedCallbackAfterCancel() {
        val slot = ScheduledCallbackSlot<Any>()
        val token = Any()
        slot.arm(token)
        val cancelled = slot.cancel()

        val claimed = slot.claim(token)

        assertEquals(token, cancelled)
        assertFalse(claimed)
    }

    @Test
    fun scheduledCallbackSlot_rejectsSupersededCallback() {
        val slot = ScheduledCallbackSlot<Any>()
        val first = Any()
        val second = Any()
        slot.arm(first)
        val replaced = slot.arm(second)

        val firstClaimed = slot.claim(first)

        assertEquals(first, replaced)
        assertFalse(firstClaimed)
    }

    @Test
    fun scheduledCallbackSlot_claimsLatestTokenExactlyOnce() {
        val slot = ScheduledCallbackSlot<Any>()
        val token = Any()
        slot.arm(token)

        val firstClaim = slot.claim(token)
        val secondClaim = slot.claim(token)

        assertTrue(firstClaim)
        assertFalse(secondClaim)
    }

    @Test
    fun reconnectScheduler_ignoresAlreadyQueuedLifecycleCallbackAfterCancel() {
        val posted = ArrayList<Runnable>()
        val lifecycleQueue = ArrayList<() -> Unit>()
        var executed = 0
        val scheduler = ReconnectScheduler(
            postDelayed = { runnable, _ -> posted.add(runnable) },
            removeCallbacks = {},
            dispatchOnLifecycle = { block -> lifecycleQueue.add(block) },
        )

        scheduler.schedule(1_000L) { executed += 1 }
        // Handler fired and queued the lifecycle block before cancel() ran on the lifecycle thread.
        posted[0].run()
        scheduler.cancel()
        lifecycleQueue[0].invoke()
        val armed = scheduler.isArmed()

        assertEquals(0, executed)
        assertFalse(armed)
    }

    @Test
    fun reconnectScheduler_runsOnlyLatestSupersededCallback() {
        val posted = ArrayList<Runnable>()
        val removed = ArrayList<Runnable>()
        val lifecycleQueue = ArrayList<() -> Unit>()
        val fired = ArrayList<String>()
        val scheduler = ReconnectScheduler(
            postDelayed = { runnable, _ -> posted.add(runnable) },
            removeCallbacks = { runnable -> removed.add(runnable) },
            dispatchOnLifecycle = { block -> lifecycleQueue.add(block) },
        )

        scheduler.schedule(1_000L) { fired.add("first") }
        posted[0].run()
        scheduler.schedule(2_000L) { fired.add("second") }
        posted[1].run()
        lifecycleQueue[0].invoke()
        lifecycleQueue[1].invoke()
        val armed = scheduler.isArmed()

        assertEquals(listOf(posted[0]), removed)
        assertEquals(listOf("second"), fired)
        assertFalse(armed)
    }
}
