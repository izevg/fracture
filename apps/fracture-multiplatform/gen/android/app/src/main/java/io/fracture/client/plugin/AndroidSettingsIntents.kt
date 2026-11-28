package io.fracture.client.plugin

import android.content.Intent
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
  const val ACTION_REQUEST_NOTIFICATIONS_PERMISSION = "request_notifications_permission"

  const val OPENED_APP_NOTIFICATIONS = "app_notifications"
  const val OPENED_APP_DETAILS = "app_details"
  const val OPENED_BATTERY_REQUEST = "battery_request"
  const val OPENED_VPN_SETTINGS = "vpn_settings"
  const val OPENED_SYSTEM_SETTINGS = "system_settings"

  /** Nothing was opened (permission dialog unavailable or permanently denied). */
  const val OPENED_NONE = "none"

  const val SYSTEM_APPLICATION_DETAILS_SETTINGS = "android.settings.APPLICATION_DETAILS_SETTINGS"
  const val SYSTEM_APP_NOTIFICATION_SETTINGS = "android.settings.APP_NOTIFICATION_SETTINGS"
  const val SYSTEM_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS =
    "android.settings.REQUEST_IGNORE_BATTERY_OPTIMIZATIONS"
  /** [Settings.ACTION_VPN_SETTINGS] (API 24+). */
  const val SYSTEM_VPN_SETTINGS = "android.settings.VPN_SETTINGS"

  /** Pre-N alias, tried only when [SYSTEM_VPN_SETTINGS] does not resolve. */
  const val SYSTEM_VPN_SETTINGS_LEGACY = "android.net.vpn.SETTINGS"
  const val SYSTEM_SETTINGS = "android.settings.SETTINGS"

  /** API 26 — first release of [Settings.ACTION_APP_NOTIFICATION_SETTINGS]. */
  const val APP_NOTIFICATION_SETTINGS_MIN_SDK = 26

  fun resolveSettingsIntentChain(
    action: String,
    state: SettingsIntentState,
    sdk: Int,
  ): List<SettingsIntentStep> {
    val primary = primaryStep(action, state, sdk) ?: return emptyList()
    val chain = ArrayList<SettingsIntentStep>(4)
    chain.add(primary)
    if (action == ACTION_VPN_SETTINGS) {
      chain.add(vpnLegacyStep())
    }
    if (primary.opened != OPENED_APP_DETAILS) {
      chain.add(appDetailsStep())
    }
    if (primary.opened != OPENED_SYSTEM_SETTINGS) {
      chain.add(systemSettingsStep())
    }
    return chain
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

  private fun primaryStep(
    action: String,
    state: SettingsIntentState,
    sdk: Int,
  ): SettingsIntentStep? {
    return when (action) {
      ACTION_APP_DETAILS -> appDetailsStep()
      ACTION_APP_NOTIFICATIONS ->
        if (sdk >= APP_NOTIFICATION_SETTINGS_MIN_SDK) {
          SettingsIntentStep(
            opened = OPENED_APP_NOTIFICATIONS,
            launch =
              AndroidSettingsLaunch(
                action = SYSTEM_APP_NOTIFICATION_SETTINGS,
                extraAppPackage = true,
              ),
          )
        } else {
          appDetailsStep()
        }
      ACTION_BATTERY_OPTIMIZATION_REQUEST,
      ACTION_BATTERY_OPTIMIZATION_SETTINGS,
      ->
        if (state.batteryExempt) {
          appDetailsStep()
        } else {
          SettingsIntentStep(
            opened = OPENED_BATTERY_REQUEST,
            launch =
              AndroidSettingsLaunch(
                action = SYSTEM_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS,
                packageData = true,
              ),
          )
        }
      ACTION_VPN_SETTINGS ->
        SettingsIntentStep(
          opened = OPENED_VPN_SETTINGS,
          launch = AndroidSettingsLaunch(action = SYSTEM_VPN_SETTINGS),
        )
      else -> null
    }
  }

  private fun vpnLegacyStep(): SettingsIntentStep {
    return SettingsIntentStep(
      opened = OPENED_VPN_SETTINGS,
      launch = AndroidSettingsLaunch(action = SYSTEM_VPN_SETTINGS_LEGACY),
    )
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
