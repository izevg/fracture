package io.fracture.client.vpn.relay.egress

import io.fracture.client.core.FractureConsts
import io.fracture.client.core.RelayEgressTarget
import io.fracture.client.core.XraySessionSpec
import io.fracture.client.vpn.telemetry.TunnelPingEndpoint
import java.io.IOException
import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.ServerSocket
import java.net.Socket
import java.net.URI
import java.util.concurrent.TimeUnit
import javax.net.ssl.SSLSocket
import javax.net.ssl.SSLSocketFactory
import org.json.JSONArray
import org.json.JSONObject

/**
 * Adds loopback-only, fixed-destination forwards to the working Xray instance.
 * Each forward is bound to the selected outbound. No listener can relay a
 * destination supplied by a caller.
 */
internal class RelayEgressPlan private constructor(
    val runtimeSpec: XraySessionSpec,
    private val probes: List<Probe>,
) {
    @Volatile
    var lastVerifiedPingMs: Int? = null
        private set

    fun primaryPingEndpoint(): TunnelPingEndpoint? {
        val chosen = probes.firstOrNull { it.target.host.contains("gstatic") }
            ?: probes.firstOrNull()
            ?: return null
        val path = chosen.target.rawPath.ifEmpty { "/" } +
            (chosen.target.rawQuery?.let { "?$it" } ?: "")
        return TunnelPingEndpoint(
            host = chosen.target.host,
            path = path,
            port = chosen.port,
            expectedStatus = chosen.expectedStatus,
        )
    }

    fun verify(isCurrent: () -> Boolean): Boolean {
        val budget = runtimeSpec.relayEgressBudget
        val total = TimeUnit.MILLISECONDS.toNanos(effectiveTotalMs(runtimeSpec))
        val perTarget = budget?.let { TimeUnit.MILLISECONDS.toNanos(it.perTargetMs.toLong()) }
            ?: TimeUnit.SECONDS.toNanos(8)
        val deadline = System.nanoTime() + total
        for (probe in probes) {
            if (!isCurrent() || remainingMillis(deadline) == 0) return false
            val probeDeadline = minOf(deadline, System.nanoTime() + perTarget)
            val measuredRtt = probe.measureResponse(probeDeadline)
            if (measuredRtt != null) {
                lastVerifiedPingMs = measuredRtt
                return isCurrent()
            }
        }
        return false
    }

    private data class Probe(val target: URI, val expectedStatus: Int?, val port: Int) {
        fun measureResponse(deadline: Long): Int? {
            return try {
                Socket().use { raw ->
                    raw.connect(
                        InetSocketAddress(FractureConsts.LOOPBACK_HOST, port),
                        remainingMillis(deadline).takeIf { it > 0 } ?: return null,
                    )
                    val factory = SSLSocketFactory.getDefault() as SSLSocketFactory
                    val secure = factory.createSocket(raw, target.host, 443, true) as SSLSocket
                    secure.use { tls ->
                        tls.soTimeout = remainingMillis(deadline).takeIf { it > 0 } ?: return null
                        tls.sslParameters = tls.sslParameters.apply {
                            endpointIdentificationAlgorithm = "HTTPS"
                        }
                        tls.startHandshake()
                        if (remainingMillis(deadline) == 0) return null

                        val resource = target.rawPath.ifEmpty { "/" } +
                            (target.rawQuery?.let { "?$it" } ?: "")
                        val requestStart = System.nanoTime()
                        tls.outputStream.apply {
                            write(
                                ("GET $resource HTTP/1.1\r\nHost: ${target.host}\r\n" +
                                    "Connection: close\r\n\r\n").toByteArray(Charsets.US_ASCII),
                            )
                            flush()
                        }
                        val line = StringBuilder()
                        val input = tls.inputStream
                        repeat(128) {
                            tls.soTimeout = remainingMillis(deadline).takeIf { it > 0 } ?: return null
                            val next = input.read()
                            if (next == -1) return null
                            if (next == '\n'.code) {
                                val status = HTTP_STATUS.matchEntire(line.toString().trimEnd('\r'))
                                    ?.groupValues?.get(1)?.toInt() ?: return null
                                val ok = status == expectedStatus ||
                                    (expectedStatus == null && status in 200..599)
                                if (!ok) return null
                                val rttMs = TimeUnit.NANOSECONDS.toMillis(System.nanoTime() - requestStart)
                                return rttMs.coerceAtLeast(1L).coerceAtMost(Int.MAX_VALUE.toLong()).toInt()
                            }
                            line.append(next.toChar())
                        }
                        null
                    }
                }
            } catch (_: IOException) {
                null
            }
        }
    }

    companion object {
        private val HTTP_STATUS = Regex("HTTP/1\\.[01] ([1-5][0-9]{2})(?: [ -~]*)?")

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
                    Probe(target, entry.expectedStatus, socket.localPort)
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

        private fun attachProbes(config: String, activeTag: String, probes: List<Probe>): String? {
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
                            JSONObject().put("address", probe.target.host).put("port", 443)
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

        private fun remainingMillis(deadline: Long): Int {
            val nanos = deadline - System.nanoTime()
            return if (nanos > 0) TimeUnit.NANOSECONDS.toMillis(nanos).coerceAtLeast(1).toInt() else 0
        }
    }
}
