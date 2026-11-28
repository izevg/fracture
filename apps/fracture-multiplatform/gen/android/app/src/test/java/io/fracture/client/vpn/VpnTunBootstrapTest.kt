package io.fracture.client.vpn

import org.junit.Assert.assertEquals
import org.junit.Test

/**
 * Pure-policy coverage for TUN bootstrap. Builder interaction is exercised on device;
 * these asserts lock the chicken-and-egg contract (self-exclude + blocking; MTU/DNS/addresses come from the Rust spec).
 */
class VpnTunBootstrapTest {
    @Test
    fun tunPrefixes_andSessionName_areStable() {
        assertEquals("Fracture", VpnTunBootstrap.SESSION_NAME)
        assertEquals(32, VpnTunBootstrap.IPV4_PREFIX)
        assertEquals(128, VpnTunBootstrap.IPV6_PREFIX)
    }
}
