package io.fracture.client.plugin

import android.Manifest
import android.app.Activity
import android.app.UiModeManager
import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.res.Configuration
import android.os.Build
import android.os.PowerManager
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.ContextCompat
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.Permission
import app.tauri.annotation.PermissionCallback
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import io.fracture.client.device.AndroidDeviceProfiles

@InvokeArg
class OpenSettingsArgs {
  var action: String? = null
}

@TauriPlugin(
  permissions = [
    Permission(
      strings = [Manifest.permission.POST_NOTIFICATIONS],
      alias = "postNotification",
    ),
  ],
)
class AndroidSettingsPlugin(private val activity: Activity) : Plugin(activity) {
  private var notificationPromptShown = false

  override fun onResume() {
    emitPermissionStatus()
  }

  @Command
  fun getPermissionStatus(invoke: Invoke) {
    invoke.resolve(currentPermissionStatus())
  }

  @Command
  fun getDeviceProfile(invoke: Invoke) {
    invoke.resolve(currentDeviceProfile())
  }

  @Command
  fun openSettings(invoke: Invoke) {
    val args = invoke.parseArgs(OpenSettingsArgs::class.java)
    val action = args.action ?: run {
      invoke.reject("Missing settings action")
      return
    }

    when (action) {
      "manual" -> invoke.reject("Open settings manually")
      AndroidSettingsIntents.ACTION_REQUEST_NOTIFICATIONS_PERMISSION ->
        requestNotificationsPermission(invoke)
      else -> launchSettingsAction(invoke, action)
    }
  }

  @PermissionCallback
  fun onPostNotificationResult(invoke: Invoke) {
    emitPermissionStatus()
    val granted =
      ContextCompat.checkSelfPermission(activity, Manifest.permission.POST_NOTIFICATIONS) ==
        PackageManager.PERMISSION_GRANTED
    invoke.resolve(
      openResult(
        if (granted) AndroidSettingsIntents.OPENED_APP_NOTIFICATIONS
        else AndroidSettingsIntents.OPENED_NONE,
        fallbackUsed = false,
      ),
    )
  }

  /**
   * Truthful result: `app_notifications` only when the runtime permission is (now) granted or
   * not needed; `none` when the system dialog cannot be shown (API < 33) or the user denied it —
   * after permanent denial the dialog is a no-op, so the UI must route to app notification settings.
   */
  private fun requestNotificationsPermission(invoke: Invoke) {
    if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) {
      invoke.resolve(openResult(AndroidSettingsIntents.OPENED_NONE, fallbackUsed = false))
      return
    }
    val granted =
      ContextCompat.checkSelfPermission(activity, Manifest.permission.POST_NOTIFICATIONS) ==
        PackageManager.PERMISSION_GRANTED
    if (granted) {
      invoke.resolve(
        openResult(AndroidSettingsIntents.OPENED_APP_NOTIFICATIONS, fallbackUsed = false),
      )
      return
    }
    if (
      !activity.shouldShowRequestPermissionRationale(Manifest.permission.POST_NOTIFICATIONS) &&
      notificationPromptShown
    ) {
      // Permanently denied: the dialog will not appear.
      invoke.resolve(openResult(AndroidSettingsIntents.OPENED_NONE, fallbackUsed = false))
      return
    }
    notificationPromptShown = true
    requestPermissionForAlias("postNotification", invoke, "onPostNotificationResult")
  }

  private fun launchSettingsAction(invoke: Invoke, action: String) {
    val chain =
      AndroidSettingsIntents.resolveSettingsIntentChain(
        action = action,
        state = SettingsIntentState(batteryExempt = isBatteryExempt()),
        sdk = Build.VERSION.SDK_INT,
      )
    if (chain.isEmpty()) {
      invoke.reject("Unsupported settings action: $action")
      return
    }

    activity.runOnUiThread {
      val selected =
        AndroidSettingsIntents.selectResolvable(chain) { step ->
          canResolve(AndroidSettingsIntents.toIntent(activity.packageName, step.launch))
        }
      if (selected == null) {
        invoke.reject("No app can handle this settings screen on this device")
        return@runOnUiThread
      }
      val (step, fallbackUsed) = selected
      try {
        startSettingsIntent(AndroidSettingsIntents.toIntent(activity.packageName, step.launch))
        invoke.resolve(openResult(step.opened, fallbackUsed))
      } catch (error: Exception) {
        invoke.reject(settingsLaunchErrorMessage(error))
      }
    }
  }

  private fun canResolve(intent: Intent): Boolean {
    return activity.packageManager.resolveActivity(intent, PackageManager.MATCH_DEFAULT_ONLY) != null
  }

  private fun startSettingsIntent(intent: Intent) {
    // Started from Activity — do not force FLAG_ACTIVITY_NEW_TASK (singleTask
    // MainActivity + NEW_TASK can produce broken task stacking on some OEMs).
    activity.startActivity(intent)
  }

  private fun settingsLaunchErrorMessage(error: Exception): String {
    return when (error) {
      is ActivityNotFoundException ->
        "No app can handle this settings screen on this device"
      is SecurityException ->
        "Android blocked opening this settings screen: ${error.message}"
      else -> error.message ?: error.toString()
    }
  }

  private fun emitPermissionStatus() {
    trigger("permissionStatusChanged", currentPermissionStatus())
  }

  private fun currentPermissionStatus(): JSObject {
    val ret = JSObject()
    ret.put("sdk_version", Build.VERSION.SDK_INT)
    ret.put(
      "notifications_enabled",
      NotificationManagerCompat.from(activity).areNotificationsEnabled(),
    )

    val powerManager = activity.getSystemService(Context.POWER_SERVICE) as PowerManager
    ret.put(
      "battery_optimization_ignored",
      powerManager.isIgnoringBatteryOptimizations(activity.packageName),
    )
    return ret
  }

  private fun currentDeviceProfile(): JSObject {
    val uiMode = activity.getSystemService(Context.UI_MODE_SERVICE) as? UiModeManager
    val uiModeType = uiMode?.currentModeType ?: Configuration.UI_MODE_TYPE_NORMAL
    val profile =
      AndroidDeviceProfiles.resolve(
        uiModeType = uiModeType,
        hasLeanback = activity.packageManager.hasSystemFeature(PackageManager.FEATURE_LEANBACK),
        hasTouchscreen =
          activity.packageManager.hasSystemFeature(PackageManager.FEATURE_TOUCHSCREEN),
        sdkInt = Build.VERSION.SDK_INT,
      )
    val ret = JSObject()
    ret.put("is_tv", profile.isTv)
    ret.put("has_touchscreen", profile.hasTouchscreen)
    ret.put("sdk_int", profile.sdkInt)
    return ret
  }

  private fun isBatteryExempt(): Boolean {
    val powerManager = activity.getSystemService(Context.POWER_SERVICE) as? PowerManager
    return powerManager?.isIgnoringBatteryOptimizations(activity.packageName) == true
  }

  private fun openResult(opened: String, fallbackUsed: Boolean): JSObject {
    val ret = JSObject()
    ret.put("opened", opened)
    ret.put("fallback_used", fallbackUsed)
    return ret
  }
}
