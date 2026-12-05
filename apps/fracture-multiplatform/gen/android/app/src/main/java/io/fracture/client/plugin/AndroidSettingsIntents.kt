package io.fracture.client.plugin

import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.provider.Settings

/**
 * Pure settings-launch plan. Unit-tested without Robolectric; converted to [Intent] on device.
 *
 * System action strings mirror [Settings] constants so JVM unit tests never touch android.jar stubs.
 */
data class AndroidSettingsLaunch(
  val action: String,
  val packageData: Boolean = false,
  val extraAppPackage: Boolean = false,
)

data class SettingsIntentState(
  val batteryExempt: Boolean,
)

data class SettingsIntentStep(
  val opened: String,
  val launch: AndroidSettingsLaunch,
)

/**
 * Intent factory for Android system settings screens used by Fracture.
 */
object AndroidSettingsIntents {
  const val ACTION_APP_DETAILS = "app_details"
  const val ACTION_APP_NOTIFICATIONS = "app_notifications"
  const val ACTION_BATTERY_OPTIMIZATION_REQUEST = "battery_optimization_request"
  const val ACTION_BATTERY_OPTIMIZATION_SETTINGS = "battery_optimization_settings"
  const val ACTION_VPN_SETTINGS = "vpn_settings"
  const val ACTION_INSTALL_UNKNOWN_APPS = "install_unknown_apps"
  const val ACTION_REQUEST_NOTIFICATIONS_PERMISSION = "request_notifications_permission"

  const val OPENED_APP_NOTIFICATIONS = "app_notifications"
  const val OPENED_APP_DETAILS = "app_details"
  const val OPENED_BATTERY_REQUEST = "battery_request"
  const val OPENED_BATTERY_SETTINGS = "battery_settings"
  const val OPENED_INSTALL_UNKNOWN_APPS = "install_unknown_apps"
  const val OPENED_VPN_SETTINGS = "vpn_settings"
  const val OPENED_SYSTEM_SETTINGS = "system_settings"

  /** Nothing was opened (permission dialog unavailable or permanently denied). */
  const val OPENED_NONE = "none"

  const val SYSTEM_APPLICATION_DETAILS_SETTINGS = "android.settings.APPLICATION_DETAILS_SETTINGS"
  const val SYSTEM_APP_NOTIFICATION_SETTINGS = "android.settings.APP_NOTIFICATION_SETTINGS"
  const val SYSTEM_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS =
    "android.settings.REQUEST_IGNORE_BATTERY_OPTIMIZATIONS"
  const val SYSTEM_IGNORE_BATTERY_OPTIMIZATION_SETTINGS =
    Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS
  const val SYSTEM_MANAGE_UNKNOWN_APP_SOURCES = Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES
  /** [Settings.ACTION_VPN_SETTINGS] (API 24+). */
  const val SYSTEM_VPN_SETTINGS = "android.settings.VPN_SETTINGS"

  /** Pre-N alias, tried only when [SYSTEM_VPN_SETTINGS] does not resolve. */
  const val SYSTEM_VPN_SETTINGS_LEGACY = "android.net.vpn.SETTINGS"
  const val SYSTEM_SETTINGS = "android.settings.SETTINGS"

  fun resolveSettingsIntentChain(
    action: String,
    state: SettingsIntentState,
  ): List<SettingsIntentStep> {
    val appDetails = appDetailsStep()
    val systemSettings = systemSettingsStep()
    val batterySettings = SettingsIntentStep(
      OPENED_BATTERY_SETTINGS,
      AndroidSettingsLaunch(SYSTEM_IGNORE_BATTERY_OPTIMIZATION_SETTINGS),
    )
    return when (action) {
      ACTION_APP_DETAILS -> listOf(appDetails, systemSettings)
      ACTION_APP_NOTIFICATIONS -> listOf(
        SettingsIntentStep(
          OPENED_APP_NOTIFICATIONS,
          AndroidSettingsLaunch(SYSTEM_APP_NOTIFICATION_SETTINGS, extraAppPackage = true),
        ),
        appDetails, systemSettings,
      )
      ACTION_BATTERY_OPTIMIZATION_SETTINGS -> listOf(batterySettings, appDetails)
      ACTION_BATTERY_OPTIMIZATION_REQUEST ->
        if (state.batteryExempt) {
          listOf(batterySettings, appDetails)
        } else {
          listOf(
            SettingsIntentStep(
              OPENED_BATTERY_REQUEST,
              AndroidSettingsLaunch(SYSTEM_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS, packageData = true),
            ),
            batterySettings, appDetails,
          )
        }
      ACTION_INSTALL_UNKNOWN_APPS -> listOf(
        SettingsIntentStep(
          OPENED_INSTALL_UNKNOWN_APPS,
          AndroidSettingsLaunch(SYSTEM_MANAGE_UNKNOWN_APP_SOURCES, packageData = true),
        ),
        appDetails,
      )
      ACTION_VPN_SETTINGS -> listOf(
        SettingsIntentStep(OPENED_VPN_SETTINGS, AndroidSettingsLaunch(SYSTEM_VPN_SETTINGS)),
        SettingsIntentStep(OPENED_VPN_SETTINGS, AndroidSettingsLaunch(SYSTEM_VPN_SETTINGS_LEGACY)),
        appDetails, systemSettings,
      )
      else -> emptyList()
    }
  }

  fun classifyInstallerSource(installerPackage: () -> String?): String = try {
    if (installerPackage() == "com.android.vending") "play_store" else "sideload"
  } catch (_: PackageManager.NameNotFoundException) {
    "unknown"
  } catch (_: SecurityException) {
    "unknown"
  } catch (_: IllegalArgumentException) {
    "unknown"
  }

  fun selectResolvable(
    chain: List<SettingsIntentStep>,
    canResolve: (SettingsIntentStep) -> Boolean,
  ): Pair<SettingsIntentStep, Boolean>? {
    chain.forEachIndexed { index, step ->
      if (canResolve(step)) {
        return step to (index > 0)
      }
    }
    return null
  }

  fun toIntent(packageName: String, launch: AndroidSettingsLaunch): Intent {
    return Intent(launch.action).apply {
      if (launch.packageData) {
        data = Uri.parse("package:$packageName")
      }
      if (launch.extraAppPackage) {
        putExtra(Settings.EXTRA_APP_PACKAGE, packageName)
      }
    }
  }

  private fun appDetailsStep(): SettingsIntentStep {
    return SettingsIntentStep(
      opened = OPENED_APP_DETAILS,
      launch =
        AndroidSettingsLaunch(
          action = SYSTEM_APPLICATION_DETAILS_SETTINGS,
          packageData = true,
        ),
    )
  }

  private fun systemSettingsStep(): SettingsIntentStep {
    return SettingsIntentStep(
      opened = OPENED_SYSTEM_SETTINGS,
      launch = AndroidSettingsLaunch(action = SYSTEM_SETTINGS),
    )
  }
}
