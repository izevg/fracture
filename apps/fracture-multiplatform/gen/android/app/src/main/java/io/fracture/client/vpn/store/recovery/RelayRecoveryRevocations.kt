package io.fracture.client.vpn.store.recovery

import android.system.Os
import android.system.OsConstants
import java.io.File
import java.io.FileOutputStream
import java.nio.file.Files
import java.nio.file.NoSuchFileException
import java.nio.file.StandardCopyOption

/** A null read is untrustworthy and conservatively blocks recovery. */
internal interface RelayRecoveryRevocations {
    fun revokedThrough(): Long?
    fun revokeThrough(desireSeq: Long): Boolean
}

internal class FileRelayRecoveryRevocations(private val file: File) : RelayRecoveryRevocations {
    override fun revokedThrough(): Long? = try {
        Files.readAllBytes(file.toPath()).toString(Charsets.US_ASCII)
            .toLongOrNull()?.takeIf { it >= 0L }
    } catch (_: NoSuchFileException) {
        0L
    } catch (_: Exception) {
        null
    }

    override fun revokeThrough(desireSeq: Long): Boolean {
        val current = revokedThrough() ?: return false
        if (desireSeq <= current) return true
        val parent = file.parentFile ?: return false
        val pending = File(parent, ".${file.name}.new")
        return try {
            FileOutputStream(pending).use {
                it.write(desireSeq.toString().toByteArray(Charsets.US_ASCII))
                it.fd.sync()
            }
            Files.move(pending.toPath(), file.toPath(), StandardCopyOption.ATOMIC_MOVE, StandardCopyOption.REPLACE_EXISTING)
            val dir = Os.open(parent.path, OsConstants.O_RDONLY, 0)
            try {
                Os.fsync(dir)
            } finally {
                Os.close(dir)
            }
            true
        } catch (_: Exception) {
            false
        } finally {
            runCatching { pending.delete() }
        }
    }
}
