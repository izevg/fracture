package io.fracture.client.vpn.store

import android.content.SharedPreferences
import io.fracture.client.core.ReconnectPolicy
import io.fracture.client.core.RelayRecoveryGrant
import io.fracture.client.vpn.store.recovery.RelayRecoveryRevocations
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

class VpnStatusStoreTest {
    private lateinit var prefs: DeferredApplySharedPreferences
    private val specPath = "/data/session/spec.json"
    private val sessionId = "s-relay"
    private val recoveryGrant = RelayRecoveryGrant(
        subscriptionUrlHash = "a".repeat(64),
        subscriptionDigest = "b".repeat(64),
        profileIdentity = "c".repeat(64),
        outboundDigest = "d".repeat(64),
        bindingId = "relay_v1-2",
        bindingDigest = "e".repeat(64),
        expiresAtUnixSecs = Long.MAX_VALUE,
    )

    @Before
    fun setUp() {
        prefs = DeferredApplySharedPreferences()
        VpnStatusStore.resetForTests(prefs)
    }

    @After
    fun tearDown() {
        VpnStatusStore.resetForTests(null)
    }

    @Test
    fun updaterCanRestoreTheSuspendedConnectionOnce() {
        val desire = VpnStatusStore.persistDesiredConnection(specPath)

        assertTrue(VpnStatusStore.suspendForUpdate(desire))
        assertFalse(VpnStatusStore.isReconnectDesired())
        assertEquals(desire + 1L, VpnStatusStore.currentDesireSeq())

        assertTrue(VpnStatusStore.restoreAfterUpdate(desire + 1L, specPath))
        assertEquals(specPath, VpnStatusStore.getPersistedSpecPath())
        assertTrue(VpnStatusStore.isReconnectDesired())
        assertFalse(VpnStatusStore.restoreAfterUpdate(desire + 1L, specPath))
    }

    @Test
    fun updaterDoesNotOverwriteNewerUserIntent() {
        val desire = VpnStatusStore.persistDesiredConnection(specPath)
        assertTrue(VpnStatusStore.suspendForUpdate(desire))
        val replacement = "/data/session/replacement.json"
        val replacementSeq = VpnStatusStore.persistDesiredConnection(replacement)

        assertFalse(VpnStatusStore.suspendForUpdate(desire))
        assertFalse(VpnStatusStore.restoreAfterUpdate(desire + 1L, specPath))
        assertEquals(replacementSeq, VpnStatusStore.currentDesireSeq())
        assertEquals(replacement, VpnStatusStore.getPersistedSpecPath())
    }

    @Test
    fun recoveryGrantRequiresMatchingOnDesirePathAndSession() {
        val desire = VpnStatusStore.persistDesiredConnection(specPath)
        val otherPath = "/data/session/other.json"

        val wrongPath = VpnStatusStore.promoteRelayRecoveryGrant(desire, otherPath, sessionId, recoveryGrant)
        val wrongDesire = VpnStatusStore.promoteRelayRecoveryGrant(desire + 1L, specPath, sessionId, recoveryGrant)
        val granted = VpnStatusStore.promoteRelayRecoveryGrant(desire, specPath, sessionId, recoveryGrant)

        assertFalse(wrongPath)
        assertFalse(wrongDesire)
        assertTrue(granted)
        assertEquals(recoveryGrant, VpnStatusStore.readRelayRecoveryGrant(desire, specPath, sessionId))
        assertNull(VpnStatusStore.readRelayRecoveryGrant(desire, specPath, "other"))
        assertNull(VpnStatusStore.readRelayRecoveryGrant(desire, otherPath, sessionId))
    }

    @Test
    fun newOnOffAndSameDesireGiveUpRevokeRecoveryGrant() {
        val first = VpnStatusStore.persistDesiredConnection(specPath)
        VpnStatusStore.promoteRelayRecoveryGrant(first, specPath, sessionId, recoveryGrant)

        val reusedPath = VpnStatusStore.persistDesiredConnection(specPath)
        val completionFromFirst = VpnStatusStore.promoteRelayRecoveryGrant(first, specPath, sessionId, recoveryGrant)
        val nextGrantBeforeVerification = VpnStatusStore.readRelayRecoveryGrant(reusedPath, specPath, sessionId)
        VpnStatusStore.promoteRelayRecoveryGrant(reusedPath, specPath, sessionId, recoveryGrant)
        val staleGiveUp = VpnStatusStore.clearDesiredConnectionIfSeq(first)
        val afterStaleGiveUp = VpnStatusStore.readRelayRecoveryGrant(reusedPath, specPath, sessionId)
        VpnStatusStore.clearDesiredConnection()
        val afterOff = VpnStatusStore.readRelayRecoveryGrant(reusedPath, specPath, sessionId)
        val afterOffPromotion = VpnStatusStore.promoteRelayRecoveryGrant(reusedPath, specPath, sessionId, recoveryGrant)
        val third = VpnStatusStore.persistDesiredConnection(specPath)
        VpnStatusStore.promoteRelayRecoveryGrant(third, specPath, sessionId, recoveryGrant)
        val gaveUp = VpnStatusStore.clearDesiredConnectionIfSeq(third)
        val afterGiveUp = VpnStatusStore.readRelayRecoveryGrant(third, specPath, sessionId)
        val afterGiveUpPromotion = VpnStatusStore.promoteRelayRecoveryGrant(third, specPath, sessionId, recoveryGrant)

        assertFalse(completionFromFirst)
        assertNull(nextGrantBeforeVerification)
        assertFalse(staleGiveUp)
        assertEquals(recoveryGrant, afterStaleGiveUp)
        assertNull(afterOff)
        assertFalse(afterOffPromotion)
        assertTrue(gaveUp)
        assertNull(afterGiveUp)
        assertFalse(afterGiveUpPromotion)
    }

    @Test
    fun failedPreferenceCommitDoesNotPublishAnInMemoryGrant() {
        val desire = VpnStatusStore.persistDesiredConnection(specPath)
        prefs.commitSucceeds = false

        val accepted = VpnStatusStore.promoteRelayRecoveryGrant(desire, specPath, sessionId, recoveryGrant)

        assertFalse(accepted)
        assertNull(VpnStatusStore.readRelayRecoveryGrant(desire, specPath, sessionId))
        assertNull(prefs.getString("relay_recovery_grant", null))
    }

    @Test
    fun failedUserOnDoesNotSupplyAnAuthorizingDesire() {
        prefs.commitSucceeds = false

        val desire = VpnStatusStore.persistDesiredConnection(specPath)
        prefs.commitSucceeds = true
        val accepted = VpnStatusStore.promoteRelayRecoveryGrant(desire, specPath, sessionId, recoveryGrant)

        assertTrue(desire > 0L)
        assertFalse(accepted)
    }

    @Test
    fun corruptPreferenceRecordCannotAuthorizeRecovery() {
        val desire = VpnStatusStore.persistDesiredConnection(specPath)
        check(VpnStatusStore.promoteRelayRecoveryGrant(desire, specPath, sessionId, recoveryGrant))
        val validRecord = requireNotNull(prefs.getString("relay_recovery_grant", null))
        val wrongDesire = JSONObject(validRecord).put("desireSeq", "$desire")
        val emptyGrant = JSONObject(validRecord).put("recoveryGrant", JSONObject())
        val expiredGrant = JSONObject(validRecord)
        expiredGrant.getJSONObject("recoveryGrant").put("expiresAtUnixSecs", 1)

        for (record in listOf("malformed", wrongDesire.toString(), emptyGrant.toString(), expiredGrant.toString())) {
            prefs.edit().putString("relay_recovery_grant", record).commit()
            val loaded = VpnStatusStore.readRelayRecoveryGrant(desire, specPath, sessionId)

            assertNull(loaded)
        }
    }

    @Test
    fun recoveryReplacesSpecAndGrantTogetherWithoutAdvancingDesire() {
        val desire = VpnStatusStore.persistDesiredConnection(specPath)
        check(VpnStatusStore.promoteRelayRecoveryGrant(desire, specPath, sessionId, recoveryGrant))
        val newPath = "/data/session/new.json"
        val newId = "new"

        val replaced = VpnStatusStore.replaceRelayRecoverySpec(
            desire, specPath, sessionId, recoveryGrant, newPath, newId,
        )
        val replay = VpnStatusStore.replaceRelayRecoverySpec(
            desire, specPath, sessionId, recoveryGrant, "/data/session/another.json", "another",
        )

        assertTrue(replaced)
        assertFalse(replay)
        assertEquals(desire, VpnStatusStore.currentDesireSeq())
        assertEquals(newPath, VpnStatusStore.getPersistedSpecPath())
        assertEquals(recoveryGrant, VpnStatusStore.readRelayRecoveryGrant(desire, newPath, newId))
        assertNull(VpnStatusStore.readRelayRecoveryGrant(desire, specPath, sessionId))
    }

    @Test
    fun failedOrExpiredReplacementKeepsPreviousSpecAndAuthority() {
        val desire = VpnStatusStore.persistDesiredConnection(specPath)
        check(VpnStatusStore.promoteRelayRecoveryGrant(desire, specPath, sessionId, recoveryGrant))
        val newPath = "/data/session/new.json"
        var validations = 0

        prefs.commitSucceeds = false
        val failedCommit = VpnStatusStore.replaceRelayRecoverySpec(
            desire, specPath, sessionId, recoveryGrant, newPath, "new",
        )
        prefs.commitSucceeds = true
        val expiredDuringCommit = VpnStatusStore.replaceRelayRecoverySpec(
            desire, specPath, sessionId, recoveryGrant, newPath, "new",
            mayCommit = { ++validations == 1 },
        )

        assertFalse(failedCommit)
        assertFalse(expiredDuringCommit)
        assertEquals(specPath, VpnStatusStore.getPersistedSpecPath())
        assertEquals(recoveryGrant, VpnStatusStore.readRelayRecoveryGrant(desire, specPath, sessionId))
        assertNull(VpnStatusStore.readRelayRecoveryGrant(desire, newPath, "new"))
    }

    @Test
    fun lateRecoveredCandidateCannotReplaceNewOnOrOff() {
        val first = VpnStatusStore.persistDesiredConnection(specPath)
        check(VpnStatusStore.promoteRelayRecoveryGrant(first, specPath, sessionId, recoveryGrant))
        val newPath = "/data/session/new.json"

        val freshOn = VpnStatusStore.persistDesiredConnection(specPath)
        val afterNewOn = VpnStatusStore.replaceRelayRecoverySpec(
            first, specPath, sessionId, recoveryGrant, newPath, "new",
        )
        check(VpnStatusStore.promoteRelayRecoveryGrant(freshOn, specPath, sessionId, recoveryGrant))
        VpnStatusStore.clearDesiredConnection()
        val afterOff = VpnStatusStore.replaceRelayRecoverySpec(
            freshOn, specPath, sessionId, recoveryGrant, newPath, "new",
        )

        assertFalse(afterNewOn)
        assertFalse(afterOff)
        assertNull(VpnStatusStore.getPersistedSpecPath())
    }

    @Test
    fun durableRevocationBlocksOldGrantAfterFailedOffAndProcessRestart() {
        val revocations = MemoryRelayRecoveryRevocations()
        VpnStatusStore.resetForTests(prefs, revocations)
        val desire = VpnStatusStore.persistDesiredConnection(specPath)
        check(VpnStatusStore.promoteRelayRecoveryGrant(desire, specPath, sessionId, recoveryGrant))
        prefs.commitSucceeds = false

        VpnStatusStore.clearDesiredConnection()
        val reopened = prefs.reopenPersisted()
        VpnStatusStore.resetForTests(reopened, revocations)
        val grant = VpnStatusStore.readRelayRecoveryGrant(desire, specPath, sessionId)

        assertTrue(reopened.getBoolean("user_wants_vpn", false))
        assertEquals(desire, reopened.getLong("desire_seq", 0L))
        assertEquals(desire, revocations.revokedThrough())
        assertNull(grant)
    }

    @Test
    fun clearDesired_isSynchronous_beforeIsReconnectDesired() {
        VpnStatusStore.persistDesiredConnection("/data/session/spec.json")
        assertTrue(VpnStatusStore.isReconnectDesired())

        VpnStatusStore.clearDesiredConnection()

        assertFalse(
            "clearDesiredConnection must commit() so isReconnectDesired is false immediately",
            VpnStatusStore.isReconnectDesired(),
        )
        assertFalse(prefs.getBoolean("user_wants_vpn", true))
        assertEquals(null, prefs.getString("desired_spec_path", null))
    }

    @Test
    fun clearDesired_usesCommitNotApply() {
        VpnStatusStore.persistDesiredConnection("/data/session/spec.json")
        prefs.pendingApplyCount = 0
        prefs.commitCount = 0

        VpnStatusStore.clearDesiredConnection()

        assertTrue("clearDesired must call commit()", prefs.commitCount >= 1)
        assertEquals(
            "clearDesired must not rely on apply()",
            0,
            prefs.pendingApplyCount,
        )
        assertFalse(VpnStatusStore.isReconnectDesired())
    }

    @Test
    fun init_staysDisconnected_whenDesirePersistedWithoutService() {
        prefs.edit()
            .putBoolean("user_wants_vpn", true)
            .putString("desired_spec_path", "/data/session/spec.json")
            .commit()

        VpnStatusStore.rehydrateFromPrefs()

        val current = VpnStatusStore.current()
        assertEquals(VpnStatusStore.State.DISCONNECTED, current.state)
        assertNotEquals(VpnStatusStore.State.RECONNECTING, current.state)
        assertEquals(VpnStatusStore.WAITING_FOR_SERVICE_MESSAGE, current.message)
    }

    @Test
    fun resolveInitStatus_neverReturnsReconnecting() {
        val resolved = VpnStatusStore.resolveInitStatus(
            wantsVpn = true,
            persistedSpecPath = """{"ok":true}""",
            currentState = VpnStatusStore.State.DISCONNECTED,
        )

        requireNotNull(resolved)
        assertEquals(VpnStatusStore.State.DISCONNECTED, resolved.state)
        assertNotEquals(VpnStatusStore.State.RECONNECTING, resolved.state)
    }

    @Test
    fun resolveInitStatus_noopWhenNoDesire() {
        assertEquals(
            null,
            VpnStatusStore.resolveInitStatus(
                wantsVpn = false,
                persistedSpecPath = """{"ok":true}""",
                currentState = VpnStatusStore.State.DISCONNECTED,
            ),
        )
    }

    @Test
    fun update_assignsMonotonicSeqAndSessionId() {
        VpnStatusStore.update(
            state = VpnStatusStore.State.CONNECTING,
            message = "start",
            sessionId = "1",
            preserveSessionId = false,
        )
        val first = VpnStatusStore.current()
        VpnStatusStore.update(
            state = VpnStatusStore.State.CONNECTED,
            message = "up",
            sessionId = "1",
        )
        val second = VpnStatusStore.current()

        assertEquals("1", first.sessionId)
        assertEquals("1", second.sessionId)
        assertTrue("seq must increase", second.seq > first.seq)
        assertEquals(VpnStatusStore.State.CONNECTED, second.state)
    }

    @Test
    fun listener_isNotifiedInOrderOnDispatchThread() {
        val seen = mutableListOf<Pair<String, Long>>()
        VpnStatusStore.setChangeListener { status ->
            seen += status.state to status.seq
        }

        VpnStatusStore.update(VpnStatusStore.State.CONNECTING, sessionId = "2")
        VpnStatusStore.update(VpnStatusStore.State.CONNECTED, sessionId = "2")
        VpnStatusStore.drainListenerForTests()

        assertEquals(2, seen.size)
        assertEquals(VpnStatusStore.State.CONNECTING, seen[0].first)
        assertEquals(VpnStatusStore.State.CONNECTED, seen[1].first)
        assertTrue(seen[1].second > seen[0].second)
    }

    @Test
    fun clearChangeListener_comparesIdentity() {
        val kept = mutableListOf<String>()
        val first: (VpnStatusResponse) -> Unit = { kept += "first-${it.state}" }
        val second: (VpnStatusResponse) -> Unit = { kept += "second-${it.state}" }

        VpnStatusStore.setChangeListener(second)
        VpnStatusStore.clearChangeListener(first)
        VpnStatusStore.update(VpnStatusStore.State.CONNECTING, sessionId = "id")
        VpnStatusStore.drainListenerForTests()

        assertEquals(listOf("second-${VpnStatusStore.State.CONNECTING}"), kept)

        VpnStatusStore.clearChangeListener(second)
        VpnStatusStore.update(VpnStatusStore.State.CONNECTED, sessionId = "id")
        VpnStatusStore.drainListenerForTests()

        assertEquals(listOf("second-${VpnStatusStore.State.CONNECTING}"), kept)
    }

    @Test
    fun desireSeq_giveUpClearsOnlyWhenSeqStillCurrent() {
        val s1 = VpnStatusStore.persistDesiredConnection("/data/session/spec.json")
        val s2 = VpnStatusStore.clearDesiredConnection()
        val s3 = VpnStatusStore.persistDesiredConnection("/data/session/spec.json")
        assertEquals(listOf(1L, 2L, 3L), listOf(s1, s2, s3))

        assertFalse(VpnStatusStore.clearDesiredConnectionIfSeq(s2))
        assertTrue("stale give-up must not clear a newer ON", VpnStatusStore.isReconnectDesired())

        assertTrue(VpnStatusStore.clearDesiredConnectionIfSeq(s3))
        assertFalse(VpnStatusStore.isReconnectDesired())
        assertEquals("give-up does not bump seq", 3L, VpnStatusStore.currentDesireSeq())
    }

    @Test
    fun metricsSessionId_persistsAndClears() {
        assertEquals(null, VpnStatusStore.getMetricsSessionId())
        VpnStatusStore.persistMetricsSessionId("uuid-1")
        assertEquals("uuid-1", VpnStatusStore.getMetricsSessionId())
        VpnStatusStore.persistMetricsSessionId(null)
        assertEquals(null, VpnStatusStore.getMetricsSessionId())
    }

    @Test
    fun markReconnectGaveUp_clearsDesiredAndDisconnects() {
        val seq = VpnStatusStore.persistDesiredConnection("/data/session/spec.json")
        VpnStatusStore.update(
            state = VpnStatusStore.State.RECONNECTING,
            message = "Восстанавливаем VPN-подключение",
            listening = false,
        )

        VpnStatusStore.markReconnectGaveUp(ReconnectPolicy.GIVE_UP_MESSAGE, seq)

        assertFalse(VpnStatusStore.isReconnectDesired())
        assertEquals(VpnStatusStore.State.DISCONNECTED, VpnStatusStore.current().state)
        assertEquals(ReconnectPolicy.GIVE_UP_MESSAGE, VpnStatusStore.current().message)
    }

    @Test
    fun purgeLegacyPrefs_removesLegacyConfig_keepsOtherKeys() {
        prefs.edit()
            .putString("desired_config_json", "{\"secret\":true}")
            .putString("desired_spec_path", "/data/session/spec.json")
            .putBoolean("user_wants_vpn", true)
            .putLong("desire_seq", 7L)
            .commit()

        VpnStatusStore.purgeLegacyPrefs()

        assertFalse(prefs.contains("desired_config_json"))
        assertEquals("/data/session/spec.json", prefs.getString("desired_spec_path", null))
        assertTrue(prefs.getBoolean("user_wants_vpn", false))
        assertEquals(7L, prefs.getLong("desire_seq", 0L))
    }

    @Test
    fun purgeLegacyPrefs_withoutLegacyKey_leavesPrefsUntouched() {
        prefs.edit().putString("desired_spec_path", "/s.json").putLong("desire_seq", 3L).commit()
        val before = prefs.all.toMap()
        prefs.commitCount = 0

        VpnStatusStore.purgeLegacyPrefs()

        assertEquals(before, prefs.all.toMap())
        assertEquals(0, prefs.commitCount)
    }

    @Test
    fun purgeLegacyPrefs_isIdempotent() {
        prefs.edit().putString("desired_config_json", "x").putLong("desire_seq", 1L).commit()

        VpnStatusStore.purgeLegacyPrefs()
        val afterFirst = prefs.all.toMap()
        VpnStatusStore.purgeLegacyPrefs()

        assertEquals(afterFirst, prefs.all.toMap())
        assertFalse(prefs.contains("desired_config_json"))
    }

    private fun collectPublished(block: () -> Unit): List<String> {
        // Finish callbacks from test setup before attaching the recorder.
        VpnStatusStore.drainListenerForTests()
        val published = java.util.Collections.synchronizedList(mutableListOf<String>())
        VpnStatusStore.setChangeListener { published.add(it.state) }
        block()
        VpnStatusStore.drainListenerForTests()
        return published
    }

    @Test
    fun controlledReconnect_publishesReconnectingInsteadOfTransientStates() {
        VpnStatusStore.update(VpnStatusStore.State.CONNECTED, listening = true)
        val published = collectPublished {
            VpnStatusStore.setControlledReconnect(true)
            VpnStatusStore.update(VpnStatusStore.State.DISCONNECTING)
            VpnStatusStore.update(VpnStatusStore.State.DISCONNECTED)
            VpnStatusStore.update(VpnStatusStore.State.PREPARING)
            VpnStatusStore.update(VpnStatusStore.State.CONNECTING)
            VpnStatusStore.update(VpnStatusStore.State.CONNECTED, listening = true)
        }
        assertEquals(
            listOf(
                VpnStatusStore.State.RECONNECTING,
                VpnStatusStore.State.RECONNECTING,
                VpnStatusStore.State.RECONNECTING,
                VpnStatusStore.State.RECONNECTING,
                VpnStatusStore.State.CONNECTED,
            ),
            published,
        )
    }

    @Test
    fun controlledReconnect_keepsTheTrueStateForTheSequencer() {
        VpnStatusStore.setControlledReconnect(true)
        VpnStatusStore.update(VpnStatusStore.State.DISCONNECTED)
        // Only the pushed copy is masked: probe/start decisions read the real state.
        assertEquals(VpnStatusStore.State.DISCONNECTED, VpnStatusStore.current().state)
    }

    @Test
    fun controlledReconnect_unmarkedStatesAreNeverMasked() {
        val published = collectPublished {
            VpnStatusStore.update(VpnStatusStore.State.DISCONNECTING)
            VpnStatusStore.update(VpnStatusStore.State.DISCONNECTED)
        }
        assertEquals(
            listOf(VpnStatusStore.State.DISCONNECTING, VpnStatusStore.State.DISCONNECTED),
            published,
        )
    }

    @Test
    fun controlledReconnect_clearingRepublishesTheRealState() {
        VpnStatusStore.setControlledReconnect(true)
        VpnStatusStore.update(VpnStatusStore.State.DISCONNECTED)
        val published = collectPublished { VpnStatusStore.setControlledReconnect(false) }
        // User Disconnect / failed flow: the UI converges on the real state, not the mask.
        assertEquals(listOf(VpnStatusStore.State.DISCONNECTED), published)
    }

    @Test
    fun controlledReconnect_settledErrorClearsTheMarker() {
        VpnStatusStore.setControlledReconnect(true)
        VpnStatusStore.update(VpnStatusStore.State.ERROR, "boom")
        val published = collectPublished {
            VpnStatusStore.update(VpnStatusStore.State.DISCONNECTED)
        }
        assertEquals(listOf(VpnStatusStore.State.DISCONNECTED), published)
    }

    @Test
    fun controlledReconnect_serviceGiveUpIsFinalNotMasked() {
        VpnStatusStore.setControlledReconnect(true)
        val published = collectPublished { VpnStatusStore.markReconnectGaveUp("gave up", 0L) }
        assertEquals(listOf(VpnStatusStore.State.DISCONNECTED), published)
    }
}

/**
 * In-memory SharedPreferences where [apply] does NOT flush immediately,
 * so tests can prove production code uses synchronous [commit].
 */
internal class DeferredApplySharedPreferences : SharedPreferences {
    private val values = linkedMapOf<String, Any?>()
    private val persisted = linkedMapOf<String, Any?>()
    private val listeners = linkedSetOf<SharedPreferences.OnSharedPreferenceChangeListener>()

    var commitCount: Int = 0
    var pendingApplyCount: Int = 0
    var commitSucceeds: Boolean = true

    fun reopenPersisted(): DeferredApplySharedPreferences = DeferredApplySharedPreferences().also {
        it.values.putAll(persisted)
        it.persisted.putAll(persisted)
    }

    override fun getAll(): MutableMap<String, *> = values.toMutableMap()

    override fun getString(key: String?, defValue: String?): String? {
        val value = values[key] as? String
        return value ?: defValue
    }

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
    ) {
        if (listener != null) {
            listeners.add(listener)
        }
    }

    override fun unregisterOnSharedPreferenceChangeListener(
        listener: SharedPreferences.OnSharedPreferenceChangeListener?,
    ) {
        listeners.remove(listener)
    }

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
            commitCount += 1
            if (commitSucceeds) {
                persisted.clear()
                persisted.putAll(values)
            }
            return commitSucceeds
        }

        override fun apply() {
            // Intentionally deferred: production critical paths must use commit().
            pendingApplyCount += 1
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

private class MemoryRelayRecoveryRevocations : RelayRecoveryRevocations {
    private var through = 0L

    override fun revokedThrough(): Long = through

    override fun revokeThrough(desireSeq: Long): Boolean {
        through = maxOf(through, desireSeq)
        return true
    }
}
