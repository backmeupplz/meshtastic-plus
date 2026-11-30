package com.backmeupplz.meshtasticplus

import org.junit.Assert.assertEquals
import org.junit.Test

class TcpTest {
    @Test fun address() {
        assertEquals("192.168.1.20", tcpAddress(" http://192.168.1.20/ "))
        assertEquals("node.local:4403", tcpAddress("node.local:4403"))
        assertEquals("192.168.1.20" to 4403, tcpEndpoint("192.168.1.20"))
        assertEquals("192.168.1.20" to 4404, tcpEndpoint("192.168.1.20:4404"))
        assertEquals("meshtastic.local" to 4403, tcpEndpoint("meshtastic.local:4403"))
        assertEquals("fe80::1" to 4403, tcpEndpoint("fe80::1"))
        assertEquals("fe80::1%wlan0" to 4403, tcpEndpoint("fe80::1%wlan0"))
        assertEquals("fe80::1" to 4404, tcpEndpoint("[fe80::1]:4404"))
        assertEquals("fe80::1" to 4403, tcpEndpoint("[fe80::1]"))
        listOf("host:abc", "host:", "host:0", "host:99999", ":4403", "", "[fe80::1]:x", "my node", "a/b").forEach {
            assertEquals(it, null, tcpEndpoint(it))
        }
    }
}
