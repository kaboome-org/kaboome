package dev.kaboome.desktop

import android.app.NotificationManager
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.provider.CalendarContract
import android.provider.Settings
import androidx.activity.enableEdgeToEdge

class MainActivity : TauriActivity() {
  companion object {
    /** Kaboome (and with it its Rust side) runs in this process. */
    @Volatile var alive = false
  }

  override fun onCreate(savedInstanceState: Bundle?) {
    enableEdgeToEdge()
    // Before super: the deep link plugin reads the launch intent while loading.
    if (savedInstanceState == null) shareAsLink(intent)
    super.onCreate(savedInstanceState)
    alive = true
    // Keeps syncing and reminding with the app closed.
    KaboomeService.start(this)
    askForFullScreen()
  }

  /** Android 14+: alarms over the lock screen need the user's permission. Asked once. */
  private fun askForFullScreen() {
    if (Build.VERSION.SDK_INT < 34) return
    val nm = getSystemService(NotificationManager::class.java)
    val prefs = getSharedPreferences("kaboome", MODE_PRIVATE)
    if (nm.canUseFullScreenIntent() || prefs.getBoolean("asked_full_screen", false)) return
    prefs.edit().putBoolean("asked_full_screen", true).apply()
    try {
      startActivity(Intent(Settings.ACTION_MANAGE_APP_USE_FULL_SCREEN_INTENT, Uri.parse("package:$packageName")))
    } catch (_: Exception) {}
  }

  override fun onNewIntent(intent: Intent) {
    shareAsLink(intent)
    super.onNewIntent(intent)
  }

  /**
   * Text shared to Kaboome (share sheet) is handed on as a `kaboome://share` deep link,
   * the way the app already receives links: lib.rs makes a new task of it.
   */
  private fun shareAsLink(intent: Intent?) {
    if (intent == null) return
    if (intent.action == Intent.ACTION_INSERT || intent.action == Intent.ACTION_EDIT) return eventAsLink(intent)
    if (intent.action != Intent.ACTION_SEND || intent.type?.startsWith("text/") != true) return
    val text = intent.getCharSequenceExtra(Intent.EXTRA_TEXT)?.toString() ?: ""
    val subject = intent.getStringExtra(Intent.EXTRA_SUBJECT) ?: intent.getStringExtra(Intent.EXTRA_TITLE) ?: ""
    if (text.isBlank() && subject.isBlank()) return
    intent.action = Intent.ACTION_VIEW
    intent.data = Uri.Builder().scheme("kaboome").authority("share")
      .appendQueryParameter("title", subject)
      .appendQueryParameter("text", text)
      .build()
  }

  /** "Save in calendar" (CalendarContract's insert intent) as a `kaboome://event` link. */
  private fun eventAsLink(intent: Intent) {
    val type = intent.type ?: intent.data?.let { contentResolver.getType(it) } ?: ""
    if (!type.endsWith("/event")) return
    val begin = intent.getLongExtra(CalendarContract.EXTRA_EVENT_BEGIN_TIME, 0L)
    val end = intent.getLongExtra(CalendarContract.EXTRA_EVENT_END_TIME, 0L)
    intent.action = Intent.ACTION_VIEW
    intent.data = Uri.Builder().scheme("kaboome").authority("event")
      .appendQueryParameter("title", intent.getStringExtra(CalendarContract.Events.TITLE) ?: "")
      .appendQueryParameter("text", intent.getStringExtra(CalendarContract.Events.DESCRIPTION) ?: "")
      .appendQueryParameter("location", intent.getStringExtra(CalendarContract.Events.EVENT_LOCATION) ?: "")
      .appendQueryParameter("begin", begin.toString())
      .appendQueryParameter("end", end.toString())
      .appendQueryParameter("allday", intent.getBooleanExtra(CalendarContract.EXTRA_EVENT_ALL_DAY, false).toString())
      .build()
  }

  override fun onDestroy() {
    alive = false
    super.onDestroy()
  }

  // Leaving the app: the home screen widget shows the latest agenda.
  override fun onStop() {
    super.onStop()
    KaboomeWidget.refresh(this)
  }
}
