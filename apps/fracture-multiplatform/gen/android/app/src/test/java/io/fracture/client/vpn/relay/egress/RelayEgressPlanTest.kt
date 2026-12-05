package io.fracture.client.vpn.relay.egress

import io.fracture.client.core.RelayEgressTarget
import io.fracture.client.core.XraySessionSpec
import java.net.InetAddress
import java.net.ServerSocket
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.concurrent.thread
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class RelayEgressPlanTest {
    private fun session(address: String = "127.0.0.1", balancers: String = "[]"): XraySessionSpec {
        val config = """
            {
              "inbounds":[{"tag":"tun-in","protocol":"tun"}],
              "outbounds":[
                {"tag":"proxy-reality-1","protocol":"vless","settings":{"vnext":[{"address":"$address","port":42567}]}},
                {"tag":"direct","protocol":"freedom"}
              ],
              "routing":{"balancers":$balancers,"rules":[
                {"type":"field","inboundTag":["tun-in"],"outboundTag":"proxy-reality-1"}
              ]}
            }
        """.trimIndent()
        val preflight = JSONObject(config).put("inbounds", org.json.JSONArray()).toString()
        return XraySessionSpec(
            configJson = config,
            preflightConfigJson = preflight,
            inboundTag = "tun-in",
            mtu = 9000,
            dnsServers = listOf("1.1.1.1"),
            tunAddressV4 = "10.8.0.2",
            tunAddressV6 = null,
            logLevel = "info",
            sessionId = "test-session",
            activeOutbound = "proxy-reality-1",
            relayEgressTargets = listOf(RelayEgressTarget("https://connectivitycheck.gstatic.com/generate_204", 204)),
        )
    }

    @Test
    fun runtimeProbeRoutesBeforeBypassAndTargetsSelectedRelayInBothConfigurations() {
        val input = session()

        val plan = requireNotNull(RelayEgressPlan.prepare(input))

        for (raw in listOf(plan.runtimeSpec.configJson, plan.runtimeSpec.preflightConfigJson)) {
            val runtime = JSONObject(raw)
            val rule = runtime.getJSONObject("routing").getJSONArray("rules").getJSONObject(0)
            val listener = runtime.getJSONArray("inbounds")
            val inbound = listener.getJSONObject(listener.length() - 1)
            assertFalse(runtime.has("metrics"))
            assertEquals("proxy-reality-1", rule.getString("outboundTag"))
            assertEquals(inbound.getString("tag"), rule.getJSONArray("inboundTag").getString(0))
            assertEquals("127.0.0.1", inbound.getString("listen"))
            assertEquals("dokodemo-door", inbound.getString("protocol"))
            assertEquals(
                "connectivitycheck.gstatic.com",
                inbound.getJSONObject("settings").getString("address"),
            )
        }
        assertEquals(1, JSONObject(input.configJson).getJSONArray("inbounds").length())
    }

    @Test
    fun cannotCheckAnUnpatchedOrBalancedOutbound() {
        val unpatched = session(address = "192.0.2.42")
        val balanced = session(balancers = """[{"tag":"proxy-auto"}]""")

        val directPlan = RelayEgressPlan.prepare(unpatched)
        val balancedPlan = RelayEgressPlan.prepare(balanced)

        assertNull(directPlan)
        assertNull(balancedPlan)
    }

    @Test
    fun pingEndpoints_prefers_the_target_that_verified_egress() {
        val base = session()
        val input = base.copy(
            relayEgressTargets = base.relayEgressTargets + listOf(
                RelayEgressTarget("https://1.1.1.1/cdn-cgi/trace", 200),
                RelayEgressTarget("https://8.8.8.8/", null),
            ),
        )
        val plan = requireNotNull(RelayEgressPlan.prepare(input))
        val attempted = mutableListOf<String>()

        val verified = plan.verify(measureProbe = { endpoint, _, _ ->
            attempted.add(endpoint.host)
            if (endpoint.host == "1.1.1.1") 42 else null
        }) { true }

        assertTrue(verified)
        assertEquals(42, plan.lastVerifiedPingMs)
        assertEquals(listOf("connectivitycheck.gstatic.com", "1.1.1.1"), attempted)
        assertEquals(
            listOf("1.1.1.1", "connectivitycheck.gstatic.com", "8.8.8.8"),
            plan.pingEndpoints().map { it.host },
        )
    }

    @Test
    fun aNonTlsResponseOnTheProbePortDoesNotProveEgress() {
        val plan = requireNotNull(RelayEgressPlan.prepare(session()))
        val runtime = JSONObject(plan.runtimeSpec.configJson)
        val inbounds = runtime.getJSONArray("inbounds")
        val port = inbounds.getJSONObject(inbounds.length() - 1).getInt("port")
        val accepted = AtomicBoolean(false)
        val result = ServerSocket(port, 1, InetAddress.getByName("127.0.0.1")).use { socket ->
            socket.soTimeout = 3000
            val responder = thread {
                socket.accept().use { client ->
                    accepted.set(true)
                    client.getOutputStream().write("HTTP/1.1 204 No Content\r\n\r\n".toByteArray())
                }
            }

            val eligible = plan.verify { true }
            responder.join(3000)

            assertFalse(responder.isAlive)
            eligible
        }

        assertTrue(accepted.get())
        assertFalse(result)
    }
}
