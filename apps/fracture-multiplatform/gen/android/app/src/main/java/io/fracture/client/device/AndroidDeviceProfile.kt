package io.fracture.client.device

data class AndroidDeviceProfile(
  val isTv: Boolean,
  val hasTouchscreen: Boolean,
  val sdkInt: Int,
)

object AndroidDeviceProfiles {
  /** [android.content.res.Configuration.UI_MODE_TYPE_TELEVISION] — numeric to stay JVM-testable. */
  const val UI_MODE_TYPE_TELEVISION = 4

  /** UI mode is authoritative; leanback alone (touch-capable tablets/phones may declare it) is not enough. */
  fun resolve(
    uiModeType: Int,
    hasLeanback: Boolean,
    hasTouchscreen: Boolean,
    sdkInt: Int,
  ): AndroidDeviceProfile {
    return AndroidDeviceProfile(
      isTv = uiModeType == UI_MODE_TYPE_TELEVISION || (hasLeanback && !hasTouchscreen),
      hasTouchscreen = hasTouchscreen,
      sdkInt = sdkInt,
    )
  }
}
