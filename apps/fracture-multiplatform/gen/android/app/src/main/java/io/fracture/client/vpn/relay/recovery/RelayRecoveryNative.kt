package io.fracture.client.vpn.relay.recovery

import androidx.annotation.Keep
import io.fracture.client.vpn.store.RelayEnvelopeSealer
import io.fracture.client.vpn.store.SealedBlob

/** The service calls these instances directly when there is no Tauri Activity. */
@Keep
internal object RelayRecoveryNative {
    init {
        System.loadLibrary("fracture_multiplatform_lib")
    }

    external fun plan(dataDir: String, grantJson: String, generation: Long): String?

    external fun stage(
        dataDir: String,
        grantJson: String,
        sessionId: String,
        generation: Long,
        loopbackPort: Int,
        lease: Long,
        attemptId: Long,
    ): String?

    external fun validate(dataDir: String, grantJson: String, sessionId: String): Boolean

    external fun owns(sessionId: String, generation: Long): Boolean

    external fun release(sessionId: String)

    @Keep
    fun unseal(format: String, ivB64: String, ciphertextB64: String): String? =
        runCatching {
            RelayEnvelopeSealer.shared.unsealToJson(SealedBlob(format, ivB64, ciphertextB64))
        }.getOrNull()
}
