package io.fracture.client.vpn.relay

import io.fracture.client.BuildConfig
import java.net.InetAddress
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class RelayNetworkHooksTest {
    @Test
    fun selectsPhysicalInternetNotVpnAndBumpsEpochOnSwitch() {
        val tracker = UnderlyingNetworkTracker()
        assertEquals(0L, tracker.currentEpoch())
        assertNull(tracker.currentNetworkId())

        // VPN network itself must never be chosen as underlying physical network.
        assertFalse(
            tracker.onNetworkUpdated(
                networkId = 99L,
                hasInternet = true,
                notVpn = false,
                validated = true,
            ),
        )
        assertNull(tracker.currentNetworkId())

        // Unvalidated physical network becomes active with epoch 1.
        assertTrue(
            tracker.onNetworkUpdated(
                networkId = 10L,
                hasInternet = true,
                notVpn = true,
                validated = false,
            ),
        )
        assertEquals(1L, tracker.currentEpoch())
        assertEquals(10L, tracker.currentNetworkId())
        assertTrue(tracker.isEpochCurrent(1L))

        // Validated physical network takes over and bumps epoch to 2.
        assertTrue(
            tracker.onNetworkUpdated(
                networkId = 20L,
                hasInternet = true,
                notVpn = true,
                validated = true,
            ),
        )
        assertEquals(2L, tracker.currentEpoch())
        assertEquals(20L, tracker.currentNetworkId())
        assertFalse(tracker.isEpochCurrent(1L))
        assertTrue(tracker.isEpochCurrent(2L))

        // A validated system default replacement switches cleanly even if prior was validated.
        assertTrue(
            tracker.onNetworkUpdated(
                30L,
                hasInternet = true,
                notVpn = true,
                validated = true,
                isDefaultNetwork = true,
            ),
        )
        assertEquals(3L, tracker.currentEpoch())
        assertEquals(30L, tracker.currentNetworkId())
        assertFalse(tracker.isEpochCurrent(2L))
        assertTrue(tracker.isEpochCurrent(3L))

        // Losing the active network clears it and bumps epoch to 4.
        assertTrue(tracker.onNetworkLost(30L))
        assertEquals(4L, tracker.currentEpoch())
        assertNull(tracker.currentNetworkId())
        assertFalse(tracker.isEpochCurrent(3L))
        assertFalse(tracker.isEpochCurrent(4L))
    }

    @Test
    fun formatsResolvedAddressesAsJsonLiteralArray() {
        val json = RelaySocketProtector.formatResolvedAddressesJson(
            listOf(
                InetAddress.getByName("198.51.100.10"),
                InetAddress.getByName("2001:db8::1"),
            ),
        )
        val parsed = org.json.JSONArray(json)
        assertEquals(2, parsed.length())
        assertEquals("198.51.100.10", parsed.getString(0))
        assertEquals("2001:db8:0:0:0:0:0:1", parsed.getString(1))
    }

    @Test
    fun reportsRelayAdapterAvailabilityPerBuildLane() {
        assertEquals(BuildConfig.FRACTURE_RELAY_COMBINED_LANE, RelayMobileFacade.isAvailable())
        if (!BuildConfig.FRACTURE_RELAY_COMBINED_LANE) {
            var threw = false
            try {
                RelayMobileFacade.prepare(
                    requestJson = "{}",
                    hooks = object : RelayHooksDelegate {
                        override fun protectAndBind(fd: Long, networkEpoch: Long): Boolean = false
                        override fun resolve(host: String, networkEpoch: Long): String = "[]"
                    },
                    onEvent = {},
                )
            } catch (_: IllegalStateException) {
                threw = true
            }
            assertTrue(threw)
        }
    }

    @Test
    fun parsesFrozenRelayPrepareEvents() {
        val ready = RelayPrepareEvent.parse(
            """{"version":1,"lease":7,"generation":2,"network_epoch":3,"kind":"ready","loopback_port":41234,"physical_endpoints":["203.0.113.10:56000"]}""",
        )!!
        assertEquals("ready", ready.kind)
        assertEquals(7L, ready.lease)
        assertEquals(2L, ready.generation)
        assertEquals(3L, ready.networkEpoch)
        assertEquals(41234, ready.loopbackPort)
        assertEquals(listOf("203.0.113.10:56000"), ready.physicalEndpoints)

        val failed = RelayPrepareEvent.parse(
            """{"version":1,"lease":7,"generation":2,"network_epoch":3,"kind":"failed","error_kind":"bootstrap_unavailable","last_phase":"preparing"}""",
        )!!
        assertEquals("failed", failed.kind)
        assertEquals("bootstrap_unavailable", failed.errorKind)
        assertEquals("preparing", failed.lastPhase)

        assertNull(RelayPrepareEvent.parse("not-json"))
        assertNull(RelayPrepareEvent.parse("{}"))
        // Unsupported or missing wire version, generation, and epoch must fail closed.
        assertNull(
            RelayPrepareEvent.parse(
                """{"lease":7,"generation":2,"network_epoch":3,"kind":"ready","loopback_port":41234}""",
            ),
        )
        assertNull(
            RelayPrepareEvent.parse(
                """{"version":2,"lease":7,"generation":2,"network_epoch":3,"kind":"ready","loopback_port":41234}""",
            ),
        )
        assertNull(
            RelayPrepareEvent.parse(
                """{"version":1,"lease":0,"generation":2,"network_epoch":3,"kind":"ready","loopback_port":41234}""",
            ),
        )
    }
    @Test
    fun rejects_frames_with_non_integer_control_coordinates() {
        val exact = mapOf("version" to "1", "lease" to "7", "generation" to "2", "network_epoch" to "3", "loopback_port" to "41234")
        val invalid = mapOf("version" to "1.9", "lease" to "7.5", "generation" to "2.1", "network_epoch" to "3.1", "loopback_port" to "41234.9")

        for ((key, value) in invalid) {
            val attributes = (exact + (key to value)).entries.joinToString(",") { (name, number) -> "\"$name\":$number" }
            val event = RelayPrepareEvent.parse("{$attributes,\"kind\":\"ready\"}")

            assertNull("fractional $key", event)
        }
    }

}
