package io.fracture.client.vpn.store

import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import java.security.KeyStore
import java.util.Base64
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec
import org.json.JSONObject

internal data class SealedBlob(
    val format: String,
    val ivB64: String,
    val ciphertextB64: String,
) {
    fun toJsonString(): String =
        JSONObject()
            .put("format", format)
            .put("iv_b64", ivB64)
            .put("ciphertext_b64", ciphertextB64)
            .toString()

    companion object {
        fun fromJson(json: String): SealedBlob {
            val obj = JSONObject(json)
            val format = obj.getString("format")
            val ivB64 = obj.getString("iv_b64")
            val ciphertextB64 = obj.getString("ciphertext_b64")
            return SealedBlob(format = format, ivB64 = ivB64, ciphertextB64 = ciphertextB64)
        }
    }
}

internal interface RelayCipherBackend {
    fun encrypt(plaintext: ByteArray, aad: ByteArray): Pair<ByteArray, ByteArray>
    fun decrypt(iv: ByteArray, ciphertext: ByteArray, aad: ByteArray): ByteArray
}

internal class AndroidKeyStoreCipherBackend(
    private val keyAlias: String = KEY_ALIAS,
) : RelayCipherBackend {
    override fun encrypt(plaintext: ByteArray, aad: ByteArray): Pair<ByteArray, ByteArray> {
        val key = getOrCreateKey()
        val cipher = Cipher.getInstance(CIPHER_TRANSFORMATION)
        cipher.init(Cipher.ENCRYPT_MODE, key)
        cipher.updateAAD(aad)
        val ciphertext = cipher.doFinal(plaintext)
        val iv = cipher.iv ?: throw IllegalStateException("AndroidKeyStore produced null GCM IV")
        return iv to ciphertext
    }

    override fun decrypt(iv: ByteArray, ciphertext: ByteArray, aad: ByteArray): ByteArray {
        val key = getExistingKey()
            ?: throw IllegalStateException("AndroidKeyStore key missing; cannot recover secrets")
        val cipher = Cipher.getInstance(CIPHER_TRANSFORMATION)
        cipher.init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(GCM_TAG_BITS, iv))
        cipher.updateAAD(aad)
        return cipher.doFinal(ciphertext)
    }

    private fun getExistingKey(): SecretKey? {
        val keyStore = KeyStore.getInstance(ANDROID_KEYSTORE).apply { load(null) }
        return keyStore.getKey(keyAlias, null) as? SecretKey
    }

    private fun getOrCreateKey(): SecretKey {
        getExistingKey()?.let { return it }
        val generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, ANDROID_KEYSTORE)
        val spec = KeyGenParameterSpec.Builder(
            keyAlias,
            KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT,
        )
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setKeySize(256)
            .setRandomizedEncryptionRequired(true)
            .build()
        generator.init(spec)
        return generator.generateKey()
    }

    companion object {
        private const val ANDROID_KEYSTORE = "AndroidKeyStore"
        private const val CIPHER_TRANSFORMATION = "AES/GCM/NoPadding"
        private const val GCM_TAG_BITS = 128
        const val KEY_ALIAS = "io.fracture.client.relay_manifest.v1"
    }
}

/**
 * Seals/unseals `StoredRelayManifest` JSON at rest via AndroidKeyStore AES-256-GCM
 * with a unique 12-byte random IV per write and stable AAD binding.
 */
internal class RelayEnvelopeSealer(
    private val backend: RelayCipherBackend = AndroidKeyStoreCipherBackend(),
) {
    fun sealJson(plaintextJson: String): SealedBlob {
        require(plaintextJson.isNotEmpty()) { "Plaintext manifest must not be empty" }
        val plaintextBytes = plaintextJson.toByteArray(Charsets.UTF_8)
        val (iv, ciphertext) = backend.encrypt(plaintextBytes, AAD)
        require(iv.size == IV_LEN_BYTES) { "Invalid GCM IV length ${iv.size}" }
        val enc = Base64.getEncoder()
        return SealedBlob(
            format = FORMAT_V1,
            ivB64 = enc.encodeToString(iv),
            ciphertextB64 = enc.encodeToString(ciphertext),
        )
    }

    fun unsealToJson(blob: SealedBlob): String {
        require(blob.format == FORMAT_V1) { "Unsupported sealed format ${blob.format}" }
        val dec = Base64.getDecoder()
        val iv = dec.decode(blob.ivB64)
        require(iv.size == IV_LEN_BYTES) { "Invalid GCM IV length ${iv.size}" }
        val ciphertext = dec.decode(blob.ciphertextB64)
        require(ciphertext.size > GCM_TAG_BYTES) { "Truncated GCM ciphertext" }
        val plaintext = backend.decrypt(iv, ciphertext, AAD)
        return String(plaintext, Charsets.UTF_8)
    }

    companion object {
        const val FORMAT_V1 = "android_keystore_aes256gcm_v1"
        private const val IV_LEN_BYTES = 12
        private const val GCM_TAG_BYTES = 16
        private val AAD = AndroidKeyStoreCipherBackend.KEY_ALIAS.toByteArray(Charsets.UTF_8)
        val shared = RelayEnvelopeSealer()
    }
}
