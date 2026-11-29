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
}
