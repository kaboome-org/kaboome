package dev.kaboome.desktop

import android.app.PendingIntent
import android.appwidget.AppWidgetManager
import android.appwidget.AppWidgetProvider
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.view.View
import android.widget.RemoteViews
import org.json.JSONObject
import java.io.File
import java.text.DateFormat
import java.text.SimpleDateFormat
import java.util.Calendar
import java.util.Locale

/**
 * Home screen widget in three sizes: small (the date and what comes next),
 * medium (the date and the agenda), large (the coming week above the agenda;
 * when it is wide enough, the task list beside it). The agenda starts with the
 * task worked on now and its checklist. The app writes it all to `widget.json`
 * in its data folder (habits.rs, `write_widget`).
 *
 * Checking a row off is queued in `widget-actions.jsonl` and shown right away;
 * the app takes it over within seconds (`apply_widget_actions`), or when it is
 * opened next. Tapping an event shows its details (EventActivity, from
 * `widget-details.json`), a day of the week scrolls the agenda there, and the
 * header opens Kaboome. Both lists scroll.
 *
 * Taps on rows go through WidgetTapActivity: a collection widget has one
 * template per list, and the details are an activity, which a broadcast may no
 * longer start from the background.
 */
class KaboomeWidget : AppWidgetProvider() {
  override fun onUpdate(context: Context, manager: AppWidgetManager, ids: IntArray) {
    val data = data(context)
    for (id in ids) manager.updateAppWidget(id, draw(context, manager, id, data))
    manager.notifyAppWidgetViewDataChanged(ids, R.id.widget_list)
    manager.notifyAppWidgetViewDataChanged(ids, R.id.widget_tasks)
  }

  private fun draw(context: Context, manager: AppWidgetManager, id: Int, data: JSONObject): RemoteViews {
    val size = sizeOf(manager, id)
    val views = RemoteViews(context.packageName, layoutOf(size))
    val open = PendingIntent.getActivity(
      context, 0,
      Intent(context, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
      PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
    )
    views.setOnClickPendingIntent(R.id.widget_header, open)
    heading(context, views, size, data)
    if (size == WidgetLogic.Size.SMALL) return views

    // The next half hour passes: a start is computed whenever the widget is drawn,
    // which happens at least every 30 minutes.
    val add = Intent(context, MainActivity::class.java).setAction(Intent.ACTION_VIEW)
      .setData(Uri.parse("kaboome://event?begin=${WidgetLogic.nextHalfHour(System.currentTimeMillis())}"))
      .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
    views.setOnClickPendingIntent(
      R.id.widget_add,
      PendingIntent.getActivity(context, 3, add, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT),
    )
    // Rows fill in what to check or which event to show; the template must be mutable for that.
    val tap = PendingIntent.getActivity(
      context, 1,
      Intent(context, WidgetTapActivity::class.java)
        .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_NO_ANIMATION),
      PendingIntent.FLAG_MUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
    )
    fun list(name: String, view: Int, empty: Int) {
      val service = Intent(context, KaboomeWidgetService::class.java).apply {
        putExtra(AppWidgetManager.EXTRA_APPWIDGET_ID, id)
        putExtra(EXTRA_LIST, name)
        this.data = Uri.parse(toUri(Intent.URI_INTENT_SCHEME))
      }
      views.setRemoteAdapter(view, service)
      views.setEmptyView(view, empty)
      views.setPendingIntentTemplate(view, tap)
      views.setOnClickPendingIntent(empty, open)
    }
    list(LIST_AGENDA, R.id.widget_list, R.id.widget_empty)
    if (size == WidgetLogic.Size.MEDIUM) return views

    list(LIST_TASKS, R.id.widget_tasks, R.id.widget_tasks_empty)
    // The task list only where there is room for two columns.
    val width = widthOf(manager, id)
    views.setViewVisibility(R.id.widget_tasks_box, if (width == 0 || width >= SPLIT_MIN_DP) View.VISIBLE else View.GONE)
    val sync = PendingIntent.getActivity(
      context, 2,
      Intent(context, WidgetSyncActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_NO_ANIMATION),
      PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
    )
    views.setOnClickPendingIntent(R.id.widget_refresh, sync)
    for ((i, day) in DAYS.withIndex()) {
      val go = Intent(context, KaboomeWidget::class.java).setAction(ACTION_DAY)
        .putExtra(AppWidgetManager.EXTRA_APPWIDGET_ID, id).putExtra(EXTRA_OFFSET, i)
      // One request code per widget and day, or they would share one intent.
      views.setOnClickPendingIntent(day, PendingIntent.getBroadcast(context, 100 + id * DAYS.size + i, go, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT))
    }
    return views
  }

  override fun onAppWidgetOptionsChanged(context: Context, manager: AppWidgetManager, id: Int, options: Bundle) {
    onUpdate(context, manager, intArrayOf(id))
  }

  override fun onReceive(context: Context, intent: Intent) {
    if (intent.action == ACTION_DAY) {
      val id = intent.getIntExtra(AppWidgetManager.EXTRA_APPWIDGET_ID, AppWidgetManager.INVALID_APPWIDGET_ID)
      if (id == AppWidgetManager.INVALID_APPWIDGET_ID) return
      val rows = data(context).optJSONArray(LIST_AGENDA) ?: return
      val headings = (0 until rows.length()).map { rows.optJSONObject(it)?.optString("date")?.ifEmpty { null } }
      val row = WidgetLogic.rowOf(WidgetLogic.dayKey(System.currentTimeMillis(), intent.getIntExtra(EXTRA_OFFSET, 0)), headings)
      val views = RemoteViews(context.packageName, R.layout.widget_kaboome)
      views.setScrollPosition(R.id.widget_list, row)
      AppWidgetManager.getInstance(context).partiallyUpdateAppWidget(id, views)
      return
    }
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
    /** A day of the week strip was tapped: `EXTRA_OFFSET` days from today. */
    const val ACTION_DAY = "dev.kaboome.desktop.WIDGET_DAY"
    const val EXTRA_OFFSET = "offset"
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

    private val DAYS = listOf(R.id.widget_day_0, R.id.widget_day_1, R.id.widget_day_2, R.id.widget_day_3, R.id.widget_day_4, R.id.widget_day_5, R.id.widget_day_6)
    private val DAY_NAMES = listOf(R.id.widget_day_0_name, R.id.widget_day_1_name, R.id.widget_day_2_name, R.id.widget_day_3_name, R.id.widget_day_4_name, R.id.widget_day_5_name, R.id.widget_day_6_name)
    private val DAY_NUMBERS = listOf(R.id.widget_day_0_number, R.id.widget_day_1_number, R.id.widget_day_2_number, R.id.widget_day_3_number, R.id.widget_day_4_number, R.id.widget_day_5_number, R.id.widget_day_6_number)
    val ROW_BACKGROUNDS = listOf(R.drawable.widget_row_0, R.drawable.widget_row_1, R.drawable.widget_row_2, R.drawable.widget_row_3, R.drawable.widget_row_4, R.drawable.widget_row_5, R.drawable.widget_row_6, R.drawable.widget_row_7)
    val ROW_INKS = listOf(R.color.widget_ink_0, R.color.widget_ink_1, R.color.widget_ink_2, R.color.widget_ink_3, R.color.widget_ink_4, R.color.widget_ink_5, R.color.widget_ink_6, R.color.widget_ink_7)

    /** Phones in portrait report their width as the minimum and their height as the maximum. */
    private fun widthOf(manager: AppWidgetManager, id: Int) =
      manager.getAppWidgetOptions(id).getInt(AppWidgetManager.OPTION_APPWIDGET_MIN_WIDTH, 0)

    private fun sizeOf(manager: AppWidgetManager, id: Int) =
      WidgetLogic.size(widthOf(manager, id), manager.getAppWidgetOptions(id).getInt(AppWidgetManager.OPTION_APPWIDGET_MAX_HEIGHT, 0))

    private fun layoutOf(size: WidgetLogic.Size) = when (size) {
      WidgetLogic.Size.SMALL -> R.layout.widget_small
      WidgetLogic.Size.MEDIUM -> R.layout.widget_medium
      WidgetLogic.Size.LARGE -> R.layout.widget_kaboome
    }

    private fun data(context: Context): JSONObject =
      try { JSONObject(file(context).readText()) } catch (_: Exception) { JSONObject() }

    /**
     * Text of an entry in its calendar's own hue. The launcher resolves the colour,
     * so it follows a switch to dark; before Android 12 the neutral one of the
     * layout stays, as a colour set from here would not.
     */
    fun ink(views: RemoteViews, view: Int, color: Int) {
      if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) views.setColor(view, "setTextColor", color)
    }

    /** Everything but the lists and the taps: dates, the time of the last update, what comes next. */
    private fun heading(context: Context, views: RemoteViews, size: WidgetLogic.Size, data: JSONObject) {
      val now = Calendar.getInstance()
      val locale = Locale.getDefault()
      if (size == WidgetLogic.Size.LARGE) {
        views.setTextViewText(R.id.widget_header, SimpleDateFormat("LLLL", locale).format(now.time))
        views.setTextViewText(R.id.widget_updated, data.optString("updated"))
        for (i in DAYS.indices) {
          val day = (now.clone() as Calendar).apply { add(Calendar.DAY_OF_MONTH, i) }
          views.setTextViewText(DAY_NAMES[i], SimpleDateFormat("EEE", locale).format(day.time).take(2))
          views.setTextViewText(DAY_NUMBERS[i], day.get(Calendar.DAY_OF_MONTH).toString())
          views.setContentDescription(DAYS[i], DateFormat.getDateInstance(DateFormat.FULL, locale).format(day.time))
        }
        return
      }
      views.setTextViewText(R.id.widget_weekday, SimpleDateFormat("EEEE", locale).format(now.time))
      views.setTextViewText(R.id.widget_day, now.get(Calendar.DAY_OF_MONTH).toString())
      if (size == WidgetLogic.Size.SMALL) next(views, data)
    }

    /** The first entry of the agenda, with its day unless that is today. */
    private fun next(views: RemoteViews, data: JSONObject) {
      val rows = data.optJSONArray(LIST_AGENDA)
      var day = ""
      val today = WidgetLogic.dayKey(System.currentTimeMillis(), 0)
      for (i in 0 until (rows?.length() ?: 0)) {
        val r = rows!!.optJSONObject(i) ?: continue
        val kind = r.optString("kind")
        if (kind == "day") day = if (r.optString("date") == today) "" else r.optString("text")
        if (kind != "item" && kind != "running" || r.optBoolean("done")) continue
        val focus = r.optBoolean("task") || kind == "running"
        val slot = WidgetLogic.slot(r.optString("color"))
        views.setViewVisibility(R.id.widget_next, View.VISIBLE)
        views.setInt(R.id.widget_next, "setBackgroundResource", if (focus) R.drawable.widget_row_focus else ROW_BACKGROUNDS[slot])
        for (v in listOf(R.id.widget_next_title, R.id.widget_next_time)) ink(views, v, if (focus) R.color.widget_on_accent_soft else ROW_INKS[slot])
        views.setTextViewText(R.id.widget_next_title, r.optString("text").removePrefix("▶ "))
        views.setTextViewText(R.id.widget_next_time, listOf(day, r.optString("time")).filter { it.isNotEmpty() }.joinToString(", "))
        return
      }
      views.setViewVisibility(R.id.widget_next, View.GONE)
    }

    fun file(context: Context): File = File(context.dataDir, "widget.json")

    /** The details of the agenda's events, by UID (habits.rs, `WidgetDetail`). */
    fun details(context: Context): File = File(context.dataDir, "widget-details.json")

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
      val data = data(context)
      for (id in ids) {
        val size = sizeOf(manager, id)
        // A partial update must name the layout that is shown.
        val views = RemoteViews(context.packageName, layoutOf(size))
        heading(context, views, size, data)
        manager.partiallyUpdateAppWidget(id, views)
      }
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
