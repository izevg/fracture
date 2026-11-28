package io.fracture.client.plugin

/** What to do when the JS back stack returns `"unhandled"`. */
enum class BackFallback { WEBVIEW_HISTORY, BACKGROUND_APP }

object FractureBackBridge {
  const val LOG_TAG = "FractureBack"

  const val EVAL_JS =
    "(function(){try{var r=window.__fractureBack&&window.__fractureBack();" +
      "return (r==='handled')?'handled':'unhandled';}catch(e){return 'unhandled';}})()"

  fun consumeResult(raw: String?): Boolean {
    if (raw == null) {
      return false
    }
    val trimmed = raw.trim()
    val unquoted =
      if (trimmed.length >= 2 && trimmed.first() == '"' && trimmed.last() == '"') {
        trimmed.substring(1, trimmed.length - 1)
      } else {
        trimmed
      }
    return unquoted == "handled"
  }

  /** Fallback only after the bridge said "unhandled": webview history first, else background the app. */
  fun fallback(canGoBack: Boolean): BackFallback {
    return if (canGoBack) BackFallback.WEBVIEW_HISTORY else BackFallback.BACKGROUND_APP
  }
}
