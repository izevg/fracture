package io.fracture.client.vpn

import io.fracture.client.vpn.VpnLifecycleSequencer.Action as a
import io.fracture.client.vpn.VpnLifecycleSequencer.Event as e
import io.fracture.client.vpn.store.VpnStatusStore
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test

/**
 * Loads the generated `vpn_transitions.json` oracle and asserts
 * [VpnLifecycleSequencer.decide] agrees with every row that maps to a sequencer event.
 * Expectations are derived from the row's `to` value (plus `from` to disambiguate a
 * `null`), never by re-implementing `decide`.
 */
class VpnTransitionParityTest {
    @Test
    fun sequencerMatchesEveryMappedOracleRow() {
        val transitions = loadFixture().getJSONArray("transitions")
        assertEquals(13 * 13, transitions.length())

        var checked = 0
        for (index in 0 until transitions.length()) {
            val row = transitions.getJSONObject(index)
            val from = row.getString("from")
            val oracleEvent = row.getString("event")
            val to = if (row.isNull("to")) null else row.getString("to")
            val mapped = map(from, oracleEvent, to) ?: continue
            val actual = decide(from, mapped.first)
            assertEquals("$from + $oracleEvent → $to", mapped.second, actual)
            checked++
        }
        assertTrue("no oracle rows were mapped", checked > 0)
    }

    @Test
    fun teardownStartIsRejectedNotQueued() {
        assertEquals(
            VpnLifecycleSequencer.Action.REJECT_START_TEARDOWN,
            decide(VpnStatusStore.State.DISCONNECTING, VpnLifecycleSequencer.Event.START),
        )
        val to = loadRows().getValue("disconnecting" to "start_requested")
        assertEquals(null, to)
    }

    /** Returns (sequencer event, expected action) or null when the row is not a sequencer event. */
    private fun map(
        from: String,
        oracleEvent: String,
        to: String?,
    ): Pair<VpnLifecycleSequencer.Event, VpnLifecycleSequencer.Action>? {
        return when (oracleEvent) {
            "start_requested" ->
                e.START to
                    when {
                        to == "connecting" || to == "permission_required" -> a.ACCEPT_START
                        to != null -> {
                            fail("unmapped START target $to from $from")
                            a.ACCEPT_START
                        }
                        from == "connected" -> a.REJECT_START_SESSION_EXISTS
                        from == "connecting" -> a.NO_STATUS_CHANGE
                        from == "disconnecting" -> a.REJECT_START_TEARDOWN
                        else -> {
                            fail("unmapped START rejection from $from")
                            a.NO_STATUS_CHANGE
                        }
                    }
            "network_restored" ->
                if (from == "reconnecting") e.RECONNECT to a.ACCEPT_START else null
            "stop_requested" ->
                e.STOP to (if (to == "disconnecting") a.BEGIN_STOP else a.NO_STATUS_CHANGE)
            "permission_granted" ->
                if (to != null) e.PREPARE_GRANTED to a.NO_STATUS_CHANGE else null
            "permission_denied" ->
                if (to != null) e.PREPARE_DENIED to a.WRITE_PERMISSION_DENIED else null
            else -> null
        }
    }

    private fun loadFixture(): JSONObject {
        val stream =
            requireNotNull(javaClass.classLoader?.getResourceAsStream("vpn_transitions.json")) {
                "vpn_transitions.json missing from test resources"
            }
        return stream.bufferedReader().use { JSONObject(it.readText()) }
    }

    private fun loadRows(): Map<Pair<String, String>, String?> {
        val transitions = loadFixture().getJSONArray("transitions")
        val rows = LinkedHashMap<Pair<String, String>, String?>()
        for (index in 0 until transitions.length()) {
            val row = transitions.getJSONObject(index)
            val to = if (row.isNull("to")) null else row.getString("to")
            rows[row.getString("from") to row.getString("event")] = to
        }
        return rows
    }

    private fun decide(
        state: String,
        event: VpnLifecycleSequencer.Event,
    ): VpnLifecycleSequencer.Action {
        return VpnLifecycleSequencer.decide(
            state = state,
            event = event,
            eventSessionId = null,
            currentSessionId = 1L,
            tearingDown = false,
            desiredConnection = false,
        )
    }
}
