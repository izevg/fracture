package io.fracture.client

import android.content.SharedPreferences
import io.fracture.client.core.ReconnectPolicy
import io.fracture.client.vpn.store.VpnStatusStore
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

/**
 * Service-level retry-cap path without instantiating [FractureVpnService]
 * (VpnService + Handler/Looper are too Android-heavy for plain JUnit).
 *
 * Exercises the same decision seam the service calls on failed auto-reconnect
 * establish (`userInitiated=false`) plus the store side-effects of
 * `terminateReconnectAttempts` / retry status updates.
 *
 * Falsifies: infinite retry, never clearing desire after N=3.
 */
class FractureVpnServiceRetryCapTest {
    private lateinit var prefs: ImmediateSharedPreferences

    @Before
    fun setUp() {
        prefs = ImmediateSharedPreferences()
        VpnStatusStore.resetForTests(prefs)
    }

    @After
    fun tearDown() {
        VpnStatusStore.resetForTests(null)
    }

    @Test
    fun failedAutoReconnect_hitsRetryCap_disconnectsAndClearsDesired() {
        // Arrange — desire persisted, service in reconnecting (auto path)
        val configJson = "/data/session/spec.json"
        VpnStatusStore.persistDesiredConnection(configJson)
        VpnStatusStore.update(
            state = VpnStatusStore.State.RECONNECTING,
            message = "Восстанавливаем VPN-подключение",
            listening = false,
        )
        assertTrue(VpnStatusStore.isReconnectDesired())

        var reconnectAttempts = 0
        val scheduledDelays = mutableListOf<Long>()

        // Act — three failed auto-establish attempts (same as service loop)
        repeat(ReconnectPolicy.MAX_ATTEMPTS) {
            reconnectAttempts = applyFailedAutoEstablish(reconnectAttempts, scheduledDelays)
        }

        // Assert — give-up: disconnected + clearDesired (no more auto-retry fuel)
        val status = VpnStatusStore.current()
        assertEquals(VpnStatusStore.State.DISCONNECTED, status.state)
        assertEquals(ReconnectPolicy.GIVE_UP_MESSAGE, status.message)
        assertFalse(
            "clearDesired must run on retry cap so isReconnectDesired is false",
            VpnStatusStore.isReconnectDesired(),
        )
        assertEquals(
            "only attempts before the cap should schedule backoff",
            listOf(2_500L, 5_000L),
            scheduledDelays,
        )
        assertEquals(
            "terminateReconnectAttempts resets the in-memory counter",
            0,
            reconnectAttempts,
        )
    }

    @Test
    fun failedAutoReconnect_beforeCap_keepsDesiredAndSchedulesRetry() {
        // Arrange
        VpnStatusStore.persistDesiredConnection("/data/session/spec.json")
        VpnStatusStore.update(
            state = VpnStatusStore.State.RECONNECTING,
            message = "Восстанавливаем VPN-подключение",
            listening = false,
        )
        val scheduledDelays = mutableListOf<Long>()

        // Act — first failure only
        val attempts = applyFailedAutoEstablish(previousAttempts = 0, scheduledDelays)

        // Assert — still fuel for auto-reconnect; not disconnected
        assertEquals(1, attempts)
        assertEquals(listOf(2_500L), scheduledDelays)
        assertTrue(VpnStatusStore.isReconnectDesired())
        assertEquals(VpnStatusStore.State.RECONNECTING, VpnStatusStore.current().state)
        assertTrue(
            VpnStatusStore.current().message!!.contains("повтор через 2с"),
        )
    }

    @Test
    fun failedAutoReconnect_neverSchedulesBeyondRetryCap() {
        // Arrange
        VpnStatusStore.persistDesiredConnection("/data/session/spec.json")
        var reconnectAttempts = 0
        val scheduledDelays = mutableListOf<Long>()

        // Act — keep failing while desire remains (service gates on isReconnectDesired)
        var safety = 0
        while (VpnStatusStore.isReconnectDesired() && safety < 10) {
            reconnectAttempts = applyFailedAutoEstablish(reconnectAttempts, scheduledDelays)
            safety += 1
        }

        // Assert — loop must terminate at cap; no infinite schedule/retry fuel
        assertTrue("retry loop must terminate within safety bound", safety < 10)
        assertEquals(ReconnectPolicy.MAX_ATTEMPTS - 1, scheduledDelays.size)
        assertFalse(VpnStatusStore.isReconnectDesired())
        assertEquals(VpnStatusStore.State.DISCONNECTED, VpnStatusStore.current().state)
        assertEquals(0, reconnectAttempts)
    }

    /**
     * Mirrors [FractureVpnService.armReconnectTimeout]: always cancel + re-arm on progress.
     * Falsifies: arm-once lets timeout fire while scheduleReconnect is still pending
     * and MAX_ATTEMPTS is not exhausted.
     */
    @Test
    fun reconnectTimeout_reArmsOnSchedule_pendingRetryNotKilledEarly() {
        // Arrange — desire + reconnecting (network-lost path)
        VpnStatusStore.persistDesiredConnection("/data/session/spec.json")
        VpnStatusStore.update(
            state = VpnStatusStore.State.RECONNECTING,
            message = "Сеть недоступна, ожидаем восстановление",
            listening = false,
        )

        var timeoutArmedAt = 0L
        var now = 0L
        fun armReconnectTimeout() {
            // Service fix: always re-arm (never early-return when already armed)
            timeoutArmedAt = now
        }
        fun timeoutWouldFire(): Boolean =
            ReconnectPolicy.isNoProgressTimeoutExpired(timeoutArmedAt, now)

        // Act — network lost arms watchdog
        armReconnectTimeout()

        // Late validated network: schedule reconnect (progress) near the old deadline
        now = 28_000L
        val scheduledDelays = mutableListOf<Long>()
        val attempts = applyFailedAutoEstablish(previousAttempts = 0, scheduledDelays)
        armReconnectTimeout() // scheduleReconnect seam

        // Assert — at former absolute T=30s the re-armed watchdog must not fire
        now = 30_000L
        assertFalse(
            "timeout must not terminate while retry is pending and attempts remain",
            timeoutWouldFire(),
        )
        assertEquals(1, attempts)
        assertEquals(listOf(2_500L), scheduledDelays)
        assertTrue(VpnStatusStore.isReconnectDesired())
        assertEquals(VpnStatusStore.State.RECONNECTING, VpnStatusStore.current().state)

        // Still expires after a full no-progress window from last progress
        now = 28_000L + ReconnectPolicy.TIMEOUT_MS
        assertTrue(timeoutWouldFire())
    }

    /**
     * Mirrors [FractureVpnService] failed-establish auto-reconnect branch:
     * [ReconnectPolicy.decideFailedAutoEstablish] then either schedule retry
     * status or [VpnStatusStore.markReconnectGaveUp] (clears desired + DISCONNECTED).
     *
     * @return updated [reconnectAttempts] (0 after give-up reset)
     */
    private fun applyFailedAutoEstablish(
        previousAttempts: Int,
        scheduledDelays: MutableList<Long>,
    ): Int {
        return when (
            val decision = ReconnectPolicy.decideFailedAutoEstablish(previousAttempts)
        ) {
            is ReconnectPolicy.FailedAutoEstablish.GiveUp -> {
                // Same store terminal path as FractureVpnService.terminateReconnectAttempts
                VpnStatusStore.markReconnectGaveUp(decision.message, VpnStatusStore.currentDesireSeq())
                0
            }
            is ReconnectPolicy.FailedAutoEstablish.Retry -> {
                scheduledDelays += decision.delayMs
                VpnStatusStore.update(
                    state = VpnStatusStore.State.RECONNECTING,
                    message =
                        "Не удалось поднять VPN-интерфейс, повтор через ${decision.delayMs / 1000}с",
                    listening = false,
                    preserveOutbound = true,
                )
                decision.attempts
            }
        }
    }
}

/** Minimal in-memory prefs with immediate [commit]/[apply] for store unit tests. */
private class ImmediateSharedPreferences : SharedPreferences {
    private val values = linkedMapOf<String, Any?>()

    override fun getAll(): MutableMap<String, *> = values.toMutableMap()

    override fun getString(key: String?, defValue: String?): String? =
        values[key] as? String ?: defValue

    override fun getStringSet(key: String?, defValues: MutableSet<String>?): MutableSet<String>? {
        @Suppress("UNCHECKED_CAST")
        return (values[key] as? MutableSet<String>) ?: defValues
    }

    override fun getInt(key: String?, defValue: Int): Int = values[key] as? Int ?: defValue

    override fun getLong(key: String?, defValue: Long): Long = values[key] as? Long ?: defValue

    override fun getFloat(key: String?, defValue: Float): Float = values[key] as? Float ?: defValue

    override fun getBoolean(key: String?, defValue: Boolean): Boolean =
        values[key] as? Boolean ?: defValue

    override fun contains(key: String?): Boolean = values.containsKey(key)

    override fun edit(): SharedPreferences.Editor = Editor()

    override fun registerOnSharedPreferenceChangeListener(
        listener: SharedPreferences.OnSharedPreferenceChangeListener?,
    ) = Unit

    override fun unregisterOnSharedPreferenceChangeListener(
        listener: SharedPreferences.OnSharedPreferenceChangeListener?,
    ) = Unit

    private inner class Editor : SharedPreferences.Editor {
        private val pending = linkedMapOf<String, Any?>()
        private val removals = linkedSetOf<String>()
        private var clearAll = false

        override fun putString(key: String?, value: String?): SharedPreferences.Editor {
            if (key != null) pending[key] = value
            return this
        }

        override fun putStringSet(
            key: String?,
            values: MutableSet<String>?,
        ): SharedPreferences.Editor {
            if (key != null) pending[key] = values
            return this
        }

        override fun putInt(key: String?, value: Int): SharedPreferences.Editor {
            if (key != null) pending[key] = value
            return this
        }

        override fun putLong(key: String?, value: Long): SharedPreferences.Editor {
            if (key != null) pending[key] = value
            return this
        }

        override fun putFloat(key: String?, value: Float): SharedPreferences.Editor {
            if (key != null) pending[key] = value
            return this
        }

        override fun putBoolean(key: String?, value: Boolean): SharedPreferences.Editor {
            if (key != null) pending[key] = value
            return this
        }

        override fun remove(key: String?): SharedPreferences.Editor {
            if (key != null) {
                removals.add(key)
                pending.remove(key)
            }
            return this
        }

        override fun clear(): SharedPreferences.Editor {
            clearAll = true
            pending.clear()
            removals.clear()
            return this
        }

        override fun commit(): Boolean {
            flush()
            return true
        }

        override fun apply() {
            flush()
        }

        private fun flush() {
            if (clearAll) {
                values.clear()
                clearAll = false
            }
            for (key in removals) {
                values.remove(key)
            }
            removals.clear()
            values.putAll(pending)
            pending.clear()
        }
    }
}
