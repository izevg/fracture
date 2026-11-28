package io.fracture.client.vpn

import io.fracture.client.vpn.store.VpnStatusStore
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class VpnLifecycleSequencerTest {
    @Test
    fun stopAllowedFromPreparingConnectingConnectedReconnecting() {
        for (
            state in listOf(
                VpnStatusStore.State.PREPARING,
                VpnStatusStore.State.CONNECTING,
                VpnStatusStore.State.CONNECTED,
                VpnStatusStore.State.RECONNECTING,
            )
        ) {
            assertTrue(state, VpnLifecycleSequencer.canStop(state))
            assertEquals(
                state,
                VpnLifecycleSequencer.Action.BEGIN_STOP,
                decide(state, VpnLifecycleSequencer.Event.STOP),
            )
        }
    }

    @Test
    fun stopFromDisconnectingIsIdempotentBeginStop() {
        assertEquals(
            VpnLifecycleSequencer.Action.BEGIN_STOP,
            decide(VpnStatusStore.State.DISCONNECTING, VpnLifecycleSequencer.Event.STOP),
        )
    }

    @Test
    fun stopFromDisconnectedDoesNotChangeStatus() {
        assertFalse(VpnLifecycleSequencer.canStop(VpnStatusStore.State.DISCONNECTED))
        assertEquals(
            VpnLifecycleSequencer.Action.NO_STATUS_CHANGE,
            decide(VpnStatusStore.State.DISCONNECTED, VpnLifecycleSequencer.Event.STOP),
        )
    }

    @Test
    fun prepareGrantedNeverChangesVpnState() {
        for (
            state in listOf(
                VpnStatusStore.State.DISCONNECTED,
                VpnStatusStore.State.PERMISSION_REQUIRED,
                VpnStatusStore.State.CONNECTING,
            )
        ) {
            assertEquals(
                state,
                VpnLifecycleSequencer.Action.NO_STATUS_CHANGE,
                decide(state, VpnLifecycleSequencer.Event.PREPARE_GRANTED),
            )
        }
    }

    @Test
    fun prepareDeniedWritesPermissionDenied() {
        assertEquals(
            VpnLifecycleSequencer.Action.WRITE_PERMISSION_DENIED,
            decide(VpnStatusStore.State.DISCONNECTED, VpnLifecycleSequencer.Event.PREPARE_DENIED),
        )
    }

    @Test
    fun startRejectedOnlyWhenLiveSessionExists() {
        // Changed from the old rule that treated CONNECTING/RECONNECTING as a live session
        // (that rejected normal ON and auto-reconnect).
        assertTrue(VpnLifecycleSequencer.sessionExists(VpnStatusStore.State.CONNECTED))
        assertFalse(VpnLifecycleSequencer.sessionExists(VpnStatusStore.State.CONNECTING))
        assertFalse(VpnLifecycleSequencer.sessionExists(VpnStatusStore.State.RECONNECTING))
        assertEquals(
            VpnLifecycleSequencer.Action.REJECT_START_SESSION_EXISTS,
            decide(VpnStatusStore.State.CONNECTED, VpnLifecycleSequencer.Event.START),
        )
    }

    @Test
    fun startFromDisconnectedAccepted_pluginFlowDoesNotPreWriteConnecting() {
        assertEquals(
            VpnLifecycleSequencer.Action.ACCEPT_START,
            decide(VpnStatusStore.State.DISCONNECTED, VpnLifecycleSequencer.Event.START),
        )
    }

    @Test
    fun startWhileConnectingIsInProgressNotRejected() {
        assertTrue(VpnLifecycleSequencer.startInProgress(VpnStatusStore.State.CONNECTING))
        assertEquals(
            VpnLifecycleSequencer.Action.NO_STATUS_CHANGE,
            decide(VpnStatusStore.State.CONNECTING, VpnLifecycleSequencer.Event.START),
        )
    }

    @Test
    fun reconnectAcceptedFromReconnecting() {
        assertTrue(VpnLifecycleSequencer.reconnectInProgress(VpnStatusStore.State.RECONNECTING))
        assertEquals(
            VpnLifecycleSequencer.Action.ACCEPT_START,
            decide(VpnStatusStore.State.RECONNECTING, VpnLifecycleSequencer.Event.RECONNECT),
        )
        assertEquals(
            VpnLifecycleSequencer.Action.ACCEPT_START,
            decide(VpnStatusStore.State.DISCONNECTED, VpnLifecycleSequencer.Event.RECONNECT),
        )
    }

    @Test
    fun reconnectRejectedWhenLiveSessionExists() {
        assertEquals(
            VpnLifecycleSequencer.Action.REJECT_START_SESSION_EXISTS,
            decide(VpnStatusStore.State.CONNECTED, VpnLifecycleSequencer.Event.RECONNECT),
        )
    }

    @Test
    fun startDuringTeardownRejectedExplicitly() {
        assertEquals(
            VpnLifecycleSequencer.Action.REJECT_START_TEARDOWN,
            decide(VpnStatusStore.State.DISCONNECTING, VpnLifecycleSequencer.Event.START),
        )
        assertEquals(
            VpnLifecycleSequencer.Action.REJECT_START_TEARDOWN,
            VpnLifecycleSequencer.decide(
                state = VpnStatusStore.State.DISCONNECTED,
                event = VpnLifecycleSequencer.Event.START,
                eventSessionId = null,
                currentSessionId = 4L,
                tearingDown = true,
                desiredConnection = false,
            ),
        )
    }

    @Test
    fun staleSessionIdIsIgnoredForNonStopEvents() {
        for (event in VpnLifecycleSequencer.Event.entries) {
            if (event == VpnLifecycleSequencer.Event.STOP) {
                continue
            }
            assertEquals(
                event.name,
                VpnLifecycleSequencer.Action.IGNORE_STALE_SESSION,
                VpnLifecycleSequencer.decide(
                    state = VpnStatusStore.State.CONNECTED,
                    event = event,
                    eventSessionId = 3L,
                    currentSessionId = 7L,
                    tearingDown = false,
                    desiredConnection = true,
                ),
            )
        }
    }

    @Test
    fun userStopIsNeverStale() {
        assertEquals(
            VpnLifecycleSequencer.Action.BEGIN_STOP,
            VpnLifecycleSequencer.decide(
                state = VpnStatusStore.State.CONNECTING,
                event = VpnLifecycleSequencer.Event.STOP,
                eventSessionId = 3L,
                currentSessionId = 7L,
                tearingDown = false,
                desiredConnection = true,
            ),
        )
        assertEquals(
            VpnLifecycleSequencer.Action.BEGIN_STOP,
            VpnLifecycleSequencer.decide(
                state = VpnStatusStore.State.CONNECTED,
                event = VpnLifecycleSequencer.Event.STOP,
                eventSessionId = null,
                currentSessionId = 7L,
                tearingDown = false,
                desiredConnection = true,
            ),
        )
    }

    @Test
    fun matchingSessionIdIsNotIgnored() {
        assertEquals(
            VpnLifecycleSequencer.Action.BEGIN_STOP,
            VpnLifecycleSequencer.decide(
                state = VpnStatusStore.State.CONNECTED,
                event = VpnLifecycleSequencer.Event.STOP,
                eventSessionId = 7L,
                currentSessionId = 7L,
                tearingDown = false,
                desiredConnection = true,
            ),
        )
    }

    @Test
    fun stickyRestartWithoutDesireStopsWithoutForeground() {
        assertEquals(
            VpnLifecycleSequencer.Action.STOP_SELF_WITHOUT_FOREGROUND,
            VpnLifecycleSequencer.decide(
                state = VpnStatusStore.State.DISCONNECTED,
                event = VpnLifecycleSequencer.Event.STICKY_RESTART,
                eventSessionId = null,
                currentSessionId = 0L,
                tearingDown = false,
                desiredConnection = false,
            ),
        )
    }

    @Test
    fun stickyRestartWithDesireAcceptsStart() {
        assertEquals(
            VpnLifecycleSequencer.Action.ACCEPT_START,
            VpnLifecycleSequencer.decide(
                state = VpnStatusStore.State.DISCONNECTED,
                event = VpnLifecycleSequencer.Event.STICKY_RESTART,
                eventSessionId = null,
                currentSessionId = 0L,
                tearingDown = false,
                desiredConnection = true,
            ),
        )
    }

    private fun decide(state: String, event: VpnLifecycleSequencer.Event): VpnLifecycleSequencer.Action {
        return VpnLifecycleSequencer.decide(
            state = state,
            event = event,
            eventSessionId = null,
            currentSessionId = 1L,
            tearingDown = false,
            desiredConnection = false,
        )
    }

    @Test
    fun probeStartAction_tableOverStateBusyProbeActiveAndStopRequested() {
        val states = listOf(
            VpnStatusStore.State.DISCONNECTED,
            VpnStatusStore.State.PREPARING,
            VpnStatusStore.State.CONNECTING,
            VpnStatusStore.State.CONNECTED,
            VpnStatusStore.State.RECONNECTING,
            VpnStatusStore.State.DISCONNECTING,
            VpnStatusStore.State.ERROR,
            VpnStatusStore.State.REVOKED,
        )
        // States in which a session core exists, is on its way, or is being prepared.
        val sessionStates = setOf(
            VpnStatusStore.State.PREPARING,
            VpnStatusStore.State.CONNECTING,
            VpnStatusStore.State.CONNECTED,
            VpnStatusStore.State.RECONNECTING,
            VpnStatusStore.State.DISCONNECTING,
        )
        for (state in states) {
            for (busy in listOf(false, true)) {
                for (probeActive in listOf(false, true)) {
                    for (stopRequested in listOf(false, true)) {
                        val expected = when {
                            busy || state in sessionStates ->
                                VpnLifecycleSequencer.ProbeAction.REJECT_SESSION_ACTIVE
                            stopRequested -> VpnLifecycleSequencer.ProbeAction.REJECT_STOP_REQUESTED
                            probeActive -> VpnLifecycleSequencer.ProbeAction.REJECT_ALREADY_RUNNING
                            else -> VpnLifecycleSequencer.ProbeAction.ACCEPT_PROBE
                        }
                        assertEquals(
                            "state=$state busy=$busy probe=$probeActive stop=$stopRequested",
                            expected,
                            VpnLifecycleSequencer.probeStartAction(state, busy, probeActive, stopRequested),
                        )
                    }
                }
            }
        }
    }
}
