package io.fracture.client.vpn.telemetry

import io.fracture.client.core.FractureConsts
import io.fracture.client.core.XraySessionSpec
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

/** Loopback `dokodemo-door` endpoint bound inside the active Xray core. */
internal data class TunnelPingEndpoint(
    val host: String,
    val path: String,
    val port: Int,
    val expectedStatus: Int? = 204,
)

/**
 * Measures real end-to-end tunnel RTT on Android through a fixed-destination
 * loopback `dokodemo-door` inbound routed to the active proxy/relay outbound.
 *
 * Because the Fracture app UID is excluded from its own TUN
 * (`addDisallowedApplication`), plain app sockets bypass the VPN and measure ISP
 * latency instead of the tunnel. Routing through an internal `dokodemo-door`
 * inbound forces traffic through Xray's active outbound and protected dialer.
 */
internal class AndroidTunnelPingProbe(
    val runtimeSpec: XraySessionSpec?,
    val endpoint: TunnelPingEndpoint,
    private val probeRunner: (TunnelPingEndpoint, Int, () -> Boolean) -> Int? = ::defaultMeasureRttMs,
) {
    fun measureRttMs(timeoutMs: Int, isCurrent: () -> Boolean): Int? {
        if (!isCurrent() || timeoutMs <= 0) return null
        return probeRunner(endpoint, timeoutMs, isCurrent)
    }

    companion object {
        const val INBOUND_TAG = "fracture-ping-in"
        private const val DEFAULT_TARGET_URL = "https://connectivitycheck.gstatic.com/generate_204"
        private val HTTP_STATUS = Regex("HTTP/1\\.[01] ([1-5][0-9]{2})(?: [ -~]*)?")

        /** Reuses an existing loopback forward created by `RelayEgressPlan`. */
        fun fromEndpoint(endpoint: TunnelPingEndpoint): AndroidTunnelPingProbe =
            AndroidTunnelPingProbe(runtimeSpec = null, endpoint = endpoint)

        /**
         * Injects a single loopback-only `dokodemo-door` inbound into `spec` for
         * Direct sessions (supporting both pinned outbounds and balancers).
         */
        fun prepareDirect(
            spec: XraySessionSpec,
            targetUrl: String = DEFAULT_TARGET_URL,
            expectedStatus: Int? = 204,
        ): AndroidTunnelPingProbe? {
            val target = parseHttpsTarget(targetUrl) ?: return null
            var reservation: ServerSocket? = null
            return try {
                val address = InetAddress.getByName(FractureConsts.LOOPBACK_HOST)
                val socket = ServerSocket(0, 1, address)
                reservation = socket
                val port = socket.localPort
                val config = attachDirectProbe(spec.configJson, spec.activeOutbound, target, port)
                    ?: return null
                val preflight = attachDirectProbe(
                    spec.preflightConfigJson,
                    spec.activeOutbound,
                    target,
                    port,
                ) ?: return null
                val path = target.rawPath.ifEmpty { "/" } +
                    (target.rawQuery?.let { "?$it" } ?: "")
                AndroidTunnelPingProbe(
                    runtimeSpec = spec.copy(configJson = config, preflightConfigJson = preflight),
                    endpoint = TunnelPingEndpoint(
                        host = target.host,
                        path = path,
                        port = port,
                        expectedStatus = expectedStatus,
                    ),
                )
            } catch (_: Exception) {
                null
            } finally {
                runCatching { reservation?.close() }
            }
        }

        internal fun attachDirectProbe(
            config: String,
            activeOutbound: String?,
            target: URI,
            port: Int,
        ): String? {
            val root = JSONObject(config)
            val inbounds = root.optJSONArray("inbounds") ?: return null
            val outbounds = root.optJSONArray("outbounds") ?: return null
            val routing = root.optJSONObject("routing") ?: return null
            val rules = routing.optJSONArray("rules") ?: return null

            if ((0 until inbounds.length()).any {
                    inbounds.getJSONObject(it).optString("tag") == INBOUND_TAG
                }
            ) {
                return null
            }

            val balancers = routing.optJSONArray("balancers")
            val firstBalancerTag = balancers
                ?.takeIf { it.length() > 0 }
                ?.optJSONObject(0)
                ?.optString("tag")
                ?.takeIf { it.isNotBlank() }

            val targetOutbound = resolveProxyOutboundTag(outbounds, activeOutbound)
            if (targetOutbound == null && firstBalancerTag == null) {
                return null
            }

            inbounds.put(
                JSONObject()
                    .put("listen", FractureConsts.LOOPBACK_HOST)
                    .put("port", port)
                    .put("protocol", "dokodemo-door")
                    .put("tag", INBOUND_TAG)
                    .put(
                        "settings",
                        JSONObject()
                            .put("address", target.host)
                            .put("port", 443)
                            .put("network", "tcp"),
                    ),
            )

            val rule = JSONObject()
                .put("type", "field")
                .put("inboundTag", JSONArray().put(INBOUND_TAG))
            if (firstBalancerTag != null && activeOutbound.isNullOrBlank()) {
                rule.put("balancerTag", firstBalancerTag)
            } else if (targetOutbound != null) {
                rule.put("outboundTag", targetOutbound)
            } else {
                rule.put("balancerTag", firstBalancerTag)
            }

            val ordered = JSONArray()
            ordered.put(rule)
            for (i in 0 until rules.length()) {
                ordered.put(rules.get(i))
            }
            routing.put("rules", ordered)
            return root.toString()
        }

        private fun resolveProxyOutboundTag(outbounds: JSONArray, preferred: String?): String? {
            val proxies = (0 until outbounds.length())
                .mapNotNull { outbounds.optJSONObject(it) }
                .filter { obj ->
                    val protocol = obj.optString("protocol")
                    val tag = obj.optString("tag")
                    tag.isNotBlank() && protocol !in setOf("freedom", "blackhole", "dns")
                }
                .map { it.optString("tag") }
            if (!preferred.isNullOrBlank() && proxies.contains(preferred)) {
                return preferred
            }
            return proxies.firstOrNull()
        }

        private fun parseHttpsTarget(url: String): URI? {
            if (url.length > 512) return null
            val uri = runCatching { URI(url) }.getOrNull() ?: return null
            return uri.takeIf {
                it.scheme == "https" &&
                    !it.host.isNullOrEmpty() &&
                    (it.port == -1 || it.port == 443) &&
                    it.rawUserInfo == null &&
                    it.rawFragment == null
            }
        }

        internal fun defaultMeasureRttMs(
            endpoint: TunnelPingEndpoint,
            timeoutMs: Int,
            isCurrent: () -> Boolean,
        ): Int? {
            val deadline = System.nanoTime() + TimeUnit.MILLISECONDS.toNanos(timeoutMs.toLong())
            return try {
                Socket().use { raw ->
                    val connectMs = remainingMillis(deadline)
                    if (connectMs <= 0 || !isCurrent()) return null
                    raw.connect(InetSocketAddress(FractureConsts.LOOPBACK_HOST, endpoint.port), connectMs)
                    val factory = SSLSocketFactory.getDefault() as SSLSocketFactory
                    val secure = factory.createSocket(raw, endpoint.host, 443, true) as SSLSocket
                    secure.use { tls ->
                        val hsTimeout = remainingMillis(deadline)
                        if (hsTimeout <= 0 || !isCurrent()) return null
                        tls.soTimeout = hsTimeout
                        tls.sslParameters = tls.sslParameters.apply {
                            endpointIdentificationAlgorithm = "HTTPS"
                        }
                        tls.startHandshake()
                        if (remainingMillis(deadline) <= 0 || !isCurrent()) return null

                        // Measure 1-RTT application latency over the established tunnel TLS channel.
                        val requestStart = System.nanoTime()
                        tls.outputStream.apply {
                            write(
                                ("HEAD ${endpoint.path} HTTP/1.1\r\nHost: ${endpoint.host}\r\n" +
                                    "Connection: close\r\n\r\n").toByteArray(Charsets.US_ASCII),
                            )
                            flush()
                        }
                        val status = readHttpStatus(tls, deadline) ?: return null
                        val elapsedMs = TimeUnit.NANOSECONDS.toMillis(System.nanoTime() - requestStart)
                        if (!isCurrent()) return null
                        val ok = endpoint.expectedStatus?.let { status == it }
                            ?: (status in 200..399)
                        if (!ok) return null
                        elapsedMs.coerceAtLeast(1L).coerceAtMost(Int.MAX_VALUE.toLong()).toInt()
                    }
                }
            } catch (_: IOException) {
                null
            } catch (_: SecurityException) {
                null
            }
        }

        private fun readHttpStatus(tls: SSLSocket, deadline: Long): Int? {
            val line = StringBuilder()
            val input = tls.inputStream
            repeat(128) {
                val rem = remainingMillis(deadline)
                if (rem <= 0) return null
                tls.soTimeout = rem
                val next = input.read()
                if (next == -1) return null
                if (next == '\n'.code) {
                    return HTTP_STATUS.matchEntire(line.toString().trimEnd('\r'))
                        ?.groupValues?.get(1)?.toIntOrNull()
                }
                line.append(next.toChar())
            }
            return null
        }

        private fun remainingMillis(deadline: Long): Int {
            val nanos = deadline - System.nanoTime()
            return if (nanos > 0) TimeUnit.NANOSECONDS.toMillis(nanos).coerceAtLeast(1).toInt() else 0
        }
    }
}
