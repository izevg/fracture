package io.fracture.client.plugin.relayauth

import java.net.URLDecoder

internal enum class RelayAuthRedirectAction { COMPLETE, REJECT, RETRY }

internal data class VkRedirectResult(
    val action: RelayAuthRedirectAction,
    val accessToken: String?,
    val userId: String?,
    val expiresIn: Long?,
    val error: String?,
)

/** Pure JVM URL parser for authorization redirects. */
internal object RelayAuthRedirectParser {
    fun isVkHost(host: String): Boolean {
        val lower = host.lowercase()
        return lower == "vk.com" ||
            lower.endsWith(".vk.com") ||
            lower == "vk.ru" ||
            lower.endsWith(".vk.ru")
    }

    fun parse(rawUrl: String): VkRedirectResult? {
        val endpoint = parseHttpsUrl(rawUrl) ?: return null
        val host = endpoint.host.lowercase()
        if (!isVkHost(host) || endpoint.path != "/blank.html") return null

        val params = mutableMapOf<String, String>()
        val url = rawUrl.trim()
        readPairs(url.substringBefore('#').substringAfter('?', ""), params)
        readPairs(url.substringAfter('#', ""), params)

        val token = params["access_token"]?.takeIf { it.isNotEmpty() }
        val error = (params["error"] ?: params["error_code"])?.takeIf { it.isNotEmpty() }
        val isOauthCallback = host == "oauth.vk.ru" || host == "oauth.vk.com"
        val action = when {
            isOauthCallback && token != null -> RelayAuthRedirectAction.COMPLETE
            isOauthCallback && error != null -> RelayAuthRedirectAction.REJECT
            token == null && isSilentToken(params) -> RelayAuthRedirectAction.RETRY
            else -> return null
        }
        return VkRedirectResult(
            action = action,
            accessToken = token,
            userId = params["user_id"]?.takeIf { it.isNotEmpty() },
            expiresIn = params["expires_in"]?.toLongOrNull()?.takeIf { it >= 0 },
            error = error,
        )
    }

    private fun isSilentToken(params: Map<String, String>): Boolean =
        "silent_token" in params ||
            params["type"].equals("silent_token", ignoreCase = true) ||
            params["payload"]?.contains("silent_token", ignoreCase = true) == true

    private fun readPairs(raw: String, out: MutableMap<String, String>) {
        if (raw.isEmpty()) return
        for (part in raw.split('&')) {
            val key = decode(part.substringBefore('=')).trim()
            if (key.isNotEmpty()) {
                out[key] = decode(part.substringAfter('=', "")).trim()
            }
        }
    }

    private fun decode(value: String): String =
        runCatching { URLDecoder.decode(value, "UTF-8") }.getOrDefault(value)
}
