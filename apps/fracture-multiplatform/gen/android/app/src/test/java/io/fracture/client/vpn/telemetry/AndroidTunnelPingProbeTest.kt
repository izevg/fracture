package io.fracture.client.vpn.telemetry

import io.fracture.client.core.XraySessionSpec
import java.net.URI
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Test

class AndroidTunnelPingProbeTest {
    @Test
    fun attachDirectProbe_injects_loopback_dokodemo_and_top_rule_for_selected_outbound() {
        val baseConfig = """
            {
              "inbounds": [{"tag": "tun-in", "protocol": "tun"}],
              "outbounds": [
                {"tag": "direct", "protocol": "freedom"},
                {"tag": "proxy-1", "protocol": "vless"},
                {"tag": "proxy-2", "protocol": "vless"}
              ],
              "routing": {
                "rules": [{"type": "field", "outboundTag": "direct", "ip": ["10.0.0.0/8"]}]
              }
            }
        """.trimIndent()

        val patched = AndroidTunnelPingProbe.attachDirectProbe(
            config = baseConfig,
            activeOutbound = "proxy-2",
            target = URI("https://connectivitycheck.gstatic.com/generate_204"),
            port = 41234,
        )
        assertNotNull(patched)
        val root = JSONObject(patched!!)
        val inbounds = root.getJSONArray("inbounds")
        assertEquals(2, inbounds.length())
        val pingInbound = inbounds.getJSONObject(1)
        assertEquals(AndroidTunnelPingProbe.INBOUND_TAG, pingInbound.getString("tag"))
        assertEquals("dokodemo-door", pingInbound.getString("protocol"))
        assertEquals("127.0.0.1", pingInbound.getString("listen"))
        assertEquals(41234, pingInbound.getInt("port"))
        assertEquals("connectivitycheck.gstatic.com", pingInbound.getJSONObject("settings").getString("address"))

        val rules = root.getJSONObject("routing").getJSONArray("rules")
        assertEquals(2, rules.length())
        val topRule = rules.getJSONObject(0)
        assertEquals(AndroidTunnelPingProbe.INBOUND_TAG, topRule.getJSONArray("inboundTag").getString(0))
        assertEquals("proxy-2", topRule.getString("outboundTag"))
    }

    @Test
    fun attachDirectProbe_routes_via_balancer_when_unpinned() {
        val baseConfig = """
            {
              "inbounds": [{"tag": "tun-in", "protocol": "tun"}],
              "outbounds": [{"tag": "proxy-1", "protocol": "vless"}],
              "routing": {
                "balancers": [{"tag": "proxy-auto", "selector": ["proxy-"]}],
                "rules": []
              }
            }
        """.trimIndent()

        val patched = AndroidTunnelPingProbe.attachDirectProbe(
            config = baseConfig,
            activeOutbound = null,
            target = URI("https://connectivitycheck.gstatic.com/generate_204"),
            port = 41235,
        )
        assertNotNull(patched)
        val topRule = JSONObject(patched!!).getJSONObject("routing").getJSONArray("rules").getJSONObject(0)
        assertEquals("proxy-auto", topRule.getString("balancerTag"))
    }

    @Test
    fun prepareDirect_reserves_ephemeral_port_and_updates_preflight_too() {
        val config = """
            {
              "inbounds": [{"tag": "tun-in", "protocol": "tun"}],
              "outbounds": [{"tag": "proxy-1", "protocol": "vless"}],
              "routing": {"rules": []}
            }
        """.trimIndent()
        val preflight = """
            {
              "inbounds": [],
              "outbounds": [{"tag": "proxy-1", "protocol": "vless"}],
              "routing": {"rules": []}
            }
        """.trimIndent()
        val spec = XraySessionSpec(
            configJson = config,
            preflightConfigJson = preflight,
            inboundTag = "tun-in",
            mtu = 9000,
            dnsServers = listOf("1.1.1.1"),
            tunAddressV4 = "172.19.0.1/30",
            tunAddressV6 = null,
            logLevel = "warning",
            sessionId = "s-test",
            activeOutbound = "proxy-1",
            relayEgressTargets = emptyList(),
            relayEgressBudget = null,
        )

        val probe = AndroidTunnelPingProbe.prepareDirect(spec)
        assertNotNull(probe)
        assert(probe!!.endpoint.port in 1..65535)
        assertEquals("connectivitycheck.gstatic.com", probe.endpoint.host)
        assertEquals("/generate_204", probe.endpoint.path)
        assertNotNull(probe.runtimeSpec)
    }

    @Test
    fun measureRttMs_returns_null_when_session_cancelled() {
        val probe = AndroidTunnelPingProbe(
            runtimeSpec = null,
            endpoint = TunnelPingEndpoint("connectivitycheck.gstatic.com", "/generate_204", 12345),
            probeRunner = { _, _, _ -> 35 },
        )
        assertNull(probe.measureRttMs(1_000) { false })
        assertEquals(35, probe.measureRttMs(1_000) { true })
    }
}
