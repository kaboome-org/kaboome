package dev.kaboome.desktop

import android.os.Bundle
import androidx.activity.enableEdgeToEdge

class MainActivity : TauriActivity() {
  companion object {
    /** Kaboome (and with it its Rust side) runs in this process. */
    @Volatile var alive = false
  }

  override fun onCreate(savedInstanceState: Bundle?) {
    enableEdgeToEdge()
    super.onCreate(savedInstanceState)
    alive = true
  }

  override fun onDestroy() {
    alive = false
    super.onDestroy()
  }

  // Leaving the app: the home screen widget shows the latest agenda.
  override fun onStop() {
    super.onStop()
    KaboomeWidget.refresh(this)
  }
}
