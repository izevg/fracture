package io.fracture.client.vpn.store

import android.content.Context
import android.net.TrafficStats
import android.os.Process
import android.os.SystemClock
import app.tauri.plugin.JSArray
import app.tauri.plugin.JSObject
import java.util.ArrayDeque
import org.json.JSONArray
import org.json.JSONObject

data class MetricsSample(
    val pingMs: Int?,
    val pingSampledAtMs: Long? = null,
    val rxBytesTotal: Long,
    val txBytesTotal: Long,
    val rxBps: Long?,
    val txBps: Long?,
    val sampledAtMs: Long,
    val source: String,
    val connectedSinceMs: Long? = null,
    val sessionId: String,
    val seq: Long,
) {
    fun toJSObject(stale: Boolean): JSObject {
        val obj = JSObject()
        if (pingMs != null) {
            obj.put("ping_ms", pingMs)
        } else {
            obj.put("ping_ms", null)
        }
        if (pingSampledAtMs != null) {
            obj.put("ping_sampled_at", pingSampledAtMs)
        } else {
            obj.put("ping_sampled_at", null)
        }
        obj.put("rx_bytes_total", rxBytesTotal)
        obj.put("tx_bytes_total", txBytesTotal)
        if (rxBps != null) {
            obj.put("rx_bps", rxBps)
        } else {
            obj.put("rx_bps", null)
        }
        if (txBps != null) {
            obj.put("tx_bps", txBps)
        } else {
            obj.put("tx_bps", null)
        }
        obj.put("sampled_at", sampledAtMs)
        obj.put("source", source)
        obj.put("stale", stale)
        if (connectedSinceMs != null) {
            obj.put("connected_since", connectedSinceMs)
        } else {
            obj.put("connected_since", null)
        }
        obj.put("session_id", sessionId)
        obj.put("seq", seq)
        return obj
    }
}

/** Cumulative byte counters of the tunnel-owning process; negative = unsupported. */
data class UidCounters(val rxBytes: Long, val txBytes: Long) {
    val supported: Boolean get() = rxBytes >= 0L && txBytes >= 0L
}

/**
 * The VPN app is excluded from its own TUN, so its uid counters reflect
 * upstream wire traffic. Injectable so JVM tests avoid TrafficStats.
 */
fun interface UidCounterReader {
    fun read(): UidCounters
}

/** Injectable monotonic + wall clock so JVM tests avoid SystemClock. */
interface MetricsClock {
    fun wallMs(): Long
    fun elapsedMs(): Long
}

private val systemMetricsClock = object : MetricsClock {
    override fun wallMs(): Long = System.currentTimeMillis()
    override fun elapsedMs(): Long = try {
        SystemClock.elapsedRealtime()
    } catch (_: Throwable) {
        System.currentTimeMillis()
    }
}

private val trafficStatsReader = UidCounterReader {
    try {
        val uid = Process.myUid()
        UidCounters(TrafficStats.getUidRxBytes(uid), TrafficStats.getUidTxBytes(uid))
    } catch (_: Throwable) {
        UidCounters(TrafficStats.UNSUPPORTED.toLong(), TrafficStats.UNSUPPORTED.toLong())
    }
}

object VpnMetricsStore {
    const val FOREGROUND_MS = 1_000L
    const val BACKGROUND_MS = 5_000L
    const val STALE_AFTER_MS = 15_000L
    const val PING_STALE_AFTER_MS = 35_000L
    const val RING_CAPACITY = 60
    private const val PERSIST_EVERY_N_SAMPLES = 10L

    private const val PREFS_NAME = "fracture_vpn_metrics"
    private const val KEY_AGGREGATES_JSON = "metrics_aggregates_json"

    object Source {
        const val XRAY_STATS = "xray_stats"
        const val PROCESS_COUNTERS = "process_counters"
        const val UNAVAILABLE = "unavailable"
    }

    private val lock = Any()
    private val ring = ArrayDeque<MetricsSample>(RING_CAPACITY)
    private var lastSampleAtMs: Long? = null
    private var lastSampleElapsedMs: Long? = null
    private var sessionMetricsId: String = ""
    private var connectedSinceMs: Long? = null
    private var sampleSeq: Long = 0L
    private var appContext: Context? = null
    private var sampleListener: ((MetricsSample) -> Unit)? = null

    @Volatile
    private var counterReader: UidCounterReader = trafficStatsReader

    @Volatile
    private var clock: MetricsClock = systemMetricsClock

    private var baseline: UidCounters? = null
    private var carriedRxBytes: Long = 0L
    private var carriedTxBytes: Long = 0L

    private var livePingMs: Int? = null
    private var livePingWallMs: Long? = null
    private var livePingElapsedMs: Long? = null

    internal fun setCounterReaderForTests(reader: UidCounterReader?) {
        counterReader = reader ?: trafficStatsReader
    }

    internal fun setClockForTests(testClock: MetricsClock?) {
        clock = testClock ?: systemMetricsClock
    }

    fun init(context: Context) {
        synchronized(lock) {
            if (appContext == null) {
                appContext = context.applicationContext
                hydrateAggregatesLocked()
            }
        }
    }

    fun setSampleListener(listener: ((MetricsSample) -> Unit)?) {
        synchronized(lock) {
            sampleListener = listener
        }
    }

    fun clearSampleListener(listener: ((MetricsSample) -> Unit)) {
        synchronized(lock) {
            if (sampleListener === listener) {
                sampleListener = null
            }
        }
    }

    fun configureSession(sessionId: String, connectedAtMs: Long = clock.wallMs()) {
        // TrafficStats is a binder call on Android 12+: never read it under `lock`.
        val counters = counterReader.read()
        synchronized(lock) {
            val isNewSession = shouldResetRing(sessionMetricsId, sessionId)
            if (isNewSession) {
                ring.clear()
                lastSampleAtMs = null
                lastSampleElapsedMs = null
                sampleSeq = 0L
                carriedRxBytes = 0L
                carriedTxBytes = 0L
                livePingMs = null
                livePingWallMs = null
                livePingElapsedMs = null
                connectedSinceMs = connectedAtMs
                baseline = counters.takeIf { it.supported }
                sessionMetricsId = sessionId
                persistAggregatesLocked()
                return
            }

            // Sticky restart preserving the same session: carry forward previously
            // accumulated totals so byte counts remain monotonic across process death.
            if (sessionId == sessionMetricsId && baseline == null) {
                ring.lastOrNull()?.let { prev ->
                    carriedRxBytes = prev.rxBytesTotal
                    carriedTxBytes = prev.txBytesTotal
                }
            }
            if (sessionId != sessionMetricsId || baseline == null) {
                baseline = counters.takeIf { it.supported }
            }
            if (connectedSinceMs == null) {
                connectedSinceMs = ring.firstOrNull()?.connectedSinceMs ?: connectedAtMs
            }
            sessionMetricsId = sessionId
        }
    }

    fun reset() {
        synchronized(lock) {
            ring.clear()
            lastSampleAtMs = null
            lastSampleElapsedMs = null
            sampleSeq = 0L
            sessionMetricsId = ""
            connectedSinceMs = null
            baseline = null
            carriedRxBytes = 0L
            carriedTxBytes = 0L
            livePingMs = null
            livePingWallMs = null
            livePingElapsedMs = null
            persistAggregatesLocked()
        }
    }

    /**
     * Records a freshly measured tunnel RTT (`pingMs != null`) or clears any
     * cached ping on probe failure (`pingMs == null`) so stale ping never sticks.
     */
    fun recordPing(
        pingMs: Int?,
        expectedSessionId: String? = null,
        wallMs: Long = clock.wallMs(),
        elapsedMs: Long = clock.elapsedMs(),
    ) {
        val (emitted, listener) = synchronized(lock) {
            if (expectedSessionId != null && expectedSessionId != sessionMetricsId) {
                return
            }
            if (pingMs != null && pingMs > 0) {
                livePingMs = pingMs
                livePingWallMs = wallMs
                livePingElapsedMs = elapsedMs
            } else {
                livePingMs = null
                livePingWallMs = null
                livePingElapsedMs = null
            }

            // Update the latest sample immediately so UI gets fresh ping without waiting.
            val prev = ring.lastOrNull()
            if (prev != null && prev.sessionId == sessionMetricsId) {
                sampleSeq += 1L
                val updated = prev.copy(
                    pingMs = livePingMs,
                    pingSampledAtMs = livePingWallMs,
                    sampledAtMs = maxOf(wallMs, prev.sampledAtMs),
                    seq = sampleSeq,
                )
                lastSampleAtMs = updated.sampledAtMs
                // The rate calculation uses the elapsed time of the last TrafficStats read.
                appendSampleLocked(updated)
                updated to sampleListener
            } else {
                null to sampleListener
            }
        }
        if (emitted != null) {
            listener?.invoke(emitted)
        }
    }

    /**
     * Take one sample. Interval pacing lives in the service executor.
     */
    fun sampleNow(expectedSessionId: String? = null): MetricsSample? {
        if (VpnStatusStore.current().state != VpnStatusStore.State.CONNECTED) {
            return null
        }

        return recordCounterSample(
            now = clock.wallMs(),
            expectedSessionId = expectedSessionId,
            elapsedNow = clock.elapsedMs(),
        )
    }

    internal fun recordCounterSample(
        now: Long,
        expectedSessionId: String? = null,
        elapsedNow: Long = now,
    ): MetricsSample? {
        // Late sample from a stopped/reset session: drop before touching TrafficStats.
        if (!isCurrentSession(expectedSessionId)) {
            return null
        }
        // Binder call stays outside `lock`.
        val counters = counterReader.read()
        val (sample, listener) = synchronized(lock) {
            if (expectedSessionId != null && expectedSessionId != sessionMetricsId) {
                return@synchronized null to sampleListener
            }
            val next = buildCounterSampleLocked(now, elapsedNow, counters)
            if (!shouldRecordSampleLocked(next)) {
                return@synchronized null to sampleListener
            }
            lastSampleAtMs = now
            lastSampleElapsedMs = elapsedNow
            appendSampleLocked(next)
            next to sampleListener
        }
        if (sample != null) {
            listener?.invoke(sample)
        }
        return sample
    }

    /** `{ latest, samples }` so the UI can seed history (ring order, oldest first). */
    fun currentSnapshotWithSamples(): JSObject {
        val now = clock.wallMs()
        val elapsedNow = clock.elapsedMs()
        val (latestObj, ringCopy) = synchronized(lock) {
            expireStalePingLocked(elapsedNow)
            val latest = currentSnapshotLocked(now, elapsedNow)
            latest to ring.toList()
        }
        val out = JSObject()
        out.put("latest", latestObj)
        val arr = JSArray()
        for (sample in ringCopy) {
            val cleaned = stripExpiredPing(sample, now)
            arr.put(cleaned.toJSObject(stale = isStale(sample.sampledAtMs, now)))
        }
        out.put("samples", arr)
        return out
    }

    /** Test seam: current ring size. */
    internal fun ringSizeForTests(): Int = synchronized(lock) { ring.size }

    fun currentSnapshot(): JSObject {
        val now = clock.wallMs()
        val elapsedNow = clock.elapsedMs()
        return synchronized(lock) {
            expireStalePingLocked(elapsedNow)
            currentSnapshotLocked(now, elapsedNow)
        }
    }

    private fun currentSnapshotLocked(nowWallMs: Long, nowElapsedMs: Long): JSObject {
        val latest = ring.lastOrNull()
        if (latest == null) {
            return unavailableSample(nowWallMs, sessionId = sessionMetricsId, seq = 0L)
                .toJSObject(stale = true)
        }
        val stale = lastSampleElapsedMs?.let { nowElapsedMs - it > STALE_AFTER_MS }
            ?: isStale(latest.sampledAtMs, nowWallMs)
        val cleaned = stripExpiredPing(latest, nowWallMs)
        return cleaned.toJSObject(stale = stale)
    }

    private fun expireStalePingLocked(nowElapsedMs: Long) {
        val pingElapsed = livePingElapsedMs ?: return
        if (nowElapsedMs - pingElapsed > PING_STALE_AFTER_MS) {
            livePingMs = null
            livePingWallMs = null
            livePingElapsedMs = null
        }
    }

    private fun stripExpiredPing(sample: MetricsSample, nowWallMs: Long): MetricsSample {
        val pingAt = sample.pingSampledAtMs ?: return sample
        return if (nowWallMs - pingAt > PING_STALE_AFTER_MS) {
            sample.copy(pingMs = null, pingSampledAtMs = null)
        } else {
            sample
        }
    }

    internal fun shouldSampleNow(
        lastSampleAtMs: Long?,
        nowMs: Long,
        foreground: Boolean,
    ): Boolean {
        if (lastSampleAtMs == null) {
            return true
        }
        val interval = if (foreground) FOREGROUND_MS else BACKGROUND_MS
        return nowMs - lastSampleAtMs >= interval
    }

    internal fun isStale(sampledAtMs: Long, nowMs: Long): Boolean {
        val ageMs = nowMs - sampledAtMs
        return ageMs > STALE_AFTER_MS
    }

    internal fun computeBps(deltaBytes: Long, deltaMs: Long): Long? {
        if (deltaMs <= 0L) {
            return null
        }
        return deltaBytes * 1_000L / deltaMs
    }

    internal fun shouldResetRing(currentSessionId: String, incomingSessionId: String): Boolean {
        if (incomingSessionId.isEmpty()) {
            return false
        }
        if (currentSessionId.isEmpty()) {
            return false
        }
        return currentSessionId != incomingSessionId
    }

    private fun isCurrentSession(expectedSessionId: String?): Boolean =
        expectedSessionId == null || synchronized(lock) { expectedSessionId == sessionMetricsId }

    private fun buildCounterSampleLocked(
        nowWallMs: Long,
        nowElapsedMs: Long,
        current: UidCounters,
    ): MetricsSample {
        expireStalePingLocked(nowElapsedMs)
        if (!current.supported) {
            return unavailableSample(nowWallMs, sessionMetricsId, sampleSeq).copy(
                pingMs = livePingMs,
                pingSampledAtMs = livePingWallMs,
                connectedSinceMs = connectedSinceMs,
            )
        }
        // Baseline missing or counters went backwards (uid stats reset): rebase cleanly.
        var base = baseline
        var rebased = false
        if (base == null || current.rxBytes < base.rxBytes || current.txBytes < base.txBytes) {
            base = current
            baseline = current
            rebased = true
        }
        val rx = carriedRxBytes + (current.rxBytes - base.rxBytes)
        val tx = carriedTxBytes + (current.txBytes - base.txBytes)
        val prev = ring.lastOrNull()?.takeIf {
            !rebased && it.source == Source.PROCESS_COUNTERS && it.sessionId == sessionMetricsId
        }
        var rxBps: Long? = null
        var txBps: Long? = null
        if (prev != null && rx >= prev.rxBytesTotal && tx >= prev.txBytesTotal) {
            val monoDt = lastSampleElapsedMs?.let { nowElapsedMs - it }?.takeIf { it > 0L }
            val dt = monoDt ?: (nowWallMs - prev.sampledAtMs)
            rxBps = computeBps(rx - prev.rxBytesTotal, dt)
            txBps = computeBps(tx - prev.txBytesTotal, dt)
        }
        sampleSeq += 1L
        return MetricsSample(
            pingMs = livePingMs,
            pingSampledAtMs = livePingWallMs,
            rxBytesTotal = rx,
            txBytesTotal = tx,
            rxBps = rxBps,
            txBps = txBps,
            sampledAtMs = nowWallMs,
            source = Source.PROCESS_COUNTERS,
            connectedSinceMs = connectedSinceMs,
            sessionId = sessionMetricsId,
            seq = sampleSeq,
        )
    }

    internal fun shouldRecordSampleLocked(sample: MetricsSample): Boolean {
        if (sample.source != Source.UNAVAILABLE) {
            return true
        }
        return sample.pingMs != null
    }

    private fun appendSampleLocked(sample: MetricsSample) {
        if (ring.size >= RING_CAPACITY) {
            ring.removeFirst()
        }
        ring.addLast(sample)
        if (sampleSeq == 1L || sampleSeq % PERSIST_EVERY_N_SAMPLES == 0L) {
            persistAggregatesLocked()
        }
    }

    private fun hydrateAggregatesLocked() {
        val context = appContext ?: return
        val raw = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .getString(KEY_AGGREGATES_JSON, null)
            ?: return

        try {
            val payload = JSONObject(raw)
            val samples = payload.optJSONArray("samples") ?: return
            ring.clear()
            for (index in 0 until samples.length()) {
                val entry = samples.getJSONObject(index)
                ring.addLast(
                    MetricsSample(
                        pingMs = entry.optInt("ping_ms", -1).takeIf { it > 0 },
                        pingSampledAtMs = entry.optLong("ping_sampled_at", 0L).takeIf { it > 0L },
                        rxBytesTotal = entry.optLong("rx_bytes_total", 0L),
                        txBytesTotal = entry.optLong("tx_bytes_total", 0L),
                        rxBps = entry.optLong("rx_bps", -1L).takeIf { it >= 0L },
                        txBps = entry.optLong("tx_bps", -1L).takeIf { it >= 0L },
                        sampledAtMs = entry.optLong("sampled_at", 0L),
                        source = entry.optString("source", Source.UNAVAILABLE),
                        connectedSinceMs = entry.optLong("connected_since", 0L).takeIf { it > 0L },
                        sessionId = entry.optString("session_id", ""),
                        seq = entry.optLong("seq", 0L),
                    ),
                )
            }
            while (ring.size > RING_CAPACITY) {
                ring.removeFirst()
            }
            lastSampleAtMs = payload.optLong("last_sample_at", 0L).takeIf { it > 0L }
            sessionMetricsId = payload.optString("session_id", sessionMetricsId)
            connectedSinceMs = payload.optLong("connected_since", 0L).takeIf { it > 0L }
            sampleSeq = payload.optLong("sample_seq", sampleSeq)
        } catch (_: Exception) {
            ring.clear()
            lastSampleAtMs = null
        }
    }

    private fun persistAggregatesLocked() {
        val context = appContext ?: return
        val samples = JSONArray()
        for (sample in ring) {
            val entry = JSONObject()
            if (sample.pingMs != null) {
                entry.put("ping_ms", sample.pingMs)
            }
            if (sample.pingSampledAtMs != null) {
                entry.put("ping_sampled_at", sample.pingSampledAtMs)
            }
            entry.put("rx_bytes_total", sample.rxBytesTotal)
            entry.put("tx_bytes_total", sample.txBytesTotal)
            if (sample.rxBps != null) {
                entry.put("rx_bps", sample.rxBps)
            }
            if (sample.txBps != null) {
                entry.put("tx_bps", sample.txBps)
            }
            entry.put("sampled_at", sample.sampledAtMs)
            entry.put("source", sample.source)
            if (sample.connectedSinceMs != null) {
                entry.put("connected_since", sample.connectedSinceMs)
            }
            entry.put("session_id", sample.sessionId)
            entry.put("seq", sample.seq)
            samples.put(entry)
        }

        val payload = JSONObject()
        payload.put("samples", samples)
        payload.put("session_id", sessionMetricsId)
        payload.put("sample_seq", sampleSeq)
        if (connectedSinceMs != null) {
            payload.put("connected_since", connectedSinceMs)
        }
        if (lastSampleAtMs != null) {
            payload.put("last_sample_at", lastSampleAtMs)
        }

        context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .edit()
            .putString(KEY_AGGREGATES_JSON, payload.toString())
            .apply()
    }

    private fun unavailableSample(nowMs: Long, sessionId: String, seq: Long): MetricsSample {
        return MetricsSample(
            pingMs = null,
            pingSampledAtMs = null,
            rxBytesTotal = 0L,
            txBytesTotal = 0L,
            rxBps = null,
            txBps = null,
            sampledAtMs = nowMs,
            source = Source.UNAVAILABLE,
            connectedSinceMs = null,
            sessionId = sessionId,
            seq = seq,
        )
    }
}
