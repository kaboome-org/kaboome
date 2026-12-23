package dev.kaboome.desktop

import android.app.Activity
import android.content.Intent
import android.os.Bundle

/**
 * A tap on a widget row (the template of both lists, see KaboomeWidget): the
 * check box queues its check mark like before, the rest of an event's row
 * shows its details (EventActivity). Shows no window of its own.
 */
class WidgetTapActivity : Activity() {
  override fun onCreate(savedInstanceState: Bundle?) {
    super.onCreate(savedInstanceState)
    val action = intent.getStringExtra(KaboomeWidget.EXTRA_ACTION)
    val detail = intent.getStringExtra(KaboomeWidget.EXTRA_DETAIL)
    if (action != null) {
      val row = intent.getIntExtra(KaboomeWidget.EXTRA_ROW, -1)
      KaboomeWidget.queue(this, action, row, intent.getStringExtra(KaboomeWidget.EXTRA_LIST) ?: KaboomeWidget.LIST_AGENDA)
      KaboomeWidget.refresh(this)
    } else if (!detail.isNullOrEmpty()) {
      startActivity(
        Intent(this, EventActivity::class.java)
          .putExtra(KaboomeWidget.EXTRA_DETAIL, detail)
          .putExtra(KaboomeWidget.EXTRA_TITLE, intent.getStringExtra(KaboomeWidget.EXTRA_TITLE))
          .putExtra(KaboomeWidget.EXTRA_TIME, intent.getStringExtra(KaboomeWidget.EXTRA_TIME))
          .putExtra(KaboomeWidget.EXTRA_DAY, intent.getStringExtra(KaboomeWidget.EXTRA_DAY)),
      )
    }
    finish()
    @Suppress("DEPRECATION")
    overridePendingTransition(0, 0)
  }
}
