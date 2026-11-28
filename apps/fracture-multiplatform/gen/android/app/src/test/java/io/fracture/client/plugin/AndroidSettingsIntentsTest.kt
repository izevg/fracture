package io.fracture.client.plugin

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class AndroidSettingsIntentsTest {
  private val notExempt = SettingsIntentState(batteryExempt = false)
  private val exempt = SettingsIntentState(batteryExempt = true)

  @Test
  fun notifications_sdk33_primaryIsAppNotificationsThenDetailsThenSystem() {
    val chain =
      AndroidSettingsIntents.resolveSettingsIntentChain(
        action = AndroidSettingsIntents.ACTION_APP_NOTIFICATIONS,
        state = notExempt,
        sdk = 33,
      )
    assertEquals(
      listOf(
        AndroidSettingsIntents.OPENED_APP_NOTIFICATIONS,
        AndroidSettingsIntents.OPENED_APP_DETAILS,
        AndroidSettingsIntents.OPENED_SYSTEM_SETTINGS,
      ),
      chain.map { it.opened },
    )
    assertEquals(
      AndroidSettingsIntents.SYSTEM_APP_NOTIFICATION_SETTINGS,
      chain[0].launch.action,
    )
    assertTrue(chain[0].launch.extraAppPackage)
  }

  @Test
  fun notifications_sdk28_samePrimaryAsSdk33() {
    val chain28 =
      AndroidSettingsIntents.resolveSettingsIntentChain(
        action = AndroidSettingsIntents.ACTION_APP_NOTIFICATIONS,
        state = notExempt,
        sdk = 28,
      )
    val chain33 =
      AndroidSettingsIntents.resolveSettingsIntentChain(
        action = AndroidSettingsIntents.ACTION_APP_NOTIFICATIONS,
        state = notExempt,
        sdk = 33,
      )
    assertEquals(chain33.map { it.opened }, chain28.map { it.opened })
    assertEquals(chain33[0].launch.action, chain28[0].launch.action)
  }

  @Test
  fun battery_notExempt_requestsIgnoreThenDetailsThenSystem() {
    val chain =
      AndroidSettingsIntents.resolveSettingsIntentChain(
        action = AndroidSettingsIntents.ACTION_BATTERY_OPTIMIZATION_REQUEST,
        state = notExempt,
        sdk = 33,
      )
    assertEquals(
      listOf(
        AndroidSettingsIntents.OPENED_BATTERY_REQUEST,
        AndroidSettingsIntents.OPENED_APP_DETAILS,
        AndroidSettingsIntents.OPENED_SYSTEM_SETTINGS,
      ),
      chain.map { it.opened },
    )
    assertEquals(
      AndroidSettingsIntents.SYSTEM_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS,
      chain[0].launch.action,
    )
    assertTrue(chain[0].launch.packageData)
  }

  @Test
  fun battery_exempt_opensAppDetailsNeverGenericList() {
    val chain =
      AndroidSettingsIntents.resolveSettingsIntentChain(
        action = AndroidSettingsIntents.ACTION_BATTERY_OPTIMIZATION_REQUEST,
        state = exempt,
        sdk = 28,
      )
    assertEquals(
      listOf(
        AndroidSettingsIntents.OPENED_APP_DETAILS,
        AndroidSettingsIntents.OPENED_SYSTEM_SETTINGS,
      ),
      chain.map { it.opened },
    )
    assertEquals(
      AndroidSettingsIntents.SYSTEM_APPLICATION_DETAILS_SETTINGS,
      chain[0].launch.action,
    )
    assertTrue(chain[0].launch.packageData)
    assertFalse(
      chain.any {
        it.launch.action == "android.settings.IGNORE_BATTERY_OPTIMIZATION_SETTINGS"
      },
    )
  }

  @Test
  fun batterySettingsAction_followsSameExemptRule() {
    val chain =
      AndroidSettingsIntents.resolveSettingsIntentChain(
        action = AndroidSettingsIntents.ACTION_BATTERY_OPTIMIZATION_SETTINGS,
        state = exempt,
        sdk = 33,
      )
    assertEquals(AndroidSettingsIntents.OPENED_APP_DETAILS, chain[0].opened)
  }

  @Test
  fun vpn_usesVpnSettingsActionThenLegacyAliasThenFallback() {
    val chain =
      AndroidSettingsIntents.resolveSettingsIntentChain(
        action = AndroidSettingsIntents.ACTION_VPN_SETTINGS,
        state = notExempt,
        sdk = 31,
      )
    assertEquals(
      listOf(
        AndroidSettingsIntents.OPENED_VPN_SETTINGS,
        AndroidSettingsIntents.OPENED_VPN_SETTINGS,
        AndroidSettingsIntents.OPENED_APP_DETAILS,
        AndroidSettingsIntents.OPENED_SYSTEM_SETTINGS,
      ),
      chain.map { it.opened },
    )
    assertEquals("android.settings.VPN_SETTINGS", chain[0].launch.action)
    assertEquals("android.net.vpn.SETTINGS", chain[1].launch.action)
  }

  @Test
  fun vpn_legacyAliasUsedOnlyWhenPrimaryDoesNotResolve() {
    val chain =
      AndroidSettingsIntents.resolveSettingsIntentChain(
        action = AndroidSettingsIntents.ACTION_VPN_SETTINGS,
        state = notExempt,
        sdk = 31,
      )
    val primaryOk = AndroidSettingsIntents.selectResolvable(chain) { true }!!
    assertEquals(AndroidSettingsIntents.SYSTEM_VPN_SETTINGS, primaryOk.first.launch.action)
    assertFalse(primaryOk.second)
    val legacyOnly =
      AndroidSettingsIntents.selectResolvable(chain) {
        it.launch.action == AndroidSettingsIntents.SYSTEM_VPN_SETTINGS_LEGACY
      }!!
    assertEquals(AndroidSettingsIntents.SYSTEM_VPN_SETTINGS_LEGACY, legacyOnly.first.launch.action)
  }

  @Test
  fun appDetails_fallsBackToSystemSettings() {
    val chain =
      AndroidSettingsIntents.resolveSettingsIntentChain(
        action = AndroidSettingsIntents.ACTION_APP_DETAILS,
        state = notExempt,
        sdk = 33,
      )
    assertEquals(
      listOf(
        AndroidSettingsIntents.OPENED_APP_DETAILS,
        AndroidSettingsIntents.OPENED_SYSTEM_SETTINGS,
      ),
      chain.map { it.opened },
    )
  }

  @Test
  fun requestNotificationsPermission_isNotAnIntentChain() {
    val chain =
      AndroidSettingsIntents.resolveSettingsIntentChain(
        action = AndroidSettingsIntents.ACTION_REQUEST_NOTIFICATIONS_PERMISSION,
        state = notExempt,
        sdk = 33,
      )
    assertTrue(chain.isEmpty())
  }

  @Test
  fun unknownAction_returnsEmptyChain() {
    val chain =
      AndroidSettingsIntents.resolveSettingsIntentChain(
        action = "manual",
        state = notExempt,
        sdk = 33,
      )
    assertTrue(chain.isEmpty())
  }

  @Test
  fun selectResolvable_missingPrimaryUsesAppDetailsFallback() {
    val chain =
      AndroidSettingsIntents.resolveSettingsIntentChain(
        action = AndroidSettingsIntents.ACTION_APP_NOTIFICATIONS,
        state = notExempt,
        sdk = 33,
      )
    val selected =
      AndroidSettingsIntents.selectResolvable(chain) { step ->
        step.opened == AndroidSettingsIntents.OPENED_APP_DETAILS
      }
    assertEquals(AndroidSettingsIntents.OPENED_APP_DETAILS, selected!!.first.opened)
    assertTrue(selected.second)
  }

  @Test
  fun selectResolvable_missingPrimaryAndDetailsUsesSystemSettings() {
    val chain =
      AndroidSettingsIntents.resolveSettingsIntentChain(
        action = AndroidSettingsIntents.ACTION_VPN_SETTINGS,
        state = notExempt,
        sdk = 28,
      )
    val selected =
      AndroidSettingsIntents.selectResolvable(chain) { step ->
        step.opened == AndroidSettingsIntents.OPENED_SYSTEM_SETTINGS
      }
    assertEquals(AndroidSettingsIntents.OPENED_SYSTEM_SETTINGS, selected!!.first.opened)
    assertTrue(selected.second)
  }

  @Test
  fun selectResolvable_primaryResolvesWithoutFallback() {
    val chain =
      AndroidSettingsIntents.resolveSettingsIntentChain(
        action = AndroidSettingsIntents.ACTION_VPN_SETTINGS,
        state = notExempt,
        sdk = 33,
      )
    val selected = AndroidSettingsIntents.selectResolvable(chain) { true }
    assertEquals(AndroidSettingsIntents.OPENED_VPN_SETTINGS, selected!!.first.opened)
    assertFalse(selected.second)
  }

  @Test
  fun selectResolvable_noneResolvable_returnsNull() {
    val chain =
      AndroidSettingsIntents.resolveSettingsIntentChain(
        action = AndroidSettingsIntents.ACTION_APP_DETAILS,
        state = notExempt,
        sdk = 33,
      )
    assertNull(AndroidSettingsIntents.selectResolvable(chain) { false })
  }
}
