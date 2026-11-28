package io.fracture.client

import android.os.Bundle
import android.os.StrictMode
import android.util.Log
import android.webkit.WebView
import androidx.activity.OnBackPressedCallback
import androidx.activity.enableEdgeToEdge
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
    enableEdgeToEdge()
    super.onCreate(savedInstanceState)
    promoteBackBridge()
  }

  override fun onWebViewCreate(webView: WebView) {
    super.onWebViewCreate(webView)
    fractureWebView = webView
    promoteBackBridge()
  }

  override fun onResume() {
    super.onResume()
    promoteBackBridge()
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
