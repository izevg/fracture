package io.fracture.client.core

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ReconnectPolicyTest {
    @Test
    fun nextDelayMs_matchesExponentialBackoff() {
        assertEquals(2_500L, ReconnectPolicy.nextDelayMs(1))
        assertEquals(5_000L, ReconnectPolicy.nextDelayMs(2))
        assertEquals(10_000L, ReconnectPolicy.nextDelayMs(3))
        assertEquals(10_000L, ReconnectPolicy.nextDelayMs(99))
        assertEquals(2_500L, ReconnectPolicy.nextDelayMs(0))
    }

    @Test
    fun shouldGiveUp_afterMaxAttempts() {
        assertFalse(ReconnectPolicy.shouldGiveUp(0))
        assertFalse(ReconnectPolicy.shouldGiveUp(1))
        assertFalse(ReconnectPolicy.shouldGiveUp(2))
        assertTrue(ReconnectPolicy.shouldGiveUp(3))
        assertTrue(ReconnectPolicy.shouldGiveUp(4))
        assertEquals(3, ReconnectPolicy.MAX_ATTEMPTS)
    }

    @Test
    fun delays_firstMatchesHistoricalDebounce() {
        assertEquals(2_500L, ReconnectPolicy.DELAYS_MS[0])
        assertEquals(3, ReconnectPolicy.DELAYS_MS.size)
        assertEquals(30_000L, ReconnectPolicy.TIMEOUT_MS)
    }

    @Test
    fun decideFailedAutoEstablish_retriesThenGivesUpAtCap() {
        val first = ReconnectPolicy.decideFailedAutoEstablish(0)
        assertTrue(first is ReconnectPolicy.FailedAutoEstablish.Retry)
        first as ReconnectPolicy.FailedAutoEstablish.Retry
        assertEquals(1, first.attempts)
        assertEquals(2_500L, first.delayMs)

        val second = ReconnectPolicy.decideFailedAutoEstablish(1)
        assertTrue(second is ReconnectPolicy.FailedAutoEstablish.Retry)
        second as ReconnectPolicy.FailedAutoEstablish.Retry
        assertEquals(2, second.attempts)
        assertEquals(5_000L, second.delayMs)

        val third = ReconnectPolicy.decideFailedAutoEstablish(2)
        assertTrue(third is ReconnectPolicy.FailedAutoEstablish.GiveUp)
        third as ReconnectPolicy.FailedAutoEstablish.GiveUp
        assertEquals(ReconnectPolicy.GIVE_UP_MESSAGE, third.message)
    }

    @Test
    fun noProgressTimeout_expiresFromLastArmNotTotalReconnectSpan() {
        // Arrange — network-lost armed at t=0
        val firstArmAt = 0L

        // Act/Assert — without re-arm, t=TIMEOUT would expire (legacy bug surface)
        assertTrue(
            ReconnectPolicy.isNoProgressTimeoutExpired(firstArmAt, ReconnectPolicy.TIMEOUT_MS),
        )

        // Progress at t=28s (scheduleReconnect) must re-arm — t=30s must NOT force give-up
        val progressArmAt = 28_000L
        assertFalse(
            "re-arm on schedule must protect pending retry before TIMEOUT from progress",
            ReconnectPolicy.isNoProgressTimeoutExpired(progressArmAt, 30_000L),
        )
        assertTrue(
            ReconnectPolicy.isNoProgressTimeoutExpired(
                progressArmAt,
                progressArmAt + ReconnectPolicy.TIMEOUT_MS,
            ),
        )
    }

    @Test
    fun noProgressTimeout_stuckWaitingForNetwork_stillGivesUp() {
        // Falsifies: re-arm policy disables the stuck-with-no-progress exit
        assertFalse(ReconnectPolicy.isNoProgressTimeoutExpired(0L, ReconnectPolicy.TIMEOUT_MS - 1))
        assertTrue(ReconnectPolicy.isNoProgressTimeoutExpired(0L, ReconnectPolicy.TIMEOUT_MS))
    }
}
