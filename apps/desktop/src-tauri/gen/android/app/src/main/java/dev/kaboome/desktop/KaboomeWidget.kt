package dev.kaboome.desktop

import android.app.PendingIntent
import android.appwidget.AppWidgetManager
import android.appwidget.AppWidgetProvider
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.widget.RemoteViews
import org.json.JSONObject
import java.io.File

/**
 * Home screen widget: the task worked on now with its checklist, then the
 * agenda of the coming week, like Google Calendar's. The app writes it to
 * `widget.json` in its data folder (habits.rs, `write_widget`).
 *
 * Checking a row off is queued in `widget-actions.jsonl` and shown right away;
 * the app takes it over within seconds (`apply_widget_actions`), or when it is
 * opened next. Tapping the header opens Kaboome.
 */
class KaboomeWidget : AppWidgetProvider() {
  override fun onUpdate(context: Context, manager: AppWidgetManager, ids: IntArray) {
    for (id in ids) {
      val views = RemoteViews(context.packageName, R.layout.widget_kaboome)
      views.setTextViewText(R.id.widget_day, title(context))

      val service = Intent(context, KaboomeWidgetService::class.java).apply {
        putExtra(AppWidgetManager.EXTRA_APPWIDGET_ID, id)
        data = Uri.parse(toUri(Intent.URI_INTENT_SCHEME))
      }
      views.setRemoteAdapter(R.id.widget_list, service)
      views.setEmptyView(R.id.widget_list, R.id.widget_empty)

      val open = PendingIntent.getActivity(
        context, 0,
        Intent(context, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
        PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
      )
      views.setOnClickPendingIntent(R.id.widget_header, open)
      views.setTextViewText(R.id.widget_updated, updated(context))
      val sync = PendingIntent.getActivity(
        context, 2,
        Intent(context, WidgetSyncActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_NO_ANIMATION),
        PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
      )
      views.setOnClickPendingIntent(R.id.widget_refresh, sync)
      views.setOnClickPendingIntent(R.id.widget_empty, open)
      // Rows fill in what to check; the template must be mutable for that.
      val check = PendingIntent.getBroadcast(
        context, 1,
        Intent(context, KaboomeWidget::class.java).setAction(ACTION_CHECK),
        PendingIntent.FLAG_MUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
      )
      views.setPendingIntentTemplate(R.id.widget_list, check)
      manager.updateAppWidget(id, views)
    }
    manager.notifyAppWidgetViewDataChanged(ids, R.id.widget_list)
  }

  override fun onReceive(context: Context, intent: Intent) {
    if (intent.action == ACTION_CHECK) {
      val action = intent.getStringExtra(EXTRA_ACTION) ?: return
      val row = intent.getIntExtra(EXTRA_ROW, -1)
      queue(context, action, row)
      refresh(context)
      return
    }
    super.onReceive(context, intent)
  }

  companion object {
    const val ACTION_CHECK = "dev.kaboome.desktop.WIDGET_CHECK"
    const val EXTRA_ACTION = "action"
    const val EXTRA_ROW = "row"

    fun file(context: Context): File = File(context.dataDir, "widget.json")

    fun updated(context: Context): String =
      try { JSONObject(file(context).readText()).optString("updated", "") } catch (_: Exception) { "" }

    fun title(context: Context): String =
      try { JSONObject(file(context).readText()).optString("title", "") } catch (_: Exception) { "" }

    /**
     * Queues a check mark for the app and shows it at once: the row in
     * `widget.json` flips (or counts up) until the app writes the real state.
     */
    @Synchronized
    fun queue(context: Context, action: String, row: Int) {
      val data = try { JSONObject(file(context).readText()) } catch (_: Exception) { return }
      val rows = data.getJSONArray("rows")
      if (row !in 0 until rows.length()) return
      val r = rows.getJSONObject(row)
      val a = JSONObject(action)
      val counter = r.optString("kind") == "line" && r.optInt("target", 1) > 1
      val done = r.optBoolean("done")
      if (counter) {
        val count = r.optInt("count") + 1
        r.put("count", count)
        r.put("time", "$count/${r.optInt("target")}")
        r.put("done", count >= r.optInt("target"))
        a.put("delta", 1)
      } else {
        r.put("done", !done)
        a.put("done", !done)
        a.put("delta", if (done) -1 else 1)
      }
      a.put("at", System.currentTimeMillis())
      File(context.dataDir, "widget-actions.jsonl").appendText(a.toString() + "\n")
      val tmp = File(context.dataDir, ".widget.json.widget")
      tmp.writeText(data.toString())
      tmp.renameTo(file(context))
    }

    /** Redraws every Kaboome widget from the latest `widget.json`. */
    fun refresh(context: Context) {
      val manager = AppWidgetManager.getInstance(context)
      val ids = manager.getAppWidgetIds(ComponentName(context, KaboomeWidget::class.java))
      if (ids.isNotEmpty()) KaboomeWidget().onUpdate(context, manager, ids)
    }
  }
}
