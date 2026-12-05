package io.fracture.client.vpn.telemetry

import io.fracture.client.core.XraySessionSpec
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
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

        val patched = AndroidTunnelPingProbe.attachDirectProbes(
            config = baseConfig,
            activeOutbound = "proxy-2",
            endpoints = listOf(TunnelPingEndpoint("connectivitycheck.gstatic.com", "/generate_204", 41234)),
        )
        val root = JSONObject(patched)
        val inbounds = root.getJSONArray("inbounds")
        assertEquals(2, inbounds.length())
        val pingInbound = inbounds.getJSONObject(1)
        assertEquals("fracture-ping-in", pingInbound.getString("tag"))
        assertEquals("dokodemo-door", pingInbound.getString("protocol"))
        assertEquals("127.0.0.1", pingInbound.getString("listen"))
        assertEquals(41234, pingInbound.getInt("port"))
        assertEquals("connectivitycheck.gstatic.com", pingInbound.getJSONObject("settings").getString("address"))

        val rules = root.getJSONObject("routing").getJSONArray("rules")
        assertEquals(2, rules.length())
        val topRule = rules.getJSONObject(0)
        assertEquals(pingInbound.getString("tag"), topRule.getJSONArray("inboundTag").getString(0))
        assertEquals("proxy-2", topRule.getString("outboundTag"))
    }

    @Test
    fun attachDirectProbe_prefers_balancer_over_fallback_outbound() {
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

        val patched = AndroidTunnelPingProbe.attachDirectProbes(
            config = baseConfig,
            activeOutbound = "proxy-1",
            endpoints = listOf(
                TunnelPingEndpoint("connectivitycheck.gstatic.com", "/generate_204", 41235),
                TunnelPingEndpoint("1.1.1.1", "/cdn-cgi/trace", 41236, 200),
            ),
        )
        val topRule = JSONObject(patched).getJSONObject("routing").getJSONArray("rules").getJSONObject(0)
        assertEquals("proxy-auto", topRule.getString("balancerTag"))
        assertFalse(topRule.has("outboundTag"))
        assertEquals(2, topRule.getJSONArray("inboundTag").length())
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

        val probe = requireNotNull(AndroidTunnelPingProbe.prepareDirect(spec))

        assertEquals(listOf("connectivitycheck.gstatic.com", "1.1.1.1", "8.8.8.8"), probe.endpoints.map { it.host })
        assertEquals(listOf("/generate_204", "/cdn-cgi/trace", "/"), probe.endpoints.map { it.path })
        assertEquals(listOf(204, 200, null), probe.endpoints.map { it.expectedStatus })
        assertEquals(3, probe.endpoints.map { it.port }.distinct().size)
        val runtime = requireNotNull(probe.runtimeSpec)
        for (raw in listOf(runtime.configJson, runtime.preflightConfigJson)) {
            val root = JSONObject(raw)
            val inbounds = root.getJSONArray("inbounds")
            val topRule = root.getJSONObject("routing").getJSONArray("rules").getJSONObject(0)
            val routedTags = topRule.getJSONArray("inboundTag")
            assertEquals(3, routedTags.length())
            probe.endpoints.forEachIndexed { index, endpoint ->
                val inbound = inbounds.getJSONObject(inbounds.length() - probe.endpoints.size + index)
                assertEquals(routedTags.getString(index), inbound.getString("tag"))
                assertEquals(endpoint.host, inbound.getJSONObject("settings").getString("address"))
                assertEquals(endpoint.port, inbound.getInt("port"))
                assertTrue(endpoint.port in 1..65535)
            }
        }
    }

    @Test
    fun measureRttMs_returns_null_when_session_cancelled() {
        val probe = AndroidTunnelPingProbe(
            runtimeSpec = null,
            endpoints = listOf(TunnelPingEndpoint("connectivitycheck.gstatic.com", "/generate_204", 12345)),
            probeRunner = { _, _, _ -> 35 },
        )
        assertNull(probe.measureRttMs(1_000) { false })
        assertEquals(35, probe.measureRttMs(1_000) { true })
    }

    @Test
    fun measureRttMs_falls_back_to_the_working_target_then_prefers_it() {
        val gstatic = TunnelPingEndpoint("connectivitycheck.gstatic.com", "/generate_204", 12345)
        val cloudflare = TunnelPingEndpoint("1.1.1.1", "/cdn-cgi/trace", 12346, expectedStatus = 200)
        val googleDns = TunnelPingEndpoint("8.8.8.8", "/", 12347, expectedStatus = null)
        val attempts = mutableListOf<TunnelPingEndpoint>()
        val probe = AndroidTunnelPingProbe(
            runtimeSpec = null,
            endpoints = listOf(gstatic, cloudflare, googleDns),
        ) { endpoint, _, _ ->
            attempts.add(endpoint)
            val response = if (endpoint == cloudflare) "200 OK" else "503 Service Unavailable"
            AndroidTunnelPingProbe.measureHttpRttMs(
                endpoint,
                ByteArrayInputStream("HTTP/1.1 $response\r\n".toByteArray()),
                ByteArrayOutputStream(),
            ) { true }
        }

        assertNotNull(probe.measureRttMs(8_000) { true })
        assertNotNull(probe.measureRttMs(8_000) { true })

        assertEquals(listOf(gstatic, cloudflare, cloudflare), attempts)
    }

    @Test
    fun measureHttpRttMs_sends_get_and_leaves_headers_and_body_unread() {
        val endpoint = TunnelPingEndpoint("1.1.1.1", "/cdn-cgi/trace", 12345, expectedStatus = 200)
        val remainder = "Content-Length: 4\r\n\r\nbody"
        val input = ByteArrayInputStream("HTTP/1.1 200 OK\r\n$remainder".toByteArray())
        val output = ByteArrayOutputStream()

        val rtt = AndroidTunnelPingProbe.measureHttpRttMs(endpoint, input, output) { true }

        assertNotNull(rtt)
        assertEquals(
            "GET /cdn-cgi/trace HTTP/1.1\r\nHost: 1.1.1.1\r\nConnection: close\r\n\r\n",
            output.toString("US-ASCII"),
        )
        assertEquals(remainder.length, input.available())
    }

    @Test
    fun measureHttpRttMs_accepts_200_through_599_when_no_status_is_required() {
        val endpoint = TunnelPingEndpoint("8.8.8.8", "/", 12345, expectedStatus = null)

        val accepted = listOf(199, 200, 404, 500, 599, 600).filter { status ->
            val input = ByteArrayInputStream("HTTP/1.1 $status Test\r\n".toByteArray())
            AndroidTunnelPingProbe.measureHttpRttMs(endpoint, input, ByteArrayOutputStream()) { true } != null
        }

        assertEquals(listOf(200, 404, 500, 599), accepted)
    }
}
