package io.fracture.client.plugin

import android.Manifest
import android.app.Activity
import android.app.UiModeManager
import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.res.Configuration
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import android.os.Build
import android.os.PowerManager
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.ContextCompat
import androidx.appcompat.app.AppCompatActivity
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.Permission
import app.tauri.annotation.PermissionCallback
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import io.fracture.client.device.AndroidDeviceProfiles
import java.net.Inet4Address
import java.util.concurrent.Executors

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
  private companion object {
    const val NOTIFICATION_PROMPT_SHOWN = "notification_prompt_shown"
    val preferencesWorker = Executors.newSingleThreadExecutor { runnable ->
      Thread(runnable, "fracture-settings-prefs")
    }
  }

  private val preferences = activity.getSharedPreferences("fracture-settings", Context.MODE_PRIVATE)
  private var notificationPromptShown = preferences.getBoolean(NOTIFICATION_PROMPT_SHOWN, false)

  override fun onResume(activity: AppCompatActivity) {
    emitPermissionStatus()
  }

  @Command
  fun getPermissionStatus(invoke: Invoke) {
    activity.runOnUiThread { invoke.resolve(currentPermissionStatus()) }
  }

  @Suppress("DEPRECATION") // Inspect physical LANs even when a VPN or cellular owns the default route.
  @Command
  fun getLanIpv4(invoke: Invoke) {
    val manager = activity.getSystemService(ConnectivityManager::class.java)
    val ip = manager?.allNetworks.orEmpty().asSequence()
      .filter { network ->
        val caps = manager?.getNetworkCapabilities(network)
        caps != null && caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_VPN) &&
          (caps.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) ||
            caps.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET))
      }
      .flatMap { manager?.getLinkProperties(it)?.linkAddresses.orEmpty().asSequence() }
      .mapNotNull { it.address as? Inet4Address }
      .firstOrNull { !it.isLoopbackAddress && !it.isAnyLocalAddress }
      ?.hostAddress
    invoke.resolve(JSObject().apply { ip?.let { put("ip", it) } })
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
        activity.runOnUiThread { requestNotificationsPermission(invoke) }
      else -> launchSettingsAction(invoke, action)
    }
  }

  @PermissionCallback
  fun onPostNotificationResult(invoke: Invoke) {
    notificationPromptShown = true
    preferencesWorker.execute {
      if (!preferences.edit().putBoolean(NOTIFICATION_PROMPT_SHOWN, true).commit()) {
        android.util.Log.w("FractureSettings", "Could not save notification prompt state")
      }
      activity.runOnUiThread {
        emitPermissionStatus()
        invoke.resolve(
          openResult(
            if (notificationPermissionGranted()) AndroidSettingsIntents.OPENED_APP_NOTIFICATIONS
            else AndroidSettingsIntents.OPENED_NONE,
            fallbackUsed = false,
          ),
        )
      }
    }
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
    if (notificationPermissionGranted()) {
      invoke.resolve(
        openResult(AndroidSettingsIntents.OPENED_APP_NOTIFICATIONS, fallbackUsed = false),
      )
      return
    }
    if (notificationsPermanentlyDenied()) {
      launchSettingsAction(invoke, AndroidSettingsIntents.ACTION_APP_NOTIFICATIONS, fallback = true)
      return
    }
    requestPermissionForAlias("postNotification", invoke, "onPostNotificationResult")
  }

  private fun launchSettingsAction(invoke: Invoke, action: String, fallback: Boolean = false) {
    val chain =
      AndroidSettingsIntents.resolveSettingsIntentChain(
        action = action,
        state = SettingsIntentState(batteryExempt = isBatteryExempt()),
      )
    if (chain.isEmpty()) {
      invoke.reject("Unsupported settings action: $action")
      return
    }

    activity.runOnUiThread {
      var launchError: Exception? = null
      val selected = AndroidSettingsIntents.selectResolvable(chain) { step ->
        val intent = AndroidSettingsIntents.toIntent(activity.packageName, step.launch)
        try {
          // startActivity can succeed even if package visibility hides resolveActivity.
          activity.startActivity(intent)
          true
        } catch (error: ActivityNotFoundException) {
          launchError = error
          false
        } catch (error: SecurityException) {
          launchError = error
          false
        }
      }
      if (selected != null) {
        val (step, fallbackUsed) = selected
        invoke.resolve(openResult(step.opened, fallback || fallbackUsed))
      } else {
        invoke.reject(launchError?.let(::settingsLaunchErrorMessage)
          ?: "No app can handle this settings screen on this device")
      }
    }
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
    ret.put("notifications_permanently_denied", notificationsPermanentlyDenied())
    ret.put("can_install_packages", activity.packageManager.canRequestPackageInstalls())
    ret.put("installer_source", installerSource())
    return ret
  }

  private fun notificationPermissionGranted() =
    ContextCompat.checkSelfPermission(activity, Manifest.permission.POST_NOTIFICATIONS) ==
      PackageManager.PERMISSION_GRANTED

  private fun notificationsPermanentlyDenied() =
    Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU && notificationPromptShown &&
      !notificationPermissionGranted() &&
      !activity.shouldShowRequestPermissionRationale(Manifest.permission.POST_NOTIFICATIONS)

  @Suppress("DEPRECATION")
  private fun installerSource() = AndroidSettingsIntents.classifyInstallerSource {
    val manager = activity.packageManager
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
      manager.getInstallSourceInfo(activity.packageName).installingPackageName
    } else {
      manager.getInstallerPackageName(activity.packageName)
    }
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
