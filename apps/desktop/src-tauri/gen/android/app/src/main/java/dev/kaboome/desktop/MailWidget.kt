package dev.kaboome.desktop

import android.app.Activity
import android.app.PendingIntent
import android.appwidget.AppWidgetManager
import android.appwidget.AppWidgetProvider
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.graphics.Paint
import android.net.Uri
import android.text.format.DateUtils
import android.os.Bundle
import android.view.View
import android.widget.RemoteViews
import android.widget.RemoteViewsService
import org.json.JSONObject
import java.io.File
import java.text.DateFormat
import java.util.Date

class MailWidget : AppWidgetProvider() {
  override fun onDisabled(context: Context) {
    File(context.dataDir, "mail-widget.enabled").delete()
    file(context).delete()
  }

  override fun onUpdate(context: Context, manager: AppWidgetManager, ids: IntArray) {
    if (ids.isEmpty()) return
    File(context.dataDir, "mail-widget.enabled").createNewFile()
    val de = KaboomeService.de()
    val connected = data(context).optBoolean("connected")
    val open = PendingIntent.getActivity(context, 31, inbox(context), PendingIntent.FLAG_IMMUTABLE)
    val tap = PendingIntent.getActivity(context, 32, Intent(context, MailTapActivity::class.java)
      .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_NO_ANIMATION), PendingIntent.FLAG_MUTABLE)
    val rows = rows(context)
    // Invitations that wait, and unread ones among the latest mails.
    val count = rows.count { it.has("kind") || it.optBoolean("unread") }
    val empty = when {
      !connected -> if (de) "Postfach verbinden" else "Connect a mailbox"
      else -> if (de) "Keine offenen Einladungen" else "No pending invitations"
    }
    for (id in ids) {
      val options = manager.getAppWidgetOptions(id)
      val size = WidgetLogic.size(
        options.getInt(AppWidgetManager.OPTION_APPWIDGET_MIN_WIDTH, 0),
        options.getInt(AppWidgetManager.OPTION_APPWIDGET_MAX_HEIGHT, 0),
      )
      val views = if (size == WidgetLogic.Size.SMALL) {
        RemoteViews(context.packageName, R.layout.widget_mail_small).apply {
          val first = rows.firstOrNull()
          setTextViewText(R.id.mail_number, count.toString())
          setTextViewText(R.id.mail_label, if (de) "offen" else "waiting")
          setTextViewText(R.id.mail_first, first?.optString("title") ?: empty)
          setTextViewText(R.id.mail_first_sub, first?.brief(context, false) ?: "")
          setViewVisibility(R.id.mail_first_sub, if (first == null) View.GONE else View.VISIBLE)
        }
      } else {
        RemoteViews(context.packageName, R.layout.widget_mail).apply {
          setTextViewText(R.id.mail_count, count.toString())
          setViewVisibility(R.id.mail_count, if (count == 0) View.GONE else View.VISIBLE)
          setTextViewText(R.id.mail_empty, empty)
          setOnClickPendingIntent(R.id.mail_empty, open)
          // The data tells the two lists apart: extras alone would not.
          setRemoteAdapter(R.id.mail_list, Intent(context, MailWidgetService::class.java).setData(Uri.parse("kaboome://mail-rows/$size")))
          setEmptyView(R.id.mail_list, R.id.mail_empty)
          setPendingIntentTemplate(R.id.mail_list, tap)
        }
      }
      views.setOnClickPendingIntent(R.id.mail_header, open)
      manager.updateAppWidget(id, views)
    }
    manager.notifyAppWidgetViewDataChanged(ids, R.id.mail_list)
  }

  override fun onAppWidgetOptionsChanged(context: Context, manager: AppWidgetManager, id: Int, options: Bundle) {
    onUpdate(context, manager, intArrayOf(id))
  }

  companion object {
    fun inbox(c: Context) = Intent(c, MainActivity::class.java).setAction(Intent.ACTION_VIEW)
      .setData(Uri.parse("kaboome://mail")).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
    fun file(c: Context) = File(c.dataDir, "mail-widget.json")
    fun data(c: Context) = try { JSONObject(file(c).readText()) } catch (_: Exception) { JSONObject() }
    fun rows(c: Context): List<JSONObject> {
      val a = data(c).optJSONArray("rows") ?: return emptyList()
      return (0 until a.length()).mapNotNull { a.optJSONObject(it) }
    }
    fun refresh(c: Context) {
      val manager = AppWidgetManager.getInstance(c)
      MailWidget().onUpdate(c, manager, manager.getAppWidgetIds(ComponentName(c, MailWidget::class.java)))
    }
  }
}

private fun JSONObject.key() = optString("token").ifEmpty { optString("source") + ":" + optString("id") }
private fun JSONObject.time(): String {
  if (!has("at")) return if (KaboomeService.de()) "Zeit wählen" else "Choose time"
  val date = DateFormat.getDateTimeInstance(DateFormat.SHORT, DateFormat.SHORT).format(Date(getLong("at")))
  return if (has("end")) date + " – " + DateFormat.getTimeInstance(DateFormat.SHORT).format(Date(getLong("end"))) else date
}

/** As short as it is clear: no year, and today only the time. */
private fun JSONObject.brief(c: Context, range: Boolean = true): String {
  if (!has("at")) return time()
  val at = getLong("at")
  val day = if (WidgetLogic.dayKey(at, 0) == WidgetLogic.dayKey(System.currentTimeMillis(), 0)) 0 else DateUtils.FORMAT_SHOW_DATE or DateUtils.FORMAT_SHOW_WEEKDAY or DateUtils.FORMAT_NO_YEAR
  return DateUtils.formatDateRange(c, at, if (range && has("end")) getLong("end") else at, DateUtils.FORMAT_SHOW_TIME or DateUtils.FORMAT_ABBREV_ALL or day)
}

private val AVATARS = listOf(R.drawable.widget_avatar_0, R.drawable.widget_avatar_1, R.drawable.widget_avatar_2, R.drawable.widget_avatar_3, R.drawable.widget_avatar_4, R.drawable.widget_avatar_5, R.drawable.widget_avatar_6, R.drawable.widget_avatar_7)

class MailWidgetService : RemoteViewsService() {
  override fun onGetViewFactory(intent: Intent) = object : RemoteViewsFactory {
    /** The medium widget has room for two lines a row, not for buttons. */
    private val compact = intent.data?.lastPathSegment == WidgetLogic.Size.MEDIUM.name
    private var rows = emptyList<JSONObject>()
    override fun onCreate() = onDataSetChanged()
    override fun onDestroy() { rows = emptyList() }
    override fun onDataSetChanged() { rows = MailWidget.rows(applicationContext) }
    override fun getCount() = rows.size
    override fun getItemId(position: Int) = position.toLong()
    override fun hasStableIds() = false
    override fun getViewTypeCount() = 1
    override fun getLoadingView(): RemoteViews? = null
    override fun getViewAt(position: Int): RemoteViews {
      val view = RemoteViews(packageName, R.layout.widget_mail_row)
      val row = rows.getOrNull(position) ?: return view
      val de = KaboomeService.de()
      val kind = row.optString("kind")
      val provider = when (row.optString("provider")) {
        "Meet" -> "Google Meet"
        else -> row.optString("provider")
      }
      val change = when (kind) {
        "cancel" -> if (de) "Absage · " else "Cancellation · "
        "update" -> if (de) "Änderung · " else "Update · "
        else -> ""
      }
      fun tap(op: String) = Intent().putExtra("op", op).putExtra("key", row.key())
      return view.apply {
        // An invitation is about its title, a mail about who wrote it.
        val sender = WidgetLogic.senderName(row.optString("sender"))
        val invitation = kind.isNotEmpty()
        setTextViewText(R.id.mail_title, if (invitation || sender.isEmpty()) row.optString("title") else sender)
        setTextViewText(R.id.mail_sender, if (invitation) WidgetLogic.senderFull(row.optString("sender")).ifEmpty { if (de) "Absender unbekannt" else "Unknown sender" } else row.brief(this@MailWidgetService) + "  ·  " + row.optString("title"))
        setViewVisibility(R.id.mail_sender, if (invitation && compact) View.GONE else View.VISIBLE)
        setInt(R.id.mail_sender, "setMaxLines", if (invitation) 2 else 1)
        setTextViewText(R.id.mail_when, listOf(change + row.brief(this@MailWidgetService, !compact), provider).filter { it.isNotEmpty() }.joinToString("  ·  "))
        setViewVisibility(R.id.mail_when, if (invitation) View.VISIBLE else View.GONE)
        val slot = WidgetLogic.avatarSlot(sender)
        setTextViewText(R.id.mail_avatar, WidgetLogic.initials(sender.ifEmpty { row.optString("title") }))
        setInt(R.id.mail_avatar, "setBackgroundResource", AVATARS[slot])
        KaboomeWidget.ink(this, R.id.mail_avatar, KaboomeWidget.ROW_INKS[slot])
        // Read mails step back; an invitation always waits for an answer.
        setInt(R.id.mail_title, "setPaintFlags", Paint.ANTI_ALIAS_FLAG or if (invitation || row.optBoolean("unread")) Paint.FAKE_BOLD_TEXT_FLAG else 0)
        setOnClickFillInIntent(R.id.mail_detail, tap("open"))
        setViewVisibility(R.id.mail_actions, if (compact || !invitation) View.GONE else View.VISIBLE)
        val add = when (kind) {
          "cancel" -> if (de) "Entfernen" else "Remove"
          "update" -> if (de) "Aktualisieren" else "Update"
          "draft" -> if (de) "Zeit wählen" else "Choose time"
          else -> if (de) "Zum Kalender" else "Add to calendar"
        }
        setTextViewText(R.id.mail_add, add)
        setTextViewText(R.id.mail_decline, if (de) "Ablehnen" else "Decline")
        setTextViewText(R.id.mail_join, if (de) "Teilnehmen" else "Join")
        val soon = EventLogic.joinSoon(row.optLong("at"), row.optLong("end"), System.currentTimeMillis())
        val join = soon && row.optString("meet").isNotEmpty()
        setViewVisibility(R.id.mail_join, if (join) View.VISIBLE else View.GONE)
        // Three buttons need the whole width, two line up with the text.
        setViewPadding(R.id.mail_actions, if (join) 0 else (48 * resources.displayMetrics.density).toInt(), 0, 0, 0)
        setViewPadding(R.id.mail_row, 0, 0, 0, if (compact) 0 else (8 * resources.displayMetrics.density).toInt())
        // There is no room for who sent it here, so the icon leads to the review instead of accepting.
        setViewVisibility(R.id.mail_quick, if (compact && invitation) View.VISIBLE else View.GONE)
        setImageViewResource(R.id.mail_quick, if (join) R.drawable.widget_ic_join else R.drawable.widget_ic_add_event)
        val archive = !invitation && row.optString("archive").isNotEmpty()
        setViewVisibility(R.id.mail_archive, if (archive) View.VISIBLE else View.GONE)
        setOnClickFillInIntent(R.id.mail_archive, tap("archive"))
        setContentDescription(R.id.mail_quick, if (join) (if (de) "Teilnehmen" else "Join") else if (de) "Prüfen" else "Review")
        setOnClickFillInIntent(R.id.mail_quick, tap(if (join) "join" else "review"))
        setOnClickFillInIntent(R.id.mail_add, tap("accept"))
        setOnClickFillInIntent(R.id.mail_decline, tap("decline"))
        setOnClickFillInIntent(R.id.mail_join, tap("join"))
      }
    }
  }
}

// A launcher supplies only a row key and an operation. Resolve links and
// review tokens from the current private snapshot, never from intent extras.
class MailTapActivity : Activity() {
  override fun onCreate(savedInstanceState: Bundle?) {
    super.onCreate(savedInstanceState)
    try {
      val key = intent.getStringExtra("key") ?: return
      val row = MailWidget.rows(this).firstOrNull { it.key() == key } ?: return
      val op = intent.getStringExtra("op")
      if (!row.has("kind")) {
        if (op == "archive") {
          val token = row.optString("archive")
          if (token.isNotEmpty() && token == key) {
            startActivity(MailWidget.inbox(this).setData(
              Uri.parse("kaboome://mail").buildUpon().appendQueryParameter("archive", token).build()))
          }
        } else openMail(row)
      } else if (op == "review" || op == "accept" && row.optString("kind") == "draft") {
        startActivity(MailWidget.inbox(this))
      } else if (op == "accept" || op == "decline") {
        val dir = File(dataDir, "mail-actions").apply { mkdirs() }
        val tmp = File.createTempFile("review", ".tmp", dir)
        tmp.writeText("$op $key")
        if (tmp.renameTo(File(dir, tmp.name + ".tap")) && !MainActivity.alive) {
          startActivity(Intent(this, MainActivity::class.java))
        }
      } else {
        startActivity(Intent(this, EventActivity::class.java)
          .putExtra("mailToken", key).putExtra("join", op == "join")
          .putExtra(KaboomeWidget.EXTRA_TIME, row.time()))
      }
    } catch (_: java.io.IOException) {
      startActivity(MailWidget.inbox(this))
    } finally {
      finish()
    }
  }

  private fun openMail(row: JSONObject) {
    val id = Uri.encode(row.optString("id").trim('<', '>'))
    val url = when (row.optString("source")) {
      "gmail" -> "https://mail.google.com/mail/u/0/#all/$id"
      "outlook" -> "https://outlook.office.com/mail/deeplink/read/$id"
      else -> "mid:$id"
    }
    if (id.isNotEmpty() && runCatching { startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url))) }.isSuccess) return
    runCatching { startActivity(Intent.makeMainSelectorActivity(Intent.ACTION_MAIN, Intent.CATEGORY_APP_EMAIL)) }
  }
}
