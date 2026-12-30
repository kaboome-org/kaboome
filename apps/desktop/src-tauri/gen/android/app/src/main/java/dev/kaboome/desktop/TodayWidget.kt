package dev.kaboome.desktop

import android.appwidget.AppWidgetManager
import android.appwidget.AppWidgetProvider
import android.content.ComponentName
import android.content.Context
import android.os.Bundle
import android.view.View
import android.widget.RemoteViews
import org.json.JSONObject

/**
 * Home screen widget with what is up today and still open: the tasks committed to
 * today and the habits, those with a time at that time, the rest on top. The app
 * writes them in this order to `widget.json` (habits.rs, `widget_today`). Rows,
 * taps and check marks are those of the calendar widget (see KaboomeWidget).
 */
class TodayWidget : AppWidgetProvider() {
  override fun onUpdate(context: Context, manager: AppWidgetManager, ids: IntArray) {
    val data = KaboomeWidget.data(context)
    for (id in ids) manager.updateAppWidget(id, draw(context, manager, id, data))
    manager.notifyAppWidgetViewDataChanged(ids, R.id.today_list)
  }

  override fun onAppWidgetOptionsChanged(context: Context, manager: AppWidgetManager, id: Int, options: Bundle) {
    onUpdate(context, manager, intArrayOf(id))
  }

  private fun draw(context: Context, manager: AppWidgetManager, id: Int, data: JSONObject): RemoteViews {
    val views = RemoteViews(context.packageName, R.layout.widget_today)
    val narrow = KaboomeWidget.sizeOf(manager, id) == WidgetLogic.Size.SMALL
    for (v in listOf(R.id.today_updated, R.id.today_refresh)) views.setViewVisibility(v, if (narrow) View.GONE else View.VISIBLE)
    views.setTextViewText(R.id.today_updated, data.optString("updated"))
    views.setOnClickPendingIntent(R.id.today_header, KaboomeWidget.open(context))
    views.setOnClickPendingIntent(R.id.today_refresh, KaboomeWidget.sync(context))
    KaboomeWidget.list(context, views, id, KaboomeWidget.LIST_TODAY, R.id.today_list, R.id.today_empty)
    return views
  }

  companion object {
    private fun ids(context: Context, manager: AppWidgetManager) =
      manager.getAppWidgetIds(ComponentName(context, TodayWidget::class.java))

    /** Like `KaboomeWidget.update`: the list keeps where it was scrolled to. */
    fun update(context: Context, rowsChanged: Boolean) {
      val manager = AppWidgetManager.getInstance(context)
      val ids = ids(context, manager)
      if (ids.isEmpty()) return
      val views = RemoteViews(context.packageName, R.layout.widget_today)
      views.setTextViewText(R.id.today_updated, KaboomeWidget.data(context).optString("updated"))
      manager.partiallyUpdateAppWidget(ids, views)
      if (rowsChanged) manager.notifyAppWidgetViewDataChanged(ids, R.id.today_list)
    }

    fun refresh(context: Context) {
      val manager = AppWidgetManager.getInstance(context)
      val ids = ids(context, manager)
      if (ids.isNotEmpty()) TodayWidget().onUpdate(context, manager, ids)
    }
  }
}
