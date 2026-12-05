package io.fracture.client.update

import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.SharedPreferences
import android.content.pm.PackageInfo
import android.content.pm.PackageInstaller
import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import android.os.ResultReceiver
import android.util.Log
import io.fracture.client.FractureVpnService
import io.fracture.client.vpn.VpnLifecycleSequencer
import io.fracture.client.vpn.store.VpnStatusStore
import java.io.File
import java.io.IOException
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit

internal object AndroidUpdateSession {
  const val TAG = "FractureUpdate"
  const val ACTION_INSTALL_STATUS = "io.fracture.client.update.INSTALL_STATUS"
  const val NO_SESSION = -1

  val worker = Executors.newSingleThreadExecutor { runnable -> Thread(runnable, "fracture-update") }

  private const val PREFS = "fracture-update-session"
  private const val SESSION = "id"
  private const val VERSION = "version_code"
  private const val RESUME_SPEC = "resume_spec"
  private const val RESUME_SEQ = "resume_seq"
  private var currentSession = NO_SESSION

  @Suppress("DEPRECATION") // SDK 28 supports both package info and signing APIs used here.
  fun submit(context: Context, input: File, expectedVersion: String): String = try {
    val apk = input.canonicalFile
    val cache = context.cacheDir.canonicalFile
    if (!apk.path.startsWith(cache.path + File.separator) || !apk.isFile) {
      "invalid_asset"
    } else {
      val manager = context.packageManager
      val installed = manager.getPackageInfo(context.packageName, 0)
      val candidate = manager.getPackageArchiveInfo(apk.path, PackageManager.GET_SIGNING_CERTIFICATES)
      if (
        candidate == null || candidate.signingInfo?.apkContentsSigners.isNullOrEmpty() ||
        !candidate.identity().updates(installed.identity(), expectedVersion)
      ) {
        "invalid_asset"
      } else {
        commit(context, apk, candidate.longVersionCode)
      }
    }
  } catch (error: Exception) {
    Log.w(TAG, "Could not stage Android package installer session", error)
    "failed"
  }

  private fun PackageInfo.identity() = ApkIdentity(packageName, versionName, longVersionCode)

  private fun commit(context: Context, apk: File, versionCode: Long): String {
    val installer = context.packageManager.packageInstaller
    val prefs = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
    val priorSession = prefs.getInt(SESSION, NO_SESSION)
    if (priorSession != NO_SESSION && installer.getSessionInfo(priorSession) != null) {
      if (priorSession == currentSession) return "busy"
      // A previous app process can lose the platform confirmation Intent. Retry with a new session.
      installer.abandonSession(priorSession)
    }
    if (!stopVpnForUpdate(context, prefs)) return "disconnect_failed"

    val params = PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL).apply {
      setAppPackageName(context.packageName)
      setSize(apk.length())
      if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
        setRequireUserAction(PackageInstaller.SessionParams.USER_ACTION_NOT_REQUIRED)
      }
    }
    val sessionId = installer.createSession(params)
    try {
      // Record the session before copying the APK so a new process can recover after interruption.
      if (!prefs.edit().putInt(SESSION, sessionId).putLong(VERSION, versionCode).commit()) {
        throw IOException("Could not record the package installer session")
      }
      currentSession = sessionId
      installer.openSession(sessionId).use { session ->
        session.openWrite("base.apk", 0, apk.length()).use { output ->
          apk.inputStream().use { input -> input.copyTo(output) }
          session.fsync(output)
        }
        val status = Intent(context, AndroidUpdateReceiver::class.java).setAction(ACTION_INSTALL_STATUS)
        val flags = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) PendingIntent.FLAG_MUTABLE else 0
        val callback = PendingIntent.getBroadcast(context, sessionId, status, flags)
        // PackageInstaller verifies the candidate against the installed APK's signing lineage.
        session.commit(callback.intentSender)
      }
    } catch (error: Exception) {
      runCatching { installer.abandonSession(sessionId) }
      finish(context, sessionId)
      throw error
    }
    return "submitted"
  }

  /**
   * Store the reconnect intent before switching the VPN off. Wait on this worker until
   * the service has completed its serialized teardown, before opening the installer.
   */
  private fun stopVpnForUpdate(context: Context, prefs: SharedPreferences): Boolean {
    val state = VpnStatusStore.current().state
    val priorSeq = VpnStatusStore.currentDesireSeq()
    val desired = VpnStatusStore.isReconnectDesired()
    if (!desired && !VpnLifecycleSequencer.canStop(state) && !VpnLifecycleSequencer.isTeardownState(state)) {
      return true
    }
    val path = VpnStatusStore.getPersistedSpecPath()
    val stopSeq = priorSeq + 1
    if (desired && path != null &&
      !prefs.edit().putString(RESUME_SPEC, path).putLong(RESUME_SEQ, stopSeq).commit()
    ) {
      return false
    }
    if (!VpnStatusStore.suspendForUpdate(priorSeq)) return false
    val stopped = CountDownLatch(1)
    val result = object : ResultReceiver(null) {
      override fun onReceiveResult(resultCode: Int, resultData: Bundle?) {
        stopped.countDown()
      }
    }
    context.startService(Intent(context, FractureVpnService::class.java).apply {
      action = FractureVpnService.ACTION_STOP
      putExtra(FractureVpnService.EXTRA_DESIRE_SEQ, stopSeq)
      putExtra(FractureVpnService.EXTRA_STOP_RESULT, result)
    })
    return stopped.await(7, TimeUnit.SECONDS) && VpnStatusStore.currentDesireSeq() == stopSeq
  }

  /** Called on the update worker while the app is foregrounded. */
  fun restoreVpn(context: Context) {
    val prefs = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
    val spec = prefs.getString(RESUME_SPEC, null) ?: return
    val session = prefs.getInt(SESSION, NO_SESSION)
    if (session != NO_SESSION) {
      if (!takeCompletedUpdate(context) &&
        context.packageManager.packageInstaller.getSessionInfo(session) != null
      ) return
    }
    VpnStatusStore.init(context)
    val seq = prefs.getLong(RESUME_SEQ, -1)
    if (File(spec).isFile && VpnStatusStore.restoreAfterUpdate(seq, spec)) {
      try {
        context.startForegroundService(Intent(context, FractureVpnService::class.java)
          .setAction(FractureVpnService.ACTION_RESUME_AFTER_UPDATE))
      } catch (error: RuntimeException) {
        Log.w(TAG, "Could not restart VPN after update", error)
        if (VpnStatusStore.clearDesiredConnectionIfSeq(seq + 1)) {
          prefs.edit().putLong(RESUME_SEQ, seq + 1).commit()
          return
        }
      }
    }
    prefs.edit().remove(RESUME_SPEC).remove(RESUME_SEQ).commit()
  }

  fun owns(context: Context, sessionId: Int): Boolean =
    sessionId != NO_SESSION &&
      context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).getInt(SESSION, NO_SESSION) == sessionId

  fun rememberPending(sessionId: Int) {
    currentSession = sessionId
  }

  fun finish(context: Context, sessionId: Int) {
    if (owns(context, sessionId)) {
      context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit().remove(SESSION).remove(VERSION).apply()
    }
    if (currentSession == sessionId) currentSession = NO_SESSION
  }

  @Suppress("DEPRECATION")
  fun takeCompletedUpdate(context: Context): Boolean {
    val prefs = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
    val version = context.packageManager.getPackageInfo(context.packageName, 0).longVersionCode
    if (prefs.getLong(VERSION, -1) != version) return false
    finish(context, prefs.getInt(SESSION, NO_SESSION))
    return true
  }
}
