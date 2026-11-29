package io.fracture.client.update

import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.PackageInfo
import android.content.pm.PackageInstaller
import android.content.pm.PackageManager
import android.os.Build
import android.util.Log
import java.io.File
import java.io.IOException
import java.util.concurrent.Executors

internal object AndroidUpdateSession {
  const val TAG = "FractureUpdate"
  const val ACTION_INSTALL_STATUS = "io.fracture.client.update.INSTALL_STATUS"
  const val NO_SESSION = -1

  val worker = Executors.newSingleThreadExecutor { runnable -> Thread(runnable, "fracture-update") }

  private const val PREFS = "fracture-update-session"
  private const val SESSION = "id"
  private const val VERSION = "version_code"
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

  fun owns(context: Context, sessionId: Int): Boolean =
    sessionId != NO_SESSION &&
      context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).getInt(SESSION, NO_SESSION) == sessionId

  fun rememberPending(sessionId: Int) {
    currentSession = sessionId
  }

  fun finish(context: Context, sessionId: Int) {
    if (owns(context, sessionId)) {
      context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit().clear().apply()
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
