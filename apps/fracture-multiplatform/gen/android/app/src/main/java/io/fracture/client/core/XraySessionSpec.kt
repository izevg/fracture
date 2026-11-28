package io.fracture.client.core

import java.io.File
import org.json.JSONObject

internal fun JSONObject.integralLong(key: String): Long? = when (val value = opt(key)) {
    is Int -> value.toLong()
    is Long -> value
    else -> null
}

/** Public metadata binding recovery consent to the profile and relay verified by Rust. */
internal data class RelayRecoveryGrant(
    val subscriptionUrlHash: String,
    val subscriptionDigest: String,
    val profileIdentity: String,
    val outboundDigest: String,
    val bindingId: String,
    val bindingDigest: String,
    val expiresAtUnixSecs: Long,
) {
    fun toJson(): JSONObject = JSONObject()
        .put("subscriptionUrlHash", subscriptionUrlHash)
        .put("subscriptionDigest", subscriptionDigest)
        .put("profileIdentity", profileIdentity)
        .put("outboundDigest", outboundDigest)
        .put("bindingId", bindingId)
        .put("bindingDigest", bindingDigest)
        .put("expiresAtUnixSecs", expiresAtUnixSecs)

    companion object {
        private val digest = Regex("[a-f0-9]{64}")
        private val publisherId = Regex("[A-Za-z0-9_-]{1,64}")

        fun parse(root: JSONObject): RelayRecoveryGrant? {
            return RelayRecoveryGrant(
                subscriptionUrlHash = root.matchingString("subscriptionUrlHash", digest) ?: return null,
                subscriptionDigest = root.matchingString("subscriptionDigest", digest) ?: return null,
                profileIdentity = root.matchingString("profileIdentity", digest) ?: return null,
                outboundDigest = root.matchingString("outboundDigest", digest) ?: return null,
                bindingId = root.matchingString("bindingId", publisherId) ?: return null,
                bindingDigest = root.matchingString("bindingDigest", digest) ?: return null,
                expiresAtUnixSecs = root.integralLong("expiresAtUnixSecs")?.takeIf { it > 0L }
                    ?: return null,
            )
        }

        private fun JSONObject.matchingString(key: String, pattern: Regex): String? =
            (opt(key) as? String)?.takeIf(pattern::matches)
    }
}

/**
 * Kotlin view of the Rust-owned `XraySessionSpec` (camelCase JSON written by
 * `mobile_persistence::write_session_spec_file`). Kotlin never derives MTU, DNS, ports, tags
 * or log level from the Xray config — it uses these fields verbatim.
 *
 * Preflight contract: [preflightConfigJson] is [configJson] with every inbound whose protocol is
 * `tun` removed — nothing else differs (asserted in proxy-core `android_vpn_transitions`). Kotlin
 * applies the identical [withErrorLogPath] substitution to both before TestXray / run, so the
 * validated JSON equals the started JSON minus the tun inbound (no fd exists at preflight time).
 */
internal data class RelaySessionIntent(
    val version: Int,
    val sessionId: String,
    val relayRequired: Boolean,
    val bindingId: String? = null,
    val attemptId: Long? = null,
    val generation: Long? = null,
    val deadlineUnixSecs: Long? = null,
    val recoveryGrant: RelayRecoveryGrant? = null,
) {
    fun recoveryGrantFor(
        actualSessionId: String,
        actualGeneration: Long,
        actualAttemptId: Long,
    ): RelayRecoveryGrant? = recoveryGrant?.takeIf {
        relayRequired &&
            actualSessionId == sessionId &&
            actualGeneration == generation &&
            actualAttemptId == attemptId &&
            it.bindingId == bindingId &&
            it.expiresAtUnixSecs == deadlineUnixSecs
    }

    companion object {
        fun intentPathForSpec(specPath: String?): File? {
            val trimmed = specPath?.trim()?.takeIf { it.isNotEmpty() } ?: return null
            val specFile = File(trimmed)
            val name = specFile.name
            val stem = if (name.endsWith(".json")) name.removeSuffix(".json") else name
            val parent = specFile.parentFile ?: return File("$stem.intent.json")
            return File(parent, "$stem.intent.json")
        }

        fun readForSpec(specPath: String?): RelaySessionIntent? {
            val file = intentPathForSpec(specPath) ?: return null
            if (!file.exists()) return null
            return try {
                val root = JSONObject(file.readText(Charsets.UTF_8))
                if (root.integralLong("version") != 1L) return null
                val sessionId = (root.opt("sessionId") as? String)?.takeIf { it.isNotBlank() }
                    ?: return null
                val relayRequired = root.opt("relayRequired") as? Boolean ?: return null
                RelaySessionIntent(
                    version = 1,
                    sessionId = sessionId,
                    relayRequired = relayRequired,
                    bindingId = (root.opt("bindingId") as? String)?.takeIf { it.isNotBlank() },
                    attemptId = root.integralLong("attemptId"),
                    generation = root.integralLong("generation"),
                    deadlineUnixSecs = root.integralLong("deadlineUnixSecs"),
                    recoveryGrant = if (relayRequired) {
                        root.optJSONObject("recoveryGrant")?.let { RelayRecoveryGrant.parse(it) }
                    } else {
                        null
                    },
                )
            } catch (_: Exception) {
                null
            }
        }

        fun invalidateForSpec(specPath: String?) {
            val file = intentPathForSpec(specPath) ?: return
            try {
                if (file.exists()) {
                    file.delete()
                }
            } catch (_: Exception) {
                // Best effort invalidation.
            }
        }
    }
}

internal data class RelayEgressTarget(val url: String, val expectedStatus: Int?)

internal data class RelayEgressBudget(val totalMs: Int, val perTargetMs: Int)

internal data class XraySessionSpec(
    val configJson: String,
    val preflightConfigJson: String,
    val inboundTag: String,
    val mtu: Int,
    val dnsServers: List<String>,
    val tunAddressV4: String,
    val tunAddressV6: String?,
    val logLevel: String,
    val sessionId: String,
    val activeOutbound: String?,
    val relayEgressTargets: List<RelayEgressTarget> = emptyList(),
    val relayEgressBudget: RelayEgressBudget? = null,
) {
    /**
     * Returns true if any `proxy*` outbound in [configJson] dials local loopback (i.e. a relay-
     * patched session that must not start on sticky restart or without a verified relay lease).
     */
    fun hasLoopbackProxyOutbound(): Boolean {
        return try {
            val outbounds = JSONObject(configJson).optJSONArray("outbounds") ?: return false
            for (i in 0 until outbounds.length()) {
                val ob = outbounds.optJSONObject(i) ?: continue
                val tag = ob.optString("tag")
                if (!tag.startsWith("proxy")) continue
                val vnext = ob.optJSONObject("settings")?.optJSONArray("vnext") ?: continue
                for (j in 0 until vnext.length()) {
                    val addr = vnext.optJSONObject(j)?.optString("address")?.trim()?.lowercase()
                    if (addr == "127.0.0.1" || addr == "::1" || addr == "localhost") {
                        return true
                    }
                }
            }
            false
        } catch (_: Exception) {
            false
        }
    }

    companion object {
        /** Rust leaves this in `log.error`; only the Android files dir path is Kotlin-known. */
        const val ERROR_LOG_PLACEHOLDER = "__FRACTURE_XRAY_ERROR_LOG__"

        const val SPEC_MISSING_CODE = "spec_missing"

        /** Plugin-side gate: [SPEC_MISSING_CODE] unless [path] names a readable, complete spec. */
        fun rejectionCode(path: String?): String? =
            if (read(path) == null) SPEC_MISSING_CODE else null

        /** Null when the file is missing, unreadable or not a complete spec. */
        fun read(path: String?): XraySessionSpec? {
            if (path.isNullOrBlank()) return null
            return try {
                parse(File(path).readText(Charsets.UTF_8))
            } catch (_: Exception) {
                null
            }
        }

        internal fun parse(json: String): XraySessionSpec? {
            val root = JSONObject(json)
            val configJson = root.optString("configJson").takeIf { it.isNotBlank() } ?: return null
            val preflight = root.optString("preflightConfigJson").takeIf { it.isNotBlank() }
                ?: return null
            val dns = root.optJSONArray("dnsServers") ?: return null
            val servers = (0 until dns.length()).map { dns.getString(it) }
            if (servers.isEmpty() || !root.has("mtu")) return null
            val probeArray = root.optJSONArray("relayEgressTargets")
            if (probeArray != null && probeArray.length() > 3) return null
            val relayEgress = probeArray?.let { entries ->
                List(entries.length()) { index ->
                    val target = entries.getJSONObject(index)
                    RelayEgressTarget(
                        url = target.getString("url"),
                        expectedStatus = if (target.isNull("expectedStatus")) null else target.getInt("expectedStatus"),
                    )
                }
            }.orEmpty()
            val relayEgressBudget = if (root.isNull("relayEgressBudget")) {
                null
            } else {
                val budget = root.optJSONObject("relayEgressBudget") ?: return null
                val total = budget.optInt("totalMs")
                val perTarget = budget.optInt("perTargetMs")
                if (perTarget !in 1..total) return null
                RelayEgressBudget(total, perTarget)
            }
            return XraySessionSpec(
                configJson = configJson,
                preflightConfigJson = preflight,
                inboundTag = root.getString("inboundTag"),
                mtu = root.getInt("mtu"),
                dnsServers = servers,
                tunAddressV4 = root.getString("tunAddressV4"),
                tunAddressV6 = root.nullableString("tunAddressV6"),
                logLevel = root.optString("logLevel", "info"),
                sessionId = root.optString("sessionId"),
                activeOutbound = root.nullableString("activeOutbound"),
                relayEgressTargets = relayEgress,
                relayEgressBudget = relayEgressBudget,
            )
        }

        /** `org.json` renders JSON null as the string "null"; treat it as absent. */
        private fun JSONObject.nullableString(key: String): String? =
            if (isNull(key)) null else optString(key).takeIf { it.isNotBlank() }

        /** Substitutes the real error-log path for the Rust placeholder (JSON-escaped). */
        fun withErrorLogPath(configJson: String, errorLogPath: String): String {
            val escaped = JSONObject.quote(errorLogPath).removeSurrounding("\"")
            return configJson.replace(ERROR_LOG_PLACEHOLDER, escaped)
        }
    }
}
