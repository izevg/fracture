package io.fracture.client.vpn.relay

import org.json.JSONObject

internal interface RelayHooksDelegate {
    fun protectAndBind(fd: Long, networkEpoch: Long): Boolean
    fun resolve(host: String, networkEpoch: Long): String
}

internal data class RelayPrepareEvent(
    val version: Int,
    val lease: Long,
    val generation: Long,
    val networkEpoch: Long,
    val kind: String,
    val loopbackPort: Int? = null,
    val physicalEndpoints: List<String> = emptyList(),
    val errorKind: String? = null,
    val lastPhase: String? = null,
) {
    companion object {
        private fun JSONObject.wireLong(field: String): Long? = when (val number = opt(field)) {
            is Int -> number.toLong()
            is Long -> number
            else -> null
        }

        fun parse(json: String): RelayPrepareEvent? {
            if (json.isBlank()) return null
            return try {
                val root = JSONObject(json)
                val version = root.wireLong("version")?.takeIf { it == 1L }?.toInt() ?: return null
                val generation = root.wireLong("generation")?.takeIf { it > 0L } ?: return null
                val networkEpoch = root.wireLong("network_epoch")?.takeIf { it >= 0L } ?: return null

                val kind = root.optString("kind").takeIf { it.isNotBlank() } ?: return null
                val lease = if (root.has("lease")) {
                    root.wireLong("lease")?.takeIf { it >= 0L } ?: return null
                } else {
                    0L
                }
                if (kind == "ready" && lease <= 0L) return null

                val endpoints = mutableListOf<String>()
                root.optJSONArray("physical_endpoints")?.let { arr ->
                    for (i in 0 until arr.length()) {
                        val item = arr.optString(i).trim()
                        if (item.isNotEmpty()) endpoints.add(item)
                    }
                }
                val port = if (root.has("loopback_port") && !root.isNull("loopback_port")) {
                    val exactPort = root.wireLong("loopback_port") ?: return null
                    exactPort.takeIf { it in 1L..65535L }?.toInt()
                } else {
                    null
                }
                RelayPrepareEvent(
                    version = version,
                    lease = lease,
                    generation = generation,
                    networkEpoch = networkEpoch,
                    kind = kind,
                    loopbackPort = port,
                    physicalEndpoints = endpoints,
                    errorKind = if (root.isNull("error_kind")) null else root.optString("error_kind").takeIf { it.isNotBlank() },
                    lastPhase = if (root.isNull("last_phase")) null else root.optString("last_phase").takeIf { it.isNotBlank() },
                )
            } catch (_: Exception) {
                null
            }
        }
    }
}

/**
 * Thin facade over the compile-time [RelayMobileBridge] selected per build lane (`relayCombined`
 * for the combined `libXray` + `adapters/relay/mobile` AAR, `relayStock` for stock direct AAR).
 */
internal object RelayMobileFacade {
    fun isAvailable(): Boolean = RelayMobileBridge.isAvailable()

    fun prepare(
        requestJson: String,
        hooks: RelayHooksDelegate,
        onEvent: (String) -> Unit,
    ): Long = RelayMobileBridge.prepare(requestJson, hooks, onEvent)

    fun stop(lease: Long) = RelayMobileBridge.stop(lease)
}
