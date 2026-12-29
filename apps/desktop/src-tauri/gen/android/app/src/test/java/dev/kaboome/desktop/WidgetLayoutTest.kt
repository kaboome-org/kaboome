package dev.kaboome.desktop

import java.io.File
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/** The launcher draws a widget and refuses any view that is not made for it: the whole widget then only says so. */
class WidgetLayoutTest {
  private val allowed = setOf("FrameLayout", "LinearLayout", "RelativeLayout", "GridLayout", "TextView", "ImageView", "ImageButton", "Button", "ProgressBar", "ListView", "GridView", "ViewFlipper", "Chronometer")

  @Test
  fun widget_layouts_only_use_views_a_launcher_can_draw() {
    val layouts = File("src/main/res/layout").listFiles { f -> f.name.startsWith("widget_") }.orEmpty()
    assertTrue("run from the app module", layouts.size >= 5)
    for (f in layouts) {
      val used = Regex("<([A-Za-z.]+)[\\s>]").findAll(f.readText().replace(Regex("<!--.*?-->", RegexOption.DOT_MATCHES_ALL), "")).map { it.groupValues[1] }.toSet()
      assertEquals(f.name, emptySet<String>(), used - allowed)
    }
  }
}
