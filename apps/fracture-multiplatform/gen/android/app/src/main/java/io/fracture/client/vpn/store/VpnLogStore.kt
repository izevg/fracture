package io.fracture.client.vpn.store

import android.content.Context
import app.tauri.plugin.JSObject
import org.json.JSONArray
import java.io.File
import java.io.RandomAccessFile
import java.util.ArrayDeque

data class LogEvent(
    val id: Long,
    val timestampMs: Long,
    val level: String,
    val source: String,
    val message: String,
) {
    fun toJSObject(): JSObject {
        val obj = JSObject()
        obj.put("id", id)
        obj.put("timestamp_ms", timestampMs)
        obj.put("level", level)
        obj.put("source", source)
        obj.put("message", message)
        return obj
    }
}

object VpnLogStore {
    const val MAX_EVENTS = 2000
    const val DEFAULT_TAIL_LIMIT = 200
    const val XRAY_ERROR_LOG_PLACEHOLDER = "__FRACTURE_XRAY_ERROR_LOG__"
    private const val MAX_INGEST_BYTES = 64 * 1024
    private const val MAX_XRAY_LOG_FILE_BYTES = 8L * 1024L * 1024L

    object Level {
        const val DEBUG = "debug"
        const val INFO = "info"
        const val WARN = "warn"
        const val ERROR = "error"

        val ALL = setOf(DEBUG, INFO, WARN, ERROR)
    }

    object Source {
        const val SERVICE = "service"
        const val XRAY = "xray"
        const val VPN = "vpn"
        const val SYSTEM = "system"

        val ALL = setOf(SERVICE, XRAY, VPN, SYSTEM)
    }

    private val lock = Any()
    private val fileSyncLock = Any()
    private val events = ArrayDeque<LogEvent>(MAX_EVENTS)
    private var nextId = 1L
    private var xrayErrorLogByteOffset = 0L

    fun init(@Suppress("UNUSED_PARAMETER") context: Context) {
        synchronized(lock) {
            // In-memory ring buffer; init is idempotent.
        }
    }

    fun append(level: String, source: String, rawMessage: String) {
        val normalizedLevel = level.lowercase()
        val normalizedSource = source.lowercase()
        if (normalizedLevel !in Level.ALL || normalizedSource !in Source.ALL) {
            return
        }

        val event = LogEvent(
            id = 0L,
            timestampMs = System.currentTimeMillis(),
            level = normalizedLevel,
            source = normalizedSource,
            message = redactMessage(rawMessage),
        )

        synchronized(lock) {
            val assigned = event.copy(id = nextId++)
            events.addLast(assigned)
            while (events.size > MAX_EVENTS) {
                events.removeFirst()
            }
        }
    }

    fun tail(
        afterId: Long? = null,
        limit: Int = DEFAULT_TAIL_LIMIT,
        sources: Set<String>? = null,
        levels: Set<String>? = null,
    ): JSObject {
        val effectiveLimit = limit.coerceIn(1, MAX_EVENTS)
        val sourceFilter = sources
            ?.map { it.lowercase() }
            ?.filter { it in Source.ALL }
            ?.toSet()
            ?.takeIf { it.isNotEmpty() }
        val levelFilter = levels
            ?.map { it.lowercase() }
            ?.filter { it in Level.ALL }
            ?.toSet()
            ?.takeIf { it.isNotEmpty() }

        val matched = synchronized(lock) {
            val latestId = events.lastOrNull()?.id ?: 0L
            val effectiveAfterId = if (afterId != null && afterId > latestId) null else afterId
            events.filter { event ->
                val afterCursor = effectiveAfterId == null || event.id > effectiveAfterId
                val sourceMatches = sourceFilter == null || event.source in sourceFilter
                val levelMatches = levelFilter == null || event.level in levelFilter
                afterCursor && sourceMatches && levelMatches
            }
        }

        val page = matched.takeLast(effectiveLimit)
        val eventsArray = JSONArray()
        for (event in page) {
            eventsArray.put(event.toJSObject())
        }

        val response = JSObject()
        response.put("events", eventsArray)
        response.put("next_cursor", page.lastOrNull()?.id)
        return response
    }

    fun xrayErrorLogFile(context: Context): File {
        return File(context.filesDir, "xray/xray-error.log")
    }

    fun resetXrayErrorLogOffset() {
        synchronized(lock) {
            xrayErrorLogByteOffset = 0L
        }
    }

    fun capXrayErrorLog(context: Context) {
        synchronized(fileSyncLock) {
            val file = xrayErrorLogFile(context)
            if (file.exists() && file.length() > MAX_XRAY_LOG_FILE_BYTES) {
                val rotated = File(file.parentFile, "${file.name}.1")
                rotated.delete()
                if (!file.renameTo(rotated)) {
                    file.delete()
                }
                synchronized(lock) {
                    xrayErrorLogByteOffset = 0L
                }
            }
        }
    }

    fun syncXrayErrorLog(context: Context) {
        synchronized(fileSyncLock) {
            val file = xrayErrorLogFile(context)
            if (!file.exists()) {
                return
            }

            val fileSize = file.length()
            val startOffset = synchronized(lock) {
                if (fileSize < xrayErrorLogByteOffset) {
                    xrayErrorLogByteOffset = 0L
                }
                if (fileSize <= xrayErrorLogByteOffset) {
                    return
                }
                xrayErrorLogByteOffset
            }

            val unreadLength = fileSize - startOffset
            if (unreadLength <= 0L) {
                return
            }
            val readLength = minOf(unreadLength, MAX_INGEST_BYTES.toLong()).toInt()
            val bytes = ByteArray(readLength)
            val bytesRead = RandomAccessFile(file, "r").use { reader ->
                reader.seek(startOffset)
                reader.read(bytes)
            }
            if (bytesRead <= 0) {
                return
            }
            val content = bytes.copyOf(bytesRead).toString(Charsets.UTF_8)
            val lastNewline = content.lastIndexOf('\n')
            val complete: String
            val consumedBytes: Long
            if (lastNewline >= 0) {
                complete = content.substring(0, lastNewline + 1)
                consumedBytes = complete.toByteArray(Charsets.UTF_8).size.toLong()
            } else if (bytesRead >= MAX_INGEST_BYTES) {
                // Single overlong line without '\n': advance anyway so ingestion never wedges.
                complete = content
                consumedBytes = bytesRead.toLong()
            } else {
                return
            }

            synchronized(lock) {
                xrayErrorLogByteOffset = startOffset + consumedBytes
            }

            for (line in complete.split('\n')) {
                val trimmed = line.trim()
                if (trimmed.isEmpty()) {
                    continue
                }
                append(inferLevelFromLine(trimmed), Source.XRAY, trimmed)
            }
        }
    }

    private fun inferLevelFromLine(line: String): String {
        val upper = line.trimStart().uppercase()
        return when {
            upper.startsWith("[ERROR]") || upper.contains("[ERROR]") -> Level.ERROR
            upper.startsWith("[WARNING]") ||
                upper.startsWith("[WARN]") ||
                upper.contains("[WARNING]") ||
                upper.contains("[WARN]") -> Level.WARN
            upper.startsWith("[DEBUG]") || upper.contains("[DEBUG]") -> Level.DEBUG
            upper.startsWith("[INFO]") || upper.contains("[INFO]") -> Level.INFO
            else -> Level.INFO
        }
    }

    internal fun redactMessage(message: String): String {
        var result = message
        result = VLESS_URL_PATTERN.replace(result, "<redacted>")
        result = UUID_PATTERN.replace(result, "<redacted>")
        result = SUBSCRIPTION_URL_PATTERN.replace(result, "<redacted>")
        result = URL_TOKEN_PARAM_PATTERN.replace(result, "$1<redacted>")
        result = WINDOWS_PATH_PATTERN.replace(result, "<path>")
        result = UNIX_PATH_PATTERN.replace(result, "$1<path>")
        return result
    }

    private val VLESS_URL_PATTERN =
        Regex("""vless://[^\s"'<>]+""", RegexOption.IGNORE_CASE)

    private val UUID_PATTERN =
        Regex("""[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}""")

    private val SUBSCRIPTION_URL_PATTERN =
        Regex(
            """https?://[^\s"'<>]+/(?:sub|subscription|api)/[^\s"'<>]+""",
            RegexOption.IGNORE_CASE,
        )

    private val URL_TOKEN_PARAM_PATTERN =
        Regex("""(?i)([?&](?:token|key|access|secret|password|auth)=)[^&\s"'<>]+""")

    private val WINDOWS_PATH_PATTERN =
        Regex("""[A-Za-z]:\\(?:[^\s"'<>]+\\)*[^\s"'<>]+""")

    private val UNIX_PATH_PATTERN =
        Regex("""(^|[\s=])(/[^\s"'<>]+)""")
}
