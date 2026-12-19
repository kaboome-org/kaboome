package dev.kaboome.desktop

/**
 * What KaboomeService does with `alarm.json`, without Android: kept apart so
 * it can be tested on the JVM (`src/test`).
 *
 * The app (habits.rs) counts `ring` up when the alarm should ring (new) or
 * when what it shows changed, and again every five minutes while nothing is
 * answered. Once ringing, the sound goes on until the app removes the file.
 */
object AlarmLogic {
  enum class Step {
    /** Start ringing: sound, vibration, notification and alarm screen. */
    RING,
    /** Already ringing: show the new content, the sound goes on (and keeps getting louder). */
    UPDATE,
    /** Still ringing as before: a bit louder. */
    LOUDER,
    /** Silenced, nothing new: quiet until the app rings again. */
    NOTHING,
  }

  /** `ring` from the file, the one handled last, and whether the sound plays. */
  fun next(ring: Long, lastRing: Long, playing: Boolean): Step = when {
    ring != lastRing && playing -> Step.UPDATE
    ring != lastRing -> Step.RING
    playing -> Step.LOUDER
    else -> Step.NOTHING
  }

  /** From a soft start to full volume within half a minute. */
  fun volume(sinceMs: Long): Float = (0.15f + sinceMs.coerceAtLeast(0) / 30_000f).coerceAtMost(1f)

  /** The text of the notification: one "title: text" line per alert. */
  fun body(lines: List<Pair<String, String>>): String = lines.joinToString("\n") { "${it.first}: ${it.second}" }
}
