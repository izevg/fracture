package io.fracture.client.core

import io.fracture.client.FractureVpnService

/**
 * Pure reconnect backoff / retry-cap policy for [FractureVpnService].
 * Delays match the historical first debounce (2500ms), then exponential steps.
 */
object ReconnectPolicy {
    const val MAX_ATTEMPTS = 3
    const val TIMEOUT_MS = 30_000L

    val DELAYS_MS: LongArray = longArrayOf(2_500L, 5_000L, 10_000L)

    const val GIVE_UP_MESSAGE =
        "Не удалось восстановить VPN. Нажмите «Подключить» для повторной попытки."

    /** Outcome of one failed auto-reconnect establish (`userInitiated=false`). */
    sealed class FailedAutoEstablish {
        data class Retry(val attempts: Int, val delayMs: Long) : FailedAutoEstablish()
        data class GiveUp(val message: String) : FailedAutoEstablish()
    }

    fun shouldGiveUp(attempts: Int): Boolean = attempts >= MAX_ATTEMPTS

    /**
     * Delay after [attempts] failed establish/reconnect tries (1-based).
     * attempt=1 → 2500ms, attempt=2 → 5000ms, attempt=3+ → 10000ms (before give-up).
     */
    fun nextDelayMs(attempts: Int): Long {
        if (attempts <= 0) {
            return DELAYS_MS[0]
        }
        val index = (attempts - 1).coerceIn(0, DELAYS_MS.lastIndex)
        return DELAYS_MS[index]
    }

    /**
     * Decision for [FractureVpnService] after TUN establish fails during auto-reconnect.
     * [previousAttempts] is the in-memory counter before this failure is counted.
     */
    fun decideFailedAutoEstablish(previousAttempts: Int): FailedAutoEstablish {
        val attempt = previousAttempts + 1
        return if (shouldGiveUp(attempt)) {
            FailedAutoEstablish.GiveUp(GIVE_UP_MESSAGE)
        } else {
            FailedAutoEstablish.Retry(attempt, nextDelayMs(attempt))
        }
    }

    /**
     * No-progress reconnect watchdog (not total time-in-reconnecting).
     *
     * Each progress signal (`scheduleReconnect` / auto `beginVpnStart`) must cancel any
     * prior callback and arm a fresh [TIMEOUT_MS] window. Arming only once lets a timer
     * started on network-lost fire while backoff retries remain and a reconnect is pending.
     */
    fun isNoProgressTimeoutExpired(armedAtElapsedMs: Long, nowElapsedMs: Long): Boolean {
        if (nowElapsedMs < armedAtElapsedMs) {
            return false
        }
        return nowElapsedMs - armedAtElapsedMs >= TIMEOUT_MS
    }
}
