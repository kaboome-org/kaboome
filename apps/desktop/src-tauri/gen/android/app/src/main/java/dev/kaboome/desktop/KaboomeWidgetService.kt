package dev.kaboome.desktop

import android.content.Context
import android.content.Intent
import android.graphics.Color
import android.view.View
import android.widget.RemoteViews
import android.widget.RemoteViewsService
import org.json.JSONObject

/** The rows of the Kaboome widget, from `widget.json` (see KaboomeWidget). */
class KaboomeWidgetService : RemoteViewsService() {
  override fun onGetViewFactory(intent: Intent): RemoteViewsFactory =
    Rows(applicationContext, intent.getStringExtra(KaboomeWidget.EXTRA_LIST) ?: KaboomeWidget.LIST_AGENDA)

  /** One of the widget's lists (`list`: the array in `widget.json`). */
  private class Rows(private val context: Context, private val list: String) : RemoteViewsFactory {
    private var rows: List<JSONObject> = emptyList()

    override fun onCreate() {}
    override fun onDestroy() {}
    override fun getCount() = rows.size
    override fun getLoadingView(): RemoteViews? = null
    override fun getViewTypeCount() = 2
    override fun getItemId(position: Int) = position.toLong()
    override fun hasStableIds() = false

    override fun onDataSetChanged() {
      rows = try {
        val arr = JSONObject(KaboomeWidget.file(context).readText()).optJSONArray(list)
        if (arr == null) emptyList() else (0 until arr.length()).map { arr.getJSONObject(it) }
      } catch (_: Exception) {
        emptyList()
      }
    }

    /** The heading of the day a row is listed under. */
    private fun dayOf(position: Int): String {
      for (i in position downTo 0) {
        val r = rows.getOrNull(i) ?: continue
        if (r.optString("kind") == "day") return r.optString("text")
      }
      return ""
    }

    override fun getViewAt(position: Int): RemoteViews {
      val r = rows.getOrNull(position) ?: return RemoteViews(context.packageName, R.layout.widget_day)
      val kind = r.optString("kind")
      if (kind == "day") {
        return RemoteViews(context.packageName, R.layout.widget_day).apply { setTextViewText(R.id.day_text, r.optString("text")) }
      }
      val done = r.optBoolean("done")
      val target = r.optInt("target", 1)
      return RemoteViews(context.packageName, R.layout.widget_item).apply {
        setTextViewText(R.id.item_title, r.optString("text"))
        setTextViewText(R.id.item_time, r.optString("time"))
        setViewVisibility(R.id.item_time, if (r.optString("time").isEmpty()) View.GONE else View.VISIBLE)
        val color = try { Color.parseColor(r.optString("color")) } catch (_: Exception) { Color.parseColor("#4F3BE8") }
        setInt(R.id.item_bar, "setBackgroundColor", color)
        // Lines of the running task sit indented under it; task blocks are lighter.
        setViewPadding(R.id.item_row, if (kind == "line") 28 else 0, 4, 0, 4)
        val light = r.optBoolean("task") || done
        setTextColor(R.id.item_title, if (light) Color.parseColor("#C9C5E6") else Color.WHITE)
        val check = r.optJSONObject("check")
        if (check == null) {
          setViewVisibility(R.id.item_check, View.GONE)
        } else {
          setViewVisibility(R.id.item_check, View.VISIBLE)
          setTextViewText(R.id.item_check, when {
            kind == "line" && target > 1 && !done -> "＋"
            done -> "☑"
            else -> "☐"
          })
          setOnClickFillInIntent(
            R.id.item_check,
            Intent()
              .putExtra(KaboomeWidget.EXTRA_ACTION, check.toString())
              .putExtra(KaboomeWidget.EXTRA_ROW, position)
              .putExtra(KaboomeWidget.EXTRA_LIST, list),
          )
        }
        if (kind == "running") setTextViewText(R.id.item_title, r.optString("text"))
        // The rest of the row shows the event's details. Every row sets it: the
        // list reuses its views, and an old fill-in would otherwise stay.
        val tap = Intent()
        val detail = r.optString("detail")
        if (detail.isNotEmpty()) {
          tap.putExtra(KaboomeWidget.EXTRA_DETAIL, detail)
            .putExtra(KaboomeWidget.EXTRA_TITLE, r.optString("text"))
            .putExtra(KaboomeWidget.EXTRA_TIME, r.optString("time"))
            .putExtra(KaboomeWidget.EXTRA_DAY, dayOf(position))
        }
        setOnClickFillInIntent(R.id.item_row, tap)
      }
    }
  }
}
