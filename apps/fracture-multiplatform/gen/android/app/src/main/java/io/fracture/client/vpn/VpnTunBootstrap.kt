package io.fracture.client.vpn

import android.net.Network
import android.net.VpnService
import io.fracture.client.core.XraySessionSpec

/**
 * TUN / VpnService.Builder policy for Android VPN bootstrap.
 *
 * Full-tunnel + system DNS pointed at public resolvers is fine only when Xray
 * answers port 53 via `dns-out` and resolves proxy hostnames via `dns-internal → direct`.
 * Native side must also keep the VPN process off its own TUN (disallow self) and
 * [VpnService.protect] outbound fds (DialerController) so bootstrap DNS/dial never loop.
 */
internal object VpnTunBootstrap {
    const val SESSION_NAME = "Fracture"
    const val IPV4_PREFIX = 32
    const val IPV6_PREFIX = 128

    /**
     * Applies the Rust-owned [spec] (addresses, MTU, DNS) to [builder]; Kotlin owns only
     * the session name, route-all policy and self-exclusion.
     *
     * @return the same [builder] for chaining into [VpnService.Builder.establish]
     */
    fun configure(
        builder: VpnService.Builder,
        packageName: String,
        spec: XraySessionSpec,
        underlyingNetwork: Network? = null,
    ): VpnService.Builder {
        builder
            .setSession(SESSION_NAME)
            .addAddress(spec.tunAddressV4, IPV4_PREFIX)
        spec.tunAddressV6?.let { builder.addAddress(it, IPV6_PREFIX) }
        builder
            .addRoute("0.0.0.0", 0)
            .addRoute("::", 0)
            .setMtu(spec.mtu)
            .setBlocking(true)

        for (dns in spec.dnsServers) {
            builder.addDnsServer(dns)
        }

        if (underlyingNetwork != null) {
            builder.setUnderlyingNetworks(arrayOf(underlyingNetwork))
        }

        // Keep libXray / app sockets on the underlying network so Go DNS + proxy dial
        // are not re-captured by TUN (complements DialerController.protectFd).
        try {
            builder.addDisallowedApplication(packageName)
        } catch (_: Exception) {
            // Package must exist for a running service; ignore if the OEM rejects the call.
        }

        return builder
    }
}
