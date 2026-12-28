package com.backmeupplz.meshtasticplus

import org.junit.Assert.*
import org.junit.Test

/** Same checks as the desktop app's radio.rs. */
class RadioTest {
    private fun lora(region: Long, preset: Long, slot: Long = 0) =
        Pb().uint(1, 1).uint(2, preset).uint(7, region).uint(8, 3).uint(9, 1).uint(10, 22).uint(11, slot)
    private fun bits(mhz: Float) = mhz.toRawBits().toLong() and 0xFFFFFFFFL
    private fun link(set: Pb) = "https://meshtastic.org/e/#" + java.util.Base64.getUrlEncoder().withoutPadding().encodeToString(set.build())
    private fun room(name: String) = Pb().bytes(2, ByteArray(32) { 7 }).str(3, name)

    /** An invite as the official apps make it: the group's rooms, the primary one first, with their module_settings. */
    private fun invite(rooms: List<String>, lora: Pb) = link(rooms.fold(Pb()) { set, r -> set.msg(1, room(r).msg(7, Pb())) }.msg(2, lora))

    private fun check(link: String, own: ByteArray, primary: String = "") = inviteRadio(link)?.let { mismatch(it, own, primary, "") }

    /** Switching puts the node where the group is, and changes nothing else. */
    private fun switched(link: String, own: ByteArray, primary: String = ""): Msg {
        val m = check(link, own, primary) as Mismatch.Settings
        val now = Msg(own + m.change.build())
        assertTrue(radio(now, primary, "")!!.hears(m.theirs))
        assertNull(check(link, own + m.change.build(), primary))
        assertEquals(listOf(1L, 3L, 1L, 22L), listOf(7, 8, 9, 10).map(now::long))
        return now
    }

    @Test fun frequencies() {
        for (f in firmware) {
            val r = radio(Msg(lora(f.region, f.preset, f.slot).build()), f.name, if (f.old) "2.7.26.54e0d8d" else "2.8.4")!!
            assertEquals("$f", f.want, r.slot)
            assertEquals("$f", f.mhz, r.mhz, 0.001)
        }
    }

    @Test fun whoHearsWhom() {
        val us = lora(1, 0).build()
        // The same settings, however they're said: the public room, no region, the slot written out.
        assertNull(check(invite(listOf(""), lora(1, 0)), us))
        assertNull(check(invite(listOf("", "Hiking"), lora(0, 0)), us))
        assertNull(check(invite(listOf("Berlin"), lora(1, 0, 20)), us))
        assertNull(check("https://meshtastic.org/e/#CgMSAQESBggBQANIAQ", us))
        // another preset: the public room's name follows it, so no slot is needed
        var now = switched(invite(listOf(""), lora(1, 4)), us)
        assertEquals(4L to 0L, now.long(2) to now.long(11))
        // another slot
        assertEquals(7L, switched(invite(listOf(""), lora(1, 0, 7)), us).long(11))
        // slot 0 and a primary room of its own, which this node adds as a side room: it needs the slot
        assertEquals(radio(Msg(us), "Berlin", "")!!.slot, switched(invite(listOf("Berlin"), lora(1, 0)), us).long(11))
        assertNull(check(invite(listOf("Berlin"), lora(1, 0)), us, "Berlin"))
        // back to the public frequency from a slot and an exact frequency
        now = switched(invite(listOf(""), lora(1, 0)), lora(1, 0, 7).fixed32(14, bits(915.5f)).build())
        assertEquals(0L to 0L, now.long(11) to now.long(14))
        // no radio settings, or rooms only
        assertNull(inviteRadio(invite(listOf("Berlin"), Pb())))
        assertNull(inviteRadio(link(Pb().msg(1, room("Berlin")))))
        assertNull(inviteRadio("nonsense"))
        val berlin = invite(listOf("Berlin"), lora(1, 4))
        assertNull(inviteRadio(berlin.replace("/e/#", "/e/?add=true#")))
        assertNull(inviteRadio("$berlin?add=true"))
        assertEquals(1, inviteRooms("$berlin?add=true").size)
        assertEquals(0, inviteRooms("https://meshtastic.org/e/#CgIKfw").size) // a room that ends too early
    }

    @Test fun exactAndCustom() {
        val us = lora(1, 0).build()
        val exact = { mhz: Float -> invite(listOf(""), lora(1, 0).fixed32(14, bits(mhz))) }
        assertNull(check(exact(906.875f), us)) // the public slot's frequency
        assertEquals(bits(915.5f), switched(exact(915.5f), us).long(14))
        assertFalse((check(exact(433.5f), us) as Mismatch.Settings).theirs.inBand)
        for (junk in listOf(Float.NaN, Float.POSITIVE_INFINITY, -1f, 5000f)) assertNull(check(exact(junk), us))
        val custom = Pb().uint(3, 125).uint(4, 9).uint(5, 8).uint(7, 1).uint(8, 3).uint(9, 1).uint(10, 22).uint(11, 30)
        val now = switched(invite(listOf("Berlin"), custom), us)
        assertEquals(listOf(0L, 125L, 9L, 8L, 30L), listOf(1, 3, 4, 5, 11).map(now::long))
        val odd = Pb().uint(2, -1).uint(3, 250).uint(4, 300).uint(5, 9000).uint(7, 1).uint(11, 30) // nothing odd gets to the node
        assertEquals(listOf(0L, 0L, 250L, 11L, 5L), listOf(1, 2, 3, 4, 5).map(switched(invite(listOf("Berlin"), odd), us)::long))
        assertEquals(250L, switched(invite(listOf("Berlin"), Pb().uint(4, 9).uint(7, 1)), us).long(3)) // unset: 250 kHz
        assertEquals(1L, switched(invite(listOf(""), lora(1, 0)), custom.build()).long(1)) // and back
        for (bad in listOf(lora(1, 2), lora(1, 99), lora(1, -1), lora(1, 10), lora(1, 13), Pb().uint(7, 1).uint(3, 100),
            Pb().uint(7, 1).uint(3, 800), Pb().uint(7, 1).uint(3, -5)))
            assertNull(check(invite(listOf(""), bad), us))
    }

    @Test fun regions() {
        val us = lora(1, 0).build()
        assertEquals(3L, (check(invite(listOf(""), lora(3, 0)), us) as Mismatch.Region).code)
        assertEquals(99L, (check(invite(listOf(""), lora(99, 0)), us) as Mismatch.Region).code) // one this app doesn't know
        assertNull(check(invite(listOf(""), lora(8, 0)), lora(12, 0).build())) // Taiwan and Thailand share a band
        assertNull(check(invite(listOf(""), lora(1, 0)), lora(0, 0).build())) // this node has no region yet
    }

    @Test fun oldFirmware() {
        val us = lora(1, 0).build()
        val on = { preset: Long, firmware: String -> mismatch(inviteRadio(invite(listOf(""), lora(1, preset)))!!, us, "", firmware) }
        assertEquals(9L, (on(9, "2.7.15.567b8ea") as Mismatch.Firmware).theirs.preset)
        assertEquals(16L, (on(16, "2.7.26.54e0d8d") as Mismatch.Firmware).theirs.preset)
        for ((preset, firmware) in listOf(8L to "2.7.15.567b8ea", 9L to "2.7.17.9058cce", 16L to "2.8.0.7239fe8", 16L to ""))
            assertTrue(firmware, on(preset, firmware) is Mismatch.Settings)
        // custom settings too: 41.7 kHz, SF5
        val custom = { khz: Long, sf: Long, firmware: String ->
            mismatch(inviteRadio(invite(listOf("Berlin"), Pb().uint(3, khz).uint(4, sf).uint(7, 1)))!!, us, "", firmware) is Mismatch.Firmware
        }
        assertEquals(listOf(true, false, true, false, false),
            listOf(custom(42, 9, "2.7.26"), custom(42, 9, "2.8.0"), custom(125, 5, "2.7.22"), custom(125, 5, "2.7.23"), custom(31, 9, "2.7.15")))
        // a slot past the band's last one: 52 slots of 500 kHz
        val past = Msg(lora(1, 8, 100).build())
        assertEquals(48L to 50L, radio(past, "", "2.7.26.54e0d8d")!!.slot to radio(past, "", "2.8.4.518d1da")!!.slot)
    }

    /** Mesh+ shares one room, often a side one: its name mustn't be taken for the primary room's. */
    @Test fun ownInvites() {
        val us = lora(1, 0).build()
        val own = { lora: ByteArray -> link(Pb().msg(1, room("Hiking")).bytes(2, lora)) }
        assertNull(check(own(us), us)) // up to 0.8.18
        assertNull(check(own(withSlot(us, "", "")), us))
        assertEquals(radio(Msg(us), "Berlin", "")!!.slot, switched(own(withSlot(us, "Berlin", "")), us).long(11))
        val exact = lora(1, 0).fixed32(14, bits(915.5f)).build()
        assertArrayEquals(exact, withSlot(exact, "", ""))
    }

    private data class Row(val region: Long, val preset: Long, val name: String, val slot: Long, val old: Boolean, val want: Long, val mhz: Double)

    /** From the firmware's own formula (RadioInterface.cpp, 2.7.26 for [Row.old] and 2.8.4). */
    private val firmware = listOf(
        Row(1, 0, "", 0, false, 20, 906.875),
        Row(1, 0, "Hiking", 0, false, 48, 913.875),
        Row(1, 0, "Привет", 0, false, 96, 925.875),
        Row(1, 8, "", 0, false, 50, 926.75),
        Row(1, 0, "", 7, false, 7, 903.625),
        Row(3, 0, "Hiking", 0, false, 1, 869.525),
        Row(3, 7, "Hiking", 0, false, 2, 869.5875),
        Row(6, 1, "", 0, false, 27, 918.3125),
        Row(9, 0, "Berlin", 0, false, 2, 869.075),
        Row(13, 0, "", 0, false, 26, 2420.7188),
        Row(13, 0, "", 0, true, 6, 2404.4688),
        Row(14, 0, "Hiking", 0, false, 1, 433.125),
        Row(14, 0, "Hiking", 0, true, 4, 433.875),
        Row(22, 4, "", 0, false, 6, 434.425),
        Row(22, 4, "", 0, true, 1, 433.175),
        Row(27, 14, "", 0, false, 26, 144.51),
        Row(29, 10, "", 0, false, 2, 866.2999),
        Row(32, 13, "", 0, false, 1, 869.4417),
        Row(35, 13, "Hiking", 0, false, 137, 433.65),
    )
}
