package dev.kaboome.desktop

import android.app.Activity
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.PackageInfo
import android.content.pm.PackageInstaller
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.provider.Settings
import androidx.appcompat.app.AppCompatActivity
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import java.io.File
import java.security.MessageDigest

@InvokeArg
class UpdateArgs {
  lateinit var path: String
  lateinit var version: String
}

/**
 * Installs an update that updates.rs has downloaded and compared with the
 * release's checksums. Only an APK signed with the certificate of the installed
 * app gets as far as Android's own question (Android checks it once more).
 */
@TauriPlugin
class UpdatePlugin(private val activity: Activity) : Plugin(activity) {
  companion object {
    /** The installation running now: its session and who waits for the result. */
    private var running: Pair<Int, Invoke>? = null

    /** Android has put its question to the user and not answered since. */
    private var asked = false
    private var front = true
    private val clock = Handler(Looper.getMainLooper())
    private val silence = Runnable { running?.first?.let { finish(it, "blocked", "no answer") } }

    /** Android asks the user now. If Kaboome is in front and no dialog covers it, the wait for an answer starts at once. */
    @Synchronized
    fun asking(session: Int) {
      if (running?.first != session) return
      asked = true
      inFront(front)
    }

    /**
     * Kaboome came to the front or left it. Some phones block an update without any answer:
     * Android's dialogs are gone, and nothing happens. An update that works ends the app.
     */
    @Synchronized
    private fun inFront(yes: Boolean) {
      front = yes
      clock.removeCallbacks(silence)
      if (yes && asked && running != null) clock.postDelayed(silence, UpdateLogic.SILENCE_MS)
    }

    /** A result of `session`; `code` is null if it is installed. */
    @Synchronized
    fun finish(session: Int, code: String?, message: String?) {
      val (id, invoke) = running ?: return
      if (id != session) return
      running = null
      asked = false
      clock.removeCallbacks(silence)
      if (code == null) invoke.resolve(JSObject()) else invoke.reject(message ?: code, code)
    }

    /** A new installation; one still waiting for an answer is over. */
    @Synchronized
    private fun begin(session: Int, invoke: Invoke) {
      running?.second?.reject("replaced", "cancelled")
      running = Pair(session, invoke)
      asked = false
      clock.removeCallbacks(silence)
    }
  }

  override fun onResume(activity: AppCompatActivity) = inFront(true)

  override fun onPause(activity: AppCompatActivity) = inFront(false)

  /** Whether the user lets Kaboome install apps. Before Android 8 the installer asks itself. */
  @Command
  fun allowed(invoke: Invoke) {
    val yes = Build.VERSION.SDK_INT < 26 || activity.packageManager.canRequestPackageInstalls()
    invoke.resolve(JSObject().put("yes", yes))
  }

  /** "Install unknown apps" for Kaboome, or the list of all apps where that page is missing. */
  @Command
  fun settings(invoke: Invoke) {
    val own = Uri.parse("package:${activity.packageName}")
    val pages = listOf(
      Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, own),
      Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES),
      Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, own),
    )
    for (page in pages) {
      try {
        activity.startActivity(page)
        invoke.resolve(JSObject())
        return
      } catch (_: Exception) {}
    }
    invoke.reject("No settings page")
  }

  @Command
  fun install(invoke: Invoke) {
    val args = invoke.parseArgs(UpdateArgs::class.java)
    val apk = File(args.path)
    // Reading and copying the file takes a moment: not on the main thread.
    Thread {
      try {
        val refusal = UpdateLogic.refusal(installed(), file(apk), args.version)
        if (refusal != null) invoke.reject("Refused: $refusal", refusal) else commit(apk, invoke)
      } catch (e: Exception) {
        invoke.reject(e.message ?: e.javaClass.simpleName, "failed")
      }
    }.start()
  }

  private fun commit(apk: File, invoke: Invoke) {
    val installer = activity.packageManager.packageInstaller
    // Left over from an attempt that was never answered.
    for (old in installer.mySessions) try { installer.abandonSession(old.sessionId) } catch (_: Exception) {}
    val params = PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL)
    params.setAppPackageName(activity.packageName)
    params.setSize(apk.length())
    val id = installer.createSession(params)
    begin(id, invoke)
    try {
      installer.openSession(id).use { session ->
        session.openWrite("kaboome", 0, apk.length()).use { out ->
          apk.inputStream().use { it.copyTo(out) }
          session.fsync(out)
        }
        // Mutable: the installer adds the result to the intent. It names our receiver, so nobody else gets it.
        val flags = PendingIntent.FLAG_UPDATE_CURRENT or (if (Build.VERSION.SDK_INT >= 31) PendingIntent.FLAG_MUTABLE else 0)
        val result = PendingIntent.getBroadcast(activity, id, Intent(activity, UpdateReceiver::class.java), flags)
        session.commit(result.intentSender)
      }
    } catch (e: Exception) {
      try { installer.abandonSession(id) } catch (_: Exception) {}
      finish(id, "failed", e.message)
    }
  }

  private fun installed(): UpdateLogic.Apk =
    describe(activity.packageManager.getPackageInfo(activity.packageName, flags()))

  private fun file(apk: File): UpdateLogic.Apk? =
    activity.packageManager.getPackageArchiveInfo(apk.path, flags())?.let { describe(it) }

  /** Both flags: Android 9 and 10 only read the certificates of a file with the old one. */
  @Suppress("DEPRECATION")
  private fun flags(): Int =
    PackageManager.GET_SIGNATURES or (if (Build.VERSION.SDK_INT >= 28) PackageManager.GET_SIGNING_CERTIFICATES else 0)

  @Suppress("DEPRECATION")
  private fun describe(info: PackageInfo): UpdateLogic.Apk {
    val certificates = (if (Build.VERSION.SDK_INT >= 28) info.signingInfo?.apkContentsSigners else null) ?: info.signatures
    val signers = certificates.orEmpty().map { c ->
      MessageDigest.getInstance("SHA-256").digest(c.toByteArray()).joinToString("") { "%02x".format(it) }
    }
    val code = if (Build.VERSION.SDK_INT >= 28) info.longVersionCode else info.versionCode.toLong()
    return UpdateLogic.Apk(info.packageName, code, info.versionName, signers.toSet())
  }
}

/** Android's answers about the installation: first its question to the user, then the result. */
class UpdateReceiver : BroadcastReceiver() {
  override fun onReceive(context: Context, intent: Intent) {
    val session = intent.getIntExtra(PackageInstaller.EXTRA_SESSION_ID, -1)
    val status = intent.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE)
    if (status == PackageInstaller.STATUS_PENDING_USER_ACTION) {
      @Suppress("DEPRECATION")
      val question = intent.getParcelableExtra<Intent>(Intent.EXTRA_INTENT)
      try {
        context.startActivity(question!!.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
        UpdatePlugin.asking(session)
      } catch (e: Exception) {
        UpdatePlugin.finish(session, "failed", e.message)
      }
      return
    }
    val message = intent.getStringExtra(PackageInstaller.EXTRA_STATUS_MESSAGE)
    UpdatePlugin.finish(session, UpdateLogic.failure(status, message), message)
  }
}
