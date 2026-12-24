package dev.kaboome.desktop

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
import org.json.JSONObject
import java.io.File

/**
 * Home screen widget: the task worked on now with its checklist, then the
 * agenda of the coming week, like Google Calendar's; when it is wide enough,
 * the task list beside it. The app writes it to
 * `widget.json` in its data folder (habits.rs, `write_widget`).
 *
 * Checking a row off is queued in `widget-actions.jsonl` and shown right away;
 * the app takes it over within seconds (`apply_widget_actions`), or when it is
 * opened next. Tapping an event shows its details (EventActivity, from
 * `widget-details.json`). Tapping the header opens Kaboome. Both lists scroll.
 *
 * Taps on rows go through WidgetTapActivity: a collection widget has one
 * template per list, and the details are an activity, which a broadcast may no
 * longer start from the background.
 */
class KaboomeWidget : AppWidgetProvider() {
  override fun onUpdate(context: Context, manager: AppWidgetManager, ids: IntArray) {
    for (id in ids) {
      val views = RemoteViews(context.packageName, R.layout.widget_kaboome)
      views.setTextViewText(R.id.widget_day, title(context))

      for ((list, view, empty) in listOf(
        Triple(LIST_AGENDA, R.id.widget_list, R.id.widget_empty),
        Triple(LIST_TASKS, R.id.widget_tasks, R.id.widget_tasks_empty),
      )) {
        val service = Intent(context, KaboomeWidgetService::class.java).apply {
          putExtra(AppWidgetManager.EXTRA_APPWIDGET_ID, id)
          putExtra(EXTRA_LIST, list)
          data = Uri.parse(toUri(Intent.URI_INTENT_SCHEME))
        }
        views.setRemoteAdapter(view, service)
        views.setEmptyView(view, empty)
      }
      // The task list only where there is room for two columns (portrait phones report
      // their width as the minimum).
      val width = manager.getAppWidgetOptions(id).getInt(AppWidgetManager.OPTION_APPWIDGET_MIN_WIDTH, 0)
      views.setViewVisibility(R.id.widget_tasks_box, if (width == 0 || width >= SPLIT_MIN_DP) View.VISIBLE else View.GONE)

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
      // Rows fill in what to check or which event to show; the template must be mutable for that.
      val tap = PendingIntent.getActivity(
        context, 1,
        Intent(context, WidgetTapActivity::class.java)
          .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_NO_ANIMATION),
        PendingIntent.FLAG_MUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
      )
      views.setPendingIntentTemplate(R.id.widget_list, tap)
      views.setPendingIntentTemplate(R.id.widget_tasks, tap)
      manager.updateAppWidget(id, views)
    }
    manager.notifyAppWidgetViewDataChanged(ids, R.id.widget_list)
    manager.notifyAppWidgetViewDataChanged(ids, R.id.widget_tasks)
  }

  override fun onAppWidgetOptionsChanged(context: Context, manager: AppWidgetManager, id: Int, options: Bundle) {
    onUpdate(context, manager, intArrayOf(id))
  }

  override fun onReceive(context: Context, intent: Intent) {
    // Templates of an older version, until the widget is next drawn.
    if (intent.action == ACTION_CHECK) {
      val action = intent.getStringExtra(EXTRA_ACTION) ?: return
      val row = intent.getIntExtra(EXTRA_ROW, -1)
      queue(context, action, row, intent.getStringExtra(EXTRA_LIST) ?: LIST_AGENDA)
      refresh(context)
      return
    }
    super.onReceive(context, intent)
  }

  companion object {
    const val ACTION_CHECK = "dev.kaboome.desktop.WIDGET_CHECK"
    const val EXTRA_ACTION = "action"
    const val EXTRA_ROW = "row"
    const val EXTRA_LIST = "list"
    /** A row's event: the key in `widget-details.json`, and what the row shows. */
    const val EXTRA_DETAIL = "detail"
    const val EXTRA_TITLE = "title"
    const val EXTRA_TIME = "time"
    const val EXTRA_DAY = "day"
    /** The arrays in `widget.json`: the agenda and the task list. */
    const val LIST_AGENDA = "rows"
    const val LIST_TASKS = "tasks"
    /** Below this width (dp) only the agenda is shown. */
    const val SPLIT_MIN_DP = 320

    fun file(context: Context): File = File(context.dataDir, "widget.json")

    /** The details of the agenda's events, by UID (habits.rs, `WidgetDetail`). */
    fun details(context: Context): File = File(context.dataDir, "widget-details.json")

    fun updated(context: Context): String =
      try { JSONObject(file(context).readText()).optString("updated", "") } catch (_: Exception) { "" }

    fun title(context: Context): String =
      try { JSONObject(file(context).readText()).optString("title", "") } catch (_: Exception) { "" }

    /**
     * Queues a check mark for the app and shows it at once: the row in
     * `widget.json` flips (or counts up) until the app writes the real state.
     */
    @Synchronized
    fun queue(context: Context, action: String, row: Int, list: String) {
      val data = try { JSONObject(file(context).readText()) } catch (_: Exception) { return }
      val rows = data.optJSONArray(list) ?: return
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

    /**
     * The app wrote a new `widget.json` (KaboomeService notices): the header
     * again, and the lists only if their rows changed. Unlike `refresh` this
     * leaves the layout alone, so a list keeps where it was scrolled to.
     */
    fun update(context: Context, rowsChanged: Boolean) {
      val manager = AppWidgetManager.getInstance(context)
      val ids = manager.getAppWidgetIds(ComponentName(context, KaboomeWidget::class.java))
      if (ids.isEmpty()) return
      val views = RemoteViews(context.packageName, R.layout.widget_kaboome)
      views.setTextViewText(R.id.widget_day, title(context))
      views.setTextViewText(R.id.widget_updated, updated(context))
      manager.partiallyUpdateAppWidget(ids, views)
      if (rowsChanged) {
        manager.notifyAppWidgetViewDataChanged(ids, R.id.widget_list)
        manager.notifyAppWidgetViewDataChanged(ids, R.id.widget_tasks)
      }
    }

    /** Redraws every Kaboome widget from the latest `widget.json`. */
    fun refresh(context: Context) {
      val manager = AppWidgetManager.getInstance(context)
      val ids = manager.getAppWidgetIds(ComponentName(context, KaboomeWidget::class.java))
      if (ids.isNotEmpty()) KaboomeWidget().onUpdate(context, manager, ids)
    }
  }
}
