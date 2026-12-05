package io.fracture.client.plugin.relayauth

import java.net.URI

internal enum class RelayAuthPhase { LOGIN, TOKEN }

internal class RelayAuthFlow(hasSession: Boolean) {
    @Volatile
    var phase = if (hasSession) RelayAuthPhase.TOKEN else RelayAuthPhase.LOGIN
        private set

    private var tokenRetries = 0

    fun onPageVisited(url: String, hasSession: Boolean): Boolean {
        if (phase != RelayAuthPhase.LOGIN || !hasSession) return false
        val landing = parseHttpsUrl(url) ?: return false
        if (landing.host.lowercase() !in LOGIN_HOSTS || landing.path !in LOGIN_PATHS) {
            return false
        }
        phase = RelayAuthPhase.TOKEN
        return true
    }

    fun retryToken(): Boolean {
        if (phase != RelayAuthPhase.TOKEN || tokenRetries >= MAX_TOKEN_RETRIES) return false
        tokenRetries++
        return true
    }

    private companion object {
        val LOGIN_HOSTS = setOf("m.vk.ru", "vk.ru")
        val LOGIN_PATHS = setOf("", "/", "/feed", "/feed/")
        const val MAX_TOKEN_RETRIES = 2
    }
}

internal fun parseHttpsUrl(url: String): URI? {
    val endpoint = url.trim().substringBefore('#').substringBefore('?')
    return runCatching { URI(endpoint) }.getOrNull()?.takeIf {
        it.scheme.equals("https", ignoreCase = true) && it.host != null && it.userInfo == null
    }
}

private val WEBVIEW_VERSION_MARKER = Regex(" Version/[0-9.]+(?= )")

internal fun chromeLikeUserAgent(defaultUserAgent: String): String =
    defaultUserAgent.replace("; wv)", ")").replace(WEBVIEW_VERSION_MARKER, "")
