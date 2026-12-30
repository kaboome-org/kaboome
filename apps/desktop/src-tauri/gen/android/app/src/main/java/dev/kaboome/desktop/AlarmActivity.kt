package dev.kaboome.desktop

import android.app.Activity
import android.app.KeyguardManager
import android.content.Intent
import android.graphics.Color
import android.graphics.Typeface
import android.os.Build
import android.os.Bundle
import android.view.Gravity
import android.view.ViewGroup
import android.view.WindowManager
import android.widget.Button
import android.widget.LinearLayout
import android.widget.TextView
import org.json.JSONObject
import java.lang.ref.WeakReference

/**
 * The full-screen alarm, like an incoming call: over the lock screen, the
 * screen turns on. The sound comes from KaboomeService; the buttons go there.
 */
class AlarmActivity : Activity() {
  private lateinit var title: TextView
  private lateinit var body: TextView
  private lateinit var done: Button
  private lateinit var overrun: LinearLayout
  private lateinit var notNow: Button

  override fun onCreate(savedInstanceState: Bundle?) {
    super.onCreate(savedInstanceState)
    if (Build.VERSION.SDK_INT >= 27) {
      setShowWhenLocked(true)
      setTurnScreenOn(true)
      getSystemService(KeyguardManager::class.java)?.requestDismissKeyguard(this, null)
    } else {
      @Suppress("DEPRECATION")
      window.addFlags(WindowManager.LayoutParams.FLAG_SHOW_WHEN_LOCKED or WindowManager.LayoutParams.FLAG_TURN_SCREEN_ON)
    }
    window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
    val de = KaboomeService.de()
    val pad = (24 * resources.displayMetrics.density).toInt()
    val root = LinearLayout(this).apply {
      orientation = LinearLayout.VERTICAL
      gravity = Gravity.CENTER
      setPadding(pad, pad, pad, pad)
      setBackgroundColor(Color.parseColor("#1b1d2a"))
    }
    title = TextView(this).apply {
      textSize = 28f
      setTypeface(typeface, Typeface.BOLD)
      setTextColor(Color.WHITE)
      gravity = Gravity.CENTER
    }
    body = TextView(this).apply {
      textSize = 18f
      setTextColor(Color.parseColor("#d0d4e8"))
      gravity = Gravity.CENTER
      setPadding(0, pad, 0, pad * 2)
    }
    root.addView(TextView(this).apply {
      text = "⏰"
      textSize = 64f
      gravity = Gravity.CENTER
    })
    root.addView(title)
    root.addView(body)
    val row = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }
    fun button(label: String, color: String, action: String): Button = Button(this).apply {
      text = label
      textSize = 18f
      setTextColor(Color.WHITE)
      setBackgroundColor(Color.parseColor(color))
      setOnClickListener {
        startService(Intent(this@AlarmActivity, KaboomeService::class.java).setAction(action))
        finish()
      }
      layoutParams = LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT).apply {
        topMargin = pad / 2
      }
    }
    // A task past its estimate: "5 more minutes" first and largest, the
    // preselected answer: one tap quiets it and corrects the estimate.
    overrun = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }
    val more5 = button(if (de) "Ich brauch noch 5 min" else "I need 5 more min", "#3d5afe", KaboomeService.ACTION_MORE_5)
    more5.textSize = 22f
    more5.setTypeface(more5.typeface, Typeface.BOLD)
    more5.minHeight = pad * 3
    overrun.addView(more5)
    overrun.addView(button(if (de) "Noch 15 min" else "15 more min", "#5c6bc0", KaboomeService.ACTION_MORE_15))
    overrun.addView(button(if (de) "Fertig" else "Done", "#2e9d5b", KaboomeService.ACTION_FINISH))
    overrun.addView(button(if (de) "Stumm (bis zur Pause)" else "Mute (until a break)", "#6d6f7d", KaboomeService.ACTION_MUTE))
    row.addView(overrun)
    done = button(if (de) "Erledigt" else "Done", "#2e9d5b", KaboomeService.ACTION_DONE)
    row.addView(done)
    notNow = button(if (de) "Nicht jetzt" else "Not now", "#6d6f7d", KaboomeService.ACTION_NOT_NOW)
    row.addView(notNow)
    row.addView(button(if (de) "Öffnen" else "Open", "#3d5afe", KaboomeService.ACTION_OPEN))
    row.addView(button(if (de) "Ruhe" else "Silence", "#b23b3b", KaboomeService.ACTION_SILENCE))
    root.addView(row)
    setContentView(root)
    KaboomeService.screen = WeakReference(this)
    KaboomeService.current?.let { show(it) }
  }

  fun show(data: JSONObject) {
    runOnUiThread {
      title.text = data.optString("title", "Kaboome")
      val lines = data.optJSONArray("lines")
      body.text = (0 until (lines?.length() ?: 0)).mapNotNull { lines!!.optJSONArray(it)?.optString(1) }.joinToString("\n")
      done.visibility = if ((data.optJSONArray("acks")?.length() ?: 0) > 0) Button.VISIBLE else Button.GONE
      notNow.visibility = if (data.optBoolean("free")) Button.VISIBLE else Button.GONE
      val over = data.optJSONObject("overrun") != null
      overrun.visibility = if (over) LinearLayout.VISIBLE else LinearLayout.GONE
    }
  }

  override fun onDestroy() {
    if (KaboomeService.screen?.get() === this) KaboomeService.screen = null
    super.onDestroy()
  }

  // Back is like "Silence": it does not leave a ringing phone behind.
  @Deprecated("Deprecated in Java")
  override fun onBackPressed() {
    startService(Intent(this, KaboomeService::class.java).setAction(KaboomeService.ACTION_SILENCE))
    @Suppress("DEPRECATION")
    super.onBackPressed()
  }
}
