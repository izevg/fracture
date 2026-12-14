package io.fracture.client

import android.app.ActivityManager
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.net.NetworkRequest
import android.net.VpnService
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.ParcelFileDescriptor
import android.os.ResultReceiver
import android.os.SystemClock
import androidx.core.content.IntentCompat
import android.util.Log
import androidx.core.app.NotificationCompat
import io.fracture.client.core.ReconnectPolicy
import io.fracture.client.core.RelaySessionIntent
import io.fracture.client.core.XraySessionSpec
import io.fracture.client.vpn.PendingStartTracker
import io.fracture.client.vpn.VpnLifecycleSequencer
import io.fracture.client.vpn.VpnServiceLifecycle
import io.fracture.client.vpn.VpnTunBootstrap
import io.fracture.client.vpn.relay.ActiveSessionOwnership
import io.fracture.client.vpn.relay.RelayLossReason
import io.fracture.client.vpn.relay.RelayPrepareCompletion
import io.fracture.client.vpn.relay.RelayRebuildBridge
import io.fracture.client.vpn.relay.RelaySessionCoordinator
import io.fracture.client.vpn.relay.RelaySocketProtector
import io.fracture.client.vpn.relay.RelayStartGate
import io.fracture.client.vpn.relay.egress.RelayEgressPlan
import io.fracture.client.vpn.telemetry.AndroidTunnelPingProbe
import io.fracture.client.vpn.relay.recovery.RelayRecoveryAttempt
import io.fracture.client.vpn.relay.recovery.RelayRecoveryNative
import io.fracture.client.vpn.relay.recovery.RelayRecoveryPlan
import io.fracture.client.vpn.store.VpnLogStore
import io.fracture.client.vpn.store.VpnMetricsStore
import io.fracture.client.vpn.store.VpnStatusStore
import io.fracture.client.xray.LibXrayFacade
import io.fracture.client.xray.XrayRuntime
import io.fracture.client.xray.XrayRuntimeException
import java.io.File
import java.util.concurrent.Executors
import java.util.concurrent.RejectedExecutionException
import java.util.concurrent.ScheduledExecutorService
import java.util.concurrent.ScheduledFuture
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong

class FractureVpnService : VpnService() {
    companion object {
        private const val TAG = "FractureVpnService"

        const val ACTION_START = "io.fracture.client.vpn.START"
        const val ACTION_STOP = "io.fracture.client.vpn.STOP"
        const val ACTION_RESUME_AFTER_UPDATE = "io.fracture.client.vpn.RESUME_AFTER_UPDATE"
        const val ACTION_PREPARE_RELAY = "io.fracture.client.vpn.PREPARE_RELAY"
        const val ACTION_STOP_RELAY_IF_IDLE = "io.fracture.client.vpn.STOP_RELAY_IF_IDLE"
        const val EXTRA_SPEC_PATH = "spec_path"
        const val EXTRA_DESIRE_SEQ = "desire_seq"
        const val EXTRA_STOP_RESULT = "stop_result"
        const val EXTRA_RELAY_REQUEST = "relay_request"
        const val EXTRA_RELAY_SESSION_ID = "relay_session_id"
        const val EXTRA_RELAY_GENERATION = "relay_generation"
        const val EXTRA_RELAY_LEASE = "relay_lease"
        const val EXTRA_RELAY_EPOCH = "relay_network_epoch"
        const val EXTRA_RELAY_REQUIRED = "relay_required"
        const val EXTRA_RELAY_ATTEMPT_ID = "relay_attempt_id"

        private const val NOTIFICATION_CHANNEL_ID = "fracture_vpn"
        private const val NOTIFICATION_ID = 1001
        private const val LOG_SYNC_INTERVAL_MS = 2000L
        private const val METRICS_STOP_AWAIT_MS = 1500L
        private const val PING_DIRECT_FOREGROUND_MS = 10_000L
        private const val PING_RELAY_FOREGROUND_MS = 15_000L
        private const val PING_BACKGROUND_MS = 20_000L
        private const val PING_DIRECT_TIMEOUT_MS = 8_000
        private const val PING_RELAY_TIMEOUT_MS = 10_000
        private const val PING_FAILURE_THRESHOLD = 2
    }

    private val lifecycleExecutor = Executors.newSingleThreadExecutor { runnable ->
        Thread(runnable, "fracture-vpn-lifecycle").apply { isDaemon = true }
    }
    private val ioExecutor: ScheduledExecutorService =
        Executors.newSingleThreadScheduledExecutor { runnable ->
            Thread(runnable, "fracture-vpn-io").apply { isDaemon = true }
        }
    private val pingExecutor: ScheduledExecutorService =
        Executors.newSingleThreadScheduledExecutor { runnable ->
            Thread(runnable, "fracture-vpn-ping").apply { isDaemon = true }
        }
    private val recoveryExecutor = Executors.newSingleThreadExecutor { runnable ->
        Thread(runnable, "fracture-relay-recovery").apply { isDaemon = true }
    }
    private val sessionId = AtomicLong(0L)

    /** START intents pending on the executor + newest delivered startId (see [PendingStartTracker]). */
    private val startTracker = PendingStartTracker()

    /** Runtime owner token from [XrayRuntime.start]; 0 = this instance owns none (executor-confined). */
    private var runtimeOwner = 0L

    /** Set on main by [onRevoke]; honoured by the destroy task so REVOKED survives destroy. */
    @Volatile
    private var revokePending = false

    /** Highest user-OFF desire seq seen on main; START tasks older than it never establish. */
    private val latestStopSeq = AtomicLong(0L)

    @Volatile
    private var destroyRequested = false
    private var lifecycleDestroyed = false

    /** startId of the START that created the current session (lifecycle thread only). */
    private var sessionStartId = 0

    /** Desire seq of the START that created the current session (lifecycle thread only). */
    private var sessionDesireSeq = 0L

    private val reconnectHandler = Handler(Looper.getMainLooper())
    private var reconnectRunnable: Runnable? = null
    private var reconnectTimeoutRunnable: Runnable? = null
    private var relayRecovery: RelayRecoveryAttempt? = null
    private var relayRecoveryTimeout: ScheduledFuture<*>? = null
    private var recoveredRelayOwner: Pair<Long, String>? = null
    private var logSyncFuture: ScheduledFuture<*>? = null
    private var metricsSyncFuture: ScheduledFuture<*>? = null
    private var pingSyncFuture: ScheduledFuture<*>? = null
    @Volatile
    private var activePingProbe: AndroidTunnelPingProbe? = null
    @Volatile
    private var activeSessionIsRelay: Boolean = false
    private val metricsRunning = AtomicBoolean(false)
    private val metricsGeneration = AtomicLong(0L)
    private val logSyncRunning = AtomicBoolean(false)

    @Volatile
    private var metricsSessionId: String? = null

    private var connectivityManager: ConnectivityManager? = null
    private var networkCallback: ConnectivityManager.NetworkCallback? = null
    private var physicalNetworkCallback: ConnectivityManager.NetworkCallback? = null
    private val relayProtector = RelaySocketProtector()

    @Volatile
    private var vpnInterface: ParcelFileDescriptor? = null

    @Volatile
    private var activeOutbound: String? = null

    /** Ownership of the currently establishing or active VPN session for strict Lost fencing. */
    @Volatile
    private var currentSessionOwnership: ActiveSessionOwnership? = null

    @Volatile
    private var tearingDown = false

    /** Failed auto-reconnect establishes in this service lifetime (retry-cap). */
    private var reconnectAttempts = 0

    /** True after at least one successful CONNECTED session in this service lifetime. */
    private val hadSuccessfulSession = AtomicBoolean(false)

    override fun onCreate() {
        super.onCreate()
        VpnStatusStore.init(applicationContext)
        VpnLogStore.init(applicationContext)
        VpnMetricsStore.init(applicationContext)
        XrayRuntime.bindVpnService(this)
        relayProtector.bindVpnService(this)
        logInfo(VpnLogStore.Source.SERVICE, "FractureVpnService created")
        createNotificationChannel()
        registerNetworkCallback()
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        startTracker.onDelivered(startId)
        when (intent?.action) {
            ACTION_STOP -> {
                // User STOP is never filtered by session id (RC5). Record the OFF seq on main
                // so a START still queued on the executor sees it before establish().
                val stopSeq = intent.getLongExtra(EXTRA_DESIRE_SEQ, 0L)
                val result = IntentCompat.getParcelableExtra(intent, EXTRA_STOP_RESULT, ResultReceiver::class.java)
                latestStopSeq.accumulateAndGet(stopSeq) { a, b -> maxOf(a, b) }
                runOnLifecycle {
                    stopVpnInternal(userInitiated = true, stopStartId = startId)
                    result?.send(0, null)
                }
                return START_NOT_STICKY
            }
            ACTION_START -> {
                startTracker.enqueueStart(startId)
                val alreadyConnected =
                    VpnStatusStore.current().state == VpnStatusStore.State.CONNECTED
                val fgText = if (alreadyConnected) {
                    getString(R.string.vpn_notification_text_connected)
                } else {
                    getString(R.string.vpn_notification_text_connecting)
                }
                if (!enterForegroundOrError(fgText, startId)) {
                    return START_NOT_STICKY
                }
                val specPath = intent.getStringExtra(EXTRA_SPEC_PATH)?.trim().orEmpty()
                val desireSeq = intent.getLongExtra(EXTRA_DESIRE_SEQ, 0L)
                val relayRequiredExtra = if (intent.hasExtra(EXTRA_RELAY_REQUIRED)) {
                    intent.getBooleanExtra(EXTRA_RELAY_REQUIRED, false)
                } else {
                    null
                }
                val expectedRelayLease = if (intent.hasExtra(EXTRA_RELAY_LEASE)) {
                    intent.getLongExtra(EXTRA_RELAY_LEASE, 0L).takeIf { it > 0L }
                } else {
                    null
                }
                val expectedRelayEpoch = if (intent.hasExtra(EXTRA_RELAY_EPOCH)) {
                    intent.getLongExtra(EXTRA_RELAY_EPOCH, -1L).takeIf { it >= 0L }
                } else {
                    null
                }
                val expectedRelayGeneration = if (intent.hasExtra(EXTRA_RELAY_GENERATION)) {
                    intent.getLongExtra(EXTRA_RELAY_GENERATION, 0L).takeIf { it > 0L }
                } else {
                    null
                }
                val expectedRelayAttemptId = if (intent.hasExtra(EXTRA_RELAY_ATTEMPT_ID)) {
                    intent.getLongExtra(EXTRA_RELAY_ATTEMPT_ID, 0L).takeIf { it > 0L }
                } else {
                    null
                }
                runOnLifecycle {
                    val spec = loadSpecOrReject(specPath, startId, desireSeq)
                        ?: return@runOnLifecycle
                    beginVpnStart(
                        spec,
                        userInitiated = true,
                        startId = startId,
                        desireSeq = desireSeq,
                        specPath = specPath,
                        relayRequiredOverride = relayRequiredExtra,
                        expectedRelayLease = expectedRelayLease,
                        expectedRelayEpoch = expectedRelayEpoch,
                        expectedRelayGeneration = expectedRelayGeneration,
                        expectedRelayAttemptId = expectedRelayAttemptId,
                    )
                }
                return START_STICKY
            }
            ACTION_PREPARE_RELAY -> {
                val requestJson = intent.getStringExtra(EXTRA_RELAY_REQUEST).orEmpty()
                val relaySessionId = intent.getStringExtra(EXTRA_RELAY_SESSION_ID).orEmpty()
                val generation = intent.getLongExtra(EXTRA_RELAY_GENERATION, 0L)
                if (!enterForegroundOrError(getString(R.string.vpn_notification_text_connecting), startId)) {
                    RelaySessionCoordinator.shared.failPending(
                        relaySessionId,
                        generation,
                        "foreground_not_allowed",
                        "Foreground service start not allowed for relay prepare",
                    )
                    return START_NOT_STICKY
                }
                runOnLifecycle {
                    if (destroyRequested || revokePending) {
                        RelaySessionCoordinator.shared.failPending(
                            relaySessionId,
                            generation,
                            "canceled",
                            "VPN service is stopping",
                        )
                        finishRejectedStart(startId)
                        return@runOnLifecycle
                    }
                    seedActivePhysicalNetwork()
                    RelaySessionCoordinator.shared.startPendingWithAttempt(
                        sessionId = relaySessionId,
                        generation = generation,
                        requestJson = requestJson,
                        hooks = relayProtector,
                        timeoutExecutor = ioExecutor,
                        onLateLostAttempt = { lostSid, lease, lostGen, attemptId, reason ->
                            runOnLifecycle {
                                handleRelayLeaseLost(lostSid, lease, lostGen, attemptId, reason)
                            }
                        },
                    )
                }
                return START_NOT_STICKY
            }
            ACTION_STOP_RELAY_IF_IDLE -> {
                runOnLifecycle {
                    if (
                        vpnInterface == null &&
                        !startTracker.hasPendingStarts() &&
                        !RelaySessionCoordinator.shared.hasActiveOrPending()
                    ) {
                        finishStop(startId)
                    }
                }
                return START_NOT_STICKY
            }
            null, ACTION_RESUME_AFTER_UPDATE -> return handleStickyRestart(startId)
            else -> return START_NOT_STICKY
        }
    }

    override fun onRevoke() {
        logWarn(VpnLogStore.Source.VPN, "VPN permission revoked by system")
        val capturedSession = sessionId.get()
        // super.onRevoke() calls stopSelf(): the destroy task may run right after this one,
        // and must honour revoke even if this task were dropped.
        revokePending = true
        runOnLifecycle(afterDestroy = true) {
            if (!isCurrentSession(capturedSession) && capturedSession != 0L) {
                return@runOnLifecycle
            }
            cancelReconnectWatchdogs()
            cancelRelayRecovery()
            reconnectAttempts = 0
            VpnStatusStore.clearDesiredConnectionIfSeq(sessionDesireSeq)
            hadSuccessfulSession.set(false)
            RelaySessionCoordinator.shared.markRevoked()
            updateVpnStatus(
                VpnStatusStore.State.REVOKED,
                "Система отозвала разрешение VPN",
            )
            stopVpnInternal(userInitiated = false, stopStartId = sessionStartId)
        }
        super.onRevoke()
    }

    override fun onDestroy() {
        destroyRequested = true
        unregisterNetworkCallback()
        // Cleanup decision and teardown happen on the lifecycle executor, never on main.
        runOnLifecycle(afterDestroy = true) {
            cancelReconnectWatchdogs()
            cancelRelayRecovery()
            stopLogSync()
            val cleanup = VpnServiceLifecycle.shouldCleanupTunnelOnDestroy(
                hasTun = vpnInterface != null,
                holdsRuntimeOwner = runtimeOwner != 0L,
            )
            if (cleanup) {
                teardownFdBarrier()
            } else {
                RelaySessionCoordinator.shared.stopAll()
            }
            if (VpnServiceLifecycle.shouldClearDesireOnDestroy(revokePending)) {
                VpnStatusStore.clearDesiredConnectionIfSeq(sessionDesireSeq)
            }
            val state = VpnStatusStore.current().state
            val destroyStatus = VpnServiceLifecycle.destroyStatusAfter(revokePending, state)
            if (destroyStatus != null && destroyStatus != state) {
                val message = if (destroyStatus == VpnStatusStore.State.REVOKED) {
                    "Система отозвала разрешение VPN"
                } else {
                    "VPN-сервис остановлен"
                }
                updateVpnStatus(destroyStatus, message)
            }
            if (cleanup || !VpnStatusStore.isReconnectDesired()) {
                clearMetricsSession()
            }
            activePingProbe = null
            ioExecutor.shutdownNow()
            pingExecutor.shutdownNow()
            recoveryExecutor.shutdownNow()
            lifecycleDestroyed = true
            relayProtector.unbindVpnService(this)
            relayProtector.clearNetworks()
            XrayRuntime.unbindVpnService(this)
        }
        lifecycleExecutor.shutdown()
        super.onDestroy()
    }

    private fun handleStickyRestart(startId: Int): Int {
        val desired = VpnStatusStore.isReconnectDesired()
        val action = VpnLifecycleSequencer.decide(
            state = VpnStatusStore.current().state,
            event = VpnLifecycleSequencer.Event.STICKY_RESTART,
            eventSessionId = null,
            currentSessionId = sessionId.get(),
            tearingDown = tearingDown,
            desiredConnection = desired,
        )
        if (action == VpnLifecycleSequencer.Action.STOP_SELF_WITHOUT_FOREGROUND) {
            stopSelfResult(startId)
            return START_NOT_STICKY
        }

        val desireSeq = VpnStatusStore.currentDesireSeq()
        val specPath = VpnStatusStore.getPersistedSpecPath()
        if (specPath.isNullOrEmpty()) {
            runOnLifecycle {
                VpnStatusStore.clearDesiredConnectionIfSeq(desireSeq)
                updateVpnStatus(
                    VpnStatusStore.State.DISCONNECTED,
                    "Сохранённая конфигурация VPN не найдена",
                )
                stopSelfResult(startId)
            }
            return START_NOT_STICKY
        }

        startTracker.enqueueStart(startId)
        if (!enterForegroundOrError(getString(R.string.vpn_notification_text_connecting), startId)) {
            return START_NOT_STICKY
        }
        logInfo(
            VpnLogStore.Source.VPN,
            "Service sticky restart: auto-reconnect with persisted spec",
        )
        runOnLifecycle {
            val spec = loadSpecOrReject(specPath, startId, desireSeq)
                ?: return@runOnLifecycle
            val intentMeta = RelaySessionIntent.readForSpec(specPath)
            val relayRequired = intentMeta?.relayRequired ?: spec.hasLoopbackProxyOutbound()
            if (relayRequired) {
                if (!VpnStatusStore.isCurrentDesiredConnection(desireSeq, specPath)) {
                    startTracker.retireStart(startId)
                    finishRejectedStart(startId)
                    return@runOnLifecycle
                }
                logWarn(
                    VpnLogStore.Source.VPN,
                    "Sticky restart detected relay-backed spec; invalidating its previous lease intent",
                )
                RelaySessionIntent.invalidateForSpec(specPath)
                RelaySessionCoordinator.shared.stopSession(sessionId = spec.sessionId)
                startTracker.retireStart(startId)
                sessionStartId = startId
                sessionDesireSeq = desireSeq
                updateVpnStatus(
                    VpnStatusStore.State.RECONNECTING,
                    "Пересоздаём защищённый relay-канал",
                    activeOutbound = spec.activeOutbound,
                    listening = false,
                )
                if (!beginRelayRecovery(specPath, spec.sessionId, desireSeq, startId)) {
                    cancelReconnectWatchdogs()
                    VpnStatusStore.clearDesiredConnectionIfSeq(desireSeq)
                    if (VpnStatusStore.currentDesireSeq() == desireSeq) {
                        updateVpnStatus(
                            VpnStatusStore.State.DISCONNECTED,
                            "Требуется повторное подключение через relay",
                        )
                    }
                    finishRejectedStart(startId)
                }
                return@runOnLifecycle
            }
            beginVpnStart(
                spec,
                userInitiated = false,
                startId = startId,
                desireSeq = desireSeq,
                specPath = specPath,
                relayRequiredOverride = false,
            )
        }
        return START_STICKY
    }

    private fun enterForegroundOrError(contentText: String, capturedStartId: Int): Boolean {
        return try {
            startForegroundWithNotification(contentText)
            true
        } catch (error: Exception) {
            if (!isForegroundStartNotAllowed(error)) {
                throw error
            }
            logWarn(VpnLogStore.Source.VPN, "Foreground service start not allowed", error)
            runOnLifecycle {
                startTracker.retireStart(capturedStartId)
                updateVpnStatus(
                    VpnStatusStore.State.ERROR,
                    error.message ?: "Foreground service start not allowed",
                )
                stopSelfResult(capturedStartId)
            }
            false
        }
    }

    /**
     * Reads the Rust-written spec on the lifecycle executor. Missing / unreadable / invalid
     * file is a typed reject (state ERROR "Session spec missing"), never an exception out of
     * onStartCommand; the pending START is retired and the service stops itself.
     */
    private fun loadSpecOrReject(specPath: String?, startId: Int, desireSeq: Long): XraySessionSpec? {
        val spec = XraySessionSpec.read(specPath)
        if (spec != null) {
            return spec
        }
        logWarn(VpnLogStore.Source.VPN, "VPN start rejected: session spec missing or invalid")
        startTracker.retireStart(startId)
        VpnStatusStore.markSpecMissing(desireSeq)
        finishRejectedStart(startId)
        return null
    }

    private fun beginVpnStart(
        spec: XraySessionSpec,
        userInitiated: Boolean,
        startId: Int,
        desireSeq: Long,
        specPath: String? = null,
        relayRequiredOverride: Boolean? = null,
        expectedRelayLease: Long? = null,
        expectedRelayEpoch: Long? = null,
        expectedRelayGeneration: Long? = null,
        expectedRelayAttemptId: Long? = null,
        recovery: RelayRecoveryAttempt? = null,
    ) {
        // Executing now: no longer pending. A START that does not become a session finishes
        // the stop itself (see [retireRejectedStart]); the accepted one is a session below.
        startTracker.retireStart(startId)
        cancelScheduledReconnect()

        if (!VpnServiceLifecycle.shouldEstablish(desireSeq, latestStopSeq.get(), destroyRequested)) {
            logInfo(
                VpnLogStore.Source.VPN,
                "START seq=$desireSeq superseded by OFF seq=${latestStopSeq.get()} (or destroy); not establishing",
            )
            finishRejectedStart(startId)
            return
        }

        if (userInitiated) {
            reconnectAttempts = 0
            cancelReconnectTimeout()
        }

        val event = if (userInitiated) {
            VpnLifecycleSequencer.Event.START
        } else {
            VpnLifecycleSequencer.Event.RECONNECT
        }
        val decision = VpnLifecycleSequencer.decide(
            state = VpnStatusStore.current().state,
            event = event,
            eventSessionId = null,
            currentSessionId = sessionId.get(),
            tearingDown = tearingDown,
            desiredConnection = VpnStatusStore.isReconnectDesired(),
        )
        when (decision) {
            VpnLifecycleSequencer.Action.REJECT_START_SESSION_EXISTS -> {
                logWarn(
                    VpnLogStore.Source.VPN,
                    "$event rejected: live session exists state=${VpnStatusStore.current().state}",
                )
                finishRejectedStart(startId)
                return
            }
            VpnLifecycleSequencer.Action.ACCEPT_START -> Unit
            VpnLifecycleSequencer.Action.NO_STATUS_CHANGE -> {
                logInfo(
                    VpnLogStore.Source.VPN,
                    "$event already in progress state=${VpnStatusStore.current().state}",
                )
                finishRejectedStart(startId)
                return
            }
            else -> {
                logWarn(VpnLogStore.Source.VPN, "$event ignored: sequencer action=$decision")
                finishRejectedStart(startId)
                return
            }
        }

        // The session owns the startId and desire seq of the START that created it.
        if (userInitiated) {
            cancelRelayRecovery()
            recoveredRelayOwner = null
        }
        sessionStartId = startId
        sessionDesireSeq = desireSeq
        sessionId.incrementAndGet()
        activeOutbound = spec.activeOutbound

        val statusMessage = if (userInitiated) {
            "Подключаем VPN-туннель"
        } else {
            "Восстанавливаем VPN-подключение"
        }
        val statusState = if (userInitiated) {
            VpnStatusStore.State.CONNECTING
        } else {
            VpnStatusStore.State.RECONNECTING
        }

        updateVpnStatus(
            statusState,
            statusMessage,
            activeOutbound = activeOutbound,
            listening = false,
        )
        if (!userInitiated && recovery == null) {
            armReconnectTimeout()
        }

        startVpnInternal(
            spec = spec,
            userInitiated = userInitiated,
            specPath = specPath,
            relayRequiredOverride = relayRequiredOverride,
            expectedRelayLease = expectedRelayLease,
            expectedRelayEpoch = expectedRelayEpoch,
            expectedRelayGeneration = expectedRelayGeneration,
            expectedRelayAttemptId = expectedRelayAttemptId,
            recovery = recovery,
        )
    }

    private fun registerNetworkCallback() {
        val manager = getSystemService(Context.CONNECTIVITY_SERVICE) as ConnectivityManager
        connectivityManager = manager

        val callback = object : ConnectivityManager.NetworkCallback() {
            override fun onAvailable(network: Network) {
                val caps = manager.getNetworkCapabilities(network) ?: return
                if (caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_VALIDATED)) {
                    val captured = sessionId.get()
                    runOnLifecycle {
                        if (!isCurrentSession(captured) && captured != 0L) {
                            return@runOnLifecycle
                        }
                        onValidatedNetworkAvailable()
                    }
                }
            }

            override fun onLost(network: Network) {
                val captured = sessionId.get()
                runOnLifecycle {
                    if (!isCurrentSession(captured) && captured != 0L) {
                        return@runOnLifecycle
                    }
                    if (!hadSuccessfulSession.get()) {
                        return@runOnLifecycle
                    }
                    val state = VpnStatusStore.current().state
                    if (
                        vpnInterface != null ||
                        state == VpnStatusStore.State.CONNECTED ||
                        state == VpnStatusStore.State.RECONNECTING
                    ) {
                        handleNetworkLost()
                    }
                }
            }

            override fun onCapabilitiesChanged(
                network: Network,
                networkCapabilities: NetworkCapabilities,
            ) {
                if (networkCapabilities.hasCapability(NetworkCapabilities.NET_CAPABILITY_VALIDATED)) {
                    val captured = sessionId.get()
                    runOnLifecycle {
                        if (!isCurrentSession(captured) && captured != 0L) {
                            return@runOnLifecycle
                        }
                        onValidatedNetworkAvailable()
                    }
                }
            }
        }

        networkCallback = callback
        manager.registerDefaultNetworkCallback(callback, reconnectHandler)

        val physicalCallback = object : ConnectivityManager.NetworkCallback() {
            override fun onAvailable(network: Network) {
                val caps = manager.getNetworkCapabilities(network) ?: return
                updatePhysicalNetwork(network, caps)
            }

            override fun onCapabilitiesChanged(
                network: Network,
                networkCapabilities: NetworkCapabilities,
            ) {
                updatePhysicalNetwork(network, networkCapabilities)
            }

            override fun onLost(network: Network) {
                if (relayProtector.onPhysicalNetworkLost(network)) {
                    RelaySessionCoordinator.shared.onNetworkEpochChanged(
                        relayProtector.tracker.currentEpoch(),
                    )
                    if (vpnInterface != null) {
                        applyUnderlyingNetworksToVpn()
                    }
                }
            }
        }
        physicalNetworkCallback = physicalCallback
        val physicalRequest = NetworkRequest.Builder()
            .addCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)
            .addCapability(NetworkCapabilities.NET_CAPABILITY_NOT_VPN)
            .build()
        manager.registerNetworkCallback(physicalRequest, physicalCallback, reconnectHandler)
        seedActivePhysicalNetwork()
    }

    private fun seedActivePhysicalNetwork() {
        val manager = connectivityManager ?: return
        val active = manager.activeNetwork ?: return
        val caps = manager.getNetworkCapabilities(active) ?: return
        updatePhysicalNetwork(active, caps)
    }

    private fun handleRelayLeaseLost(
        lostSessionId: String,
        lease: Long,
        generation: Long,
        attemptId: Long,
        reason: RelayLossReason,
    ) {
        if (
            !RelayStartGate.ownsRelayLoss(
                currentSessionOwnership,
                lostSessionId,
                lease,
                generation,
                attemptId,
            )
        ) {
            logInfo(
                VpnLogStore.Source.VPN,
                "Ignoring stale relay loss (session=$lostSessionId, lease=$lease, gen=$generation, attempt=$attemptId)",
            )
            return
        }
        logWarn(
            VpnLogStore.Source.VPN,
            "Relay lease lost (session=$lostSessionId, lease=$lease, gen=$generation, attempt=$attemptId, reason=${reason.wireName})",
        )
        if (reason == RelayLossReason.WITHDRAWN || reason == RelayLossReason.PERMISSION_REVOKED) {
            VpnStatusStore.clearDesiredConnectionIfSeq(sessionDesireSeq)
            hadSuccessfulSession.set(false)
            updateVpnStatus(
                if (reason == RelayLossReason.PERMISSION_REVOKED) {
                    VpnStatusStore.State.REVOKED
                } else {
                    VpnStatusStore.State.ERROR
                },
                "Relay-доступ отозван или разрешение VPN снято",
                activeOutbound = activeOutbound,
                listening = false,
            )
            teardownAndStopSelf(sessionStartId)
            return
        }
        if (!VpnStatusStore.isReconnectDesired()) {
            return
        }
        val state = VpnStatusStore.current().state
        if (
            vpnInterface != null ||
            state == VpnStatusStore.State.CONNECTED ||
            state == VpnStatusStore.State.CONNECTING
        ) {
            handleNetworkLost()
        }
    }

    private fun updatePhysicalNetwork(network: Network, caps: NetworkCapabilities) {
        val hasInternet = caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)
        val notVpn = caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_VPN)
        val validated = caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_VALIDATED)
        val isDefault = network == connectivityManager?.activeNetwork
        if (relayProtector.onPhysicalNetworkCapabilities(network, hasInternet, notVpn, validated, isDefault)) {
            RelaySessionCoordinator.shared.onNetworkEpochChanged(
                relayProtector.tracker.currentEpoch(),
            )
            if (vpnInterface != null) {
                applyUnderlyingNetworksToVpn()
            }
        }
    }

    private fun applyUnderlyingNetworksToVpn() {
        val active = relayProtector.activePhysicalNetwork()
        try {
            setUnderlyingNetworks(if (active != null) arrayOf(active) else null)
        } catch (error: Exception) {
            logWarn(VpnLogStore.Source.VPN, "Failed to update underlying networks", error)
        }
    }

    private fun unregisterNetworkCallback() {
        val manager = connectivityManager
        val callback = networkCallback
        val physical = physicalNetworkCallback
        if (manager != null && callback != null) {
            try {
                manager.unregisterNetworkCallback(callback)
            } catch (error: Exception) {
                logWarn(VpnLogStore.Source.VPN, "Failed to unregister network callback", error)
            }
        }
        if (manager != null && physical != null) {
            try {
                manager.unregisterNetworkCallback(physical)
            } catch (error: Exception) {
                logWarn(VpnLogStore.Source.VPN, "Failed to unregister physical network callback", error)
            }
        }
        networkCallback = null
        physicalNetworkCallback = null
        connectivityManager = null
    }

    private fun onValidatedNetworkAvailable() {
        if (relayRecovery != null || !VpnStatusStore.isReconnectDesired()) {
            return
        }
        if (vpnInterface != null) {
            return
        }
        logInfo(
            VpnLogStore.Source.VPN,
            "Validated network available; scheduling reconnect",
        )
        scheduleReconnect(ReconnectPolicy.DELAYS_MS[0])
    }

    private fun handleNetworkLost() {
        if (!VpnStatusStore.isReconnectDesired()) {
            return
        }

        val state = VpnStatusStore.current().state
        when (VpnServiceLifecycle.networkLossAction(vpnInterface != null, state)) {
            VpnServiceLifecycle.NetworkLossAction.IGNORE -> return
            VpnServiceLifecycle.NetworkLossAction.CANCEL_RETRY_KEEP_WATCHDOG -> {
                // Keep sessionId intact so the armed reconnect timeout watchdog stays valid.
                cancelScheduledReconnect()
                if (reconnectTimeoutRunnable == null) {
                    armReconnectTimeout()
                }
                return
            }
            VpnServiceLifecycle.NetworkLossAction.TEARDOWN_AND_RECONNECT -> {}
        }

        cancelScheduledReconnect()
        invalidateSession()

        updateVpnStatus(
            VpnStatusStore.State.RECONNECTING,
            "Сеть недоступна, ожидаем восстановление",
            activeOutbound = activeOutbound,
            preserveOutbound = true,
            listening = false,
        )
        armReconnectTimeout()

        logInfo(
            VpnLogStore.Source.VPN,
            "Network lost; waiting for validated network before reconnect",
        )

        teardownFdBarrier()
        restoreActiveConfigFromPersistence()
    }

    private fun scheduleReconnect(delayMs: Long = ReconnectPolicy.DELAYS_MS[0]) {
        reconnectRunnable?.let { reconnectHandler.removeCallbacks(it) }

        val captured = sessionId.get()
        val runnable = object : Runnable {
            override fun run() {
                // Handler thread only posts; fields are touched on the lifecycle thread.
                runOnLifecycle {
                    if (reconnectRunnable !== this) {
                        return@runOnLifecycle
                    }
                    reconnectRunnable = null
                    if (!isCurrentSession(captured) && captured != 0L) {
                        return@runOnLifecycle
                    }
                    attemptReconnect()
                }
            }
        }
        reconnectRunnable = runnable
        reconnectHandler.postDelayed(runnable, delayMs)
        armReconnectTimeout()
    }

    private fun cancelScheduledReconnect() {
        reconnectRunnable?.let { reconnectHandler.removeCallbacks(it) }
        reconnectRunnable = null
    }

    private fun cancelReconnectTimeout() {
        reconnectTimeoutRunnable?.let { reconnectHandler.removeCallbacks(it) }
        reconnectTimeoutRunnable = null
    }

    private fun cancelReconnectWatchdogs() {
        cancelScheduledReconnect()
        cancelReconnectTimeout()
    }

    /**
     * Arms (or re-arms) the no-progress reconnect watchdog.
     * Always cancels a prior callback first — never "arm once".
     */
    private fun armReconnectTimeout() {
        cancelReconnectTimeout()
        val captured = sessionId.get()
        val runnable = object : Runnable {
            override fun run() {
                runOnLifecycle {
                    if (reconnectTimeoutRunnable !== this) {
                        return@runOnLifecycle
                    }
                    reconnectTimeoutRunnable = null
                    if (!isCurrentSession(captured) && captured != 0L) {
                        return@runOnLifecycle
                    }
                    if (VpnStatusStore.current().state == VpnStatusStore.State.RECONNECTING) {
                        logWarn(
                            VpnLogStore.Source.VPN,
                            "Reconnect timeout exceeded (${ReconnectPolicy.TIMEOUT_MS}ms)",
                        )
                        terminateReconnectAttempts(ReconnectPolicy.GIVE_UP_MESSAGE)
                    }
                }
            }
        }
        reconnectTimeoutRunnable = runnable
        reconnectHandler.postDelayed(runnable, ReconnectPolicy.TIMEOUT_MS)
    }

    private fun terminateReconnectAttempts(message: String) {
        cancelReconnectWatchdogs()
        reconnectAttempts = 0
        hadSuccessfulSession.set(false)
        VpnStatusStore.markReconnectGaveUp(message, sessionDesireSeq)
        logInfo(
            VpnLogStore.Source.VPN,
            "Status → ${VpnStatusStore.State.DISCONNECTED}: $message",
        )
        teardownAndStopSelf(sessionStartId)
    }

    private fun startLogSync() {
        stopLogSync()
        if (ioExecutor.isShutdown) {
            return
        }
        logSyncRunning.set(true)
        logSyncFuture = try { ioExecutor.scheduleWithFixedDelay(
            {
                if (logSyncRunning.get()) {
                    try {
                        VpnLogStore.syncXrayErrorLog(applicationContext)
                    } catch (error: Exception) {
                        logWarn(VpnLogStore.Source.SERVICE, "[fracture] log sync failed", error)
                    }
                }
            },
            0L,
            LOG_SYNC_INTERVAL_MS,
            TimeUnit.MILLISECONDS,
        ) } catch (_: RejectedExecutionException) { null }
    }

    private fun stopLogSync() {
        logSyncRunning.set(false)
        logSyncFuture?.cancel(false)
        logSyncFuture = null
    }

    /**
     * Sampler start is driven only by service lifecycle (CONNECTED → start).
     * Called on the lifecycle thread; the chain itself lives on [ioExecutor] and
     * carries a generation token so a stale tick can never reschedule.
     */
    private fun startMetricsSync(
        preserveSession: Boolean,
        initialPingMs: Int? = null,
    ) {
        val generation = metricsGeneration.incrementAndGet()
        val sessionKey = resolveMetricsSessionId(preserveSession)
        VpnMetricsStore.configureSession(sessionKey)
        if (initialPingMs != null && initialPingMs > 0) {
            VpnMetricsStore.recordPing(initialPingMs, expectedSessionId = sessionKey)
        }
        metricsRunning.set(true)
        runOnIo {
            metricsSyncFuture?.cancel(false)
            metricsSyncFuture = null
            tickMetrics(generation, sessionKey)
        }
        val probe = activePingProbe
        val isRelay = activeSessionIsRelay
        if (probe != null && !pingExecutor.isShutdown) {
            val initialDelay = if (initialPingMs != null) {
                if (isRelay) PING_RELAY_FOREGROUND_MS else PING_DIRECT_FOREGROUND_MS
            } else {
                500L
            }
            try {
                pingSyncFuture?.cancel(false)
                pingSyncFuture = pingExecutor.schedule(
                    { tickPing(generation, sessionKey, probe, isRelay) },
                    initialDelay,
                    TimeUnit.MILLISECONDS,
                )
            } catch (_: RejectedExecutionException) {
                // Destroyed: chain ends.
            }
        }
    }

    /** Runs on [pingExecutor]. Each sampling generation starts with a fresh failure count. */
    private fun tickPing(
        generation: Long,
        sessionKey: String,
        probe: AndroidTunnelPingProbe,
        isRelay: Boolean,
        consecutivePingFailures: Int = 0,
    ) {
        if (!VpnServiceLifecycle.shouldRescheduleMetricsTick(metricsGeneration.get(), generation)) {
            return
        }
        val isCurrent = {
            VpnServiceLifecycle.shouldRescheduleMetricsTick(metricsGeneration.get(), generation) &&
                VpnStatusStore.current().state == VpnStatusStore.State.CONNECTED &&
                !destroyRequested
        }
        var nextFailures = consecutivePingFailures
        if (isCurrent()) {
            val rttMs = try {
                val timeoutMs = if (isRelay) PING_RELAY_TIMEOUT_MS else PING_DIRECT_TIMEOUT_MS
                probe.measureRttMs(timeoutMs, isCurrent)
            } catch (error: Exception) {
                logWarn(VpnLogStore.Source.SERVICE, "[fracture] ping probe tick failed (${error.javaClass.simpleName})")
                null
            }
            if (isCurrent()) {
                nextFailures = if (rttMs != null) 0 else minOf(consecutivePingFailures + 1, PING_FAILURE_THRESHOLD)
                val reachedFailureThreshold = rttMs == null && consecutivePingFailures == PING_FAILURE_THRESHOLD - 1
                if (reachedFailureThreshold) {
                    logWarn(VpnLogStore.Source.VPN, "[fracture] tunnel ping failed on two consecutive ticks")
                }
                if (rttMs != null || reachedFailureThreshold) {
                    try {
                        VpnMetricsStore.recordPing(rttMs, expectedSessionId = sessionKey)
                    } catch (error: Exception) {
                        logWarn(
                            VpnLogStore.Source.SERVICE,
                            "[fracture] ping sample publication failed (${error.javaClass.simpleName})",
                        )
                    }
                }
            }
        }
        if (!VpnServiceLifecycle.shouldRescheduleMetricsTick(metricsGeneration.get(), generation)) {
            return
        }
        val delayMs = try {
            if (isAppInForeground()) {
                if (isRelay) PING_RELAY_FOREGROUND_MS else PING_DIRECT_FOREGROUND_MS
            } else {
                PING_BACKGROUND_MS
            }
        } catch (_: Exception) {
            PING_BACKGROUND_MS
        }
        try {
            pingSyncFuture = pingExecutor.schedule(
                { tickPing(generation, sessionKey, probe, isRelay, nextFailures) },
                delayMs,
                TimeUnit.MILLISECONDS,
            )
        } catch (_: RejectedExecutionException) {
            // Destroyed: chain ends.
        }
    }

    /** Runs on [ioExecutor] only (owns [metricsSyncFuture]). */
    private fun tickMetrics(
        generation: Long,
        sessionKey: String,
    ) {
        if (!VpnServiceLifecycle.shouldRescheduleMetricsTick(metricsGeneration.get(), generation)) {
            return
        }
        try {
            if (VpnStatusStore.current().state == VpnStatusStore.State.CONNECTED) {
                VpnMetricsStore.sampleNow(expectedSessionId = sessionKey)
            }
        } catch (error: Exception) {
            logWarn(VpnLogStore.Source.SERVICE, "[fracture] metrics tick failed", error)
        }
        if (!VpnServiceLifecycle.shouldRescheduleMetricsTick(metricsGeneration.get(), generation)) {
            return
        }
        val delayMs = try {
            if (isAppInForeground()) VpnMetricsStore.FOREGROUND_MS else VpnMetricsStore.BACKGROUND_MS
        } catch (_: Exception) {
            VpnMetricsStore.BACKGROUND_MS
        }
        try {
            metricsSyncFuture = ioExecutor.schedule(
                { tickMetrics(generation, sessionKey) },
                delayMs,
                TimeUnit.MILLISECONDS,
            )
        } catch (_: RejectedExecutionException) {
            // Destroyed: chain ends.
        }
    }

    /**
     * Invalidates the current sampler generation and, when [await], waits for
     * any in-flight tick to leave [ioExecutor] so a following reset cannot race it.
     */
    private fun stopMetricsSync(await: Boolean = false) {
        metricsGeneration.incrementAndGet()
        metricsRunning.set(false)
        pingSyncFuture?.cancel(true)
        pingSyncFuture = null
        val done = runOnIo {
            metricsSyncFuture?.cancel(false)
            metricsSyncFuture = null
        }
        if (await && done != null) {
            try {
                done.get(METRICS_STOP_AWAIT_MS, TimeUnit.MILLISECONDS)
            } catch (_: Exception) {
                // Timed out / interrupted: late samples are dropped by session mismatch.
            }
        }
    }

    /** Submit to [ioExecutor]; no-op (null) after destroy. */
    private fun runOnIo(block: () -> Unit): java.util.concurrent.Future<*>? {
        if (ioExecutor.isShutdown) {
            return null
        }
        return try {
            ioExecutor.submit {
                try {
                    block()
                } catch (error: Exception) {
                    logWarn(VpnLogStore.Source.SERVICE, "[fracture] io task failed", error)
                }
            }
        } catch (_: RejectedExecutionException) {
            null
        }
    }

    /** UUID per user START; preserved across RECONNECT. */
    private fun resolveMetricsSessionId(preserveSession: Boolean): String {
        val existing = metricsSessionId ?: VpnStatusStore.getMetricsSessionId()
        if (preserveSession && !existing.isNullOrEmpty()) {
            metricsSessionId = existing
            return existing
        }
        val next = java.util.UUID.randomUUID().toString()
        metricsSessionId = next
        VpnStatusStore.persistMetricsSessionId(next)
        return next
    }

    private fun clearMetricsSession() {
        stopMetricsSync(await = true)
        metricsSessionId = null
        VpnStatusStore.persistMetricsSessionId(null)
        VpnMetricsStore.reset()
    }

    private fun isAppInForeground(): Boolean {
        val info = ActivityManager.RunningAppProcessInfo()
        ActivityManager.getMyMemoryState(info)
        return info.importance <= ActivityManager.RunningAppProcessInfo.IMPORTANCE_FOREGROUND
    }

    private fun attemptReconnect() {
        if (relayRecovery != null || !VpnStatusStore.isReconnectDesired()) {
            return
        }
        if (vpnInterface != null) {
            return
        }

        val specPath = VpnStatusStore.getPersistedSpecPath()
        if (specPath.isNullOrEmpty()) {
            logWarn(VpnLogStore.Source.VPN, "Reconnect skipped: no persisted spec")
            return
        }
        val spec = XraySessionSpec.read(specPath)
        if (spec == null) {
            logWarn(VpnLogStore.Source.VPN, "Reconnect aborted: session spec missing or invalid")
            cancelReconnectWatchdogs()
            VpnStatusStore.markSpecMissing(sessionDesireSeq)
            teardownAndStopSelf(sessionStartId)
            return
        }
        val intentMeta = RelaySessionIntent.readForSpec(specPath)
        val relayRequired = intentMeta?.relayRequired ?: spec.hasLoopbackProxyOutbound()
        if (relayRequired) {
            if (!VpnStatusStore.isCurrentDesiredConnection(sessionDesireSeq, specPath)) {
                return
            }
            logWarn(VpnLogStore.Source.VPN, "Reconnect invalidated the previous relay lease intent")
            RelaySessionIntent.invalidateForSpec(specPath)
            RelaySessionCoordinator.shared.stopSession(sessionId = spec.sessionId)
            updateVpnStatus(
                VpnStatusStore.State.RECONNECTING,
                "Пересоздаём защищённый relay-канал",
                activeOutbound = spec.activeOutbound,
                listening = false,
            )
            val recoveringInService = recoveredRelayOwner == (sessionDesireSeq to spec.sessionId)
            val accepted = if (recoveringInService) {
                beginRelayRecovery(specPath, spec.sessionId, sessionDesireSeq, sessionStartId)
            } else {
                armReconnectTimeout()
                VpnStatusStore.readRelayRecoveryGrant(sessionDesireSeq, specPath, spec.sessionId) != null &&
                    RelayRebuildBridge.requestRebuild(spec.sessionId, sessionDesireSeq, "reconnect")
            }
            if (!accepted) {
                cancelReconnectWatchdogs()
                VpnStatusStore.clearDesiredConnectionIfSeq(sessionDesireSeq)
                if (VpnStatusStore.currentDesireSeq() == sessionDesireSeq) {
                    updateVpnStatus(
                        VpnStatusStore.State.DISCONNECTED,
                        "Требуется повторное подключение через relay",
                    )
                    teardownAndStopSelf(sessionStartId)
                }
            }
            return
        }

        logInfo(VpnLogStore.Source.VPN, "Attempting VPN reconnect with persisted spec")
        beginVpnStart(
            spec,
            userInitiated = false,
            startId = sessionStartId,
            desireSeq = sessionDesireSeq,
            specPath = specPath,
            relayRequiredOverride = false,
        )
    }

    private fun restoreActiveConfigFromPersistence() {
        activeOutbound = XraySessionSpec.read(VpnStatusStore.getPersistedSpecPath())?.activeOutbound
    }

    private fun beginRelayRecovery(
        specPath: String,
        previousSessionId: String,
        desireSeq: Long,
        startId: Int,
    ): Boolean {
        if (!VpnServiceLifecycle.shouldEstablish(desireSeq, latestStopSeq.get(), destroyRequested) ||
            revokePending || VpnService.prepare(this) != null ||
            !RelaySessionCoordinator.shared.isRuntimeAvailable()
        ) {
            return false
        }
        val grant = VpnStatusStore.readRelayRecoveryGrant(desireSeq, specPath, previousSessionId)
            ?: return false
        if (relayRecovery?.let { it.desireSeq == desireSeq && it.oldSpecPath == specPath } == true) {
            return true
        }
        cancelReconnectWatchdogs()
        cancelRelayRecovery()
        val attempt = RelayRecoveryAttempt(specPath, previousSessionId, desireSeq, startId, grant)
        relayRecovery = attempt
        armRelayRecovery(attempt, SystemClock.elapsedRealtime() + ReconnectPolicy.TIMEOUT_MS)
        val dataDir = applicationContext.dataDir
        return submitRelayRecovery(attempt) {
            val json = runCatching {
                RelayRecoveryNative.plan(dataDir.absolutePath, attempt.grantJson, desireSeq)
            }.getOrNull()
            val plan = RelayRecoveryPlan.parse(json)
            val authorized = plan != null && plan.sessionId != previousSessionId &&
                plan.canPrepare(SystemClock.elapsedRealtime()) && validateRecoveryGrant(attempt, plan.sessionId)
            runOnLifecycle(onSkipped = { plan?.let { releaseNativeRelayRecovery(it.sessionId) } }) {
                prepareRecoveredRelay(attempt, plan, authorized)
            }
        }
    }

    private fun submitRelayRecovery(attempt: RelayRecoveryAttempt, work: () -> Unit): Boolean =
        try {
            recoveryExecutor.execute { work() }
            true
        } catch (_: RejectedExecutionException) {
            cancelRelayRecovery(attempt)
            false
        }

    private fun isRelayRecoveryCurrent(attempt: RelayRecoveryAttempt): Boolean =
        relayRecovery === attempt && attempt.isLive(SystemClock.elapsedRealtime()) &&
            VpnServiceLifecycle.shouldEstablish(attempt.desireSeq, latestStopSeq.get(), destroyRequested) &&
            !revokePending &&
            VpnStatusStore.readRelayRecoveryGrant(
                attempt.desireSeq,
                attempt.oldSpecPath,
                attempt.oldSessionId,
            ) == attempt.grant

    private fun armRelayRecovery(attempt: RelayRecoveryAttempt, deadlineMs: Long) {
        if (!attempt.arm(deadlineMs)) return
        relayRecoveryTimeout?.cancel(false)
        relayRecoveryTimeout = ioExecutor.schedule(
            {
                if (attempt.expire(deadlineMs)) {
                    runOnLifecycle {
                        logWarn(VpnLogStore.Source.VPN, "Relay recovery operation deadline exceeded")
                        failRelayRecovery(attempt)
                    }
                }
            },
            (deadlineMs - SystemClock.elapsedRealtime()).coerceAtLeast(0L),
            TimeUnit.MILLISECONDS,
        )
    }

    private fun prepareRecoveredRelay(
        attempt: RelayRecoveryAttempt,
        plan: RelayRecoveryPlan?,
        authorized: Boolean,
    ) {
        if (plan == null || plan.sessionId == attempt.oldSessionId) {
            logWarn(VpnLogStore.Source.VPN, "Relay recovery could not produce a fresh authorized plan")
            failRelayRecovery(attempt)
            return
        }
        attempt.plan = plan
        if (!authorized || !plan.canPrepare(SystemClock.elapsedRealtime()) || !isRelayRecoveryCurrent(attempt)) {
            logWarn(VpnLogStore.Source.VPN, "Relay recovery lost authorization before preparation")
            failRelayRecovery(attempt)
            return
        }
        armRelayRecovery(attempt, plan.leaseDeadlineMs.coerceAtMost(
            plan.prepareDeadlineMs + ReconnectPolicy.TIMEOUT_MS,
        ))
        val coordinator = RelaySessionCoordinator.shared
        seedActivePhysicalNetwork()
        val registered = coordinator.registerPending(
            plan.sessionId, attempt.desireSeq, plan.prepareDeadlineMs, plan.leaseDeadlineMs,
        ) { completion ->
            runOnLifecycle(onSkipped = { discardRelayRecoveryCandidate(plan) }) {
                stageRecoveredRelay(attempt, plan, completion)
            }
        }
        if (!registered || !runCatching {
                RelayRecoveryNative.owns(plan.sessionId, attempt.desireSeq)
            }.getOrDefault(false)
        ) {
            logWarn(VpnLogStore.Source.VPN, "Relay recovery could not retain preparation ownership")
            failRelayRecovery(attempt)
            return
        }
        logInfo(VpnLogStore.Source.VPN, "Relay recovery is preparing the protected lease")
        coordinator.startPendingWithAttempt(
            sessionId = plan.sessionId,
            generation = attempt.desireSeq,
            requestJson = plan.requestJson,
            hooks = relayProtector,
            timeoutExecutor = ioExecutor,
        ) { sid, lease, generation, attemptId, reason ->
            runOnLifecycle {
                if (relayRecovery === attempt) {
                    val ready = attempt.ready
                    if (ready != null && sid == plan.sessionId && ready.lease == lease &&
                        ready.generation == generation && ready.attemptId == attemptId
                    ) {
                        failRelayRecovery(attempt)
                    }
                } else {
                    handleRelayLeaseLost(sid, lease, generation, attemptId, reason)
                }
            }
        }
    }

    private fun stageRecoveredRelay(
        attempt: RelayRecoveryAttempt,
        plan: RelayRecoveryPlan,
        completion: RelayPrepareCompletion,
    ) {
        if (completion is RelayPrepareCompletion.Failed) {
            val reason = RelayLossReason.fromWireName(completion.code)?.wireName ?: "prepare_failed"
            logWarn(VpnLogStore.Source.VPN, "Relay recovery preparation ended ($reason)")
        }
        val ready = (completion as? RelayPrepareCompletion.Ready)?.outcome
        val now = SystemClock.elapsedRealtime()
        if (!isRelayRecoveryCurrent(attempt) || ready == null ||
            !plan.accepts(ready, attempt.desireSeq, now)
        ) {
            failRelayRecovery(attempt)
            return
        }
        attempt.ready = ready
        armRelayRecovery(attempt, minOf(now + ReconnectPolicy.TIMEOUT_MS, plan.leaseDeadlineMs))
        val dataDir = applicationContext.dataDir
        if (!submitRelayRecovery(attempt) {
                val path = runCatching {
                    RelayRecoveryNative.stage(
                        dataDir.absolutePath, attempt.grantJson, plan.sessionId, attempt.desireSeq,
                        ready.loopbackPort, ready.lease, ready.attemptId,
                    )
                }.getOrNull()
                runOnLifecycle(onSkipped = { discardRelayRecoveryCandidate(plan) }) {
                    startRecoveredRelay(attempt, plan, path)
                }
            }
        ) {
            failRelayRecovery(attempt)
        }
    }

    private fun startRecoveredRelay(attempt: RelayRecoveryAttempt, plan: RelayRecoveryPlan, path: String?) {
        val dataDir = applicationContext.dataDir
        val ready = attempt.ready
        if (!isRelayRecoveryCurrent(attempt) || ready == null || path != plan.specFile(dataDir).absolutePath
        ) {
            failRelayRecovery(attempt)
            return
        }
        val spec = XraySessionSpec.read(path)
        val intent = RelaySessionIntent.readForSpec(path)
        if (spec == null || spec.sessionId != plan.sessionId || !spec.hasLoopbackProxyOutbound() ||
            intent?.recoveryGrantFor(plan.sessionId, attempt.desireSeq, ready.attemptId) != attempt.grant ||
            !validateRecoveryGrant(attempt, plan.sessionId) || !isRelayRecoveryCurrent(attempt)
        ) {
            failRelayRecovery(attempt)
            return
        }
        val now = SystemClock.elapsedRealtime()
        armRelayRecovery(
            attempt,
            minOf(plan.leaseDeadlineMs, now + ReconnectPolicy.TIMEOUT_MS + RelayEgressPlan.effectiveTotalMs(spec)),
        )
        logInfo(VpnLogStore.Source.VPN, "Starting relay recovery after protected preparation")
        beginVpnStart(
            spec,
            userInitiated = false,
            startId = attempt.startId,
            desireSeq = attempt.desireSeq,
            specPath = path,
            relayRequiredOverride = true,
            expectedRelayLease = ready.lease,
            expectedRelayEpoch = ready.networkEpoch,
            expectedRelayGeneration = ready.generation,
            expectedRelayAttemptId = ready.attemptId,
            recovery = attempt,
        )
        if (relayRecovery === attempt) cancelRelayRecovery(attempt)
    }

    private fun validateRecoveryGrant(attempt: RelayRecoveryAttempt, sessionId: String): Boolean =
        runCatching {
            RelayRecoveryNative.validate(applicationContext.dataDir.absolutePath, attempt.grantJson, sessionId)
        }.getOrDefault(false)

    private fun failRelayRecovery(attempt: RelayRecoveryAttempt) {
        if (relayRecovery !== attempt) {
            cancelRelayRecovery(attempt)
            return
        }
        val owned = VpnStatusStore.isCurrentDesiredConnection(attempt.desireSeq, attempt.oldSpecPath)
        if (owned) {
            VpnStatusStore.clearDesiredConnectionIfSeq(attempt.desireSeq)
            if (VpnStatusStore.currentDesireSeq() == attempt.desireSeq) {
                updateVpnStatus(
                    VpnStatusStore.State.DISCONNECTED,
                    "Требуется повторное подключение через relay",
                )
            }
        }
        cancelRelayRecovery(attempt)
        if (owned) finishRejectedStart(attempt.startId)
    }

    private fun cancelRelayRecovery(attempt: RelayRecoveryAttempt? = relayRecovery) {
        if (attempt == null || attempt.published) return
        attempt.close()
        if (relayRecovery === attempt) {
            relayRecovery = null
            relayRecoveryTimeout?.cancel(false)
            relayRecoveryTimeout = null
        }
        attempt.plan?.let(::discardRelayRecoveryCandidate)
    }

    private fun discardRelayRecoveryCandidate(plan: RelayRecoveryPlan) {
        RelaySessionCoordinator.shared.stopSession(sessionId = plan.sessionId)
        plan.discardStagedFiles(applicationContext.dataDir)
        releaseNativeRelayRecovery(plan.sessionId)
    }

    private fun releaseNativeRelayRecovery(sessionId: String) {
        runCatching { RelayRecoveryNative.release(sessionId) }
    }

    private fun publishRecoveredRelay(attempt: RelayRecoveryAttempt, newSpecPath: String, newSessionId: String): Boolean {
        if (!isRelayRecoveryCurrent(attempt) || !validateRecoveryGrant(attempt, newSessionId) ||
            !isRelayRecoveryCurrent(attempt) || !VpnStatusStore.replaceRelayRecoverySpec(
                attempt.desireSeq, attempt.oldSpecPath, attempt.oldSessionId, attempt.grant,
                newSpecPath, newSessionId,
                mayCommit = {
                    attempt.isLive(SystemClock.elapsedRealtime()) &&
                        VpnServiceLifecycle.shouldEstablish(attempt.desireSeq, latestStopSeq.get(), destroyRequested) &&
                        !revokePending
                },
            )
        ) {
            return false
        }
        attempt.published = true
        recoveredRelayOwner = attempt.desireSeq to newSessionId
        relayRecovery = null
        relayRecoveryTimeout?.cancel(false)
        relayRecoveryTimeout = null
        attempt.close()
        val old = File(attempt.oldSpecPath)
        if (old.parentFile == File(applicationContext.dataDir, "session")) {
            RelaySessionIntent.invalidateForSpec(old.path)
            runCatching { old.delete() }
        }
        logInfo(VpnLogStore.Source.VPN, "Published recovered relay after HTTPS verification")
        return true
    }

    /** Runs on the serial lifecycle executor: nothing can interleave, so no token checks. */
    private fun startVpnInternal(
        spec: XraySessionSpec,
        userInitiated: Boolean,
        specPath: String? = null,
        relayRequiredOverride: Boolean? = null,
        expectedRelayLease: Long? = null,
        expectedRelayEpoch: Long? = null,
        expectedRelayGeneration: Long? = null,
        expectedRelayAttemptId: Long? = null,
        recovery: RelayRecoveryAttempt? = null,
    ) {
        val capturedStartId = sessionStartId
        val intentMeta = RelaySessionIntent.readForSpec(specPath)
        val needsRelay = relayRequiredOverride
            ?: (expectedRelayLease != null)
            || (intentMeta?.relayRequired ?: spec.hasLoopbackProxyOutbound())
        val effectiveGen = expectedRelayGeneration ?: intentMeta?.generation
        val effectiveAttemptId = expectedRelayAttemptId ?: intentMeta?.attemptId
        currentSessionOwnership = ActiveSessionOwnership(
            sessionId = spec.sessionId,
            relayRequired = needsRelay,
            relayLease = expectedRelayLease,
            relayGeneration = effectiveGen,
            relayAttemptId = effectiveAttemptId,
            relayEpoch = expectedRelayEpoch,
        )
        fun relayLeaseValidNow(): Boolean {
            if (!needsRelay) return true
            val lease = expectedRelayLease ?: return false
            if (
                !RelaySessionCoordinator.shared.isActiveForSessionAndLease(
                    sessionId = spec.sessionId,
                    expectedLease = lease,
                    hooks = relayProtector,
                    expectedGeneration = effectiveGen,
                    expectedAttemptId = effectiveAttemptId,
                )
            ) {
                return false
            }
            if (expectedRelayEpoch != null && relayProtector.tracker.currentEpoch() != expectedRelayEpoch) {
                return false
            }
            return true
        }
        if (!relayLeaseValidNow()) {
            logWarn(
                VpnLogStore.Source.VPN,
                "Relay lease/epoch unavailable for session=${spec.sessionId}; aborting tunnel start",
            )
            VpnStatusStore.clearDesiredConnectionIfSeq(sessionDesireSeq)
            hadSuccessfulSession.set(false)
            updateVpnStatus(
                VpnStatusStore.State.ERROR,
                "Локальный relay-канал недоступен или устарел",
                activeOutbound = activeOutbound,
                listening = false,
            )
            teardownAndStopSelf(capturedStartId)
            return
        }
        val tunInterface = try {
            VpnTunBootstrap
                .configure(
                    Builder(),
                    packageName,
                    spec,
                    underlyingNetwork = relayProtector.activePhysicalNetwork(),
                )
                .establish()
        } catch (error: Exception) {
            logError(VpnLogStore.Source.VPN, "Failed to establish VPN interface", error)
            null
        }

        if (tunInterface == null) {
            run {
                val vpnPermissionMissing = VpnService.prepare(this) != null
                if (vpnPermissionMissing) {
                    VpnStatusStore.clearDesiredConnectionIfSeq(sessionDesireSeq)
                    hadSuccessfulSession.set(false)
                    updateVpnStatus(
                        VpnStatusStore.State.PERMISSION_REQUIRED,
                        "Для запуска VPN требуется повторно подтвердить системное разрешение",
                        listening = false,
                    )
                    teardownAndStopSelf(capturedStartId)
                    return
                }

                val allowReconnectRetry = !userInitiated
                if (allowReconnectRetry) {
                    when (
                        val decision =
                            ReconnectPolicy.decideFailedAutoEstablish(reconnectAttempts)
                    ) {
                        is ReconnectPolicy.FailedAutoEstablish.GiveUp -> {
                            logWarn(
                                VpnLogStore.Source.VPN,
                                "Auto-reconnect retry cap reached " +
                                    "(attempts=${reconnectAttempts + 1})",
                            )
                            terminateReconnectAttempts(decision.message)
                        }
                        is ReconnectPolicy.FailedAutoEstablish.Retry -> {
                            reconnectAttempts = decision.attempts
                            val delayMs = decision.delayMs
                            updateVpnStatus(
                                VpnStatusStore.State.RECONNECTING,
                                "Не удалось поднять VPN-интерфейс, повтор через ${delayMs / 1000}с",
                                activeOutbound = activeOutbound,
                                preserveOutbound = true,
                                listening = false,
                            )
                            teardownFdBarrier()
                            restoreActiveConfigFromPersistence()
                            scheduleReconnect(delayMs)
                        }
                    }
                } else {
                    VpnStatusStore.clearDesiredConnectionIfSeq(sessionDesireSeq)
                    hadSuccessfulSession.set(false)
                    updateVpnStatus(
                        VpnStatusStore.State.ANOTHER_VPN_ACTIVE,
                        "Не удалось поднять VPN-интерфейс. Проверьте, что другое VPN-приложение не активно.",
                    )
                    teardownAndStopSelf(capturedStartId)
                }
            }
            return
        }

        if (!relayLeaseValidNow()) {
            logWarn(
                VpnLogStore.Source.VPN,
                "Relay lease/epoch changed during TUN establish; closing interface",
            )
            closeTunInterface(tunInterface)
            VpnStatusStore.clearDesiredConnectionIfSeq(sessionDesireSeq)
            hadSuccessfulSession.set(false)
            updateVpnStatus(
                VpnStatusStore.State.RECONNECTING,
                "Сеть изменилась во время настройки relay",
                activeOutbound = activeOutbound,
                preserveOutbound = true,
                listening = false,
            )
            teardownAndStopSelf(capturedStartId)
            return
        }

        val previous = vpnInterface
        if (previous != null) {
            logWarn(
                VpnLogStore.Source.VPN,
                "vpnInterface already assigned; closing previous PFD before replace",
            )
            closeTunInterface(previous)
        }
        vpnInterface = tunInterface

        if (!XrayRuntime.isAvailable()) {
            logError(
                VpnLogStore.Source.XRAY,
                "libXray runtime is not bundled",
            )
            VpnStatusStore.clearDesiredConnectionIfSeq(sessionDesireSeq)
            hadSuccessfulSession.set(false)
            updateVpnStatus(
                VpnStatusStore.State.XRAY_RUNTIME_MISSING,
                "Библиотека libXray не подключена. Добавьте libXray.aar в app/libs/ и пересоберите проект.",
                activeOutbound = activeOutbound,
                listening = false,
            )
            teardownAndStopSelf(capturedStartId)
            return
        }

        val relayEgress = if (needsRelay) RelayEgressPlan.prepare(spec) else null
        val directPingProbe = if (!needsRelay) AndroidTunnelPingProbe.prepareDirect(spec) else null
        if (!needsRelay && directPingProbe == null) {
            logWarn(VpnLogStore.Source.VPN, "[fracture] direct tunnel ping could not be prepared")
        }
        try {
            if (needsRelay && relayEgress == null) {
                throw XrayRuntimeException(
                    VpnStatusStore.State.ERROR,
                    "Не удалось подготовить проверку рабочего relay-маршрута",
                )
            }
            VpnLogStore.capXrayErrorLog(applicationContext)
            logInfo(VpnLogStore.Source.XRAY, "Starting Xray runtime")
            val launchSpec = relayEgress?.runtimeSpec ?: directPingProbe?.runtimeSpec ?: spec
            runtimeOwner = XrayRuntime.start(applicationContext, tunInterface, launchSpec)
            logInfo(VpnLogStore.Source.XRAY, "Xray runtime started")
            startLogSync()
        } catch (error: XrayRuntimeException) {
            logError(VpnLogStore.Source.XRAY, "Xray runtime failed", error)
            VpnStatusStore.clearDesiredConnectionIfSeq(sessionDesireSeq)
            hadSuccessfulSession.set(false)
            updateVpnStatus(
                error.statusState,
                error.message,
                activeOutbound = activeOutbound,
                listening = false,
            )
            teardownAndStopSelf(capturedStartId)
            return
        } catch (error: Exception) {
            logError(VpnLogStore.Source.XRAY, "Unexpected Xray startup failure", error)
            VpnStatusStore.clearDesiredConnectionIfSeq(sessionDesireSeq)
            hadSuccessfulSession.set(false)
            updateVpnStatus(
                VpnStatusStore.State.ERROR,
                error.message ?: "Неожиданная ошибка запуска Xray",
                activeOutbound = activeOutbound,
                listening = false,
            )
            teardownAndStopSelf(capturedStartId)
            return
        }

        if (!relayLeaseValidNow()) {
            logWarn(
                VpnLogStore.Source.VPN,
                "Relay lease/epoch lost while Xray runtime was starting; aborting CONNECTED publish",
            )
            VpnStatusStore.clearDesiredConnectionIfSeq(sessionDesireSeq)
            hadSuccessfulSession.set(false)
            updateVpnStatus(
                VpnStatusStore.State.RECONNECTING,
                "Relay-канал прервался при запуске туннеля",
                activeOutbound = activeOutbound,
                preserveOutbound = true,
                listening = false,
            )
            teardownAndStopSelf(capturedStartId)
            return
        }

        if (needsRelay) {
            val egressOk = relayEgress?.verify {
                vpnInterface?.fileDescriptor?.valid() == true &&
                    LibXrayFacade.isRunning() &&
                    relayLeaseValidNow() &&
                    VpnServiceLifecycle.shouldEstablish(sessionDesireSeq, latestStopSeq.get(), destroyRequested) &&
                    !revokePending && (recovery == null || isRelayRecoveryCurrent(recovery))
            } == true
            if (egressOk && userInitiated && specPath != null &&
                expectedRelayLease != null && expectedRelayGeneration != null &&
                expectedRelayAttemptId != null && expectedRelayEpoch != null &&
                relayLeaseValidNow() && spec.hasLoopbackProxyOutbound() &&
                VpnServiceLifecycle.shouldEstablish(sessionDesireSeq, latestStopSeq.get(), destroyRequested) &&
                !revokePending
            ) {
                intentMeta?.recoveryGrantFor(
                    spec.sessionId,
                    expectedRelayGeneration,
                    expectedRelayAttemptId,
                )?.let { grant ->
                    if (!VpnStatusStore.promoteRelayRecoveryGrant(
                            sessionDesireSeq,
                            specPath,
                            spec.sessionId,
                            grant,
                        )
                    ) {
                        logWarn(VpnLogStore.Source.VPN, "Could not publish relay recovery grant")
                    }
                }
            }
            if (!egressOk || !relayLeaseValidNow()) {
                logWarn(
                    VpnLogStore.Source.VPN,
                    "Post-establish relay egress verification failed; tearing down tunnel",
                )
                VpnStatusStore.clearDesiredConnectionIfSeq(sessionDesireSeq)
                hadSuccessfulSession.set(false)
                updateVpnStatus(
                    VpnStatusStore.State.ERROR,
                    "Не удалось подтвердить выходной трафик через установленный relay-туннель",
                    activeOutbound = activeOutbound,
                    listening = false,
                )
                teardownAndStopSelf(capturedStartId)
                return
            }
        }

        if (!VpnServiceLifecycle.shouldEstablish(sessionDesireSeq, latestStopSeq.get(), destroyRequested) || revokePending) {
            if (needsRelay) {
                VpnStatusStore.clearDesiredConnectionIfSeq(sessionDesireSeq)
            }
            teardownAndStopSelf(capturedStartId)
            return
        }

        if (recovery != null && (specPath == null || !publishRecoveredRelay(recovery, specPath, spec.sessionId))) {
            failRelayRecovery(recovery)
            teardownAndStopSelf(capturedStartId, spec.sessionId)
            return
        }
        if (recovery != null && (!relayLeaseValidNow() || revokePending || destroyRequested ||
                specPath == null || !VpnStatusStore.isCurrentDesiredConnection(sessionDesireSeq, specPath)
            )
        ) {
            VpnStatusStore.clearDesiredConnectionIfSeq(sessionDesireSeq)
            teardownAndStopSelf(capturedStartId, spec.sessionId)
            return
        }

        hadSuccessfulSession.set(true)
        reconnectAttempts = 0
        cancelReconnectTimeout()
        activePingProbe = relayEgress?.pingEndpoints()
            ?.let { AndroidTunnelPingProbe.fromEndpoints(it) }
            ?: directPingProbe
        activeSessionIsRelay = needsRelay
        updateVpnStatus(
            VpnStatusStore.State.CONNECTED,
            "VPN подключен",
            activeOutbound = activeOutbound,
            listening = true,
        )
        startMetricsSync(
            preserveSession = !userInitiated,
            initialPingMs = relayEgress?.lastVerifiedPingMs,
        )
        updateForegroundNotification(getString(R.string.vpn_notification_text_connected))
    }

    /**
     * Idempotent teardown on the lifecycle executor. A user STOP never touches
     * persisted desire (the plugin already wrote it); give-up paths clear it via seq.
     */
    private fun stopVpnInternal(userInitiated: Boolean, stopStartId: Int) {
        cancelReconnectWatchdogs()
        cancelRelayRecovery()
        invalidateSession()

        if (userInitiated) {
            hadSuccessfulSession.set(false)
            reconnectAttempts = 0
        }
        clearMetricsSession()
        activePingProbe = null

        val currentStatus = VpnStatusStore.current()
        val outboundSnapshot = activeOutbound ?: currentStatus.activeOutbound
        val hadActiveSession = vpnInterface != null ||
            VpnLifecycleSequencer.canStop(currentStatus.state) ||
            VpnLifecycleSequencer.isTeardownState(currentStatus.state)

        if (
            userInitiated &&
            hadActiveSession &&
            currentStatus.state != VpnStatusStore.State.DISCONNECTING
        ) {
            updateVpnStatus(
                VpnStatusStore.State.DISCONNECTING,
                "Останавливаем VPN-туннель",
                activeOutbound = outboundSnapshot,
                preserveOutbound = true,
                listening = false,
            )
        }

        teardownFdBarrier()
        recoveredRelayOwner = null
        activeOutbound = null

        if (hadActiveSession && (userInitiated || currentStatus.state != VpnStatusStore.State.REVOKED)) {
            updateVpnStatus(
                VpnStatusStore.State.DISCONNECTED,
                if (userInitiated) "VPN отключен" else currentStatus.message,
            )
        }

        finishStop(stopStartId)
    }

    private fun teardownAndStopSelf(stopStartId: Int, relayScope: String? = relayRecovery?.plan?.sessionId) {
        teardownFdBarrier(relayScope)
        activePingProbe = null
        if (!VpnStatusStore.isReconnectDesired()) {
            clearMetricsSession()
        }
        activeOutbound = null
        finishStop(stopStartId)
    }

    /**
     * Foreground removal and stopSelf only while no START is pending ([PendingStartTracker]);
     * [stopStartId] is the session's own start id or the user STOP's id.
     */
    private fun finishStop(stopStartId: Int) {
        val hasPending = startTracker.hasPendingStarts()
        if (VpnServiceLifecycle.shouldRemoveForegroundAfterStop(hasPending)) {
            stopForeground(STOP_FOREGROUND_REMOVE)
        }
        stopSelfResult(
            VpnServiceLifecycle.stopSelfId(hasPending, startTracker.latestDelivered(), stopStartId),
        )
    }

    /**
     * A START rejected/skipped on the executor must not pin the foreground service: when it
     * leaves no session and no other START is pending, finish the stop nobody else will.
     */
    private fun finishRejectedStart(startId: Int) {
        if (VpnServiceLifecycle.shouldFinishAfterRejectedStart(
                hasPendingStarts = startTracker.hasPendingStarts(),
                hasSession = vpnInterface != null,
            )
        ) {
            finishStop(startId)
        }
    }

    /**
     * Fd barrier: StopXray → poll GetXrayState → close Go dup → close VpnService PFD.
     * Baseline branch (no deferred-PFD escalation): no live Go panic evidence this run.
     */
    private fun teardownFdBarrier(relayScope: String? = null) {
        tearingDown = true
        val activeSession = currentSessionOwnership?.sessionId
        currentSessionOwnership = null
        try {
            RelaySessionCoordinator.shared.stopSession(sessionId = relayScope)
            if (activeSession != null && recoveredRelayOwner?.second == activeSession) {
                releaseNativeRelayRecovery(activeSession)
            }
            stopLogSync()
            stopMetricsSync()
            try {
                logInfo(VpnLogStore.Source.XRAY, "Stopping Xray runtime")
                val owner = runtimeOwner
                runtimeOwner = 0L
                if (owner != 0L) {
                    XrayRuntime.stop(owner)
                }
                logInfo(VpnLogStore.Source.XRAY, "Xray runtime stopped")
            } catch (error: Exception) {
                logWarn(VpnLogStore.Source.XRAY, "Xray stop failed", error)
            }
            closeTunInterface(vpnInterface)
            vpnInterface = null
        } finally {
            tearingDown = false
        }
    }

    private fun closeTunInterface(descriptor: ParcelFileDescriptor?) {
        try {
            descriptor?.close()
        } catch (error: Exception) {
            logWarn(VpnLogStore.Source.VPN, "Failed to close TUN fd", error)
        }
    }

    private fun invalidateSession() {
        sessionId.incrementAndGet()
    }

    /**
     * Serial lifecycle executor. [afterDestroy] is only for the final destroy task.
     * A throwing task logs, writes ERROR and tears down; it never rethrows.
     */
    private fun runOnLifecycle(afterDestroy: Boolean = false, onSkipped: () -> Unit = {}, block: () -> Unit) {
        if (!VpnServiceLifecycle.shouldRunLifecycleTask(
                executorShutdown = lifecycleExecutor.isShutdown,
                destroyed = lifecycleDestroyed,
            )
        ) {
            onSkipped()
            return
        }
        try {
            lifecycleExecutor.execute {
                if (lifecycleDestroyed || (destroyRequested && !afterDestroy)) {
                    onSkipped()
                    return@execute
                }
                try {
                    block()
                } catch (error: Throwable) {
                    logError(VpnLogStore.Source.SERVICE, "Lifecycle task failed", error)
                    try {
                        updateVpnStatus(VpnStatusStore.State.ERROR, "Ошибка VPN-сервиса")
                        teardownAndStopSelf(sessionStartId)
                    } catch (cleanup: Throwable) {
                        logError(VpnLogStore.Source.SERVICE, "Lifecycle failure cleanup failed", cleanup)
                    }
                }
            }
        } catch (_: RejectedExecutionException) {
            onSkipped()
        }
    }

    private fun isCurrentSession(expected: Long): Boolean {
        return sessionId.get() == expected
    }

    private fun isForegroundStartNotAllowed(error: Throwable): Boolean {
        return Build.VERSION.SDK_INT >= Build.VERSION_CODES.S &&
            error.javaClass.name == "android.app.ForegroundServiceStartNotAllowedException"
    }

    private fun createNotificationChannel() {
        val channel = NotificationChannel(
            NOTIFICATION_CHANNEL_ID,
            getString(R.string.vpn_notification_channel_name),
            NotificationManager.IMPORTANCE_LOW,
        ).apply {
            description = getString(R.string.vpn_notification_channel_description)
            setShowBadge(false)
        }

        val manager = getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        manager.createNotificationChannel(channel)
    }

    private fun buildNotification(contentText: String): Notification {
        val launchIntent = packageManager.getLaunchIntentForPackage(packageName)
        val pendingIntent = PendingIntent.getActivity(
            this,
            0,
            launchIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )

        return NotificationCompat.Builder(this, NOTIFICATION_CHANNEL_ID)
            .setContentTitle(getString(R.string.vpn_notification_title))
            .setContentText(contentText)
            .setSmallIcon(R.drawable.ic_notification)
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setContentIntent(pendingIntent)
            .setCategory(NotificationCompat.CATEGORY_SERVICE)
            .build()
    }

    private fun startForegroundWithNotification(contentText: String) {
        val notification = buildNotification(contentText)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            startForeground(
                NOTIFICATION_ID,
                notification,
                ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE,
            )
        } else {
            startForeground(NOTIFICATION_ID, notification)
        }
    }

    private fun updateForegroundNotification(contentText: String) {
        val manager = getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        manager.notify(NOTIFICATION_ID, buildNotification(contentText))
    }

    private fun updateVpnStatus(
        state: String,
        message: String? = null,
        activeOutbound: String? = null,
        listening: Boolean = false,
        preserveOutbound: Boolean = false,
    ) {
        val summary = buildString {
            append("Status → ")
            append(state)
            if (!message.isNullOrBlank()) {
                append(": ")
                append(message)
            }
        }
        logInfo(VpnLogStore.Source.VPN, summary)
        val currentSession = sessionId.get().takeIf { it > 0L }?.toString()
        VpnStatusStore.update(
            state = state,
            message = message,
            activeOutbound = activeOutbound,
            listening = listening,
            preserveOutbound = preserveOutbound,
            sessionId = currentSession,
            preserveSessionId = currentSession == null,
        )
    }

    private fun logInfo(source: String, message: String) {
        Log.i(TAG, message)
        VpnLogStore.append(VpnLogStore.Level.INFO, source, message)
    }

    private fun logWarn(source: String, message: String, error: Throwable? = null) {
        if (error != null) {
            Log.w(TAG, message, error)
        } else {
            Log.w(TAG, message)
        }
        val text = if (error?.message != null) "$message: ${error.message}" else message
        VpnLogStore.append(VpnLogStore.Level.WARN, source, text)
    }

    private fun logError(source: String, message: String, error: Throwable? = null) {
        if (error != null) {
            Log.e(TAG, message, error)
        } else {
            Log.e(TAG, message)
        }
        val text = if (error?.message != null) "$message: ${error.message}" else message
        VpnLogStore.append(VpnLogStore.Level.ERROR, source, text)
    }
}
