package io.fracture.client.device

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class AndroidDeviceProfileTest {
  @Test
  fun televisionUiMode_isTv() {
    val profile =
      AndroidDeviceProfiles.resolve(
        uiModeType = AndroidDeviceProfiles.UI_MODE_TYPE_TELEVISION,
        hasLeanback = false,
        hasTouchscreen = false,
        sdkInt = 31,
      )
    assertTrue(profile.isTv)
    assertFalse(profile.hasTouchscreen)
    assertEquals(31, profile.sdkInt)
  }

  @Test
  fun leanbackWithoutTouchscreen_isTvOnNormalUiMode() {
    val profile =
      AndroidDeviceProfiles.resolve(
        uiModeType = 1,
        hasLeanback = true,
        hasTouchscreen = false,
        sdkInt = 33,
      )
    assertTrue(profile.isTv)
  }

  @Test
  fun leanbackWithTouchscreen_isNotTv() {
    val profile =
      AndroidDeviceProfiles.resolve(
        uiModeType = 1,
        hasLeanback = true,
        hasTouchscreen = true,
        sdkInt = 33,
      )
    assertFalse(profile.isTv)
    assertTrue(profile.hasTouchscreen)
  }

  @Test
  fun phone_isNotTv() {
    val profile =
      AndroidDeviceProfiles.resolve(
        uiModeType = 1,
        hasLeanback = false,
        hasTouchscreen = true,
        sdkInt = 28,
      )
    assertFalse(profile.isTv)
    assertTrue(profile.hasTouchscreen)
    assertEquals(28, profile.sdkInt)
  }
}
