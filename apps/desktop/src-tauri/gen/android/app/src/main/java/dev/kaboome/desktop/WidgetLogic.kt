package dev.kaboome.desktop

import java.util.Calendar
import java.util.Locale

/** What the Kaboome widget decides without Android, so it can be tested on the JVM. */
object WidgetLogic {
  enum class Size { SMALL, MEDIUM, LARGE }

  /** Below this width (dp) there is no room for a list beside the date. */
  private const val MEDIUM_MIN_WIDTH = 230
  /** Below this height (dp) the week strip would leave no room for the agenda. */
  private const val LARGE_MIN_HEIGHT = 200

  /** The layout for a widget of `width` x `height` dp; 0: the launcher does not say. */
  fun size(width: Int, height: Int): Size = when {
    width in 1 until MEDIUM_MIN_WIDTH -> Size.SMALL
    height in 1 until LARGE_MIN_HEIGHT -> Size.MEDIUM
    else -> Size.LARGE
  }

  /** The calendar colours, in the order of `account_color` (habits.rs). */
  private val COLORS = listOf("#2b7de0", "#d9592f", "#2b8f63", "#8659d0", "#cc4585", "#6b7285", "#a57a10", "#178a99")

  /** Which of the eight row colours a calendar's colour stands for. */
  fun slot(color: String): Int = COLORS.indexOf(color.lowercase()).coerceAtLeast(0)

  /** `YYYY-MM-DD` of the day `offset` days after the one `now` lies in. */
  fun dayKey(now: Long, offset: Int): String {
    val c = Calendar.getInstance().apply {
      timeInMillis = now
      add(Calendar.DAY_OF_MONTH, offset)
    }
    // The key is for comparing, so always with the digits of widget.json.
    return "%04d-%02d-%02d".format(Locale.ROOT, c.get(Calendar.YEAR), c.get(Calendar.MONTH) + 1, c.get(Calendar.DAY_OF_MONTH))
  }

  /** The row to scroll to for a day: its heading, else that of the next day with entries, else the end. */
  fun rowOf(day: String, headings: List<String?>): Int {
    val i = headings.indexOfFirst { it != null && it >= day }
    return if (i >= 0) i else (headings.size - 1).coerceAtLeast(0)
  }

  /** A new event starts at the next half hour. */
  fun nextHalfHour(now: Long): Long = (now / HALF_HOUR + 1) * HALF_HOUR

  /** `"Doe, Jane" <jane@example.org>` → `Doe, Jane`; without a name the address. */
  fun senderName(from: String): String {
    val name = from.substringBefore('<').trim().trim('"').trim()
    return name.ifEmpty { from.substringAfter('<').substringBefore('>').trim() }
  }

  /**
   * Who an invitation is from, for deciding about it: the address first, since anyone can choose
   * the name, and a long one must not push the address out of sight.
   */
  fun senderFull(from: String): String {
    val name = senderName(from)
    val address = if ('<' in from) from.substringAfterLast('<').substringBefore('>').trim() else name
    return if (address.isEmpty() || address == name) name else "$address · $name"
  }

  /** Up to two letters for the circle beside a mail. */
  fun initials(name: String): String {
    val words = name.split(' ', ',', '.', '@', '-', '_').filter { it.firstOrNull()?.isLetterOrDigit() == true }
    return words.take(2).joinToString("") { String(Character.toChars(it.codePointAt(0))).uppercase() }
  }

  /** The same colour for the same sender every time. */
  fun avatarSlot(name: String): Int = Math.floorMod(name.lowercase().hashCode(), COLORS.size)

  private const val HALF_HOUR = 1_800_000L
}
