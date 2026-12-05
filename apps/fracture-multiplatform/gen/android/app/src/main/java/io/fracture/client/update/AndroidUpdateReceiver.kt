package io.fracture.client.update

import android.app.Activity
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.PackageInstaller
import android.os.Handler
import android.os.Looper
import android.util.Log
import android.widget.Toast
import androidx.annotation.MainThread
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.IntentCompat
import io.fracture.client.MainActivity
import io.fracture.client.R
import java.lang.ref.WeakReference

class AndroidUpdateReceiver : BroadcastReceiver() {
  override fun onReceive(context: Context, intent: Intent) {
    val pending = goAsync()
    AndroidUpdateSession.worker.execute {
      try {
        when (intent.action) {
          AndroidUpdateSession.ACTION_INSTALL_STATUS -> receiveStatus(context, intent)
          Intent.ACTION_MY_PACKAGE_REPLACED -> {
            if (AndroidUpdateSession.takeCompletedUpdate(context)) {
              notifyUser(context, COMPLETED, R.string.update_notification_title, R.string.update_notification_open)
            }
          }
        }
      } catch (error: Exception) {
        Log.w(AndroidUpdateSession.TAG, "Could not handle Android update result", error)
      } finally {
        pending.finish()
      }
    }
  }

  private fun receiveStatus(context: Context, intent: Intent) {
    val id = intent.getIntExtra(PackageInstaller.EXTRA_SESSION_ID, AndroidUpdateSession.NO_SESSION)
    val status = intent.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE)
    if (!AndroidUpdateSession.owns(context, id) || status == PackageInstaller.STATUS_SUCCESS) return

    if (status == PackageInstaller.STATUS_PENDING_USER_ACTION) {
      val confirmation = IntentCompat.getParcelableExtra(intent, Intent.EXTRA_INTENT, Intent::class.java)
      if (confirmation != null) {
        AndroidUpdateSession.rememberPending(id)
        main.post {
          prompt = id to confirmation
          val activity = foreground.get()
          if (activity == null || activity.isFinishing || activity.isDestroyed) {
            notifyUser(context, CONFIRMATION, R.string.update_notification_channel, R.string.update_notification_confirm)
          } else {
            showConfirmation(activity)
          }
        }
        return
      }
      runCatching { context.packageManager.packageInstaller.abandonSession(id) }
    }
    AndroidUpdateSession.finish(context, id)
    NotificationManagerCompat.from(context).cancel(CHANNEL, CONFIRMATION)
    main.post {
      if (prompt?.first == id) prompt = null
      foreground.get()?.let { restoreVpn(it) }
      if (status != PackageInstaller.STATUS_FAILURE_ABORTED) {
        Log.w(AndroidUpdateSession.TAG, "Android installer returned status $status")
        foreground.get()?.let {
          Toast.makeText(it, R.string.update_failed, Toast.LENGTH_LONG).show()
        }
      }
    }
  }

  @Suppress("MissingPermission") // The user controls notifications in system settings.
  private fun notifyUser(context: Context, id: Int, title: Int, text: Int) {
    val notifications = NotificationManagerCompat.from(context)
    if (!notifications.areNotificationsEnabled()) return
    val manager = context.getSystemService(NotificationManager::class.java)
    manager.createNotificationChannel(
      NotificationChannel(CHANNEL, context.getString(R.string.update_notification_channel), NotificationManager.IMPORTANCE_DEFAULT),
    )
    val launch = Intent(context, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
    val open = PendingIntent.getActivity(context, 0, launch, PendingIntent.FLAG_IMMUTABLE)
    notifications.notify(
      CHANNEL, id,
      NotificationCompat.Builder(context, CHANNEL)
        .setSmallIcon(R.drawable.ic_notification)
        .setContentTitle(context.getString(title))
        .setContentText(context.getString(text))
        .setContentIntent(open)
        .setAutoCancel(true)
        .build(),
    )
  }

  companion object {
    private const val CHANNEL = "fracture-updates"
    private const val CONFIRMATION = 1
    private const val COMPLETED = 2
    private val main = Handler(Looper.getMainLooper())
    private var foreground = WeakReference<Activity>(null)
    private var prompt: Pair<Int, Intent>? = null

    @MainThread
    internal fun resume(activity: Activity) {
      foreground = WeakReference(activity)
      showConfirmation(activity)
      restoreVpn(activity)
    }

    private fun restoreVpn(activity: Activity) {
      if (activity.isFinishing || activity.isDestroyed) return
      val context = activity.applicationContext
      AndroidUpdateSession.worker.execute {
        runCatching { AndroidUpdateSession.restoreVpn(context) }
          .onFailure { Log.w(AndroidUpdateSession.TAG, "Could not restore VPN after update", it) }
      }
    }

    @MainThread
    internal fun pause(activity: Activity) {
      if (foreground.get() == activity) foreground.clear()
    }

    @MainThread
    private fun showConfirmation(activity: Activity) {
      val (id, confirmation) = prompt ?: return
      if (activity.isFinishing || activity.isDestroyed) return
      prompt = null
      NotificationManagerCompat.from(activity).cancel(CHANNEL, CONFIRMATION)
      try {
        activity.startActivity(confirmation)
      } catch (error: RuntimeException) {
        Log.w(AndroidUpdateSession.TAG, "Could not open Android installer confirmation", error)
        Toast.makeText(activity, R.string.update_failed, Toast.LENGTH_LONG).show()
        val context = activity.applicationContext
        AndroidUpdateSession.worker.execute {
          runCatching { context.packageManager.packageInstaller.abandonSession(id) }
          AndroidUpdateSession.finish(context, id)
        }
        restoreVpn(activity)
      }
    }
  }
}
