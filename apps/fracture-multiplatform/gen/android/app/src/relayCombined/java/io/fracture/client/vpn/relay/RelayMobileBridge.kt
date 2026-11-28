package io.fracture.client.vpn.relay

/**
 * Compile-time typed bridge for the combined AAR (`mobile.Mobile`, `mobile.NetworkHooks`,
 * `mobile.Events` from `adapters/relay/mobile`). Zero reflection (`AGENTS.md`).
 */
internal object RelayMobileBridge {
    fun isAvailable(): Boolean = true

    fun prepare(
        requestJson: String,
        hooks: RelayHooksDelegate,
        onEvent: (String) -> Unit,
    ): Long {
        val typedHooks = object : mobile.NetworkHooks {
            override fun protectAndBind(fd: Long, networkEpoch: Long): Boolean =
                hooks.protectAndBind(fd, networkEpoch)

            override fun resolve(host: String, networkEpoch: Long): String =
                hooks.resolve(host, networkEpoch)
        }
        val typedEvents = object : mobile.Events {
            override fun onEvent(message: String) {
                onEvent(message)
            }
        }
        return mobile.Mobile.prepare(requestJson, typedHooks, typedEvents)
    }

    fun stop(lease: Long) {
        if (lease > 0L) {
            mobile.Mobile.stop(lease)
        }
    }
}
