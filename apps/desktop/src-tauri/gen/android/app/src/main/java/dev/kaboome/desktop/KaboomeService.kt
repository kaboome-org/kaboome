package dev.kaboome.desktop

import android.annotation.SuppressLint
import android.app.AlarmManager
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.media.AudioAttributes
import android.media.MediaPlayer
import android.media.RingtoneManager
import android.os.Build
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.PowerManager
import android.os.SystemClock
import android.os.VibrationEffect
import android.os.Vibrator
import android.os.VibratorManager
import org.json.JSONObject
import java.io.File
import java.lang.ref.WeakReference
import java.util.Locale

/**
 * Keeps Kaboome running in the background, so that its Rust side keeps syncing
 * (every 10 minutes, autosync.rs) and alerting (habits.rs) with the app closed.
 *
 * - A foreground service with a quiet, permanent notification keeps the process.
 * - Every two minutes an alarm wakes the phone for a few seconds, also in
 *   Doze, so that reminders and syncs are not held up until the screen goes on.
 * - When the app writes `alarm.json` (a reminder or a free window), it rings like
 *   a call: a full-screen alarm (AlarmActivity) with the alarm sound getting
 *   louder and vibration, and it does not stop until it is answered (the app
 *   removes `alarm.json`). "Silence" only pauses the sound: the app rings again
 *   five minutes later if it is still not answered.
 *
 * The Rust side only runs once the app was opened; the service does not start
 * it by itself (it is started from MainActivity).
 */
class KaboomeService : Service() {
  companion object {
    const val ACTION_DONE = "dev.kaboome.desktop.ALARM_DONE"
    const val ACTION_SILENCE = "dev.kaboome.desktop.ALARM_SILENCE"
    const val ACTION_OPEN = "dev.kaboome.desktop.ALARM_OPEN"
    const val ACTION_WAKE = "dev.kaboome.desktop.WAKE"
    const val ACTION_MORE_5 = "dev.kaboome.desktop.OVERRUN_MORE_5"
    const val ACTION_MORE_15 = "dev.kaboome.desktop.OVERRUN_MORE_15"
    const val ACTION_FINISH = "dev.kaboome.desktop.OVERRUN_FINISH"
    const val ACTION_MUTE = "dev.kaboome.desktop.OVERRUN_MUTE"
    const val ACTION_NOT_NOW = "dev.kaboome.desktop.FREE_NOT_NOW"
    private const val CHANNEL_RUNNING = "kaboome_running"
    private const val CHANNEL_ALARM = "kaboome_alarm"
    private const val ID_RUNNING = 1
    private const val ID_ALARM = 2
    private const val WAKE_EVERY_MS = 2 * 60_000L
    private const val WAKE_HOLD_MS = 15_000L

    /** The alarm on screen, so the service can close it once it is over. */
    @Volatile var screen: WeakReference<AlarmActivity>? = null
    /** What rings now, for AlarmActivity. */
    @Volatile var current: JSONObject? = null

    fun start(context: Context) {
      val i = Intent(context, KaboomeService::class.java)
      try {
        if (Build.VERSION.SDK_INT >= 26) context.startForegroundService(i) else context.startService(i)
      } catch (_: Exception) {
        // Not allowed from the background right now; the next start of the app tries again.
      }
    }

    fun de(): Boolean = Locale.getDefault().language == "de"
  }

  private val handler = Handler(Looper.getMainLooper())
  private var lastRing = -1L
  private var player: MediaPlayer? = null
  private var ringingSince = 0L

  override fun onBind(intent: Intent?): IBinder? = null

  override fun onCreate() {
    super.onCreate()
    channels()
    val n = Notification.Builder(this, CHANNEL_RUNNING)
      .setSmallIcon(R.mipmap.ic_launcher)
      .setContentTitle("Kaboome")
      .setContentText(if (de()) "Synchronisiert und erinnert im Hintergrund" else "Syncing and reminding in the background")
      .setOngoing(true)
      .setContentIntent(openApp())
      .build()
    if (Build.VERSION.SDK_INT >= 34) {
      startForeground(ID_RUNNING, n, ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE)
    } else {
      startForeground(ID_RUNNING, n)
    }
    handler.post(poll)
    scheduleWake()
  }

  override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
    when (intent?.action) {
      ACTION_DONE -> done()
      ACTION_SILENCE -> stopSound()
      ACTION_MORE_5 -> overrun("extend", 5)
      ACTION_MORE_15 -> overrun("extend", 15)
      ACTION_FINISH -> overrun("task", 0)
      ACTION_MUTE -> overrun("mute", 0)
      ACTION_NOT_NOW -> notNow()
      ACTION_OPEN -> {
        stopSound()
        startActivity(Intent(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
      }
      ACTION_WAKE -> {
        holdAwake()
        scheduleWake()
      }
    }
    return START_STICKY
  }

  override fun onDestroy() {
    handler.removeCallbacksAndMessages(null)
    stopSound()
    super.onDestroy()
  }

  private fun channels() {
    val nm = getSystemService(NotificationManager::class.java)
    nm.createNotificationChannel(
      NotificationChannel(CHANNEL_RUNNING, if (de()) "Läuft im Hintergrund" else "Running in the background", NotificationManager.IMPORTANCE_MIN),
    )
    // The sound comes from the service (louder and louder), not from the channel.
    val alarm = NotificationChannel(CHANNEL_ALARM, if (de()) "Erinnerungen (wie ein Anruf)" else "Reminders (like a call)", NotificationManager.IMPORTANCE_HIGH)
    alarm.setSound(null, null)
    alarm.enableVibration(false)
    alarm.setBypassDnd(true)
    alarm.lockscreenVisibility = Notification.VISIBILITY_PUBLIC
    nm.createNotificationChannel(alarm)
  }

  private fun openApp(): PendingIntent = PendingIntent.getActivity(
    this, 0, Intent(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
    PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
  )

  private fun action(what: String, code: Int): PendingIntent = PendingIntent.getService(
    this, code, Intent(this, KaboomeService::class.java).setAction(what),
    PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
  )

  // ---- Staying awake ---------------------------------------------------------

  @SuppressLint("MissingPermission")
  private fun scheduleWake() {
    val am = getSystemService(AlarmManager::class.java)
    val at = SystemClock.elapsedRealtime() + WAKE_EVERY_MS
    val pi = action(ACTION_WAKE, 10)
    try {
      if (Build.VERSION.SDK_INT >= 31 && !am.canScheduleExactAlarms()) {
        am.setAndAllowWhileIdle(AlarmManager.ELAPSED_REALTIME_WAKEUP, at, pi)
      } else {
        am.setExactAndAllowWhileIdle(AlarmManager.ELAPSED_REALTIME_WAKEUP, at, pi)
      }
    } catch (_: Exception) {
      am.set(AlarmManager.ELAPSED_REALTIME_WAKEUP, at, pi)
    }
  }

  /** A few seconds for the Rust side: its loops check reminders and syncs meanwhile. */
  private fun holdAwake() {
    val pm = getSystemService(PowerManager::class.java)
    pm.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "kaboome:tick").acquire(WAKE_HOLD_MS)
  }

  // ---- Ringing ----------------------------------------------------------------

  private val poll = object : Runnable {
    override fun run() {
      check()
      watchWidget()
      handler.postDelayed(this, 2000)
    }
  }

  // ---- The widget ----------------------------------------------------------------

  private var mailStamp = 0L
  private var mailMinute = -1L
  private var widgetStamp = 0L
  private var widgetRows: Int? = null
  private var widgetUpdated = ""
  private var widgetShown = 0L
  private var headerDue = false

  /**
   * Shows what the app writes to `widget.json` (habits.rs, every half minute when
   * something changed) on the home screen. The list reloads only when its rows
   * changed; a header that only says a newer "updated" is redrawn at most once a
   * minute, unless it shows "…" (⟳ was tapped). The file is read only when it
   * changed. So the widget stays current without costing more than that.
   */
  private fun watchWidget() {
    val now = SystemClock.elapsedRealtime()
    val mail = MailWidget.file(this).lastModified()
    val minute = System.currentTimeMillis() / 60_000
    if (mail != 0L && (mailStamp != mail || mailMinute != minute)) {
      mailStamp = mail
      mailMinute = minute
      runCatching { MailWidget.refresh(this) }
    }
    val f = KaboomeWidget.file(this)
    val stamp = f.lastModified()
    if (stamp != 0L && stamp != widgetStamp) {
      widgetStamp = stamp
      val data = try { JSONObject(f.readText()) } catch (_: Exception) { return }
      val rows = listOf(
        data.optString("title"),
        data.optJSONArray(KaboomeWidget.LIST_AGENDA)?.toString(),
        data.optJSONArray(KaboomeWidget.LIST_TODAY)?.toString(),
      ).hashCode()
      val waiting = widgetUpdated == "…"
      widgetUpdated = data.optString("updated")
      if (rows != widgetRows) {
        widgetRows = rows
        show(now, true)
        return
      }
      headerDue = true
      if (waiting) return show(now, false)
    }
    if (headerDue && now - widgetShown >= 60_000) show(now, false)
  }

  private fun show(now: Long, rowsChanged: Boolean) {
    widgetShown = now
    headerDue = false
    try { KaboomeWidget.update(this, rowsChanged) } catch (_: Exception) {}
  }

  private fun alarmFile() = File(dataDir, "alarm.json")

  private fun check() {
    val f = alarmFile()
    if (!f.exists()) {
      if (current != null) quiet()
      return
    }
    val data = try { JSONObject(f.readText()) } catch (_: Exception) { return }
    current = data
    val ring = data.optLong("ring", 0)
    val step = AlarmLogic.next(ring, lastRing, player != null)
    lastRing = ring
    when (step) {
      AlarmLogic.Step.RING -> ringNow(data)
      AlarmLogic.Step.UPDATE -> show(data)
      AlarmLogic.Step.LOUDER -> louder()
      AlarmLogic.Step.NOTHING -> {}
    }
  }

  private fun lines(data: JSONObject): List<Pair<String, String>> {
    val lines = data.optJSONArray("lines") ?: return emptyList()
    return (0 until lines.length()).mapNotNull { i -> lines.optJSONArray(i)?.let { Pair(it.optString(0), it.optString(1)) } }
  }

  /** The notification and the alarm screen show what rings now; the sound goes on. */
  private fun show(data: JSONObject) {
    val title = data.optString("title", "Kaboome")
    val body = AlarmLogic.body(lines(data))
    getSystemService(NotificationManager::class.java).notify(ID_ALARM, notification(data, title, body))
    screen?.get()?.show(data)
  }

  private fun ringNow(data: JSONObject) {
    show(data)
    startSound()
  }

  private fun notification(data: JSONObject, title: String, body: String): Notification {
    val fullScreen = PendingIntent.getActivity(
      this, 1, Intent(this, AlarmActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_NO_USER_ACTION),
      PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
    )
    val b = Notification.Builder(this, CHANNEL_ALARM)
      .setSmallIcon(R.mipmap.ic_launcher)
      .setContentTitle(title)
      .setContentText(body)
      .setStyle(Notification.BigTextStyle().bigText(body))
      .setCategory(Notification.CATEGORY_CALL)
      .setOngoing(true)
      .setFullScreenIntent(fullScreen, true)
      .setContentIntent(fullScreen)
      .setDeleteIntent(action(ACTION_SILENCE, 3))
      .addAction(Notification.Action.Builder(null, if (de()) "Ruhe" else "Silence", action(ACTION_SILENCE, 4)).build())
      .addAction(Notification.Action.Builder(null, if (de()) "Öffnen" else "Open", action(ACTION_OPEN, 5)).build())
    if (data.optJSONObject("overrun") != null) {
      // More time first: the quickest way to quiet it and fix the estimate.
      b.addAction(Notification.Action.Builder(null, if (de()) "Noch 5 min" else "5 more min", action(ACTION_MORE_5, 7)).build())
      b.addAction(Notification.Action.Builder(null, if (de()) "Fertig" else "Done", action(ACTION_FINISH, 8)).build())
      b.addAction(Notification.Action.Builder(null, if (de()) "Stumm" else "Mute", action(ACTION_MUTE, 9)).build())
    } else if ((data.optJSONArray("acks")?.length() ?: 0) > 0) {
      b.addAction(Notification.Action.Builder(null, if (de()) "Erledigt" else "Done", action(ACTION_DONE, 6)).build())
    } else if (data.optBoolean("free")) {
      b.addAction(Notification.Action.Builder(null, if (de()) "Nicht jetzt" else "Not now", action(ACTION_NOT_NOW, 10)).build())
    }
    return b.build()
  }

  private fun startSound() {
    stopSound(keepScreen = true)
    holdAwake()
    val uri = RingtoneManager.getDefaultUri(RingtoneManager.TYPE_ALARM)
      ?: RingtoneManager.getDefaultUri(RingtoneManager.TYPE_RINGTONE)
      ?: return
    try {
      val p = MediaPlayer()
      p.setAudioAttributes(
        AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_ALARM).setContentType(AudioAttributes.CONTENT_TYPE_SONIFICATION).build(),
      )
      p.setDataSource(this, uri)
      p.isLooping = true
      p.prepare()
      p.setVolume(0.15f, 0.15f)
      p.start()
      player = p
      ringingSince = SystemClock.elapsedRealtime()
    } catch (_: Exception) {
      player = null
    }
    vibrate()
  }

  /** From a soft start to full volume within half a minute. */
  private fun louder() {
    val p = player ?: return
    val v = AlarmLogic.volume(SystemClock.elapsedRealtime() - ringingSince)
    try { p.setVolume(v, v) } catch (_: Exception) {}
  }

  private fun vibrator(): Vibrator =
    if (Build.VERSION.SDK_INT >= 31) getSystemService(VibratorManager::class.java).defaultVibrator
    else @Suppress("DEPRECATION") (getSystemService(Context.VIBRATOR_SERVICE) as Vibrator)

  private fun vibrate() {
    try {
      val attrs = AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_ALARM).build()
      @Suppress("DEPRECATION")
      vibrator().vibrate(VibrationEffect.createWaveform(longArrayOf(0, 800, 600), 0), attrs)
    } catch (_: Exception) {}
  }

  private fun stopSound(keepScreen: Boolean = false) {
    player?.let {
      try { it.stop() } catch (_: Exception) {}
      it.release()
    }
    player = null
    try { vibrator().cancel() } catch (_: Exception) {}
    if (!keepScreen) screen?.get()?.finish()
  }

  /** Nothing alerts any more. */
  private fun quiet() {
    current = null
    stopSound()
    getSystemService(NotificationManager::class.java).cancel(ID_ALARM)
  }

  /**
   * The alarm of a task past its estimate: more time ("extend", minutes),
   * finished ("task"), or quiet for this run ("mute"). The app takes it over
   * within seconds, like a check mark in the widget.
   */
  private fun overrun(op: String, minutes: Int) {
    val o = current?.optJSONObject("overrun") ?: return quiet()
    synchronized(KaboomeWidget) {
      File(dataDir, "widget-actions.jsonl").appendText(
        JSONObject().put("op", op).put("uid", o.optString("task_uid")).put("done", true).put("delta", minutes)
          .put("at", System.currentTimeMillis()).toString() + "\n",
      )
    }
    quiet()
  }

  /** "Not now": this free window stays quiet, on the person's other devices as well. */
  private fun notNow() {
    synchronized(KaboomeWidget) {
      File(dataDir, "widget-actions.jsonl")
        .appendText(JSONObject().put("op", "free").put("uid", "").put("at", System.currentTimeMillis()).toString() + "\n")
    }
    quiet()
  }

  /** "Done": acknowledges the reminders (the app takes it over within seconds). */
  private fun done() {
    val acks = current?.optJSONArray("acks")
    if (acks != null && acks.length() > 0) {
      synchronized(KaboomeWidget) {
        val queue = File(dataDir, "widget-actions.jsonl")
        for (i in 0 until acks.length()) {
          val a = acks.optJSONArray(i) ?: continue
          queue.appendText(
            JSONObject().put("op", "ack").put("uid", a.optString(0)).put("key", a.optString(1))
              .put("at", System.currentTimeMillis()).toString() + "\n",
          )
        }
      }
    }
    quiet()
  }
}
