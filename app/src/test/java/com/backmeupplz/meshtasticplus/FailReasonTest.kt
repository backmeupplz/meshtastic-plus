package com.backmeupplz.meshtasticplus

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

/** Same checks as the iPhone app's FailReasonTests and the desktop app's `answers`. */
class FailReasonTest {
    private val room = Message(1, "", "hi", 0, mine = true, status = "…")
    private val dm = room.copy(peer = 7)

    private fun Message.after(error: Int, by: Long = 2, txOff: Boolean = false) = answered(error, by, txOff).let { it.status to it.error }

    @Test
    fun answers() {
        // Only the recipient's own node can say a DM got there; 2 is our node, reporting a relay.
        assertEquals("✓" to 0, dm.after(0))
        assertEquals("✓✓" to 0, dm.after(0, by = 7))
        assertEquals("✓✓" to 0, dm.copy(status = "✓").after(0, by = 7))
        assertEquals("✓✓" to 0, dm.copy(status = "✓✓").after(0))
        assertEquals("✓✓" to 0, dm.copy(status = "✓✓").after(5))
        assertEquals("✓" to 0, room.after(0, by = 7))
        assertEquals("✗" to 5, dm.after(5))
        assertEquals("✗" to TX_OFF, dm.after(5, txOff = true))
        assertEquals("✗" to TX_OFF, room.after(34, txOff = true))
        assertEquals("✗" to 9, dm.after(9, txOff = true))
        // A relayed room message stays relayed; a DM a relay confirmed can still be refused by the recipient's node.
        assertEquals("✓" to 0, room.copy(status = "✓").after(5))
        assertEquals("✗" to 35, dm.copy(status = "✓").after(35))
        assertEquals("✓" to 0, dm.copy(status = "✗", error = 5).after(0))
    }

    @Test
    fun reasons() {
        assertNull(failReason(0, dm = true)) // failed before the app kept reasons
        assertEquals(R.string.fail_no_answer, failReason(5, dm = true))
        assertEquals(R.string.fail_not_relayed, failReason(5, dm = false))
        assertEquals(R.string.fail_not_decrypted, failReason(6, dm = true))
        assertEquals(R.string.fail_code, failReason(6, dm = false))
        assertEquals(R.string.fail_code, failReason(99, dm = true))
    }
}
