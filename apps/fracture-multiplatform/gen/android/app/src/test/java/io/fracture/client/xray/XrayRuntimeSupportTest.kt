package io.fracture.client.xray

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.io.File

class XrayRuntimeSupportTest {
    @get:Rule
    val tempDir = TemporaryFolder()

    @Test
    fun clearMphCacheArtifacts_removesExistingCacheFile() {
        val dir = tempDir.newFolder("xray")
        val cache = File(dir, XrayRuntimeSupport.MPH_CACHE_NAME)
        cache.writeText("stale-cache")

        XrayRuntimeSupport.clearMphCacheArtifacts(dir)

        assertFalse(cache.exists())
    }

    @Test
    fun clearMphCacheArtifacts_isNoOpWhenMissing() {
        val dir = tempDir.newFolder("xray-missing")

        XrayRuntimeSupport.clearMphCacheArtifacts(dir)

        assertFalse(File(dir, XrayRuntimeSupport.MPH_CACHE_NAME).exists())
    }

    @Test
    fun mustStopBeforeStart_whenPreviousSessionStillActive() {
        // Falsifies: second RunXrayFromJSON while sessionActive — in-process gVisor crash.
        assertTrue(XrayRuntimeSupport.mustStopBeforeStart(sessionActive = true))
        assertFalse(XrayRuntimeSupport.mustStopBeforeStart(sessionActive = false))
    }

    @Test
    fun mustStopBeforeStart_tableOverSessionAndProbe() {
        // A live probe core blocks a session start exactly like a live session core does.
        for (session in listOf(false, true)) {
            for (probe in listOf(false, true)) {
                assertEquals(
                    "session=$session probe=$probe",
                    session || probe,
                    XrayRuntimeSupport.mustStopBeforeStart(sessionActive = session, probeActive = probe),
                )
            }
        }
    }

    @Test
    fun probeActiveAfterStop_concreteRows() {
        // Stop confirmed: the probe is gone.
        assertFalse(XrayRuntimeSupport.probeActiveAfterStop(wasProbeActive = true, stopTimedOut = false))
        // Wait timed out: the core is still live and must keep blocking a session start.
        assertTrue(XrayRuntimeSupport.probeActiveAfterStop(wasProbeActive = true, stopTimedOut = true))
        // No probe was running: a session-stop timeout does not invent one.
        assertFalse(XrayRuntimeSupport.probeActiveAfterStop(wasProbeActive = false, stopTimedOut = true))
        assertFalse(XrayRuntimeSupport.probeActiveAfterStop(wasProbeActive = false, stopTimedOut = false))
    }

    @Test
    fun shouldRegisterControllers_onlyOncePerProcess() {
        // Falsifies: registerDialerController on every connect stacks protect hooks.
        assertTrue(XrayRuntimeSupport.shouldRegisterControllers(alreadyRegistered = false))
        assertFalse(XrayRuntimeSupport.shouldRegisterControllers(alreadyRegistered = true))
    }

    @Test
    fun resolveExclusiveTunFd_rejectsSharedVpnServiceFd() {
        try {
            XrayRuntimeSupport.resolveExclusiveTunFd(originalFd = 52, duplicatedFd = 52)
            throw AssertionError("shared VpnService fd must be rejected")
        } catch (error: IllegalArgumentException) {
            assertTrue(error.message!!.contains("dup"))
        }
    }

    @Test
    fun resolveExclusiveTunFd_acceptsDuplicatedFd() {
        assertEquals(53, XrayRuntimeSupport.resolveExclusiveTunFd(originalFd = 52, duplicatedFd = 53))
    }

    @Test
    fun protectAllowed_isFalseWhenVpnServiceUnbound() {
        // Falsifies: leftover Go goroutine calling protect() after onDestroy unbind.
        assertFalse(XrayRuntimeSupport.protectAllowed(serviceBound = false))
        assertTrue(XrayRuntimeSupport.protectAllowed(serviceBound = true))
    }

    @Test
    fun tunFdClear_isInvalidDescriptorSentinel() {
        assertEquals(-1, XrayRuntimeSupport.TUN_FD_CLEAR)
    }

    @Test
    fun staleOwnerStop_isNoOp() {
        val registry = XrayRuntimeSupport.OwnerRegistry()
        val first = registry.claim()
        val second = registry.claim()
        assertTrue(second > first)
        assertFalse(registry.release(first))
        assertTrue(registry.isCurrent(second))
        assertTrue(registry.release(second))
        assertFalse(registry.isCurrent(second))
        assertFalse(registry.isCurrent(0L))
    }
}
