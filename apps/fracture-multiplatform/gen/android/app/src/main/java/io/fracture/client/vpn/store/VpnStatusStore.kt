package io.fracture.client.vpn.store

import android.content.Context
import android.content.SharedPreferences
import android.util.Log
import app.tauri.plugin.JSObject
import io.fracture.client.FractureVpnService
import io.fracture.client.core.RelayRecoveryGrant
import io.fracture.client.core.integralLong
import io.fracture.client.vpn.store.recovery.FileRelayRecoveryRevocations
import io.fracture.client.vpn.store.recovery.RelayRecoveryRevocations
import java.io.File
import java.util.concurrent.ExecutionException
import java.util.concurrent.Executors
import java.util.concurrent.Future
import java.util.concurrent.TimeUnit
import java.util.concurrent.TimeoutException
import org.json.JSONObject

data class VpnStatusResponse(
    val state: String,
    val message: String? = null,
    val activeOutbound: String? = null,
    val listening: Boolean = false,
    val seq: Long = 0L,
    val sessionId: String? = null,
) {
    fun toJSObject(): JSObject {
        val obj = JSObject()
        obj.put("state", state)
        if (message != null) {
            obj.put("message", message)
        } else {
            obj.put("message", null)
        }
        if (activeOutbound != null) {
            obj.put("active_outbound", activeOutbound)
        } else {
            obj.put("active_outbound", null)
        }
        obj.put("listening", listening)
        obj.put("seq", seq)
        if (sessionId != null) {
            obj.put("session_id", sessionId)
        } else {
            obj.put("session_id", null)
        }
        return obj
    }
}

object VpnStatusStore {
    object State {
        const val DISCONNECTED = "disconnected"
        const val PREPARING = "preparing"
        const val CONNECTING = "connecting"
        const val CONNECTED = "connected"
        const val RECONNECTING = "reconnecting"
        const val DISCONNECTING = "disconnecting"
        const val PERMISSION_DENIED = "permission_denied"
        const val PERMISSION_REQUIRED = "permission_required"
        const val REVOKED = "revoked"
        const val ANOTHER_VPN_ACTIVE = "another_vpn_active"
        const val NO_SUBSCRIPTION = "no_subscription"
        const val XRAY_RUNTIME_MISSING = "xray_runtime_missing"
        const val ERROR = "error"
    }

    /**
     * States a controlled reconnect (Rust-owned, amend1 R4) publishes as RECONNECTING. Mirrors
     * Rust's `ConnectState::decorate`; Kotlin computes nothing beyond honoring the flag.
     */
    private val MASKED_DURING_CONTROLLED_RECONNECT = setOf(
        State.DISCONNECTED,
        State.DISCONNECTING,
        State.CONNECTING,
        State.PREPARING,
    )

    /** The status pushed to the UI: the real [snapshot], or RECONNECTING while the flag masks it. */
    internal fun publishedStatus(snapshot: VpnStatusResponse, controlledReconnect: Boolean): VpnStatusResponse {
        return if (controlledReconnect && snapshot.state in MASKED_DURING_CONTROLLED_RECONNECT) {
            snapshot.copy(state = State.RECONNECTING)
        } else {
            snapshot
        }
    }

    private const val TAG = "VpnStatusStore"
    private const val PREFS_NAME = "fracture_vpn_status"
    private const val KEY_SPEC_PATH = "desired_spec_path"
    private const val KEY_USER_WANTS_VPN = "user_wants_vpn"
    private const val KEY_DESIRE_SEQ = "desire_seq"
    private const val KEY_RELAY_RECOVERY_GRANT = "relay_recovery_grant"
    private const val RELAY_RECOVERY_REVOCATIONS = "relay-recovery-revoked-through-v1"
    private const val KEY_METRICS_SESSION_ID = "metrics_session_id"
    private const val LEGACY_KEY_CONFIG_JSON = "desired_config_json"

    internal const val WAITING_FOR_SERVICE_MESSAGE =
        "Ожидаем запуск VPN-сервиса для восстановления подключения"

    private val lock = Any()

    private val persistExecutor = Executors.newSingleThreadExecutor { runnable ->
        Thread(runnable, "fracture-vpn-prefs").apply { isDaemon = true }
    }

    private val listenerExecutor = Executors.newSingleThreadExecutor { runnable ->
        Thread(runnable, "fracture-vpn-status-dispatch").apply { isDaemon = true }
    }

    /** Accessed only on [persistExecutor]. A failed ON still carries its ordering sequence. */
    private var uncommittedDesireSeq: Long? = null
    private var revokedInProcessThrough: Long = 0L

    @Volatile
    private var appContext: Context? = null

    @Volatile
    private var testSharedPreferences: SharedPreferences? = null

    @Volatile
    private var testRecoveryRevocations: RelayRecoveryRevocations? = null

    @Volatile
    private var status = VpnStatusResponse(state = State.DISCONNECTED)

    @Volatile
    private var changeListener: ((VpnStatusResponse) -> Unit)? = null

    private var seq: Long = 0L

    /** Guarded by [lock]. Only the published state is masked; [status] and the sequencer see the truth. */
    private var controlledReconnect = false

    fun init(context: Context) {
        appContext = context.applicationContext
        VpnLogStore.init(context.applicationContext)
        purgeLegacyPrefs()
        rehydrateFromPrefs()
    }

    /** Pre-BE-08 builds stored the full xray config (server credentials) under this key; drop it. */
    internal fun purgeLegacyPrefs() {
        runOnPersistExecutor(Unit) {
            val prefs = sharedPreferences() ?: return@runOnPersistExecutor
            if (prefs.contains(LEGACY_KEY_CONFIG_JSON)) {
                prefs.edit().remove(LEGACY_KEY_CONFIG_JSON).commit()
            }
        }
    }

    fun setChangeListener(listener: ((VpnStatusResponse) -> Unit)?) {
        synchronized(lock) {
            changeListener = listener
        }
    }

    fun clearChangeListener(listener: ((VpnStatusResponse) -> Unit)) {
        synchronized(lock) {
            if (changeListener === listener) {
                changeListener = null
            }
        }
    }

    fun current(): VpnStatusResponse = status

    fun update(
        state: String,
        message: String? = null,
        activeOutbound: String? = null,
        listening: Boolean = false,
        preserveOutbound: Boolean = false,
        sessionId: String? = null,
        preserveSessionId: Boolean = true,
    ) {
        val snapshot = synchronized(lock) {
            val outbound = when {
                activeOutbound != null -> activeOutbound
                preserveOutbound -> status.activeOutbound
                else -> null
            }
            val nextSession = when {
                sessionId != null -> sessionId
                preserveSessionId -> status.sessionId
                else -> null
            }
            seq += 1L
            status = VpnStatusResponse(
                state = state,
                message = message,
                activeOutbound = outbound,
                listening = listening,
                seq = seq,
                sessionId = nextSession,
            )
            publishLocked()
        }
        dispatchListener(snapshot)
    }

    fun updateFromSnapshot(snapshot: VpnStatusResponse) {
        val stamped = synchronized(lock) {
            seq = maxOf(seq + 1L, snapshot.seq)
            status = snapshot.copy(seq = seq)
            publishLocked()
        }
        dispatchListener(stamped)
    }

    /**
     * Rust marks a controlled reconnect (stop → forced probe → restart) so the pushed
     * `vpnStatusChanged` never flashes DISCONNECTING/DISCONNECTED in between. Cleared by Rust
     * when the flow ends on any path, and here by any settled state (CONNECTED, ERROR, ...)
     * or a service give-up. Turning it off republishes the real state.
     */
    fun setControlledReconnect(active: Boolean) {
        val snapshot = synchronized(lock) {
            if (controlledReconnect == active) return
            controlledReconnect = active
            if (active) return
            seq += 1L
            status = status.copy(seq = seq)
            status
        }
        dispatchListener(snapshot)
    }

    /** Applies the flag's auto-clear and returns what listeners receive. Caller holds [lock]. */
    private fun publishLocked(): VpnStatusResponse {
        if (status.state !in MASKED_DURING_CONTROLLED_RECONNECT) {
            controlledReconnect = false
        }
        return publishedStatus(status, controlledReconnect)
    }

    /** User ON. The plugin is the only caller; returns the new desire seq. */
    fun persistDesiredConnection(specPath: String): Long {
        return runOnPersistExecutor(0L) {
            val prefs = sharedPreferences() ?: return@runOnPersistExecutor 0L
            val next = prefs.getLong(KEY_DESIRE_SEQ, 0L) + 1L
            revokeRecoveryBeforeClearing(prefs)
            uncommittedDesireSeq = next
            val stored = prefs.edit()
                .putString(KEY_SPEC_PATH, specPath)
                .putBoolean(KEY_USER_WANTS_VPN, true)
                .putLong(KEY_DESIRE_SEQ, next)
                .remove(KEY_RELAY_RECOVERY_GRANT)
                .commit()
            if (stored) uncommittedDesireSeq = null
            next
        }
    }

    /** User OFF. The plugin is the only caller; returns the new desire seq. */
    fun clearDesiredConnection(): Long {
        return runOnPersistExecutor(0L) {
            val prefs = sharedPreferences() ?: return@runOnPersistExecutor 0L
            val next = prefs.getLong(KEY_DESIRE_SEQ, 0L) + 1L
            revokeRecoveryBeforeClearing(prefs)
            prefs.edit()
                .remove(KEY_SPEC_PATH)
                .putBoolean(KEY_USER_WANTS_VPN, false)
                .putLong(KEY_DESIRE_SEQ, next)
                .remove(KEY_RELAY_RECOVERY_GRANT)
                .commit()
            next
        }
    }

    /** Reserve an OFF sequence for the installer without overriding a newer user command. */
    internal fun suspendForUpdate(expectedSeq: Long): Boolean = runOnPersistExecutor(false, awaitCommit = true) {
        val prefs = sharedPreferences() ?: return@runOnPersistExecutor false
        if (prefs.getLong(KEY_DESIRE_SEQ, 0L) != expectedSeq) return@runOnPersistExecutor false
        revokeRecoveryBeforeClearing(prefs)
        prefs.edit()
            .remove(KEY_SPEC_PATH)
            .putBoolean(KEY_USER_WANTS_VPN, false)
            .putLong(KEY_DESIRE_SEQ, expectedSeq + 1)
            .remove(KEY_RELAY_RECOVERY_GRANT)
            .commit()
    }

    internal fun restoreAfterUpdate(expectedSeq: Long, specPath: String): Boolean =
        runOnPersistExecutor(false, awaitCommit = true) {
            val prefs = sharedPreferences() ?: return@runOnPersistExecutor false
            if (prefs.getLong(KEY_DESIRE_SEQ, 0L) != expectedSeq ||
                prefs.getBoolean(KEY_USER_WANTS_VPN, false)
            ) {
                return@runOnPersistExecutor false
            }
            prefs.edit()
                .putString(KEY_SPEC_PATH, specPath)
                .putBoolean(KEY_USER_WANTS_VPN, true)
                .putLong(KEY_DESIRE_SEQ, expectedSeq + 1)
                .commit()
        }

    /**
     * Service give-up (retry cap, timeout, revoke, fatal start error): clears desire
     * only if no newer user intent was persisted since [seq]. Does not bump the seq.
     */
    fun clearDesiredConnectionIfSeq(seq: Long): Boolean {
        return runOnPersistExecutor(false) {
            val prefs = sharedPreferences() ?: return@runOnPersistExecutor false
            if (prefs.getLong(KEY_DESIRE_SEQ, 0L) != seq) {
                return@runOnPersistExecutor false
            }
            revokeRecoveryBeforeClearing(prefs)
            prefs.edit()
                .remove(KEY_SPEC_PATH)
                .putBoolean(KEY_USER_WANTS_VPN, false)
                .remove(KEY_RELAY_RECOVERY_GRANT)
                .commit()
        }
    }

    /** Called after the new relay tunnel proves live egress, on the service lifecycle worker. */
    internal fun promoteRelayRecoveryGrant(
        desireSeq: Long,
        specPath: String,
        sessionId: String,
        grant: RelayRecoveryGrant,
    ): Boolean = runOnPersistExecutor(false) {
        val prefs = sharedPreferences() ?: return@runOnPersistExecutor false
        if (sessionId.isBlank() || !matchesDesiredConnection(prefs, desireSeq, specPath) ||
            grant.expiresAtUnixSecs <= System.currentTimeMillis() / 1_000L
        ) {
            return@runOnPersistExecutor false
        }
        val record = recoveryRecord(desireSeq, specPath, sessionId, grant)
        var committed = false
        try {
            committed = prefs.edit().putString(KEY_RELAY_RECOVERY_GRANT, record.toString()).commit()
            committed
        } finally {
            if (!committed) {
                // Android updates its in-memory preferences before the durable write.
                prefs.edit().remove(KEY_RELAY_RECOVERY_GRANT).commit()
            }
        }
    }

    internal fun readRelayRecoveryGrant(
        desireSeq: Long,
        specPath: String,
        sessionId: String,
    ): RelayRecoveryGrant? = runOnPersistExecutor<RelayRecoveryGrant?>(null) {
        val prefs = sharedPreferences() ?: return@runOnPersistExecutor null
        readRelayRecoveryGrantLocked(prefs, desireSeq, specPath, sessionId)
    }

    /** Replace the verified recovery target and its grant with one committed preferences edit. */
    internal fun replaceRelayRecoverySpec(
        desireSeq: Long,
        oldSpecPath: String,
        oldSessionId: String,
        expectedGrant: RelayRecoveryGrant,
        newSpecPath: String,
        newSessionId: String,
        mayCommit: () -> Boolean = { true },
    ): Boolean = runOnPersistExecutor(false, awaitCommit = true) {
        val prefs = sharedPreferences() ?: return@runOnPersistExecutor false
        if (newSpecPath.isBlank() || newSpecPath == oldSpecPath ||
            newSessionId.isBlank() || newSessionId == oldSessionId ||
            readRelayRecoveryGrantLocked(prefs, desireSeq, oldSpecPath, oldSessionId) != expectedGrant ||
            !mayCommit()
        ) {
            return@runOnPersistExecutor false
        }
        val previous = requireNotNull(prefs.getString(KEY_RELAY_RECOVERY_GRANT, null))
        val replacement = recoveryRecord(desireSeq, newSpecPath, newSessionId, expectedGrant)
        var committed = false
        try {
            committed = prefs.edit()
                .putString(KEY_SPEC_PATH, newSpecPath)
                .putString(KEY_RELAY_RECOVERY_GRANT, replacement.toString())
                .commit() && mayCommit()
            committed
        } finally {
            if (!committed) {
                prefs.edit()
                    .putString(KEY_SPEC_PATH, oldSpecPath)
                    .putString(KEY_RELAY_RECOVERY_GRANT, previous)
                    .commit()
            }
        }
    }

    private fun recoveryRecord(
        desireSeq: Long,
        specPath: String,
        sessionId: String,
        grant: RelayRecoveryGrant,
    ): JSONObject = JSONObject()
        .put("version", 1)
        .put("desireSeq", desireSeq)
        .put("specPath", specPath)
        .put("sessionId", sessionId)
        .put("recoveryGrant", grant.toJson())

    private fun readRelayRecoveryGrantLocked(
        prefs: SharedPreferences,
        desireSeq: Long,
        specPath: String,
        sessionId: String,
    ): RelayRecoveryGrant? {
        if (sessionId.isBlank() || !matchesDesiredConnection(prefs, desireSeq, specPath)) return null
        return try {
            val json = prefs.getString(KEY_RELAY_RECOVERY_GRANT, null) ?: return null
            val record = JSONObject(json)
            if (record.integralLong("version") != 1L || record.integralLong("desireSeq") != desireSeq ||
                record.opt("specPath") != specPath || record.opt("sessionId") != sessionId
            ) {
                return null
            }
            record.optJSONObject("recoveryGrant")
                ?.let { RelayRecoveryGrant.parse(it) }
                ?.takeIf { it.expiresAtUnixSecs > System.currentTimeMillis() / 1_000L }
        } catch (_: Exception) {
            null
        }
    }

    internal fun isCurrentDesiredConnection(desireSeq: Long, specPath: String): Boolean =
        runOnPersistExecutor(false) {
            val prefs = sharedPreferences() ?: return@runOnPersistExecutor false
            desiredConnectionMatches(prefs, desireSeq, specPath)
        }

    private fun matchesDesiredConnection(
        prefs: SharedPreferences,
        desireSeq: Long,
        specPath: String,
    ): Boolean {
        if (desireSeq <= revokedInProcessThrough || uncommittedDesireSeq == desireSeq ||
            !desiredConnectionMatches(prefs, desireSeq, specPath)
        ) {
            return false
        }
        val revokedThrough = recoveryRevocations()?.revokedThrough() ?: return false
        return desireSeq > revokedThrough
    }

    private fun recoveryRevocations(): RelayRecoveryRevocations? =
        testRecoveryRevocations ?: appContext?.let {
            FileRelayRecoveryRevocations(File(it.filesDir, RELAY_RECOVERY_REVOCATIONS))
        }

    private fun revokeRecoveryBeforeClearing(prefs: SharedPreferences) {
        if (!prefs.contains(KEY_RELAY_RECOVERY_GRANT)) return
        val desireSeq = prefs.getLong(KEY_DESIRE_SEQ, 0L)
        revokedInProcessThrough = maxOf(revokedInProcessThrough, desireSeq)
        if (runCatching { recoveryRevocations()?.revokeThrough(desireSeq) }.getOrNull() != true) {
            Log.w(TAG, "Could not persist relay recovery revocation")
        }
    }

    private fun desiredConnectionMatches(
        prefs: SharedPreferences,
        desireSeq: Long,
        specPath: String,
    ): Boolean = specPath.isNotBlank() &&
        prefs.getLong(KEY_DESIRE_SEQ, 0L) == desireSeq &&
        prefs.getBoolean(KEY_USER_WANTS_VPN, false) &&
        prefs.getString(KEY_SPEC_PATH, null) == specPath

    fun currentDesireSeq(): Long {
        return sharedPreferences()?.getLong(KEY_DESIRE_SEQ, 0L) ?: 0L
    }

    fun getMetricsSessionId(): String? {
        return sharedPreferences()?.getString(KEY_METRICS_SESSION_ID, null)?.takeIf { it.isNotEmpty() }
    }

    fun persistMetricsSessionId(id: String?) {
        runOnPersistExecutor(Unit) {
            val prefs = sharedPreferences() ?: return@runOnPersistExecutor
            val editor = prefs.edit()
            if (id == null) editor.remove(KEY_METRICS_SESSION_ID) else editor.putString(KEY_METRICS_SESSION_ID, id)
            editor.commit()
        }
    }

    /**
     * Terminal auto-reconnect give-up: clear desire (if still [desireSeq]) and land in DISCONNECTED.
     * Used by [FractureVpnService.terminateReconnectAttempts] and unit tests for that path.
     */
    internal fun markReconnectGaveUp(message: String, desireSeq: Long) {
        clearDesiredConnectionIfSeq(desireSeq)
        // A give-up is final: it must not stay masked as a reconnect.
        synchronized(lock) { controlledReconnect = false }
        update(
            state = State.DISCONNECTED,
            message = message,
            listening = false,
        )
    }

    /** Path of the Rust-written session spec; the config itself is never copied into prefs. */
    fun getPersistedSpecPath(): String? {
        val prefs = sharedPreferences() ?: return null
        return prefs.getString(KEY_SPEC_PATH, null)
            ?.trim()
            ?.takeIf { it.isNotEmpty() }
    }

    const val SPEC_MISSING_MESSAGE = "Session spec missing"

    /**
     * START / auto-reconnect found no readable spec: fail closed into ERROR (valid from every
     * state in the sequencer table) and drop the desire so nothing retries a missing file.
     */
    internal fun markSpecMissing(desireSeq: Long) {
        clearDesiredConnectionIfSeq(desireSeq)
        update(state = State.ERROR, message = SPEC_MISSING_MESSAGE, listening = false)
    }

    fun isReconnectDesired(): Boolean {
        val prefs = sharedPreferences() ?: return false
        return prefs.getBoolean(KEY_USER_WANTS_VPN, false) && getPersistedSpecPath() != null
    }

    /**
     * Store cannot start VpnService. Persisted desire must not enter RECONNECTING
     * without a live service — that is a dead-end state.
     */
    internal fun resolveInitStatus(
        wantsVpn: Boolean,
        persistedSpecPath: String?,
        currentState: String,
    ): VpnStatusResponse? {
        if (
            wantsVpn &&
            !persistedSpecPath.isNullOrEmpty() &&
            currentState == State.DISCONNECTED
        ) {
            return VpnStatusResponse(
                state = State.DISCONNECTED,
                message = WAITING_FOR_SERVICE_MESSAGE,
            )
        }
        return null
    }

    internal fun rehydrateFromPrefs() {
        synchronized(lock) {
            val prefs = sharedPreferences() ?: return
            val wantsVpn = prefs.getBoolean(KEY_USER_WANTS_VPN, false)
            val persistedSpecPath = prefs.getString(KEY_SPEC_PATH, null)?.trim()
            resolveInitStatus(wantsVpn, persistedSpecPath, status.state)?.let { next ->
                seq += 1L
                status = next.copy(seq = seq, sessionId = status.sessionId)
            }
        }
    }

    internal fun resetForTests(
        prefs: SharedPreferences? = null,
        recoveryRevocations: RelayRecoveryRevocations? = null,
    ) {
        drainExecutors()
        runOnPersistExecutor(Unit) {
            uncommittedDesireSeq = null
            revokedInProcessThrough = 0L
        }
        synchronized(lock) {
            testSharedPreferences = prefs
            testRecoveryRevocations = recoveryRevocations ?: prefs?.let {
                object : RelayRecoveryRevocations {
                    private var through = 0L
                    override fun revokedThrough(): Long = through
                    override fun revokeThrough(desireSeq: Long): Boolean {
                        through = maxOf(through, desireSeq)
                        return true
                    }
                }
            }
            appContext = null
            seq = 0L
            status = VpnStatusResponse(state = State.DISCONNECTED)
            controlledReconnect = false
            changeListener = null
        }
    }

    internal fun drainListenerForTests() {
        drainExecutors()
    }

    private fun dispatchListener(snapshot: VpnStatusResponse) {
        listenerExecutor.execute {
            val listener = synchronized(lock) { changeListener }
            listener?.invoke(snapshot)
        }
    }

    private fun <T> runOnPersistExecutor(
        fallback: T,
        awaitCommit: Boolean = false,
        work: () -> T,
    ): T {
        try {
            val result = persistExecutor.submit<T>(work)
            return if (awaitCommit) awaitReplacement(result) else result.get(3, TimeUnit.SECONDS)
        } catch (_: TimeoutException) {
            Log.w(TAG, "persist executor timed out after 3s")
        } catch (interrupted: InterruptedException) {
            Thread.currentThread().interrupt()
            Log.w(TAG, "persist executor interrupted")
        } catch (failed: ExecutionException) {
            Log.w(TAG, "persist executor failed", failed.cause ?: failed)
        }
        return fallback
    }

    /** A staged spec can be removed only once its pointer replacement has definitely settled. */
    private fun <T> awaitReplacement(result: Future<T>): T {
        var interrupted = false
        try {
            while (true) {
                try {
                    return result.get()
                } catch (_: InterruptedException) {
                    interrupted = true
                }
            }
        } finally {
            if (interrupted) Thread.currentThread().interrupt()
        }
    }

    private fun drainExecutors() {
        persistExecutor.submit { }.get(3, TimeUnit.SECONDS)
        listenerExecutor.submit { }.get(3, TimeUnit.SECONDS)
    }

    private fun sharedPreferences(): SharedPreferences? {
        testSharedPreferences?.let { return it }
        val context = appContext ?: return null
        return context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
    }
}
