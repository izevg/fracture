package io.fracture.client.vpn.relay.egress

import io.fracture.client.core.FractureConsts
import io.fracture.client.core.RelayEgressTarget
import io.fracture.client.core.XraySessionSpec
import io.fracture.client.vpn.telemetry.AndroidTunnelPingProbe
import io.fracture.client.vpn.telemetry.TunnelPingEndpoint
import java.io.IOException
import java.net.InetAddress
import java.net.ServerSocket
import java.net.URI
import java.util.concurrent.TimeUnit
import org.json.JSONArray
import org.json.JSONObject

/**
 * Adds loopback-only, fixed-destination forwards to the working Xray instance.
 * Each forward is bound to the selected outbound. No listener can relay a
 * destination supplied by a caller.
 */
internal class RelayEgressPlan private constructor(
    val runtimeSpec: XraySessionSpec,
    private val probes: List<TunnelPingEndpoint>,
) {
    private data class VerifiedProbe(val endpoint: TunnelPingEndpoint, val pingMs: Int)

    @Volatile
    private var lastVerifiedProbe: VerifiedProbe? = null

    val lastVerifiedPingMs: Int?
        get() = lastVerifiedProbe?.pingMs

    fun pingEndpoints(): List<TunnelPingEndpoint> {
        val verified = lastVerifiedProbe?.endpoint ?: return probes
        return listOf(verified) + probes.filter { it != verified }
    }

    fun verify(
        measureProbe: (TunnelPingEndpoint, Long, () -> Boolean) -> Int? = ::measureResponse,
        isCurrent: () -> Boolean,
    ): Boolean {
        val budget = runtimeSpec.relayEgressBudget
        val total = TimeUnit.MILLISECONDS.toNanos(effectiveTotalMs(runtimeSpec))
        val perTarget = budget?.let { TimeUnit.MILLISECONDS.toNanos(it.perTargetMs.toLong()) }
            ?: TimeUnit.SECONDS.toNanos(8)
        val deadline = System.nanoTime() + total
        for (probe in probes) {
            val now = System.nanoTime()
            if (!isCurrent() || deadline - now <= 0) return false
            val measuredRtt = measureProbe(probe, minOf(deadline, now + perTarget), isCurrent)
            if (measuredRtt != null) {
                if (!isCurrent()) return false
                lastVerifiedProbe = VerifiedProbe(probe, measuredRtt)
                return true
            }
        }
        return false
    }

    companion object {
        private fun measureResponse(
            endpoint: TunnelPingEndpoint,
            deadline: Long,
            isCurrent: () -> Boolean,
        ): Int? = try {
            AndroidTunnelPingProbe.measureEndpoint(endpoint, deadline, isCurrent)
        } catch (_: IOException) {
            null
        }

        fun effectiveTotalMs(spec: XraySessionSpec): Long =
            spec.relayEgressBudget?.totalMs?.toLong() ?: TimeUnit.SECONDS.toMillis(24)

        fun prepare(spec: XraySessionSpec): RelayEgressPlan? {
            val tag = spec.activeOutbound?.takeIf { it.isNotBlank() } ?: return null
            val targets = spec.relayEgressTargets
            if (targets.isEmpty() || targets.size > 3) return null

            val reservations = mutableListOf<ServerSocket>()
            return try {
                val address = InetAddress.getByName(FractureConsts.LOOPBACK_HOST)
                val probes = targets.map { entry ->
                    val target = parseTarget(entry) ?: return null
                    val socket = ServerSocket(0, 1, address)
                    reservations.add(socket)
                    val path = target.rawPath.ifEmpty { "/" } + (target.rawQuery?.let { "?$it" } ?: "")
                    TunnelPingEndpoint(target.host, path, socket.localPort, entry.expectedStatus)
                }
                val config = attachProbes(spec.configJson, tag, probes) ?: return null
                val preflight = attachProbes(spec.preflightConfigJson, tag, probes) ?: return null
                RelayEgressPlan(spec.copy(configJson = config, preflightConfigJson = preflight), probes)
            } catch (_: Exception) {
                null
            } finally {
                reservations.forEach { socket -> runCatching { socket.close() } }
            }
        }

        private fun parseTarget(entry: RelayEgressTarget): URI? {
            if (entry.url.length > 512 || (entry.expectedStatus != null && entry.expectedStatus !in 200..599)) {
                return null
            }
            val target = URI(entry.url)
            return target.takeIf {
                it.scheme == "https" &&
                    !it.host.isNullOrEmpty() &&
                    (it.port == -1 || it.port == 443) &&
                    it.rawUserInfo == null &&
                    it.rawFragment == null
            }
        }

        private fun attachProbes(
            config: String,
            activeTag: String,
            probes: List<TunnelPingEndpoint>,
        ): String? {
            val root = JSONObject(config)
            val inbounds = root.getJSONArray("inbounds")
            val outbounds = root.getJSONArray("outbounds")
            val route = root.getJSONObject("routing")
            val rules = route.getJSONArray("rules")
            if ((route.optJSONArray("balancers")?.length() ?: 0) != 0) return null

            val selected = (0 until outbounds.length())
                .map { outbounds.getJSONObject(it) }
                .singleOrNull { it.optString("tag") == activeTag } ?: return null
            val servers = selected.optJSONObject("settings")?.optJSONArray("vnext") ?: return null
            if (selected.optString("protocol") != "vless" || servers.length() != 1 ||
                servers.getJSONObject(0).optString("address") != FractureConsts.LOOPBACK_HOST
            ) return null

            val ordered = JSONArray()
            probes.forEachIndexed { index, probe ->
                val tag = "relay-egress-$index"
                if ((0 until inbounds.length()).any { inbounds.getJSONObject(it).optString("tag") == tag }) {
                    return null
                }
                inbounds.put(
                    JSONObject()
                        .put("listen", FractureConsts.LOOPBACK_HOST)
                        .put("port", probe.port)
                        .put("protocol", "dokodemo-door")
                        .put("tag", tag)
                        .put(
                            "settings",
                            JSONObject().put("address", probe.host).put("port", 443)
                                .put("network", "tcp"),
                        ),
                )
                // These rules precede the user's bypass rules. The probe always
                // goes to the selected outbound, even for an IP-literal URL.
                val rule = JSONObject().put("type", "field")
                    .put("inboundTag", JSONArray().put(tag))
                    .put("outboundTag", activeTag)
                ordered.put(rule)
            }
            for (i in 0 until rules.length()) ordered.put(rules.get(i))
            route.put("rules", ordered)
            return root.toString()
        }
    }
}
