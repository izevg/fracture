package io.fracture.client.xray

import io.fracture.client.vpn.store.VpnStatusStore
import java.lang.reflect.InvocationTargetException
import java.lang.reflect.Method
import java.lang.reflect.Proxy
import java.util.Base64
import org.json.JSONObject

/**
 * The ONLY place that touches `libXray.*`. `libXray.aar` is a generated, gitignored artifact
 * (absent in CI), so it is reached reflectively; the exact gomobile surface is pinned here:
 *
 * `LibXray.testXray(String): String`, `runXrayFromJSON(String): String`, `stopXray(): String`,
 * `xrayVersion(): String`, `getXrayState(): boolean`, `setTunFd(int)`,
 * `newXrayRunRequest(datDir, mphCachePath, configPath): String`,
 * `newXrayRunFromJSONRequest(datDir, mphCachePath, configJSON): String`,
 * `registerDialerController(DialerController)`, `registerListenerController(DialerController)`.
 *
 * Request payloads are always built by libXray's own `new*Request` constructors, never by hand.
 * Responses are base64 `CallResponse` JSON (`success`, `data`, `error`).
 */
internal object LibXrayFacade {
    private const val LIB_CLASS = "libXray.LibXray"
    private const val DIALER_CLASS = "libXray.DialerController"

    private val libClass: Class<*>? by lazy {
        try {
            Class.forName(LIB_CLASS)
        } catch (_: ClassNotFoundException) {
            null
        }
    }

    fun isAvailable(): Boolean = libClass != null

    /** TestXray preflight. Returns xray's error message for an invalid config, null when valid. */
    fun testConfig(datDir: String, configPath: String): String? {
        val request = call("newXrayRunRequest", datDir, "", configPath)
        return decodeError(call("testXray", request))
    }

    /** Starts xray from a JSON config. Returns xray's error message, null on success. */
    fun run(datDir: String, configJson: String): String? {
        val request = call("newXrayRunFromJSONRequest", datDir, "", configJson)
        return decodeError(call("runXrayFromJSON", request))
    }

    /** Stops xray. Returns xray's error message, null on success. */
    fun stop(): String? = decodeError(call("stopXray"))

    fun version(): String? = decodeData(callOrNull("xrayVersion"))

    fun isRunning(): Boolean = invoke(requireMethod("getXrayState")) as? Boolean ?: false

    fun setTunFd(fd: Int) {
        invoke(requireMethod("setTunFd", Int::class.javaPrimitiveType!!), fd)
    }

    /** Registers [protect] as libXray's dial/listen socket hook. Call once per process. */
    fun registerProtect(protect: (fd: Long) -> Boolean) {
        val dialer = requireClass(DIALER_CLASS)
        val controller = Proxy.newProxyInstance(dialer.classLoader, arrayOf(dialer)) { proxy, method, args ->
            when (method.name) {
                "protectFd" -> protect(args[0] as Long)
                "hashCode" -> System.identityHashCode(proxy)
                "equals" -> proxy === args[0]
                "toString" -> "FractureDialerController"
                else -> null
            }
        }
        invoke(requireMethod("registerDialerController", dialer), controller)
        invoke(requireMethod("registerListenerController", dialer), controller)
    }

    /** `success=false or a missing flag` -> error text (fail closed); success -> null. */
    internal fun decodeError(responseBase64: String?): String? {
        if (responseBase64.isNullOrBlank()) return "Empty response from libXray"
        return try {
            val json = JSONObject(String(Base64.getDecoder().decode(responseBase64), Charsets.UTF_8))
            if (json.optBoolean("success", false)) null
            else json.optString("error").ifBlank { "Unknown libXray error" }
        } catch (error: Exception) {
            "Failed to decode libXray response: ${error.message}"
        }
    }

    /** The `data` string of a successful response, else null. */
    internal fun decodeData(responseBase64: String?): String? {
        if (responseBase64.isNullOrBlank()) return null
        return try {
            val json = JSONObject(String(Base64.getDecoder().decode(responseBase64), Charsets.UTF_8))
            if (!json.optBoolean("success", false)) null else json.optString("data").ifBlank { null }
        } catch (_: Exception) {
            null
        }
    }

    private fun call(name: String, vararg args: String): String {
        val method = requireMethod(name, *Array(args.size) { String::class.java })
        return invoke(method, *args) as? String
            ?: throw XrayRuntimeException(
                VpnStatusStore.State.ERROR,
                "libXray.$name returned an unexpected type",
            )
    }

    private fun callOrNull(name: String): String? =
        try {
            call(name)
        } catch (_: Exception) {
            null
        }

    private fun requireClass(name: String): Class<*> =
        try {
            Class.forName(name)
        } catch (_: ClassNotFoundException) {
            throw missing()
        }

    private fun requireMethod(name: String, vararg params: Class<*>): Method {
        val lib = libClass ?: throw missing()
        return try {
            lib.getMethod(name, *params)
        } catch (_: NoSuchMethodException) {
            throw XrayRuntimeException(
                VpnStatusStore.State.ERROR,
                "libXray.$name is unavailable. Rebuild libXray.aar from the pinned libXray tag.",
            )
        }
    }

    private fun invoke(method: Method, vararg args: Any?): Any? =
        try {
            method.invoke(null, *args)
        } catch (error: InvocationTargetException) {
            throw XrayRuntimeException(
                VpnStatusStore.State.ERROR,
                error.targetException?.message ?: "libXray.${method.name} failed",
                error.targetException,
            )
        }

    private fun missing() = XrayRuntimeException(
        VpnStatusStore.State.XRAY_RUNTIME_MISSING,
        "libXray AAR is not bundled. Place libXray.aar in app/libs/ and rebuild.",
    )
}
