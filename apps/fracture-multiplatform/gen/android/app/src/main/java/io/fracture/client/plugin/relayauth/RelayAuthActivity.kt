package io.fracture.client.plugin.relayauth

import android.annotation.SuppressLint
import android.app.Activity
import android.content.Intent
import android.net.Uri
import android.os.Bundle
import android.webkit.CookieManager
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebView
import android.webkit.WebViewClient
import androidx.activity.OnBackPressedCallback
import androidx.appcompat.app.AppCompatActivity
import java.io.ByteArrayInputStream
import java.net.URLDecoder

/**
 * Full-screen embedded WebView activity for VK OAuth implicit-flow sign-in.
 *
 * Loads `oauth.vk.com/authorize` (`client_id=7793118`, `scope=1073737727`,
 * `response_type=token`, `redirect_uri=https://oauth.vk.ru/blank.html`), captures
 * `#access_token=...` on VK redirect, and returns it to [AndroidRelayAuthPlugin].
 */
class RelayAuthActivity : AppCompatActivity() {

    private var webView: WebView? = null
    private var finished = false
    private var tokenRedirectTriggered = false

    @SuppressLint("SetJavaScriptEnabled")
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)

        val view = WebView(this).apply {
            settings.javaScriptEnabled = true
            settings.domStorageEnabled = true
            settings.javaScriptCanOpenWindowsAutomatically = true
            settings.useWideViewPort = true
            settings.loadWithOverviewMode = true
        }
        webView = view
        setContentView(view)

        val cookieManager = CookieManager.getInstance()
        cookieManager.setAcceptCookie(true)
        cookieManager.setAcceptThirdPartyCookies(view, true)

        onBackPressedDispatcher.addCallback(
            this,
            object : OnBackPressedCallback(true) {
                override fun handleOnBackPressed() {
                    val current = webView
                    if (current != null && current.canGoBack()) {
                        current.goBack()
                    } else {
                        finishCanceled("Авторизация отменена пользователем")
                    }
                }
            },
        )

        view.webViewClient = object : WebViewClient() {
            override fun shouldOverrideUrlLoading(
                view: WebView,
                request: WebResourceRequest,
            ): Boolean {
                val uri = request.url
                if (uri.scheme !in ALLOWED_SCHEMES) {
                    return true
                }
                val raw = uri.toString()
                if (tryCompleteFromUrl(raw)) {
                    return true
                }
                if (!tokenRedirectTriggered && isLoggedInLanding(uri)) {
                    tokenRedirectTriggered = true
                    view.loadUrl(VK_MOBILE_OAUTH_URL)
                    return true
                }
                return false
            }

            override fun onPageFinished(view: WebView, url: String) {
                if (tryCompleteFromUrl(url)) {
                    return
                }
                if (!tokenRedirectTriggered && hasRemixSidCookie()) {
                    val uri = Uri.parse(url)
                    if (!uri.path.orEmpty().startsWith("/authorize")) {
                        tokenRedirectTriggered = true
                        view.loadUrl(VK_MOBILE_OAUTH_URL)
                    }
                }
            }

            override fun shouldInterceptRequest(
                view: WebView,
                request: WebResourceRequest,
            ): WebResourceResponse? {
                if (request.url.lastPathSegment == "blank.html") {
                    return WebResourceResponse(
                        "text/html",
                        "utf-8",
                        200,
                        "OK",
                        mapOf("Cache-Control" to "no-store"),
                        ByteArrayInputStream(WAITING_HTML.toByteArray(Charsets.UTF_8)),
                    )
                }
                return null
            }
        }

        view.loadUrl(VK_MOBILE_OAUTH_URL)
    }

    override fun onDestroy() {
        webView?.let { view ->
            runCatching { CookieManager.getInstance().flush() }
            view.stopLoading()
            view.loadUrl("about:blank")
            view.destroy()
        }
        webView = null
        super.onDestroy()
    }

    private fun tryCompleteFromUrl(rawUrl: String): Boolean {
        if (finished) return true
        val parsed = RelayAuthRedirectParser.parse(rawUrl) ?: return false
        if (parsed.accessToken != null) {
            finished = true
            runCatching { CookieManager.getInstance().flush() }
            val data = Intent().apply {
                putExtra(EXTRA_ACCESS_TOKEN, parsed.accessToken)
                parsed.userId?.let { putExtra(EXTRA_USER_ID, it) }
                parsed.expiresIn?.let { putExtra(EXTRA_EXPIRES_IN, it) }
            }
            setResult(Activity.RESULT_OK, data)
            finish()
            return true
        }
        if (parsed.isBlankRedirect && parsed.error != null) {
            finishCanceled("Авторизация отклонена")
            return true
        }
        return false
    }

    private fun finishCanceled(reason: String) {
        if (finished) return
        finished = true
        val data = Intent().apply {
            putExtra(EXTRA_ERROR, reason)
        }
        setResult(Activity.RESULT_CANCELED, data)
        finish()
    }

    private fun isLoggedInLanding(uri: Uri): Boolean {
        val host = uri.host?.lowercase() ?: return false
        if (!RelayAuthRedirectParser.isVkHost(host)) return false
        val path = uri.path.orEmpty()
        return path.startsWith("/feed") || hasRemixSidCookie()
    }

    private fun hasRemixSidCookie(): Boolean {
        val manager = CookieManager.getInstance()
        return VK_COOKIE_ORIGINS.any { origin ->
            runCatching { manager.getCookie(origin) }
                .getOrNull()
                ?.contains("remixsid=") == true
        }
    }

    companion object {
        const val EXTRA_ACCESS_TOKEN = "access_token"
        const val EXTRA_USER_ID = "user_id"
        const val EXTRA_EXPIRES_IN = "expires_in"
        const val EXTRA_ERROR = "error"

        const val VK_MOBILE_OAUTH_URL =
            "https://oauth.vk.com/authorize?client_id=7793118&display=mobile" +
                "&redirect_uri=https%3A%2F%2Foauth.vk.ru%2Fblank.html" +
                "&response_type=token&scope=1073737727&v=5.199&revoke=1"

        val VK_COOKIE_ORIGINS = listOf(
            "https://vk.com/",
            "https://vk.ru/",
            "https://id.vk.ru/",
            "https://id.vk.com/",
            "https://login.vk.com/",
            "https://login.vk.ru/",
            "https://oauth.vk.com/",
            "https://oauth.vk.ru/",
            "https://m.vk.com/",
            "https://m.vk.ru/",
        )

        private val ALLOWED_SCHEMES = setOf("https", "http")
        private const val WAITING_HTML =
            "<!doctype html><html><meta charset=utf-8><body style='background:#0b0e14;color:#e4e7ec;font-family:sans-serif;padding:24px'>Завершаем авторизацию…</body></html>"
    }
}

internal data class VkRedirectResult(
    val accessToken: String?,
    val userId: String?,
    val expiresIn: Long?,
    val error: String?,
    val isBlankRedirect: Boolean,
)

/** Pure JVM URL parser for VK OAuth redirect capture (unit-tested without Android framework). */
internal object RelayAuthRedirectParser {
    fun isVkHost(host: String): Boolean {
        val lower = host.lowercase()
        return lower == "vk.com" ||
            lower.endsWith(".vk.com") ||
            lower == "vk.ru" ||
            lower.endsWith(".vk.ru")
    }

    fun parse(rawUrl: String): VkRedirectResult? {
        val trimmed = rawUrl.trim()
        val schemeSep = trimmed.indexOf("://")
        if (schemeSep < 0) return null
        val afterScheme = trimmed.substring(schemeSep + 3)
        val slashIdx = afterScheme.indexOf('/')
        val authority = if (slashIdx >= 0) afterScheme.substring(0, slashIdx) else afterScheme
        val host = authority.substringBefore(':').lowercase()
        if (host.isEmpty() || !isVkHost(host)) return null

        val rest = if (slashIdx >= 0) afterScheme.substring(slashIdx) else ""
        val hashIdx = rest.indexOf('#')
        val beforeHash = if (hashIdx >= 0) rest.substring(0, hashIdx) else rest
        val fragment = if (hashIdx >= 0) rest.substring(hashIdx + 1) else ""
        val queryIdx = beforeHash.indexOf('?')
        val path = if (queryIdx >= 0) beforeHash.substring(0, queryIdx) else beforeHash
        val query = if (queryIdx >= 0) beforeHash.substring(queryIdx + 1) else ""

        val params = LinkedHashMap<String, String>()
        readPairs(query, params)
        readPairs(fragment, params)
        if (params.isEmpty()) return null

        val token = params["access_token"]?.takeIf { it.isNotEmpty() }
        val userId = params["user_id"]?.takeIf { it.isNotEmpty() }
        val expiresIn = params["expires_in"]?.toLongOrNull()
        val error = (params["error"] ?: params["error_code"])?.takeIf { it.isNotEmpty() }
        return VkRedirectResult(
            accessToken = token,
            userId = userId,
            expiresIn = expiresIn,
            error = error,
            isBlankRedirect = path.endsWith("/blank.html"),
        )
    }

    private fun readPairs(raw: String, out: MutableMap<String, String>) {
        if (raw.isEmpty()) return
        for (part in raw.split('&')) {
            if (part.isEmpty()) continue
            val eq = part.indexOf('=')
            val key = decode(if (eq < 0) part else part.substring(0, eq)).trim()
            if (key.isEmpty()) continue
            val value = decode(if (eq < 0) "" else part.substring(eq + 1)).trim()
            out[key] = value
        }
    }

    private fun decode(value: String): String =
        runCatching { URLDecoder.decode(value, "UTF-8") }.getOrDefault(value)
}
