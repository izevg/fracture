package io.fracture.client.vpn.relay

/**
 * Compile-time stub for the stock direct-only AAR (when `mobile.Mobile` is omitted).
 * Keeps Direct mode functional without reflection.
 */
internal object RelayMobileBridge {
    fun isAvailable(): Boolean = false

    fun prepare(
        requestJson: String,
        hooks: RelayHooksDelegate,
        onEvent: (String) -> Unit,
    ): Long {
        throw IllegalStateException("mobile.Mobile is omitted in stock direct AAR")
    }

    fun stop(lease: Long) = Unit
}
