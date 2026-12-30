package dev.kaboome.desktop

import java.io.File
import javax.xml.parsers.DocumentBuilderFactory
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.w3c.dom.Element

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

  /** The large calendar widget and Today are a header and a list: nothing above or beside the list takes its room. */
  @Test
  fun the_lists_have_the_full_width() {
    for (name in listOf("widget_kaboome", "widget_today")) {
      val android = "http://schemas.android.com/apk/res/android"
      val factory = DocumentBuilderFactory.newInstance().apply { isNamespaceAware = true }
      val root = factory.newDocumentBuilder().parse(File("src/main/res/layout/$name.xml")).documentElement
      val lists = root.getElementsByTagName("ListView")
      assertEquals(name, 1, lists.length)
      val box = lists.item(0).parentNode as Element
      for (e in listOf(lists.item(0) as Element, box)) assertEquals(name, "match_parent", e.getAttributeNS(android, "layout_width"))
      assertEquals(name, "vertical", root.getAttributeNS(android, "orientation"))
      assertEquals("the list sits right in $name", root, box.parentNode)
      val parts = (0 until root.childNodes.length).map { root.childNodes.item(it) }.filterIsInstance<Element>()
      assertEquals("only the header is above it in $name", 2, parts.size)
    }
  }
}
