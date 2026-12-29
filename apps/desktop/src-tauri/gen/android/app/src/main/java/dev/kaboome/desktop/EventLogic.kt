package dev.kaboome.desktop

import java.net.URI

/**
 * What EventActivity decides about an event from the widget, without Android:
 * kept apart so it can be tested on the JVM (`src/test`).
 */
object EventLogic {
  fun joinSoon(start: Long, end: Long, now: Long) =
    start > 0 && start <= now + 15 * 60_000 && now < end

  /** A meeting link that may be opened: https with a host, nothing else. */
  fun meetingLink(url: String): String? {
    val u = try { URI(url.trim()) } catch (_: Exception) { return null }
    if (!u.scheme.equals("https", ignoreCase = true) || u.host.isNullOrEmpty()) return null
    return u.toString()
  }

  /** Google gives notes as HTML, other calendars as plain text. */
  fun isHtml(notes: String): Boolean = Regex("<[a-zA-Z/][^>]*>").containsMatchIn(notes)

  /** Only Kaboome's own item links open the app at an event. */
  fun appLink(link: String): String? =
    link.takeIf { Regex("kaboome://open/[0-9a-v]{32}").matches(it) }

  /** A guest's reply as a mark and a word (iCalendar PARTSTAT); no word when unknown. */
  fun reply(status: String, de: Boolean): Pair<String, String?> = when (status.uppercase()) {
    "ACCEPTED" -> "✓" to (if (de) "zugesagt" else "accepted")
    "DECLINED" -> "✗" to (if (de) "abgesagt" else "declined")
    "TENTATIVE" -> "?" to (if (de) "vielleicht" else "maybe")
    "NEEDS-ACTION" -> "…" to (if (de) "keine Antwort" else "no reply")
    "DELEGATED" -> "→" to (if (de) "delegiert" else "delegated")
    else -> "•" to null
  }
}
