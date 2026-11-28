package io.fracture.client.vpn.store

import java.security.SecureRandom
import javax.crypto.AEADBadTagException
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertThrows
import org.junit.Test

class AndroidRelayKeystoreTest {
    private class JvmAesGcmBackend(var key: SecretKey?) : RelayCipherBackend {
        private val rng = SecureRandom()

        override fun encrypt(plaintext: ByteArray, aad: ByteArray): Pair<ByteArray, ByteArray> {
            val activeKey = key ?: throw IllegalStateException("Key lost")
            val iv = ByteArray(12).also { rng.nextBytes(it) }
            val cipher = Cipher.getInstance("AES/GCM/NoPadding")
            cipher.init(Cipher.ENCRYPT_MODE, activeKey, GCMParameterSpec(128, iv))
            cipher.updateAAD(aad)
            return iv to cipher.doFinal(plaintext)
        }

        override fun decrypt(iv: ByteArray, ciphertext: ByteArray, aad: ByteArray): ByteArray {
            val activeKey = key ?: throw IllegalStateException("Key lost")
            val cipher = Cipher.getInstance("AES/GCM/NoPadding")
            cipher.init(Cipher.DECRYPT_MODE, activeKey, GCMParameterSpec(128, iv))
            cipher.updateAAD(aad)
            return cipher.doFinal(ciphertext)
        }
    }

    private fun generateKey(): SecretKey =
        KeyGenerator.getInstance("AES").apply { init(256) }.generateKey()

    @Test
    fun sealsUniqueIvAndUnsealsWithValidKey() {
        val backend = JvmAesGcmBackend(generateKey())
        val sealer = RelayEnvelopeSealer(backend)
        val secretJson = """{"source_url":"https://sub.example.invalid/token","call_id":"secret-call"}"""

        val blob1 = sealer.sealJson(secretJson)
        val blob2 = sealer.sealJson(secretJson)

        assertEquals(RelayEnvelopeSealer.FORMAT_V1, blob1.format)
        assertNotEquals(blob1.ivB64, blob2.ivB64)
        assertFalse(blob1.toJsonString().contains("secret-call"))
        assertFalse(blob1.toJsonString().contains("https://sub.example.invalid"))
        assertEquals(secretJson, sealer.unsealToJson(blob1))
        assertEquals(secretJson, sealer.unsealToJson(blob2))
    }

    @Test
    fun rejectsTamperedCiphertextAndMissingKeyWithoutPlaintextRecovery() {
        val backend = JvmAesGcmBackend(generateKey())
        val sealer = RelayEnvelopeSealer(backend)
        val blob = sealer.sealJson("""{"call_id":"secret"}""")

        // Tamper ciphertext byte
        val rawCt = java.util.Base64.getDecoder().decode(blob.ciphertextB64)
        rawCt[0] = (rawCt[0].toInt() xor 0xFF).toByte()
        val tampered = blob.copy(ciphertextB64 = java.util.Base64.getEncoder().encodeToString(rawCt))
        assertThrows(AEADBadTagException::class.java) {
            sealer.unsealToJson(tampered)
        }

        // Wrong format rejected
        assertThrows(IllegalArgumentException::class.java) {
            sealer.unsealToJson(blob.copy(format = "plaintext"))
        }

        // Key loss fails closed (cannot recover plaintext)
        backend.key = null
        assertThrows(IllegalStateException::class.java) {
            sealer.unsealToJson(blob)
        }
    }
}
