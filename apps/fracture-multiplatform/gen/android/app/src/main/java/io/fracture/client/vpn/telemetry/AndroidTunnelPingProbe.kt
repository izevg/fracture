package io.fracture.client.vpn.telemetry

import android.util.Log
import io.fracture.client.core.FractureConsts
import io.fracture.client.core.XraySessionSpec
import java.io.IOException
import java.io.InputStream
import java.io.OutputStream
import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.ServerSocket
import java.net.Socket
import java.net.URI
import java.util.concurrent.ScheduledThreadPoolExecutor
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
    val endpoints: List<TunnelPingEndpoint>,
    private val probeRunner: (TunnelPingEndpoint, Long, () -> Boolean) -> Int? = ::defaultMeasureRttMs,
) {
    private var preferredEndpointIndex = 0

    fun measureRttMs(timeoutMs: Int, isCurrent: () -> Boolean): Int? {
        if (endpoints.isEmpty() || timeoutMs <= 0) return null
        val deadline = System.nanoTime() + TimeUnit.MILLISECONDS.toNanos(timeoutMs.toLong())
        val order = listOf(preferredEndpointIndex) + endpoints.indices.filter { it != preferredEndpointIndex }
        for ((attempt, index) in order.withIndex()) {
            if (!isCurrent()) return null
            val now = System.nanoTime()
            val remaining = deadline - now
            if (remaining <= 0) return null
            // Divide the remaining budget so a stalled target leaves time for its fallbacks.
            val attemptDeadline = now + remaining / (order.size - attempt)
            val rtt = probeRunner(endpoints[index], attemptDeadline, isCurrent)
            if (rtt != null && rtt > 0 && isCurrent() && attemptDeadline - System.nanoTime() > 0) {
                preferredEndpointIndex = index
                return rtt
            }
        }
        return null
    }

    companion object {
        private const val TAG = "FractureTunnelPing"
        private const val INBOUND_TAG = "fracture-ping-in"
        private val DIRECT_TARGETS = listOf(
            "https://connectivitycheck.gstatic.com/generate_204" to 204,
            "https://1.1.1.1/cdn-cgi/trace" to 200,
            "https://8.8.8.8/" to null,
        )
        private val HTTP_STATUS = Regex("HTTP/1\\.[01] ([1-5][0-9]{2})(?: [ -~]*)?")
        private val socketTimeouts = ScheduledThreadPoolExecutor(1) { runnable ->
            Thread(runnable, "fracture-tunnel-ping-timeout").apply { isDaemon = true }
        }.apply { removeOnCancelPolicy = true }

        /** Reuses the existing loopback forwards created by `RelayEgressPlan`. */
        fun fromEndpoints(endpoints: List<TunnelPingEndpoint>): AndroidTunnelPingProbe =
            AndroidTunnelPingProbe(runtimeSpec = null, endpoints = endpoints)

        /**
         * Injects loopback-only `dokodemo-door` inbounds into `spec` for
         * Direct sessions (supporting both pinned outbounds and balancers).
         */
        fun prepareDirect(spec: XraySessionSpec): AndroidTunnelPingProbe? {
            val reservations = mutableListOf<ServerSocket>()
            return try {
                val address = InetAddress.getByName(FractureConsts.LOOPBACK_HOST)
                val endpoints = DIRECT_TARGETS.map { (url, expectedStatus) ->
                    val target = URI(url)
                    val socket = ServerSocket(0, 1, address)
                    reservations.add(socket)
                    TunnelPingEndpoint(target.host, target.rawPath, socket.localPort, expectedStatus)
                }
                val config = attachDirectProbes(spec.configJson, spec.activeOutbound, endpoints)
                val preflight = attachDirectProbes(spec.preflightConfigJson, spec.activeOutbound, endpoints)
                AndroidTunnelPingProbe(
                    runtimeSpec = spec.copy(configJson = config, preflightConfigJson = preflight),
                    endpoints = endpoints,
                )
            } catch (error: Exception) {
                Log.w(TAG, "Could not prepare direct tunnel ping (${error.javaClass.simpleName})")
                null
            } finally {
                reservations.forEach { socket -> runCatching { socket.close() } }
            }
        }

        internal fun attachDirectProbes(
            config: String,
            activeOutbound: String?,
            endpoints: List<TunnelPingEndpoint>,
        ): String {
            val root = JSONObject(config)
            val inbounds = root.getJSONArray("inbounds")
            val routing = root.getJSONObject("routing")
            val rules = routing.getJSONArray("rules")
            val tags = endpoints.indices.map { if (it == 0) INBOUND_TAG else "$INBOUND_TAG-$it" }
            require((0 until inbounds.length()).none { inbounds.getJSONObject(it).optString("tag") in tags }) {
                "Tunnel ping inbound tag already exists"
            }

            val balancers = routing.optJSONArray("balancers")
            val firstBalancerTag = balancers
                ?.optJSONObject(0)
                ?.optString("tag")
                ?.takeIf { it.isNotBlank() }

            val rule = JSONObject().put("type", "field").put("inboundTag", JSONArray(tags))
            if (firstBalancerTag != null) {
                rule.put("balancerTag", firstBalancerTag)
            } else {
                val targetOutbound = requireNotNull(resolveProxyOutboundTag(root.getJSONArray("outbounds"), activeOutbound))
                rule.put("outboundTag", targetOutbound)
            }

            endpoints.forEachIndexed { index, endpoint ->
                inbounds.put(
                    JSONObject()
                        .put("listen", FractureConsts.LOOPBACK_HOST)
                        .put("port", endpoint.port)
                        .put("protocol", "dokodemo-door")
                        .put("tag", tags[index])
                        .put(
                            "settings",
                            JSONObject()
                                .put("address", endpoint.host)
                                .put("port", 443)
                                .put("network", "tcp"),
                        ),
                )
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

        private fun defaultMeasureRttMs(
            endpoint: TunnelPingEndpoint,
            deadline: Long,
            isCurrent: () -> Boolean,
        ): Int? {
            return try {
                val rtt = measureEndpoint(endpoint, deadline, isCurrent)
                if (rtt == null && isCurrent()) {
                    Log.w(TAG, "Tunnel ping on loopback port ${endpoint.port} did not get an accepted HTTP status")
                }
                rtt
            } catch (error: Exception) {
                if (isCurrent()) {
                    Log.w(TAG, "Tunnel ping on loopback port ${endpoint.port} failed (${error.javaClass.simpleName})")
                }
                null
            }
        }

        @Throws(IOException::class)
        internal fun measureEndpoint(
            endpoint: TunnelPingEndpoint,
            deadline: Long,
            isCurrent: () -> Boolean,
        ): Int? {
            val connectMs = remainingMillis(deadline)
            if (connectMs == 0 || !isCurrent()) return null
            return Socket().use { raw ->
                // SO_TIMEOUT is per read. Closing the socket also bounds the whole TLS
                // handshake and request when the peer delivers data in several reads.
                val timeout = socketTimeouts.schedule(
                    Runnable { runCatching { raw.close() } },
                    deadline - System.nanoTime(),
                    TimeUnit.NANOSECONDS,
                )
                try {
                    raw.connect(InetSocketAddress(FractureConsts.LOOPBACK_HOST, endpoint.port), connectMs)
                    val factory = SSLSocketFactory.getDefault() as SSLSocketFactory
                    (factory.createSocket(raw, endpoint.host, 443, true) as SSLSocket).use { tls ->
                        tls.soTimeout = remainingMillis(deadline).takeIf { it > 0 && isCurrent() } ?: return null
                        tls.sslParameters = tls.sslParameters.apply {
                            endpointIdentificationAlgorithm = "HTTPS"
                        }
                        tls.startHandshake()
                        if (remainingMillis(deadline) == 0 || !isCurrent()) return null
                        measureHttpRttMs(endpoint, tls.inputStream, tls.outputStream) {
                            val remaining = remainingMillis(deadline)
                            if (remaining == 0 || !isCurrent()) return@measureHttpRttMs false
                            tls.soTimeout = remaining
                            true
                        }?.takeIf { remainingMillis(deadline) > 0 && isCurrent() }
                    }
                } finally {
                    timeout.cancel(false)
                }
            }
        }

        internal fun measureHttpRttMs(
            endpoint: TunnelPingEndpoint,
            input: InputStream,
            output: OutputStream,
            beforeRead: () -> Boolean,
        ): Int? {
            // Measure 1-RTT application latency over the established tunnel TLS channel.
            val requestStart = System.nanoTime()
            output.write(
                ("GET ${endpoint.path} HTTP/1.1\r\nHost: ${endpoint.host}\r\n" +
                    "Connection: close\r\n\r\n").toByteArray(Charsets.US_ASCII),
            )
            output.flush()
            val status = readHttpStatus(input, beforeRead) ?: return null
            val elapsedMs = TimeUnit.NANOSECONDS.toMillis(System.nanoTime() - requestStart)
            val ok = endpoint.expectedStatus?.let { status == it } ?: (status in 200..599)
            return if (ok) elapsedMs.coerceIn(1L, Int.MAX_VALUE.toLong()).toInt() else null
        }

        private fun readHttpStatus(input: InputStream, beforeRead: () -> Boolean): Int? {
            val line = StringBuilder()
            repeat(128) {
                if (!beforeRead()) return null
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
