package io.fracture.client.vpn.store

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class VpnLogStoreTest {
    @Test
    fun redactMessage_masksSecretsAndPaths() {
        val input =
            "failed vless://11111111-1111-1111-1111-111111111111@node.example:443 " +
                "token=https://cdn.example.com/sub?token=super-secret " +
                "path=/Users/tester/.config/fracture/runtime.json " +
                "win=C:\\Users\\tester\\AppData\\Roaming\\Fracture\\settings.json"

        val redacted = VpnLogStore.redactMessage(input)

        assertFalse(redacted.contains("11111111-1111-1111-1111-111111111111"))
        assertFalse(redacted.contains("super-secret"))
        assertFalse(redacted.contains("/Users/tester/.config/fracture/runtime.json"))
        assertFalse(redacted.contains("C:\\Users\\tester\\AppData\\Roaming\\Fracture\\settings.json"))
        assertTrue(redacted.contains("<redacted>"))
        assertTrue(redacted.contains("<path>"))
    }
}
