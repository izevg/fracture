package io.fracture.client.plugin.update

import android.app.Activity
import android.content.Intent
import android.net.Uri
import android.provider.Settings
import android.util.Log
import androidx.appcompat.app.AppCompatActivity
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleOwner
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import io.fracture.client.update.AndroidUpdateReceiver
import io.fracture.client.update.AndroidUpdateSession
import java.io.File

@InvokeArg
class InstallUpdateArgs {
  lateinit var path: String
  lateinit var version: String
}

@InvokeArg
class OpenReleasesArgs {
  lateinit var url: String
}

@TauriPlugin
class AndroidUpdatePlugin(private val activity: Activity) : Plugin(activity) {
  override fun onResume(activity: AppCompatActivity) {
    AndroidUpdateReceiver.resume(activity)
  }

  override fun onPause(activity: AppCompatActivity) {
    AndroidUpdateReceiver.pause(activity)
  }

  @Command
  fun installUpdate(invoke: Invoke) {
    val args = invoke.parseArgs(InstallUpdateArgs::class.java)
    activity.runOnUiThread {
      try {
        if (!activity.packageManager.canRequestPackageInstalls()) {
          activity.startActivity(
            Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, Uri.fromParts("package", activity.packageName, null)),
          )
          invoke.resolve(result("permission_required"))
          return@runOnUiThread
        }
        val owner = activity as? LifecycleOwner
        if (owner?.lifecycle?.currentState?.isAtLeast(Lifecycle.State.RESUMED) == true) {
          AndroidUpdateReceiver.resume(activity)
        }
        val context = activity.applicationContext
        AndroidUpdateSession.worker.execute {
          val outcome = AndroidUpdateSession.submit(context, File(args.path), args.version)
          invoke.resolve(result(outcome))
          if (outcome != "submitted" && outcome != "busy") {
            activity.runOnUiThread {
              if (owner?.lifecycle?.currentState?.isAtLeast(Lifecycle.State.RESUMED) == true) {
                AndroidUpdateReceiver.resume(activity)
              }
            }
          }
        }
      } catch (error: RuntimeException) {
        Log.w("FractureUpdate", "Could not start update", error)
        invoke.resolve(result("failed"))
      }
    }
  }

  @Command
  fun openReleases(invoke: Invoke) {
    val args = invoke.parseArgs(OpenReleasesArgs::class.java)
    activity.runOnUiThread {
      try {
        activity.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(args.url)))
        invoke.resolve(result("opened"))
      } catch (error: RuntimeException) {
        Log.w("FractureUpdate", "Could not open release page", error)
        invoke.resolve(result("failed"))
      }
    }
  }

  private fun result(status: String): JSObject = JSObject().apply { put("status", status) }
}
