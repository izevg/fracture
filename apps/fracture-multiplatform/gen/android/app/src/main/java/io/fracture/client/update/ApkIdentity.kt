package io.fracture.client.update

internal data class ApkIdentity(val packageName: String, val versionName: String?, val versionCode: Long) {
  fun updates(installed: ApkIdentity, expectedVersion: String): Boolean =
    packageName == installed.packageName &&
      versionName == expectedVersion &&
      versionCode > installed.versionCode
}
