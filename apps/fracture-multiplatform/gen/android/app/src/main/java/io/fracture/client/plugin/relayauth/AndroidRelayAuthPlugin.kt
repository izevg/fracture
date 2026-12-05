package io.fracture.client.plugin.relayauth

import android.app.Activity
import android.content.Intent
import android.webkit.CookieManager
import androidx.activity.result.ActivityResult
import app.tauri.annotation.ActivityCallback
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin

@InvokeArg
class RelayAuthLoginArgs {
    var login_url: String? = null
    var oauth_url: String? = null
}

/** Tauri mobile plugin launching [RelayAuthActivity] and clearing VK WebView cookies. */
@TauriPlugin
class AndroidRelayAuthPlugin(private val activity: Activity) : Plugin(activity) {

    @Command
    fun startVkLogin(invoke: Invoke) {
        val args = invoke.parseArgs(RelayAuthLoginArgs::class.java)
        val intent = Intent(activity, RelayAuthActivity::class.java).apply {
            putExtra(RelayAuthActivity.EXTRA_LOGIN_URL, args.login_url)
            putExtra(RelayAuthActivity.EXTRA_OAUTH_URL, args.oauth_url)
        }
        startActivityForResult(invoke, intent, "onVkAuthResult")
    }

    @ActivityCallback
    fun onVkAuthResult(invoke: Invoke, result: ActivityResult) {
        val data = result.data
        if (result.resultCode == Activity.RESULT_OK && data != null) {
            val token = data.getStringExtra(RelayAuthActivity.EXTRA_ACCESS_TOKEN).orEmpty()
            if (token.isNotEmpty()) {
                val payload = JSObject().apply {
                    put("access_token", token)
                    data.getStringExtra(RelayAuthActivity.EXTRA_USER_ID)?.let { put("user_id", it) }
                    if (data.hasExtra(RelayAuthActivity.EXTRA_EXPIRES_IN)) {
                        put("expires_in", data.getLongExtra(RelayAuthActivity.EXTRA_EXPIRES_IN, 0L))
                    }
                }
                invoke.resolve(payload)
                return
            }
        }
        val reason = data?.getStringExtra(RelayAuthActivity.EXTRA_ERROR)
            ?: "Авторизация отменена"
        invoke.reject(reason)
    }

    @Command
    fun clearVkCookies(invoke: Invoke) {
        activity.runOnUiThread {
            runCatching {
                val manager = CookieManager.getInstance()
                manager.removeAllCookies {
                    runCatching { manager.flush() }
                    invoke.resolve(JSObject().apply { put("cleared", true) })
                }
            }.onFailure { error ->
                invoke.reject(error.message ?: "Не удалось удалить файлы cookie авторизации")
            }
        }
    }
}
