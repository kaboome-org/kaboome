package dev.kaboome.desktop

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class EventLogicTest {
  @Test
  fun join_opens_fifteen_minutes_before_start_and_closes_at_end() {
    val start = 2_000_000L
    val end = start + 60_000
    assertFalse(EventLogic.joinSoon(start, end, start - 900_001))
    assertTrue(EventLogic.joinSoon(start, end, start - 900_000))
    assertTrue(EventLogic.joinSoon(start, end, end - 1))
    assertFalse(EventLogic.joinSoon(start, end, end))
    assertFalse(EventLogic.joinSoon(0, 0, start))
  }

  @Test
  fun only_https_meeting_links_are_opened() {
    assertEquals("https://meet.google.com/abc-defg-hij", EventLogic.meetingLink("https://meet.google.com/abc-defg-hij"))
    assertEquals("https://us02web.zoom.us/j/123?pwd=x", EventLogic.meetingLink(" https://us02web.zoom.us/j/123?pwd=x "))
    for (bad in listOf("http://meet.google.com/x", "javascript:alert(1)", "intent://x#Intent;end", "https:///nohost", "", "file:///sdcard/x")) {
      assertNull(bad, EventLogic.meetingLink(bad))
    }
  }

  @Test
  fun html_notes_are_told_from_plain_ones() {
    assertTrue(EventLogic.isHtml("Agenda:<br>1. <b>Budget</b>"))
    assertFalse(EventLogic.isHtml("a < b and c > d"))
    assertFalse(EventLogic.isHtml("Room 4"))
  }

  @Test
  fun only_item_links_open_the_app_at_the_event() {
    assertEquals("kaboome://open/0123456789abcdefghijklmnopqrstuv", EventLogic.appLink("kaboome://open/0123456789abcdefghijklmnopqrstuv"))
    assertNull(EventLogic.appLink(""))
    assertNull(EventLogic.appLink("kaboome://share?text=x"))
    assertNull(EventLogic.appLink("kaboome://open/0123456789abcdefghijklmnopqrstuv/../x"))
  }

  @Test
  fun replies_read_in_both_languages_and_unknown_ones_say_nothing() {
    assertEquals("✓" to "accepted", EventLogic.reply("ACCEPTED", de = false))
    assertEquals("?" to "vielleicht", EventLogic.reply("tentative", de = true))
    assertEquals("…" to "no reply", EventLogic.reply("NEEDS-ACTION", de = false))
    assertEquals("•" to null, EventLogic.reply("", de = true))
  }
}
