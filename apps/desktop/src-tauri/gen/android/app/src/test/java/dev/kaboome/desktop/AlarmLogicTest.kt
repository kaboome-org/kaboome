package dev.kaboome.desktop

import org.junit.Assert.assertEquals
import org.junit.Test

class AlarmLogicTest {
  @Test
  fun a_new_alarm_starts_ringing() {
    assertEquals(AlarmLogic.Step.RING, AlarmLogic.next(ring = 1, lastRing = -1, playing = false))
  }

  @Test
  fun a_ringing_alarm_never_stops_by_itself() {
    // Round after round with the same alarm: it only gets louder, however long it rings.
    repeat(1000) { assertEquals(AlarmLogic.Step.LOUDER, AlarmLogic.next(ring = 3, lastRing = 3, playing = true)) }
  }

  @Test
  fun new_content_while_ringing_updates_without_restarting_the_sound() {
    assertEquals(AlarmLogic.Step.UPDATE, AlarmLogic.next(ring = 4, lastRing = 3, playing = true))
  }

  @Test
  fun silenced_stays_quiet_until_the_app_rings_again() {
    assertEquals(AlarmLogic.Step.NOTHING, AlarmLogic.next(ring = 3, lastRing = 3, playing = false))
    assertEquals(AlarmLogic.Step.RING, AlarmLogic.next(ring = 4, lastRing = 3, playing = false))
  }

  @Test
  fun the_volume_grows_to_full_within_half_a_minute() {
    assertEquals(0.15f, AlarmLogic.volume(0), 0.001f)
    assertEquals(0.65f, AlarmLogic.volume(15_000), 0.001f)
    assertEquals(1f, AlarmLogic.volume(30_000), 0.001f)
    assertEquals(1f, AlarmLogic.volume(10 * 60_000), 0.001f)
    assertEquals(0.15f, AlarmLogic.volume(-5), 0.001f)
  }

  @Test
  fun the_body_has_one_line_per_alert() {
    assertEquals(
      "Health: Water: nothing for 1 h 30 min\nDentist: starts in 1 min",
      AlarmLogic.body(listOf("Health" to "Water: nothing for 1 h 30 min", "Dentist" to "starts in 1 min")),
    )
    assertEquals("", AlarmLogic.body(emptyList()))
  }
}
