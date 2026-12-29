package dev.kaboome.desktop

import java.util.Calendar
import java.util.GregorianCalendar
import java.util.Locale
import org.junit.Assert.assertEquals
import org.junit.Test

class WidgetLogicTest {
  @Test
  fun the_size_decides_the_layout() {
    assertEquals(WidgetLogic.Size.SMALL, WidgetLogic.size(172, 172))
    assertEquals(WidgetLogic.Size.MEDIUM, WidgetLogic.size(358, 172))
    assertEquals(WidgetLogic.Size.LARGE, WidgetLogic.size(358, 344))
    // Tall and narrow still has no room for a list beside the date.
    assertEquals(WidgetLogic.Size.SMALL, WidgetLogic.size(172, 344))
    // Launchers that report nothing get the full widget, as before.
    assertEquals(WidgetLogic.Size.LARGE, WidgetLogic.size(0, 0))
  }

  @Test
  fun the_address_of_a_sender_comes_before_a_name_anyone_can_choose() {
    assertEquals("jane@example.org · Doe, Jane", WidgetLogic.senderFull("\"Doe, Jane\" <jane@example.org>"))
    assertEquals("x@evil.example · boss@example.org", WidgetLogic.senderFull("\"boss@example.org\" <x@evil.example>"))
    assertEquals("x@evil.example · Boss", WidgetLogic.senderFull("Boss <boss@example.org> <x@evil.example>"))
    assertEquals("jane@example.org", WidgetLogic.senderFull("jane@example.org"))
    assertEquals("jane@example.org", WidgetLogic.senderFull("<jane@example.org>"))
    assertEquals("", WidgetLogic.senderFull(""))
  }

  @Test
  fun the_key_of_a_day_has_plain_digits_in_every_language() {
    val before = Locale.getDefault()
    try {
      Locale.setDefault(Locale.forLanguageTag("ar-EG-u-nu-arab"))
      assertEquals("2027-03-10", WidgetLogic.dayKey(GregorianCalendar(2027, Calendar.MARCH, 10, 12, 0).timeInMillis, 0))
    } finally {
      Locale.setDefault(before)
    }
  }

  @Test
  fun calendar_colours_map_to_their_row() {
    assertEquals(0, WidgetLogic.slot("#2b7de0"))
    assertEquals(7, WidgetLogic.slot("#178A99"))
    // Written by an older version of the app, until it runs once.
    assertEquals(0, WidgetLogic.slot("#039be5"))
    assertEquals(0, WidgetLogic.slot(""))
  }

  @Test
  fun a_day_scrolls_to_its_heading_or_the_next_one() {
    val rows = listOf(null, null, "2027-03-10", null, "2027-03-12", null, null)
    assertEquals(2, WidgetLogic.rowOf("2027-03-10", rows))
    assertEquals(4, WidgetLogic.rowOf("2027-03-11", rows))
    assertEquals(6, WidgetLogic.rowOf("2027-03-13", rows))
    assertEquals(0, WidgetLogic.rowOf("2027-03-13", emptyList()))
  }

  @Test
  fun days_are_counted_in_local_time_over_the_year() {
    val eve = GregorianCalendar(2027, Calendar.DECEMBER, 31, 23, 30).timeInMillis
    assertEquals("2027-12-31", WidgetLogic.dayKey(eve, 0))
    assertEquals("2028-01-01", WidgetLogic.dayKey(eve, 1))
  }

  @Test
  fun a_sender_shows_with_name_and_initials() {
    assertEquals("Doe, Jane", WidgetLogic.senderName("\"Doe, Jane\" <jane@example.org>"))
    assertEquals("jane@example.org", WidgetLogic.senderName("<jane@example.org>"))
    assertEquals("jane@example.org", WidgetLogic.senderName("jane@example.org"))
    assertEquals("", WidgetLogic.senderName(""))
    assertEquals("DJ", WidgetLogic.initials("Doe, Jane"))
    assertEquals("ÄB", WidgetLogic.initials("ärzte Berlin GmbH"))
    assertEquals("JE", WidgetLogic.initials("jane@example.org"))
    assertEquals("", WidgetLogic.initials("—"))
    assertEquals(WidgetLogic.avatarSlot("Jane"), WidgetLogic.avatarSlot("jane"))
  }

  @Test
  fun a_new_event_starts_at_the_next_half_hour() {
    val at = { h: Int, m: Int -> GregorianCalendar(2027, Calendar.MARCH, 10, h, m).timeInMillis }
    assertEquals(at(13, 30), WidgetLogic.nextHalfHour(at(13, 20)))
    assertEquals(at(14, 0), WidgetLogic.nextHalfHour(at(13, 30)))
  }
}
