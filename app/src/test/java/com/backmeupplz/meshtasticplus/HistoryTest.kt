package com.backmeupplz.meshtasticplus

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class HistoryTest {
    private fun room(i: Int, name: String, vararg psk: Byte) = Room(i, name, psk, i == 0, ByteArray(0))

    @Test fun asksInTheFirstRoomServersAccept() {
        val default = room(0, "", 1)
        assertEquals(null, historyRoom(listOf(default, room(1, "LongFast", 1))))
        assertEquals(2, historyRoom(listOf(room(2, "Hikers", 9, 9), default, room(3, "Club", 1)))?.index)
        assertEquals(1, historyRoom(listOf(default, room(1, "Moscow", 1)))?.index) // default key, own name: allowed
    }

    @Test fun readsStoredMessages() {
        fun reply(rr: Long) = Pb().uint(1, rr).str(5, "hi").build() // StoreAndForward { rr, text }
        assertEquals("hi" to true, storedText(reply(8))?.let { it.first.decodeToString() to it.second }) // a DM to us
        assertEquals("hi" to false, storedText(reply(9))?.let { it.first.decodeToString() to it.second }) // a room's
        assertNull(storedText(Pb().uint(1, 6).msg(3, Pb().uint(1, 4)).build())) // ROUTER_HISTORY: just a count
        assertNull(storedText(byteArrayOf(0x2A, 0x7F))) // garbage
    }
}
