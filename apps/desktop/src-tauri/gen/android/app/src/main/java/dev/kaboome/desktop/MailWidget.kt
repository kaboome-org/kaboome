package dev.kaboome.desktop

import android.app.Activity
import android.app.PendingIntent
import android.appwidget.AppWidgetManager
import android.appwidget.AppWidgetProvider
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.net.Uri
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
    val views = RemoteViews(context.packageName, R.layout.widget_mail).apply {
      setTextViewText(R.id.mail_header, if (de) "✉  Einladungen & Postfach" else "✉  Invitations & mail")
      setTextViewText(R.id.mail_empty, if (connected) {
        if (de) "Keine offenen Einladungen" else "No pending invitations"
      } else if (de) "Postfach verbinden" else "Connect a mailbox")
      setOnClickPendingIntent(R.id.mail_header, open)
      setOnClickPendingIntent(R.id.mail_empty, open)
      setRemoteAdapter(R.id.mail_list, Intent(context, MailWidgetService::class.java))
      setEmptyView(R.id.mail_list, R.id.mail_empty)
      setPendingIntentTemplate(R.id.mail_list, tap)
    }
    manager.updateAppWidget(ids, views)
    manager.notifyAppWidgetViewDataChanged(ids, R.id.mail_list)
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

class MailWidgetService : RemoteViewsService() {
  override fun onGetViewFactory(intent: Intent) = object : RemoteViewsFactory {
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
        "Zoom" -> "🔵 Zoom"
        "Webex" -> "🟢 Webex"
        "Teams" -> "🟣 Teams"
        "Meet" -> "📹 Meet"
        else -> if (kind.isEmpty()) "✉" else "📅"
      }
      val change = when (kind) {
        "cancel" -> if (de) "Absage · " else "Cancellation · "
        "update" -> if (de) "Änderung · " else "Update · "
        else -> ""
      }
      fun tap(op: String) = Intent().putExtra("op", op).putExtra("key", row.key())
      return view.apply {
        setTextViewText(R.id.mail_when, "$provider  ·  $change" + row.time())
        setTextViewText(R.id.mail_title, (if (row.optBoolean("unread")) "●  " else "") + row.optString("title"))
        setTextViewText(R.id.mail_sender, row.optString("sender"))
        setOnClickFillInIntent(R.id.mail_detail, tap("open"))
        setViewVisibility(R.id.mail_actions, if (kind.isEmpty()) View.GONE else View.VISIBLE)
        setTextViewText(R.id.mail_add, when (kind) {
          "cancel" -> if (de) "Entfernen" else "Remove"
          "update" -> if (de) "Aktualisieren" else "Update"
          "draft" -> if (de) "Zeit wählen" else "Choose time"
          else -> if (de) "Zum Kalender" else "Add to calendar"
        })
        setTextViewText(R.id.mail_decline, if (de) "Ablehnen" else "Decline")
        setTextViewText(R.id.mail_join, if (de) "Teilnehmen" else "Join")
        val soon = EventLogic.joinSoon(row.optLong("at"), row.optLong("end"), System.currentTimeMillis())
        setViewVisibility(R.id.mail_join, if (soon && row.optString("meet").isNotEmpty()) View.VISIBLE else View.GONE)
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
        openMail(row)
      } else if (op == "accept" && row.optString("kind") == "draft") {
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
