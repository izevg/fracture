package io.fracture.client

import android.graphics.Color
import android.os.Build
import android.os.Bundle
import android.os.StrictMode
import android.util.Log
import android.view.KeyEvent
import android.view.View
import android.webkit.WebView
import androidx.activity.OnBackPressedCallback
import androidx.activity.SystemBarStyle
import androidx.activity.enableEdgeToEdge
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import io.fracture.client.plugin.BackFallback
import io.fracture.client.plugin.FractureBackBridge

class MainActivity : TauriActivity() {
  private var fractureWebView: WebView? = null

  // The dispatcher is LIFO. Tauri AppPlugin registers its own callback when plugins load (after
  // our onCreate) and would win, so the single Fracture callback is re-registered on top after
  // the webview exists and on every resume. TauriActivity already disables Wry's own handling.
  private val backCallback =
    object : OnBackPressedCallback(true) {
      override fun handleOnBackPressed() {
        val view = fractureWebView
        if (view == null) {
          Log.d(FractureBackBridge.LOG_TAG, "no webview -> background")
          moveTaskToBack(true)
          return
        }
        view.evaluateJavascript(FractureBackBridge.EVAL_JS) { raw ->
          val handled = FractureBackBridge.consumeResult(raw)
          Log.d(FractureBackBridge.LOG_TAG, "bridge raw=$raw handled=$handled")
          if (handled) {
            return@evaluateJavascript
          }
          when (FractureBackBridge.fallback(view.canGoBack())) {
            BackFallback.WEBVIEW_HISTORY -> view.goBack()
            BackFallback.BACKGROUND_APP -> moveTaskToBack(true)
          }
        }
      }
    }

  override fun onCreate(savedInstanceState: Bundle?) {
    installStrictModeIfDebug()
    // Fracture UI is always dark (#131315): force light status/nav icons even in Light OS theme.
    enableEdgeToEdge(
      statusBarStyle = SystemBarStyle.dark(Color.TRANSPARENT),
      navigationBarStyle = SystemBarStyle.dark(Color.TRANSPARENT),
    )
    super.onCreate(savedInstanceState)
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
      window.isNavigationBarContrastEnforced = false
    }
    installSafeAreaInsets()
    promoteBackBridge()
  }

  override fun onWebViewCreate(webView: WebView) {
    super.onWebViewCreate(webView)
    fractureWebView = webView
    webView.setBackgroundColor(Color.parseColor("#131315"))
    webView.isFocusable = true
    webView.isFocusableInTouchMode = true
    webView.requestFocus()
    requestSafeAreaInsets()
    promoteBackBridge()
  }

  override fun onResume() {
    super.onResume()
    requestSafeAreaInsets()
    fractureWebView?.requestFocus()
    promoteBackBridge()
  }

  override fun dispatchKeyEvent(event: KeyEvent): Boolean {
    // Normalize Android TV remote DPAD_CENTER (OK button) to ENTER so custom controls activate reliably.
    if (event.keyCode == KeyEvent.KEYCODE_DPAD_CENTER) {
      val mapped = KeyEvent(
        event.downTime,
        event.eventTime,
        event.action,
        KeyEvent.KEYCODE_ENTER,
        event.repeatCount,
        event.metaState,
        event.deviceId,
        event.scanCode,
        event.flags,
        event.source,
      )
      return super.dispatchKeyEvent(mapped)
    }
    return super.dispatchKeyEvent(event)
  }

  // Wry calls onWebViewCreate before attaching the WebView. Padding the content root
  // constrains the child WebView's bounds once Wry adds it with setContentView.
  private fun installSafeAreaInsets() {
    val surfaceColor = Color.parseColor("#131315")
    window.decorView.setBackgroundColor(surfaceColor)
    val content = findViewById<View>(android.R.id.content) ?: return
    content.setBackgroundColor(surfaceColor)
    ViewCompat.setOnApplyWindowInsetsListener(content) { view, insets ->
      val bars = insets.getInsets(
        WindowInsetsCompat.Type.systemBars()
          or WindowInsetsCompat.Type.displayCutout()
          or WindowInsetsCompat.Type.ime(),
      )
      view.setPadding(bars.left, bars.top, bars.right, bars.bottom)
      WindowInsetsCompat.CONSUMED
    }
    ViewCompat.requestApplyInsets(content)
  }

  private fun requestSafeAreaInsets() {
    findViewById<View>(android.R.id.content)?.let { content ->
      ViewCompat.requestApplyInsets(content)
    }
  }

  /** Remove + re-add so the callback is the most recently registered (top of the LIFO stack). */
  private fun promoteBackBridge() {
    backCallback.remove()
    onBackPressedDispatcher.addCallback(this, backCallback)
  }

  private fun installStrictModeIfDebug() {
    if (!BuildConfig.DEBUG) {
      return
    }
    StrictMode.setThreadPolicy(
      StrictMode.ThreadPolicy.Builder()
        .detectNetwork()
        .detectAll()
        .penaltyLog()
        .build(),
    )
    StrictMode.setVmPolicy(
      StrictMode.VmPolicy.Builder().detectAll().penaltyLog().build(),
    )
  }
}
