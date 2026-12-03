package dev.kaboome.desktop

import android.app.Activity
import android.content.Intent
import android.os.Bundle
import org.json.JSONObject
import java.io.File

/**
 * The widget's ⟳ button. Asks the app for a sync (queued like a check mark,
 * see KaboomeWidget). If Kaboome is running in the background it syncs within
 * seconds and nothing opens; otherwise Kaboome is opened, which takes the
 * request over as it starts. Shows no window of its own.
 */
class WidgetSyncActivity : Activity() {
  override fun onCreate(savedInstanceState: Bundle?) {
    super.onCreate(savedInstanceState)
    synchronized(KaboomeWidget) {
      File(dataDir, "widget-actions.jsonl").appendText(
        JSONObject().put("op", "sync").put("uid", "").put("at", System.currentTimeMillis()).toString() + "\n",
      )
      try {
        val data = JSONObject(KaboomeWidget.file(this).readText())
        data.put("updated", "…")
        val tmp = File(dataDir, ".widget.json.widget")
        tmp.writeText(data.toString())
        tmp.renameTo(KaboomeWidget.file(this))
      } catch (_: Exception) {
      }
    }
    KaboomeWidget.refresh(this)
    if (!MainActivity.alive) {
      startActivity(Intent(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
    }
    finish()
    overridePendingTransition(0, 0)
  }
}
