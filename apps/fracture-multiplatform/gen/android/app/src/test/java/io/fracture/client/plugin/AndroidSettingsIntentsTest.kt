package io.fracture.client.plugin

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class AndroidSettingsIntentsTest {
  private fun chain(action: String, exempt: Boolean = false) =
    AndroidSettingsIntents.resolveSettingsIntentChain(action, SettingsIntentState(exempt))

  @Test
  fun notificationsOpenAppSettingsWithPackageExtra() {
    val steps = chain("app_notifications")

    assertEquals(listOf("app_notifications", "app_details", "system_settings"), steps.map { it.opened })
    assertEquals("android.settings.APP_NOTIFICATION_SETTINGS", steps.first().launch.action)
    assertTrue(steps.first().launch.extraAppPackage)
  }

  @Test
  fun batteryRequestFallsBackToBatteryListThenAppDetails() {
    val steps = chain("battery_optimization_request")

    assertEquals(listOf("battery_request", "battery_settings", "app_details"), steps.map { it.opened })
    assertEquals("android.settings.REQUEST_IGNORE_BATTERY_OPTIMIZATIONS", steps.first().launch.action)
    assertTrue(steps.first().launch.packageData)
    assertEquals("android.settings.IGNORE_BATTERY_OPTIMIZATION_SETTINGS", steps[1].launch.action)
    assertFalse(steps[1].launch.packageData)
  }

  @Test
  fun batteryRequestSkipsDialogWhenAlreadyExempt() {
    val steps = chain("battery_optimization_request", exempt = true)

    assertEquals(listOf("battery_settings", "app_details"), steps.map { it.opened })
  }

  @Test
  fun batterySettingsOpenListRegardlessOfExemption() {
    for (exempt in listOf(false, true)) {
      val steps = chain("battery_optimization_settings", exempt)

      assertEquals(listOf("battery_settings", "app_details"), steps.map { it.opened })
      assertEquals("android.settings.IGNORE_BATTERY_OPTIMIZATION_SETTINGS", steps.first().launch.action)
    }
  }

  @Test
  fun unknownSourcesOpenPerAppSettingWithAppDetailsFallback() {
    val steps = chain("install_unknown_apps")

    assertEquals(listOf("install_unknown_apps", "app_details"), steps.map { it.opened })
    assertEquals("android.settings.MANAGE_UNKNOWN_APP_SOURCES", steps.first().launch.action)
    assertTrue(steps.first().launch.packageData)
    assertEquals("android.settings.APPLICATION_DETAILS_SETTINGS", steps.last().launch.action)
    assertTrue(steps.last().launch.packageData)
  }

  @Test
  fun vpnTriesModernAndLegacyActionsThenFallsBack() {
    val steps = chain("vpn_settings")

    assertEquals(listOf("vpn_settings", "vpn_settings", "app_details", "system_settings"), steps.map { it.opened })
    assertEquals("android.settings.VPN_SETTINGS", steps[0].launch.action)
    assertEquals("android.net.vpn.SETTINGS", steps[1].launch.action)
  }

  @Test
  fun appDetailsFallsBackToSystemSettings() {
    assertEquals(listOf("app_details", "system_settings"), chain("app_details").map { it.opened })
  }

  @Test
  fun runtimeNotificationsAndManualActionsHaveNoSettingsIntent() {
    assertTrue(chain("request_notifications_permission").isEmpty())
    assertTrue(chain("manual").isEmpty())
  }

  @Test
  fun launchSkipsUnavailablePrimaryAndReportsFallback() {
    val steps = chain("battery_optimization_request")
    val result = AndroidSettingsIntents.selectResolvable(steps) { it.opened != "battery_request" }

    assertEquals("battery_settings", result?.first?.opened)
    assertEquals(true, result?.second)
  }

  @Test
  fun launchPrefersPrimaryAndReturnsNullWhenNoneCanOpen() {
    val steps = chain("install_unknown_apps")
    assertEquals(steps.first() to false, AndroidSettingsIntents.selectResolvable(steps) { true })
    assertNull(AndroidSettingsIntents.selectResolvable(steps) { false })
  }

  @Test
  fun installerSourceDistinguishesPlaySideloadAndUnavailableLookup() {
    assertEquals("play_store", AndroidSettingsIntents.classifyInstallerSource { "com.android.vending" })
    assertEquals("sideload", AndroidSettingsIntents.classifyInstallerSource { "com.android.packageinstaller" })
    assertEquals("sideload", AndroidSettingsIntents.classifyInstallerSource { null })
    assertEquals("unknown", AndroidSettingsIntents.classifyInstallerSource { throw SecurityException() })
  }
}
