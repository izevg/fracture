package io.fracture.client.plugin

import android.app.Activity
import android.content.Intent
import android.net.VpnService
import android.util.Log
import android.webkit.WebView
import androidx.activity.result.ActivityResult
import androidx.appcompat.app.AppCompatActivity
import app.tauri.annotation.ActivityCallback
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import io.fracture.client.FractureVpnService
import io.fracture.client.core.XraySessionSpec
import io.fracture.client.vpn.relay.RelayPrepareCompletion
import io.fracture.client.vpn.relay.RelayRebuildBridge
import io.fracture.client.vpn.relay.RelaySessionCoordinator
import io.fracture.client.vpn.store.MetricsSample
import io.fracture.client.vpn.store.RelayEnvelopeSealer
import io.fracture.client.vpn.store.SealedBlob
import io.fracture.client.vpn.store.VpnLogStore
import io.fracture.client.vpn.store.VpnMetricsStore
import io.fracture.client.vpn.store.VpnStatusResponse
import io.fracture.client.vpn.store.VpnStatusStore
import io.fracture.client.xray.ProbeRejectedException
import io.fracture.client.xray.XrayRuntime
import io.fracture.client.xray.XrayRuntimeException

@InvokeArg
class StartVpnArgs {
    lateinit var spec_path: String
    var relay_required: Boolean? = null
    var relay_lease: Long? = null
    var relay_network_epoch: Long? = null
    var relay_generation: Long? = null
    var relay_attempt_id: Long? = null
}

@InvokeArg
class StartProbeCoreArgs {
    lateinit var configJson: String
}

@InvokeArg
class SetReconnectingArgs {
    var reconnecting: Boolean = false
}

@InvokeArg
class GetVpnLogsArgs {
    var after_id: Long? = null
    var limit: Int? = null
    var sources: Array<String>? = null
    var levels: Array<String>? = null
}

@InvokeArg
class PrepareRelayArgs {
    lateinit var requestJson: String
    lateinit var sessionId: String
    var generation: Long = 0L
    var prepareDeadlineMs: Long = 0L
    var leaseDeadlineMs: Long = 0L
}

@InvokeArg
class StopRelayArgs {
    var sessionId: String? = null
    var lease: Long? = null
    var lossReason: String? = null
}

@InvokeArg
class GetRelayStatusArgs {
    var consumeLoss: Boolean = false
}

@InvokeArg
class SealRelaySecretArgs {
    lateinit var plaintextJson: String
}

@InvokeArg
class UnsealRelaySecretArgs {
    lateinit var format: String
    lateinit var ivB64: String
    lateinit var ciphertextB64: String
}

@TauriPlugin
class AndroidVpnPlugin(private val activity: Activity) : Plugin(activity) {
    private val statusListener: (VpnStatusResponse) -> Unit = { status ->
        trigger("vpnStatusChanged", status.toJSObject())
    }

    private val metricsListener: (MetricsSample) -> Unit = { sample ->
        trigger(
            "vpnMetricsSample",
            sample.toJSObject(VpnMetricsStore.isStale(sample.sampledAtMs, System.currentTimeMillis())),
        )
    }

    override fun load(webView: WebView) {
        VpnStatusStore.init(activity.applicationContext)
        VpnMetricsStore.init(activity.applicationContext)
        VpnStatusStore.setChangeListener(statusListener)
        VpnMetricsStore.setSampleListener(metricsListener)
        RelayRebuildBridge.setListener { sid, desireSeq, reason ->
            val payload = JSObject()
            payload.put("session_id", sid)
            payload.put("desire_seq", desireSeq)
            payload.put("reason", reason)
            trigger("relayRebuildRequested", payload)
            true
        }
    }

    override fun onDestroy(activity: AppCompatActivity) {
        RelayRebuildBridge.setListener(null)
        VpnStatusStore.clearChangeListener(statusListener)
        VpnMetricsStore.clearSampleListener(metricsListener)
        super.onDestroy(activity)
    }

    @Command
    fun checkVpnPermission(invoke: Invoke) {
        val prepareIntent = VpnService.prepare(activity)
        val response = JSObject()
        response.put("granted", prepareIntent == null)
        response.put("needs_user_action", prepareIntent != null)
        invoke.resolve(response)
    }

    @Command
    fun prepareVpn(invoke: Invoke) {
        val prepareIntent = VpnService.prepare(activity)
        val response = JSObject()

        if (prepareIntent != null) {
            startActivityForResult(invoke, prepareIntent, "onPrepareVpnResult")
            return
        }

        response.put("granted", true)
        response.put("needs_user_action", false)
        invoke.resolve(response)
    }

    @ActivityCallback
    fun onPrepareVpnResult(invoke: Invoke, result: ActivityResult) {
        val granted = result.resultCode == Activity.RESULT_OK || VpnService.prepare(activity) == null
        val response = JSObject()

        if (granted) {
            response.put("granted", true)
            response.put("needs_user_action", false)
        } else {
            VpnStatusStore.update(
                VpnStatusStore.State.PERMISSION_DENIED,
                "Пользователь отклонил разрешение VPN",
            )
            response.put("granted", false)
            response.put("needs_user_action", false)
        }

        invoke.resolve(response)
    }

    @Command
    fun startVpn(invoke: Invoke) {
        val args = invoke.parseArgs(StartVpnArgs::class.java)
        val specPath = args.spec_path.trim()

        XraySessionSpec.rejectionCode(specPath)?.let { code ->
            VpnStatusStore.update(
                VpnStatusStore.State.ERROR,
                VpnStatusStore.SPEC_MISSING_MESSAGE,
            )
            invoke.reject(VpnStatusStore.SPEC_MISSING_MESSAGE, code)
            return
        }

        val prepareIntent = VpnService.prepare(activity)
        if (prepareIntent != null) {
            VpnStatusStore.update(
                VpnStatusStore.State.PERMISSION_REQUIRED,
                "Для запуска требуется разрешение VPN",
            )
            invoke.reject("Разрешение VPN не выдано")
            return
        }

        if (!androidx.core.app.NotificationManagerCompat.from(activity).areNotificationsEnabled()) {
            Log.w(
                TAG,
                "Notifications disabled; starting VPN anyway (TV / policy devices)",
            )
        }

        // Service is the only writer of CONNECTING/RECONNECTING/CONNECTED/DISCONNECTING.
        // Plugin persists desire + spec path and dispatches; sequencer reads store state.
        val desireSeq = VpnStatusStore.persistDesiredConnection(specPath)

        val serviceIntent = Intent(activity, FractureVpnService::class.java).apply {
            action = FractureVpnService.ACTION_START
            putExtra(FractureVpnService.EXTRA_SPEC_PATH, specPath)
            putExtra(FractureVpnService.EXTRA_DESIRE_SEQ, desireSeq)
            args.relay_required?.let { putExtra(FractureVpnService.EXTRA_RELAY_REQUIRED, it) }
            args.relay_lease?.let { putExtra(FractureVpnService.EXTRA_RELAY_LEASE, it) }
            args.relay_network_epoch?.let { putExtra(FractureVpnService.EXTRA_RELAY_EPOCH, it) }
            args.relay_generation?.let { putExtra(FractureVpnService.EXTRA_RELAY_GENERATION, it) }
            args.relay_attempt_id?.let { putExtra(FractureVpnService.EXTRA_RELAY_ATTEMPT_ID, it) }
        }

        try {
            activity.startForegroundService(serviceIntent)
        } catch (error: Exception) {
            VpnStatusStore.update(
                VpnStatusStore.State.ERROR,
                "Не удалось запустить VPN-сервис: ${error.message}",
            )
            invoke.reject("Не удалось запустить VPN-сервис: ${error.message}")
            return
        }

        invoke.resolve(VpnStatusStore.current().toJSObject())
    }

    @Command
    fun stopVpn(invoke: Invoke) {
        // OFF is never dropped: always dispatch STOP; the service STOP task is idempotent
        // and START tasks check the desire seq before establish().
        val desireSeq = VpnStatusStore.clearDesiredConnection()
        val serviceIntent = Intent(activity, FractureVpnService::class.java).apply {
            action = FractureVpnService.ACTION_STOP
            putExtra(FractureVpnService.EXTRA_DESIRE_SEQ, desireSeq)
        }
        try {
            activity.startService(serviceIntent)
        } catch (_: Exception) {
            // Idempotent stop: service may already be stopped.
        }

        invoke.resolve(VpnStatusStore.current().toJSObject())
    }

    /**
     * Internal Rust<->Kotlin probe-core commands (canon.connect-carousel C5); camelCase args.
     *
     * `startProbeCore { configJson: string }` starts a short-lived libXray core from Rust's
     * probe config (loopback SOCKS inbounds only, no TUN). Resolves with `{}` once started.
     * Rejects with code `probe_session_active` while a VPN session core exists or is starting,
     * `probe_already_running` while another probe core runs, `probe_stop_requested` when a
     * `stopProbeCore` arrived after this start was enqueued; any other failure rejects without
     * a code. `stopProbeCore {}` stops it; idempotent, resolves with `{}`.
     * Kotlin computes nothing about candidates; both run on the runtime's probe executor.
     */
    @Command
    fun startProbeCore(invoke: Invoke) {
        val args = invoke.parseArgs(StartProbeCoreArgs::class.java)
        val context = activity.applicationContext
        // Captured when the command arrives, not when it runs: a stopProbeCore that lands
        // while this start waits on the probe executor must win (amend1 R6).
        val stopEpoch = XrayRuntime.probeStopEpoch()
        XrayRuntime.submitProbe {
            try {
                XrayRuntime.startProbe(
                    context,
                    args.configJson,
                    VpnStatusStore.current().state,
                    stopRequestedSinceEnqueue = XrayRuntime.probeStopEpoch() != stopEpoch,
                )
                invoke.resolve(JSObject())
            } catch (error: ProbeRejectedException) {
                invoke.reject(error.message ?: "Probe core rejected", error.code)
            } catch (error: XrayRuntimeException) {
                // Fixed message + class only: libXray text can embed config fragments.
                Log.w(TAG, "startProbeCore failed: ${error.javaClass.simpleName}")
                invoke.reject(error.message ?: "Probe core failed")
            } catch (error: Exception) {
                Log.w(TAG, "startProbeCore failed: ${error.javaClass.simpleName}")
                invoke.reject("Probe core failed")
            }
        }
    }

    @Command
    fun stopProbeCore(invoke: Invoke) {
        XrayRuntime.noteProbeStopRequested()
        XrayRuntime.submitProbe {
            try {
                XrayRuntime.stopProbe()
                invoke.resolve(JSObject())
            } catch (error: Exception) {
                Log.w(TAG, "stopProbeCore failed: ${error.javaClass.simpleName}")
                invoke.reject("Probe core stop failed")
            }
        }
    }

    /**
     * Internal Rust->Kotlin marker of a controlled reconnect (amend1 R4); arg `reconnecting`.
     * While set, pushed status events publish RECONNECTING instead of the transient
     * stop/start states. Rust clears it on every exit path; settled states clear it too.
     */
    @Command
    fun setReconnecting(invoke: Invoke) {
        val args = invoke.parseArgs(SetReconnectingArgs::class.java)
        VpnStatusStore.setControlledReconnect(args.reconnecting)
        invoke.resolve(JSObject())
    }

    @Command
    fun getVpnStatus(invoke: Invoke) {
        invoke.resolve(VpnStatusStore.current().toJSObject())
    }

    @Command
    fun getXrayVersion(invoke: Invoke) {
        val response = JSObject()
        response.put("version", XrayRuntime.getBundledXrayVersion())
        invoke.resolve(response)
    }

    @Command
    fun getVpnMetrics(invoke: Invoke) {
        invoke.resolve(VpnMetricsStore.currentSnapshotWithSamples())
    }

    @Command
    fun getVpnLogs(invoke: Invoke) {
        val args = invoke.parseArgs(GetVpnLogsArgs::class.java)
        val limit = args.limit
            ?.coerceIn(1, VpnLogStore.MAX_EVENTS)
            ?: VpnLogStore.DEFAULT_TAIL_LIMIT
        val sources = args.sources?.toSet()?.takeIf { it.isNotEmpty() }
        val levels = args.levels?.toSet()?.takeIf { it.isNotEmpty() }
        VpnLogStore.syncXrayErrorLog(activity.applicationContext)
        val result = VpnLogStore.tail(
            afterId = args.after_id,
            limit = limit,
            sources = sources,
            levels = levels,
        )
        invoke.resolve(result)
    }

    @Command
    fun prepareRelay(invoke: Invoke) {
        if (!RelaySessionCoordinator.shared.isRuntimeAvailable()) {
            invoke.reject("Relay runtime is not bundled", "relay_unavailable")
            return
        }
        if (VpnService.prepare(activity) != null) {
            invoke.reject("VPN permission is required before preparing relay", "permission_required")
            return
        }
        val args = invoke.parseArgs(PrepareRelayArgs::class.java)
        val sessionId = args.sessionId.trim()
        val generation = args.generation
        if (
            sessionId.isEmpty() || generation <= 0L || args.requestJson.isBlank() ||
            args.prepareDeadlineMs <= 0L || args.leaseDeadlineMs < args.prepareDeadlineMs
        ) {
            invoke.reject("Invalid relay prepare arguments", "invalid_request")
            return
        }

        val registered = RelaySessionCoordinator.shared.registerPending(
            sessionId,
            generation,
            args.prepareDeadlineMs,
            args.leaseDeadlineMs,
        ) { completion ->
            when (completion) {
                is RelayPrepareCompletion.Ready -> {
                    val endpoints = org.json.JSONArray()
                    completion.outcome.physicalEndpoints.forEach { endpoints.put(it) }
                    val response = JSObject()
                    response.put("lease", completion.outcome.lease)
                    response.put("generation", completion.outcome.generation)
                    response.put("networkEpoch", completion.outcome.networkEpoch)
                    response.put("loopbackPort", completion.outcome.loopbackPort)
                    response.put("attemptId", completion.outcome.attemptId)
                    response.put("physicalEndpoints", endpoints)
                    invoke.resolve(response)
                }
                is RelayPrepareCompletion.Failed -> {
                    invoke.reject(completion.message, completion.code)
                }
            }
        }
        if (!registered) return

        val intent = Intent(activity, FractureVpnService::class.java).apply {
            action = FractureVpnService.ACTION_PREPARE_RELAY
            putExtra(FractureVpnService.EXTRA_RELAY_REQUEST, args.requestJson)
            putExtra(FractureVpnService.EXTRA_RELAY_SESSION_ID, sessionId)
            putExtra(FractureVpnService.EXTRA_RELAY_GENERATION, generation)
        }
        try {
            activity.startForegroundService(intent)
        } catch (error: Exception) {
            RelaySessionCoordinator.shared.failPending(
                sessionId,
                generation,
                "relay_service_failed",
                "Failed to start VPN service for relay: ${error.javaClass.simpleName}",
            )
        }
    }

    @Command
    fun stopRelay(invoke: Invoke) {
        val args = invoke.parseArgs(StopRelayArgs::class.java)
        RelaySessionCoordinator.shared.stopSession(
            sessionId = args.sessionId?.trim()?.takeIf { it.isNotEmpty() },
            explicitLease = args.lease,
            lossReason = args.lossReason,
        )
        try {
            activity.startService(
                Intent(activity, FractureVpnService::class.java).apply {
                    action = FractureVpnService.ACTION_STOP_RELAY_IF_IDLE
                },
            )
        } catch (_: Exception) {
            // Service may not be running; idempotent.
        }
        invoke.resolve(JSObject())
    }

    @Command
    fun getRelayStatus(invoke: Invoke) {
        val args = invoke.parseArgs(GetRelayStatusArgs::class.java)
        val snapshot = RelaySessionCoordinator.shared.getStatusSnapshot(args.consumeLoss)
        val obj = JSObject()
        obj.put("active", snapshot.active)
        obj.put("sessionId", snapshot.sessionId)
        obj.put("lease", snapshot.lease)
        obj.put("networkEpoch", snapshot.networkEpoch)
        obj.put("lastLossReason", snapshot.lastLoss?.reason?.wireName)
        obj.put("lastLossSessionId", snapshot.lastLoss?.sessionId)
        obj.put("lastLossGeneration", snapshot.lastLoss?.generation)
        obj.put("lastLossAttemptId", snapshot.lastLoss?.attemptId)
        invoke.resolve(obj)
    }

    @Command
    fun sealRelaySecret(invoke: Invoke) {
        val args = invoke.parseArgs(SealRelaySecretArgs::class.java)
        try {
            val sealed = RelayEnvelopeSealer.shared.sealJson(args.plaintextJson)
            val obj = JSObject()
            obj.put("format", sealed.format)
            obj.put("iv_b64", sealed.ivB64)
            obj.put("ciphertext_b64", sealed.ciphertextB64)
            invoke.resolve(obj)
        } catch (error: Exception) {
            Log.w(TAG, "sealRelaySecret failed: ${error.javaClass.simpleName}")
            invoke.reject("Failed to seal discovery secrets")
        }
    }

    @Command
    fun unsealRelaySecret(invoke: Invoke) {
        val args = invoke.parseArgs(UnsealRelaySecretArgs::class.java)
        try {
            val plaintext = RelayEnvelopeSealer.shared.unsealToJson(
                SealedBlob(
                    format = args.format,
                    ivB64 = args.ivB64,
                    ciphertextB64 = args.ciphertextB64,
                ),
            )
            val obj = JSObject()
            obj.put("plaintextJson", plaintext)
            invoke.resolve(obj)
        } catch (error: Exception) {
            Log.w(TAG, "unsealRelaySecret failed: ${error.javaClass.simpleName}")
            invoke.reject("Failed to unseal discovery secrets")
        }
    }

    companion object {
        private const val TAG = "AndroidVpnPlugin"
    }
}
