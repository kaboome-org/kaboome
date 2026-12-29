package dev.kaboome.desktop

import android.app.Activity
import android.content.ActivityNotFoundException
import android.content.Intent
import android.graphics.Color
import android.graphics.Paint
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.text.Html
import android.text.method.LinkMovementMethod
import android.text.util.Linkify
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.widget.Button
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import org.json.JSONObject

/**
 * An event from the widget, in a small window over the home screen: when and
 * where, the notes, who is invited and how they replied, the video call, and
 * "Open in Kaboome". Reads `widget-details.json` (written by the app,
 * habits.rs `write_widget`), so Kaboome itself does not have to start. When
 * the details are missing (written by an older version), what the row showed.
 */
class EventActivity : Activity() {
  private val de = KaboomeService.de()
  private fun dp(n: Int) = (n * resources.displayMetrics.density).toInt()

  override fun onCreate(savedInstanceState: Bundle?) {
    super.onCreate(savedInstanceState)
    val uid = intent.getStringExtra(KaboomeWidget.EXTRA_DETAIL) ?: ""
    val token = intent.getStringExtra("mailToken")
    val d = if (token != null) {
      MailWidget.rows(this).firstOrNull { it.optString("token") == token } ?: return finish()
    } else try {
      JSONObject(KaboomeWidget.details(this).readText()).optJSONObject(uid)
    } catch (_: Exception) {
      null
    } ?: JSONObject()

    if (token != null && intent.getBooleanExtra("join", false) &&
      EventLogic.joinSoon(d.optLong("at"), d.optLong("end"), System.currentTimeMillis())) {
      openMeeting(d.optString("meet"), d.optString("provider"))
      return finish()
    }
    val pad = dp(20)
    val body = LinearLayout(this).apply {
      orientation = LinearLayout.VERTICAL
      setPadding(pad, pad, pad, dp(8))
    }
    val title = d.optString("title").ifEmpty { intent.getStringExtra(KaboomeWidget.EXTRA_TITLE) ?: "" }
    body.addView(text(title, 22f, Color.WHITE, bold = true))
    val day = intent.getStringExtra(KaboomeWidget.EXTRA_DAY) ?: ""
    val time = intent.getStringExtra(KaboomeWidget.EXTRA_TIME) ?: ""
    line(body, "🕒", listOf(day, time).filter { it.isNotEmpty() }.joinToString(" · "))
    line(body, "✉", d.optString("sender"))
    line(body, "📅", d.optString("calendar"))

    val location = d.optString("location")
    if (location.isNotEmpty()) {
      line(body, "📍", location)?.apply {
        setTextColor(LINK)
        paintFlags = paintFlags or Paint.UNDERLINE_TEXT_FLAG
        setOnClickListener { openMap(location) }
      }
    }

    val meet = EventLogic.meetingLink(d.optString("meet"))
    if (meet != null) {
      body.addView(button(if (de) "An Besprechung teilnehmen" else "Join meeting", "#2E9D5B") { openMeeting(meet, d.optString("provider")) })
    }

    val organizer = d.optString("organizer")
    val guests = d.optJSONArray("guests")
    if (organizer.isNotEmpty() || (guests?.length() ?: 0) > 0) {
      val count = (guests?.length() ?: 0) + d.optInt("more")
      heading(body, if (de) "Gäste ($count)" else "Guests ($count)")
      if (organizer.isNotEmpty()) line(body, "★", organizer + if (de) " (Organisator)" else " (organizer)")
      for (i in 0 until (guests?.length() ?: 0)) {
        val g = guests!!.optJSONObject(i) ?: continue
        val (mark, reply) = EventLogic.reply(g.optString("status"), de)
        val extra = listOfNotNull(
          reply,
          if (g.optBoolean("optional")) "optional" else null,
          if (g.optBoolean("room")) (if (de) "Raum" else "room") else null,
        ).joinToString(", ")
        line(body, mark, g.optString("name") + if (extra.isEmpty()) "" else " · $extra")
      }
      val more = d.optInt("more")
      if (more > 0) line(body, "…", if (de) "und $more weitere" else "and $more more")
    }

    val notes = d.optString("notes")
    if (notes.isNotEmpty()) {
      heading(body, if (de) "Notizen" else "Notes")
      body.addView(text("", 14f, SOFT).apply {
        // Google gives notes as HTML; links in them stay tappable.
        if (EventLogic.isHtml(notes)) {
          text = Html.fromHtml(notes, Html.FROM_HTML_MODE_COMPACT)
          movementMethod = LinkMovementMethod.getInstance()
        } else {
          text = notes
          Linkify.addLinks(this, Linkify.WEB_URLS or Linkify.EMAIL_ADDRESSES or Linkify.PHONE_NUMBERS)
        }
        setLinkTextColor(LINK)
        setTextIsSelectable(true)
      })
    }

    val buttons = LinearLayout(this).apply {
      orientation = LinearLayout.HORIZONTAL
      gravity = Gravity.END
      setPadding(pad, dp(4), pad, pad)
    }
    buttons.addView(flat(if (de) "Schließen" else "Close") { finish() })
    buttons.addView(flat(if (de) "In Kaboome öffnen" else "Open in Kaboome") {
      if (token == null) openInApp(d.optString("open"))
      else { start(MailWidget.inbox(this)); finish() }
    })

    val root = LinearLayout(this).apply {
      orientation = LinearLayout.VERTICAL
      background = GradientDrawable().apply {
        setColor(Color.parseColor("#1C1B22"))
        cornerRadius = dp(24).toFloat()
      }
    }
    root.addView(ScrollView(this).apply { addView(body) }, LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 0, 1f))
    root.addView(buttons)
    setContentView(root)
    window.setBackgroundDrawableResource(android.R.color.transparent)
    // Wide like a dialog, at most most of the screen high.
    val m = resources.displayMetrics
    window.setLayout((m.widthPixels * 0.92).toInt().coerceAtMost(dp(480)), ViewGroup.LayoutParams.WRAP_CONTENT)
    root.post {
      val max = (m.heightPixels * 0.85).toInt()
      if (root.height > max) window.setLayout(window.attributes.width, max)
    }
  }

  private fun text(s: String, size: Float, color: Int, bold: Boolean = false) = TextView(this).apply {
    text = s
    textSize = size
    setTextColor(color)
    if (bold) setTypeface(typeface, Typeface.BOLD)
  }

  private fun heading(parent: LinearLayout, s: String) {
    parent.addView(text(s, 13f, Color.parseColor("#D9D5F5"), bold = true).apply { setPadding(0, dp(14), 0, dp(4)) })
  }

  /** A line with a mark in front; none when there is nothing to say. */
  private fun line(parent: LinearLayout, mark: String, s: String): TextView? {
    if (s.isBlank()) return null
    val row = LinearLayout(this).apply {
      orientation = LinearLayout.HORIZONTAL
      setPadding(0, dp(4), 0, dp(4))
    }
    row.addView(text(mark, 14f, SOFT).apply { minWidth = dp(26) })
    val t = text(s, 15f, Color.WHITE)
    row.addView(t, LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f))
    parent.addView(row)
    return t
  }

  private fun button(label: String, color: String, onClick: () -> Unit) = Button(this).apply {
    text = label
    setTextColor(Color.WHITE)
    isAllCaps = false
    background = GradientDrawable().apply {
      setColor(Color.parseColor(color))
      cornerRadius = dp(20).toFloat()
    }
    setOnClickListener { onClick() }
    layoutParams = LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT).apply {
      topMargin = dp(12)
    }
  }

  private fun flat(label: String, onClick: () -> Unit) = Button(this, null, android.R.attr.borderlessButtonStyle).apply {
    text = label
    isAllCaps = false
    setTextColor(LINK)
    setOnClickListener { onClick() }
  }

  private fun start(i: Intent): Boolean = try {
    startActivity(i.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
    true
  } catch (_: ActivityNotFoundException) {
    false
  } catch (_: SecurityException) {
    false
  }

  /** The location in a maps app; a link as a link; the web when there is no maps app. */
  private fun openMap(location: String) {
    if (EventLogic.meetingLink(location) != null) return openMeeting(location)
    val q = Uri.encode(location)
    if (!start(Intent(Intent.ACTION_VIEW, Uri.parse("geo:0,0?q=$q")))) {
      start(Intent(Intent.ACTION_VIEW, Uri.parse("https://www.openstreetmap.org/search?query=$q")))
    }
  }

  /**
   * The meeting in its app (Zoom, Teams, Meet …) when one is installed for the
   * link, otherwise in the browser (#46). Only https links.
   */
  private fun openMeeting(url: String, provider: String = "") {
    val uri = Uri.parse(EventLogic.meetingLink(url) ?: return)
    val view = Intent(Intent.ACTION_VIEW, uri).addCategory(Intent.CATEGORY_BROWSABLE)
    val packages = when (provider) {
      "Zoom" -> listOf("us.zoom.videomeetings")
      "Webex" -> listOf("com.cisco.webex.meetings", "com.cisco.wx2.android")
      "Meet" -> listOf("com.google.android.apps.tachyon", "com.google.android.apps.meetings")
      "Teams" -> listOf("com.microsoft.teams")
      else -> emptyList()
    }
    for (name in packages) if (start(Intent(view).setPackage(name))) return
    if (Build.VERSION.SDK_INT >= 30 && start(Intent(view).addFlags(Intent.FLAG_ACTIVITY_REQUIRE_NON_BROWSER))) return
    start(view)
  }

  /** Kaboome at the event (its `kaboome://open/…` link), or just Kaboome. */
  private fun openInApp(link: String) {
    val i = Intent(this, MainActivity::class.java)
    EventLogic.appLink(link)?.let {
      i.action = Intent.ACTION_VIEW
      i.data = Uri.parse(it)
    }
    start(i)
    finish()
  }

  companion object {
    private val LINK = Color.parseColor("#8AB4F8")
    private val SOFT = Color.parseColor("#B8B4D8")
  }
}
