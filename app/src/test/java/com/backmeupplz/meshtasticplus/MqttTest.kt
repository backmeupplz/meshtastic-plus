package com.backmeupplz.meshtasticplus

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Test

class MqttTest {
    @Test fun wire() {
        // CONNECT, client id "a", no login, keepalive 60, clean session (MQTT 3.1.1 spec layout).
        val connect = byteArrayOf(0x10, 13, 0, 4, 'M'.code.toByte(), 'Q'.code.toByte(), 'T'.code.toByte(), 'T'.code.toByte(), 4, 2, 0, 60, 0, 1, 'a'.code.toByte())
        assertArrayEquals(connect, MqttWire.connect("a", "", "", 60))
        assertEquals(0xC2.toByte(), MqttWire.connect("a", "u", "p", 60)[9]) // username + password + clean session flags
        assertEquals(0xC2.toByte(), MqttWire.connect("a", "", "p", 60)[9]) // a password alone still sends a (blank) username
        // Remaining length over 127 takes two bytes.
        assertArrayEquals(byteArrayOf(0x30, 0xC8.toByte(), 1), MqttWire.packet(0x30, ByteArray(200)).copyOf(3))
        // A PUBLISH we send parses back into the same topic, payload and retain flag.
        val pub = MqttWire.publish("msh/RU/2/e/LongFast/!bd05ca66", byteArrayOf(1, 2, 3), true)
        val (topic, payload, retain) = MqttWire.parsePublish(pub[0].toInt() and 15, pub.copyOfRange(2, pub.size))
        assertEquals("msh/RU/2/e/LongFast/!bd05ca66", topic)
        assertArrayEquals(byteArrayOf(1, 2, 3), payload)
        assertEquals(true, retain)
        // SUBSCRIBE: packet id 1, each topic with QoS 0.
        assertArrayEquals(byteArrayOf(0x82.toByte(), 6, 0, 1, 0, 1, 't'.code.toByte(), 0), MqttWire.subscribe(1, listOf("t")))
    }

    @Test fun downlinkQueue() {
        // Past 200 waiting, the oldest goes; nothing is dropped below that.
        val q = ArrayDeque<Int>()
        (1..250).forEach { MqttWire.push(q, it) }
        assertEquals(200, q.size)
        assertEquals(51, q.first())
        assertEquals(250, q.last())
    }

    @Test fun proxyAfterEdit() {
        // Edits as the settings screen makes them (an edit equal to the saved value goes), then the rule.
        fun edits(hw: String, saved: Map<String, Long>, vararg steps: Pair<String, Long>): Map<String, Any> {
            val e = mutableMapOf<String, Any>()
            var auto = false
            for ((k, v) in steps) {
                if (v == (saved[k] ?: 0L)) e.remove(k) else e[k] = v
                auto = proxyAfterEdit(e, k, "wifi" in hw, "eth" in hw, auto) { s, f -> saved["$s/$f"] ?: 0L }
            }
            return e
        }
        // Wi-Fi switched off: switching MQTT on turns it on, on screen; the user can switch it off again.
        assertEquals(mapOf("101/1" to 1L, "101/9" to 1L), edits("wifi", emptyMap(), "101/1" to 1L))
        assertEquals(mapOf<String, Any>("101/1" to 1L), edits("wifi", emptyMap(), "101/1" to 1L, "101/9" to 0L))
        // Switching MQTT back off leaves nothing behind.
        assertEquals(emptyMap<String, Any>(), edits("wifi", emptyMap(), "101/1" to 1L, "101/1" to 0L))
        // Wi-Fi on: not needed, in either order.
        assertEquals(mapOf("101/1" to 1L, "4/1" to 1L), edits("wifi", emptyMap(), "101/1" to 1L, "4/1" to 1L))
        assertEquals(mapOf("101/1" to 1L, "4/1" to 1L), edits("wifi", emptyMap(), "4/1" to 1L, "101/1" to 1L))
        // MQTT on: Wi-Fi switched off turns it on; anything else (role, the Wi-Fi name) leaves the user's pick alone.
        val on = mapOf("101/1" to 1L, "4/1" to 1L)
        assertEquals(mapOf("4/1" to 0L, "101/9" to 1L), edits("wifi", on, "4/1" to 0L))
        assertEquals(mapOf("4/1" to 0L, "4/3" to 1L, "1/1" to 2L), edits("wifi", on, "4/1" to 0L, "101/9" to 0L, "4/3" to 1L, "1/1" to 2L))
        assertEquals(mapOf<String, Any>("4/6" to 1L), edits("eth", mapOf("101/1" to 1L, "101/9" to 1L), "4/6" to 1L)) // Ethernet on
        assertEquals(mapOf<String, Any>("101/1" to 1L), edits("wifi", mapOf("101/9" to 1L), "101/1" to 1L)) // already on as saved
        // Back to as saved, nothing left: MQTT off and on again on a node that reaches its server by itself (a Linux
        // host, Wi-Fi setting off), Wi-Fi on and off.
        assertEquals(emptyMap<String, Any>(), edits("wifi", mapOf("101/1" to 1L), "101/1" to 0L, "101/1" to 1L))
        assertEquals(emptyMap<String, Any>(), edits("wifi", mapOf("101/1" to 1L), "4/1" to 1L, "4/1" to 0L))
        assertEquals(mapOf<String, Any>("1/1" to 2L), edits("wifi", mapOf("101/1" to 1L), "1/1" to 2L))
        // The user's own pick stays through later MQTT, Wi-Fi and Ethernet switches that don't need the proxy.
        assertEquals(mapOf("101/9" to 1L, "4/1" to 1L), edits("wifi", mapOf("101/1" to 1L), "101/9" to 1L, "4/1" to 1L))
        assertEquals(mapOf<String, Any>("101/9" to 0L), edits("wifi", mapOf("101/1" to 1L, "4/1" to 1L, "101/9" to 1L),
            "101/9" to 0L, "101/1" to 0L, "101/1" to 1L))
        assertEquals(mapOf("101/9" to 1L, "4/6" to 1L), edits("eth", mapOf("101/1" to 1L), "101/9" to 1L, "4/6" to 1L))
        // A node that can't network: on with MQTT, even after a saved state the firmware refuses; a role edit doesn't touch it.
        assertEquals(mapOf("101/1" to 1L, "101/9" to 1L), edits("", emptyMap(), "101/1" to 1L))
        assertEquals(mapOf("101/2" to 5L, "101/9" to 1L), edits("", mapOf("101/1" to 1L), "101/2" to 5L))
        assertEquals(mapOf("101/1" to 1L, "101/9" to 1L, "1/1" to 2L), edits("", emptyMap(), "101/1" to 1L, "1/1" to 2L))
        assertEquals(emptyMap<String, Any>(), edits("", emptyMap(), "101/1" to 1L, "101/1" to 0L))
    }
}
