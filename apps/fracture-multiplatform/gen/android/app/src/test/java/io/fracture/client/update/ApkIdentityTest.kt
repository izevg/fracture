package io.fracture.client.update

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ApkIdentityTest {
  private val installed = ApkIdentity("io.fracture.client", "1.2.1", 10201)
  private val candidate = ApkIdentity(installed.packageName, "1.2.2", 10202)

  @Test
  fun acceptsTheExactNewerRelease() {
    assertTrue(candidate.updates(installed, "1.2.2"))
  }

  @Test
  fun rejectsAnUnrelatedOrMismatchedPackage() {
    assertFalse(candidate.copy(packageName = "io.other.client").updates(installed, "1.2.2"))
    assertFalse(candidate.copy(versionName = "1.2.3").updates(installed, "1.2.2"))
    assertFalse(candidate.copy(versionName = null).updates(installed, "1.2.2"))
  }

  @Test
  fun rejectsTheSameOrOlderVersionCode() {
    assertFalse(candidate.copy(versionCode = 10201).updates(installed, "1.2.2"))
    assertFalse(candidate.copy(versionCode = 10200).updates(installed, "1.2.2"))
  }
}
