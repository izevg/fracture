package io.fracture.client.vpn.store

import io.fracture.client.vpn.VpnServiceLifecycle
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class VpnMetricsStoreTest {
    @Test
    fun shouldSampleNow_uses_1s_foreground_and_5s_background() {
        val now = 1_700_000_000_000L
        assertEquals(1_000L, VpnMetricsStore.FOREGROUND_MS)
        assertEquals(5_000L, VpnMetricsStore.BACKGROUND_MS)
        assertTrue(VpnMetricsStore.shouldSampleNow(null, now, foreground = true))
        assertFalse(
            VpnMetricsStore.shouldSampleNow(
                now - VpnMetricsStore.FOREGROUND_MS + 1,
                now,
                foreground = true,
            ),
        )
        assertTrue(
            VpnMetricsStore.shouldSampleNow(
                now - VpnMetricsStore.FOREGROUND_MS,
                now,
                foreground = true,
            ),
        )
        assertTrue(
            VpnMetricsStore.shouldSampleNow(
                now - VpnMetricsStore.BACKGROUND_MS,
                now,
                foreground = false,
            ),
        )
    }

    @Test
    fun computeBps_handles_zero_delta() {
        assertNull(VpnMetricsStore.computeBps(1024L, 0L))
        assertEquals(1000L, VpnMetricsStore.computeBps(3000L, 3000L))
    }

    @Test
    fun isStale_marks_old_samples() {
        val now = 1_700_000_050_000L
        assertFalse(VpnMetricsStore.isStale(now - 5_000L, now))
        assertTrue(VpnMetricsStore.isStale(now - 20_000L, now))
    }

    @Test
    fun shouldResetRing_only_on_new_non_empty_session() {
        assertFalse(VpnMetricsStore.shouldResetRing("", "s1"))
        assertFalse(VpnMetricsStore.shouldResetRing("s1", "s1"))
        assertFalse(VpnMetricsStore.shouldResetRing("s1", ""))
        assertTrue(VpnMetricsStore.shouldResetRing("s1", "s2"))
    }

    @Test
    fun metricsTick_generation_prevents_double_chain_after_fast_stop_start() {
        // stop bumps generation 1→2; the old chain (captured 1) must not reschedule.
        assertFalse(VpnServiceLifecycle.shouldRescheduleMetricsTick(2L, 1L))
        assertTrue(VpnServiceLifecycle.shouldRescheduleMetricsTick(2L, 2L))
    }

    @Test
    fun reset_after_sampler_stop_leaves_empty_ring() {
        VpnMetricsStore.configureSession("uuid-a")
        VpnMetricsStore.reset()
        assertEquals(0, VpnMetricsStore.ringSizeForTests())
    }

    private class FakeCounters(var value: UidCounters) : UidCounterReader {
        override fun read(): UidCounters = value
    }

    @Test
    fun counters_report_delta_from_session_baseline_and_bps() {
        val fake = FakeCounters(UidCounters(1_000L, 500L))
        VpnMetricsStore.reset()
        VpnMetricsStore.setCounterReaderForTests(fake)
        try {
            VpnMetricsStore.configureSession("s1")
            fake.value = UidCounters(3_000L, 700L)
            val first = VpnMetricsStore.recordCounterSample(10_000L)!!
            assertEquals(VpnMetricsStore.Source.PROCESS_COUNTERS, first.source)
            assertEquals(2_000L, first.rxBytesTotal)
            assertEquals(200L, first.txBytesTotal)
            assertNull(first.rxBps)
            fake.value = UidCounters(5_000L, 1_700L)
            val second = VpnMetricsStore.recordCounterSample(12_000L)!!
            assertEquals(4_000L, second.rxBytesTotal)
            assertEquals(1_000L, second.rxBps)
            assertEquals(500L, second.txBps)
        } finally {
            VpnMetricsStore.reset()
            VpnMetricsStore.setCounterReaderForTests(null)
        }
    }

    @Test
    fun counters_restart_from_zero_on_new_session() {
        val fake = FakeCounters(UidCounters(100L, 100L))
        VpnMetricsStore.reset()
        VpnMetricsStore.setCounterReaderForTests(fake)
        try {
            VpnMetricsStore.configureSession("s1")
            fake.value = UidCounters(900L, 900L)
            assertEquals(800L, VpnMetricsStore.recordCounterSample(1_000L)!!.rxBytesTotal)
            VpnMetricsStore.configureSession("s2")
            fake.value = UidCounters(950L, 920L)
            val s = VpnMetricsStore.recordCounterSample(2_000L)!!
            assertEquals(50L, s.rxBytesTotal)
            assertEquals(20L, s.txBytesTotal)
            assertNull(s.rxBps)
        } finally {
            VpnMetricsStore.reset()
            VpnMetricsStore.setCounterReaderForTests(null)
        }
    }

    @Test
    fun counters_unsupported_is_not_recorded() {
        val fake = FakeCounters(UidCounters(-1L, -1L))
        VpnMetricsStore.reset()
        VpnMetricsStore.setCounterReaderForTests(fake)
        try {
            VpnMetricsStore.configureSession("s1")
            assertNull(VpnMetricsStore.recordCounterSample(1_000L))
            assertEquals(0, VpnMetricsStore.ringSizeForTests())
        } finally {
            VpnMetricsStore.reset()
            VpnMetricsStore.setCounterReaderForTests(null)
        }
    }

    @Test
    fun stale_session_sample_is_dropped_without_reading_counters() {
        var reads = 0
        VpnMetricsStore.reset()
        VpnMetricsStore.setCounterReaderForTests(
            UidCounterReader {
                reads += 1
                UidCounters(1_000L, 1_000L)
            },
        )
        try {
            VpnMetricsStore.configureSession("s2")
            val readsAfterConfigure = reads
            assertNull(VpnMetricsStore.recordCounterSample(1_000L, expectedSessionId = "s1"))
            assertEquals(readsAfterConfigure, reads)
            assertEquals(0, VpnMetricsStore.ringSizeForTests())
        } finally {
            VpnMetricsStore.reset()
            VpnMetricsStore.setCounterReaderForTests(null)
        }
    }

    @Test
    fun counters_going_backwards_rebase_without_negative_bps() {
        val fake = FakeCounters(UidCounters(1_000L, 1_000L))
        VpnMetricsStore.reset()
        VpnMetricsStore.setCounterReaderForTests(fake)
        try {
            VpnMetricsStore.configureSession("s1")
            fake.value = UidCounters(2_000L, 2_000L)
            VpnMetricsStore.recordCounterSample(1_000L)
            fake.value = UidCounters(10L, 10L)
            val s = VpnMetricsStore.recordCounterSample(2_000L)!!
            assertEquals(0L, s.rxBytesTotal)
            assertNull(s.rxBps)
            assertNull(s.txBps)
        } finally {
            VpnMetricsStore.reset()
            VpnMetricsStore.setCounterReaderForTests(null)
        }
    }

    @Test
    fun recordPing_attaches_live_ping_expires_when_stale_and_clears_on_failure() {
        val fake = FakeCounters(UidCounters(1_000L, 1_000L))
        var wall = 1_700_000_000_000L
        var elapsed = 10_000L
        val testClock = object : MetricsClock {
            override fun wallMs(): Long = wall
            override fun elapsedMs(): Long = elapsed
        }
        VpnMetricsStore.reset()
        VpnMetricsStore.setCounterReaderForTests(fake)
        VpnMetricsStore.setClockForTests(testClock)
        try {
            VpnMetricsStore.configureSession("s-ping", connectedAtMs = wall)
            VpnMetricsStore.recordPing(47, expectedSessionId = "s-ping", wallMs = wall, elapsedMs = elapsed)

            fake.value = UidCounters(3_000L, 2_000L)
            wall += 1_000L
            elapsed += 1_000L
            val fresh = VpnMetricsStore.recordCounterSample(wall, expectedSessionId = "s-ping", elapsedNow = elapsed)!!
            assertEquals(47, fresh.pingMs)
            assertEquals(1_700_000_000_000L, fresh.pingSampledAtMs)
            assertEquals(1_700_000_000_000L, fresh.connectedSinceMs)

            // After PING_STALE_AFTER_MS without a fresh probe, ping expires to null.
            wall += VpnMetricsStore.PING_STALE_AFTER_MS + 1_000L
            elapsed += VpnMetricsStore.PING_STALE_AFTER_MS + 1_000L
            fake.value = UidCounters(5_000L, 3_000L)
            val expired = VpnMetricsStore.recordCounterSample(wall, expectedSessionId = "s-ping", elapsedNow = elapsed)!!
            assertNull(expired.pingMs)
            assertNull(expired.pingSampledAtMs)

            // Recording null ping clears any cached ping immediately.
            VpnMetricsStore.recordPing(62, expectedSessionId = "s-ping", wallMs = wall, elapsedMs = elapsed)
            VpnMetricsStore.recordPing(null, expectedSessionId = "s-ping", wallMs = wall + 100L, elapsedMs = elapsed + 100L)
            val cleared = VpnMetricsStore.recordCounterSample(wall + 1_000L, expectedSessionId = "s-ping", elapsedNow = elapsed + 1_000L)!!
            assertNull(cleared.pingMs)
        } finally {
            VpnMetricsStore.reset()
            VpnMetricsStore.setCounterReaderForTests(null)
            VpnMetricsStore.setClockForTests(null)
        }
    }

    @Test
    fun recordPing_preserves_the_counter_sampling_interval() {
        val fake = FakeCounters(UidCounters(1_000L, 500L))
        VpnMetricsStore.reset()
        VpnMetricsStore.setCounterReaderForTests(fake)
        try {
            VpnMetricsStore.configureSession("s-ping-delta", connectedAtMs = 50_000L)
            VpnMetricsStore.recordCounterSample(now = 50_000L, elapsedNow = 10_000L)

            VpnMetricsStore.recordPing(47, wallMs = 51_500L, elapsedMs = 11_500L)
            fake.value = UidCounters(5_000L, 1_500L)
            val sample = requireNotNull(
                VpnMetricsStore.recordCounterSample(now = 52_000L, elapsedNow = 12_000L),
            )

            assertEquals(47, sample.pingMs)
            assertEquals(2_000L, sample.rxBps)
            assertEquals(500L, sample.txBps)
        } finally {
            VpnMetricsStore.reset()
            VpnMetricsStore.setCounterReaderForTests(null)
        }
    }

    @Test
    fun monotonic_dt_survives_backward_wall_clock_jump() {
        val fake = FakeCounters(UidCounters(0L, 0L))
        VpnMetricsStore.reset()
        VpnMetricsStore.setCounterReaderForTests(fake)
        try {
            VpnMetricsStore.configureSession("s-clock", connectedAtMs = 50_000L)
            fake.value = UidCounters(1_000L, 500L)
            VpnMetricsStore.recordCounterSample(now = 50_000L, expectedSessionId = "s-clock", elapsedNow = 10_000L)

            // Wall clock jumps backwards by 20s (NTP step), but monotonic elapsed advances by 2s.
            fake.value = UidCounters(5_000L, 1_500L)
            val sample = VpnMetricsStore.recordCounterSample(now = 30_000L, expectedSessionId = "s-clock", elapsedNow = 12_000L)!!
            assertEquals(2_000L, sample.rxBps)
            assertEquals(500L, sample.txBps)
        } finally {
            VpnMetricsStore.reset()
            VpnMetricsStore.setCounterReaderForTests(null)
        }
    }
}
