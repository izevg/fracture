package io.fracture.client.vpn

import io.fracture.client.FractureVpnService
import io.fracture.client.vpn.store.VpnStatusStore

/**
 * Pure VPN lifecycle decisions for (state, event, sessionId).
 * [FractureVpnService] executes; this type does not touch Android APIs.
 *
 * START distinguishes a live established TUN ([sessionExists] = CONNECTED)
 * from a start already in progress (CONNECTING → [Action.NO_STATUS_CHANGE]).
 * Reconnect is a first-class [Event.RECONNECT] accepted from RECONNECTING.
 * Teardown is synchronous on the serial lifecycle executor, so a START that observes
 * teardown is rejected explicitly ([Action.REJECT_START_TEARDOWN]); the service retires it.
 * User STOP is never filtered by session id.
 */
internal object VpnLifecycleSequencer {
    enum class Event {
        START,
        RECONNECT,
        STOP,
        PREPARE_GRANTED,
        PREPARE_DENIED,
        STICKY_RESTART,
    }

    enum class Action {
        ACCEPT_START,
        REJECT_START_SESSION_EXISTS,
        REJECT_START_TEARDOWN,
        BEGIN_STOP,
        IGNORE_STALE_SESSION,
        NO_STATUS_CHANGE,
        WRITE_PERMISSION_DENIED,
        STOP_SELF_WITHOUT_FOREGROUND,
    }

    enum class ProbeAction {
        ACCEPT_PROBE,
        REJECT_SESSION_ACTIVE,
        REJECT_STOP_REQUESTED,
        REJECT_ALREADY_RUNNING,
    }

    /**
     * The probe core is a second libXray core and libXray is a process singleton, so it may
     * only run while no session core exists or is on its way (CONNECTING, CONNECTED,
     * RECONNECTING, DISCONNECTING) or is being prepared (PREPARING: the session START that
     * follows would meet a live probe core) and no other probe core runs. [runtimeSessionBusy] is the
     * runtime's own view (session core or TUN fd still held) and wins over a stale store state.
     * [stopRequested] = a stop was requested after this start was enqueued on the probe
     * executor (Disconnect overtook it): the start must not bring a core up.
     * The opposite direction needs no decision: a session START stops a leftover probe core
     * in the runtime's fd barrier ([io.fracture.client.xray.XrayRuntimeSupport.mustStopBeforeStart]).
     */
    fun probeStartAction(
        state: String,
        runtimeSessionBusy: Boolean,
        probeActive: Boolean,
        stopRequested: Boolean = false,
    ): ProbeAction {
        return when {
            runtimeSessionBusy ||
                sessionExists(state) ||
                startInProgress(state) ||
                reconnectInProgress(state) ||
                state == VpnStatusStore.State.PREPARING ||
                isTeardownState(state) -> ProbeAction.REJECT_SESSION_ACTIVE
            stopRequested -> ProbeAction.REJECT_STOP_REQUESTED
            probeActive -> ProbeAction.REJECT_ALREADY_RUNNING
            else -> ProbeAction.ACCEPT_PROBE
        }
    }

    /** Live established session — TUN is up. CONNECTING/RECONNECTING are not live. */
    fun sessionExists(state: String): Boolean {
        return state == VpnStatusStore.State.CONNECTED
    }

    fun startInProgress(state: String): Boolean {
        return state == VpnStatusStore.State.CONNECTING
    }

    fun reconnectInProgress(state: String): Boolean {
        return state == VpnStatusStore.State.RECONNECTING
    }

    fun canStop(state: String): Boolean {
        return state == VpnStatusStore.State.PREPARING ||
            state == VpnStatusStore.State.CONNECTING ||
            state == VpnStatusStore.State.CONNECTED ||
            state == VpnStatusStore.State.RECONNECTING
    }

    fun isTeardownState(state: String): Boolean {
        return state == VpnStatusStore.State.DISCONNECTING
    }

    fun decide(
        state: String,
        event: Event,
        eventSessionId: Long?,
        currentSessionId: Long,
        tearingDown: Boolean,
        desiredConnection: Boolean,
    ): Action {
        if (
            event != Event.STOP &&
            eventSessionId != null &&
            eventSessionId != currentSessionId
        ) {
            return Action.IGNORE_STALE_SESSION
        }

        return when (event) {
            Event.START -> when {
                sessionExists(state) -> Action.REJECT_START_SESSION_EXISTS
                startInProgress(state) -> Action.NO_STATUS_CHANGE
                tearingDown || isTeardownState(state) -> Action.REJECT_START_TEARDOWN
                else -> Action.ACCEPT_START
            }
            Event.RECONNECT -> when {
                sessionExists(state) -> Action.REJECT_START_SESSION_EXISTS
                tearingDown || isTeardownState(state) -> Action.REJECT_START_TEARDOWN
                else -> Action.ACCEPT_START
            }
            Event.STOP -> if (canStop(state) || isTeardownState(state)) {
                Action.BEGIN_STOP
            } else {
                Action.NO_STATUS_CHANGE
            }
            Event.PREPARE_GRANTED -> Action.NO_STATUS_CHANGE
            Event.PREPARE_DENIED -> Action.WRITE_PERMISSION_DENIED
            Event.STICKY_RESTART -> if (!desiredConnection) {
                Action.STOP_SELF_WITHOUT_FOREGROUND
            } else {
                Action.ACCEPT_START
            }
        }
    }
}
