package io.fracture.client.plugin.relayauth

import android.annotation.SuppressLint
import android.app.Activity
import android.content.Intent
import android.os.Bundle
import android.os.Message
import android.view.Gravity
import android.view.ViewGroup
import android.webkit.CookieManager
import android.webkit.WebChromeClient
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebSettings
import android.webkit.WebView
import android.webkit.WebViewClient
import android.widget.Button
import android.widget.FrameLayout
import android.widget.LinearLayout
import androidx.activity.OnBackPressedCallback
import androidx.appcompat.app.AlertDialog
import androidx.appcompat.app.AppCompatActivity

/** Signs in interactively when needed, then captures the OAuth token in a WebView. */
class RelayAuthActivity : AppCompatActivity() {

    private lateinit var loginUrl: String
    private lateinit var oauthUrl: String
    private lateinit var webContainer: FrameLayout

    @Volatile
    private var flow = RelayAuthFlow(hasSession = false)

    private var webView: WebView? = null
    private var popupView: WebView? = null
    private var popupDialog: AlertDialog? = null
    private var finished = false
    private var tokenNavigationPending = false

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)

        val login = intent.getStringExtra(EXTRA_LOGIN_URL)?.takeIf { it.isNotBlank() }
        val oauth = intent.getStringExtra(EXTRA_OAUTH_URL)?.takeIf { it.isNotBlank() }
        if (login == null || oauth == null) {
            finishCanceled("Адрес авторизации недоступен")
            return
        }
        loginUrl = login
        oauthUrl = oauth

        CookieManager.getInstance().setAcceptCookie(true)
        webContainer = FrameLayout(this)
        val resetButton = Button(this).apply {
            text = "Сбросить cookies"
            setOnClickListener { resetSession(this) }
        }
        setContentView(LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            addView(resetButton, LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
            ).apply { gravity = Gravity.END })
            addView(webContainer, LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                0,
                1f,
            ))
        })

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

        openSession(hasRemixSidCookie())
    }

    override fun onDestroy() {
        closePopup()
        closeMainWebView()
        runCatching { CookieManager.getInstance().flush() }
        super.onDestroy()
    }

    private fun openSession(hasSession: Boolean) {
        flow = RelayAuthFlow(hasSession)
        tokenNavigationPending = false
        val view = createWebView()
        webView = view
        webContainer.addView(view)
        view.loadUrl(if (flow.phase == RelayAuthPhase.TOKEN) oauthUrl else loginUrl)
    }

    private fun resetSession(button: Button) {
        button.isEnabled = false
        closePopup()
        closeMainWebView()
        val cookies = CookieManager.getInstance()
        cookies.removeAllCookies {
            if (!finished && !isDestroyed) {
                runCatching { cookies.flush() }
                openSession(hasSession = false)
                button.isEnabled = true
            }
        }
    }

    @SuppressLint("SetJavaScriptEnabled")
    private fun createWebView(): WebView = WebView(this).apply {
        settings.javaScriptEnabled = true
        settings.domStorageEnabled = true
        settings.javaScriptCanOpenWindowsAutomatically = true
        settings.setSupportMultipleWindows(true)
        settings.useWideViewPort = true
        settings.loadWithOverviewMode = true
        settings.userAgentString = chromeLikeUserAgent(WebSettings.getDefaultUserAgent(context))
        CookieManager.getInstance().setAcceptThirdPartyCookies(this, true)
        webViewClient = navigationClient
        webChromeClient = chromeClient
    }

    private val chromeClient = object : WebChromeClient() {
        override fun onCreateWindow(
            view: WebView,
            isDialog: Boolean,
            isUserGesture: Boolean,
            resultMsg: Message,
        ): Boolean {
            if (finished || view !== webView || popupDialog != null) return false
            val opener = view.url?.let(::parseHttpsUrl) ?: return false
            if (!RelayAuthRedirectParser.isVkHost(opener.host)) return false
            val transport = resultMsg.obj as? WebView.WebViewTransport ?: return false

            val child = createWebView()
            val dialog = AlertDialog.Builder(this@RelayAuthActivity)
                .setTitle("Авторизация")
                .setView(child)
                .setNegativeButton("Закрыть", null)
                .create()
            popupView = child
            popupDialog = dialog
            dialog.setOnDismissListener { closePopup() }
            dialog.show()
            dialog.window?.setLayout(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.MATCH_PARENT,
            )
            transport.webView = child
            resultMsg.sendToTarget()
            return true
        }

        override fun onCloseWindow(window: WebView) {
            if (window === popupView) closePopup()
        }
    }

    private val navigationClient = object : WebViewClient() {
        override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest): Boolean {
            val url = request.url.toString()
            if (url == "about:blank") return false
            if (request.url.scheme != "https") return true
            if (!request.isForMainFrame) return false
            val capture = RelayAuthRedirectParser.parse(url) ?: return false
            return handleRedirect(view, capture)
        }

        override fun onPageFinished(view: WebView, url: String) {
            handlePageChange(view, view.url ?: url)
        }

        override fun doUpdateVisitedHistory(view: WebView, url: String, isReload: Boolean) {
            handlePageChange(view, url)
        }

        override fun shouldInterceptRequest(
            view: WebView,
            request: WebResourceRequest,
        ): WebResourceResponse? {
            if (!request.isForMainFrame || flow.phase != RelayAuthPhase.TOKEN) return null
            val capture = RelayAuthRedirectParser.parse(request.url.toString()) ?: return null
            if (capture.action == RelayAuthRedirectAction.RETRY) return null

            view.post { handleRedirect(view, capture) }
            return WebResourceResponse(
                "text/html",
                "utf-8",
                200,
                "OK",
                mapOf("Cache-Control" to "no-store"),
                WAITING_HTML.byteInputStream(),
            )
        }
    }

    private fun handlePageChange(view: WebView, url: String) {
        if (!canHandleNavigation(view)) return
        when (flow.phase) {
            RelayAuthPhase.LOGIN -> {
                if (flow.onPageVisited(url, hasRemixSidCookie())) loadTokenPage()
            }
            RelayAuthPhase.TOKEN -> {
                val capture = RelayAuthRedirectParser.parse(url) ?: return
                handleRedirect(view, capture)
            }
        }
    }

    private fun handleRedirect(view: WebView, capture: VkRedirectResult): Boolean {
        if (!canHandleNavigation(view) || flow.phase != RelayAuthPhase.TOKEN) return false
        when (capture.action) {
            RelayAuthRedirectAction.COMPLETE -> complete(capture)
            RelayAuthRedirectAction.REJECT -> finishCanceled("Авторизация отклонена")
            RelayAuthRedirectAction.RETRY -> {
                if (tokenNavigationPending) return true
                if (flow.retryToken()) {
                    loadTokenPage()
                } else {
                    finishCanceled("Не получен токен доступа. Повторите вход.")
                }
            }
        }
        return true
    }

    private fun canHandleNavigation(view: WebView): Boolean =
        !finished && (view === webView || view === popupView)

    private fun loadTokenPage() {
        val view = webView ?: return
        tokenNavigationPending = true
        view.post {
            if (canHandleNavigation(view)) {
                tokenNavigationPending = false
                closePopup()
                view.loadUrl(oauthUrl)
            }
        }
    }

    private fun complete(capture: VkRedirectResult) {
        finished = true
        val data = Intent().apply {
            putExtra(EXTRA_ACCESS_TOKEN, capture.accessToken)
            capture.userId?.let { putExtra(EXTRA_USER_ID, it) }
            capture.expiresIn?.let { putExtra(EXTRA_EXPIRES_IN, it) }
        }
        setResult(Activity.RESULT_OK, data)
        finish()
    }

    private fun finishCanceled(reason: String) {
        if (finished) return
        finished = true
        setResult(Activity.RESULT_CANCELED, Intent().putExtra(EXTRA_ERROR, reason))
        finish()
    }

    private fun closeMainWebView() {
        val view = webView ?: return
        webView = null
        destroyWebView(view)
    }

    private fun closePopup() {
        val dialog = popupDialog ?: return
        val view = popupView
        popupDialog = null
        popupView = null
        dialog.setOnDismissListener(null)
        dialog.dismiss()
        view?.let(::destroyWebView)
    }

    private fun destroyWebView(view: WebView) {
        view.stopLoading()
        (view.parent as? ViewGroup)?.removeView(view)
        view.destroy()
    }

    private fun hasRemixSidCookie(): Boolean {
        val cookies = CookieManager.getInstance()
        return sequenceOf(loginUrl, "https://vk.ru/").any { origin ->
            cookies.getCookie(origin)?.split(';')?.any { cookie ->
                val entry = cookie.trim()
                entry.substringBefore('=') == "remixsid" && entry.substringAfter('=', "").isNotEmpty()
            } == true
        }
    }

    companion object {
        const val EXTRA_LOGIN_URL = "login_url"
        const val EXTRA_OAUTH_URL = "oauth_url"
        const val EXTRA_ACCESS_TOKEN = "access_token"
        const val EXTRA_USER_ID = "user_id"
        const val EXTRA_EXPIRES_IN = "expires_in"
        const val EXTRA_ERROR = "error"

        private const val WAITING_HTML =
            "<!doctype html><html lang=ru><meta charset=utf-8><body>Завершаем авторизацию…</body></html>"
    }
}
