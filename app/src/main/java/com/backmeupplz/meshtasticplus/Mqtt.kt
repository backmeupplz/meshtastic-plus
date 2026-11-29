package com.backmeupplz.meshtasticplus

import android.os.Handler
import android.os.Looper
import android.util.Log
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import java.io.ByteArrayOutputStream
import java.io.DataInputStream
import java.io.OutputStream
import java.net.InetSocketAddress
import java.net.Socket
import java.net.SocketTimeoutException
import java.util.concurrent.Executors
import javax.net.ssl.SNIHostName
import javax.net.ssl.SSLSocket
import javax.net.ssl.SSLSocketFactory

/** Where the phone connects for a node in MQTT client proxy mode (the node has no internet of its own). */
data class MqttTarget(
    val host: String, val port: Int, val tls: Boolean, val user: String, val pass: String,
    val clientId: String, val topics: List<String>, // clientId gets a random suffix per connection, so two phones don't kick each other off
)

/** MQTT 3.1.1 packets, QoS 0 only: all the proxy needs. */
object MqttWire {
    fun str(s: String) = s.toByteArray().let { byteArrayOf((it.size shr 8).toByte(), it.size.toByte()) + it }

    fun packet(type: Int, body: ByteArray): ByteArray {
        val out = ByteArrayOutputStream()
        out.write(type)
        var n = body.size
        do { out.write((n % 128) or (if (n >= 128) 0x80 else 0)); n /= 128 } while (n > 0) // remaining length
        out.write(body)
        return out.toByteArray()
    }

    fun connect(clientId: String, user: String, pass: String, keepAlive: Int): ByteArray {
        val flags = 0x02 or (if (user.isNotEmpty()) 0x80 else 0) or (if (pass.isNotEmpty()) 0x40 else 0) // clean session
        var body = str("MQTT") + byteArrayOf(4, flags.toByte(), (keepAlive shr 8).toByte(), keepAlive.toByte()) + str(clientId)
        if (user.isNotEmpty()) body += str(user)
        if (pass.isNotEmpty()) body += str(pass)
        return packet(0x10, body)
    }

    fun subscribe(id: Int, topics: List<String>) =
        packet(0x82, byteArrayOf((id shr 8).toByte(), id.toByte()) + topics.fold(ByteArray(0)) { a, t -> a + str(t) + byteArrayOf(0) })

    fun publish(topic: String, payload: ByteArray, retain: Boolean) = packet(0x30 or (if (retain) 1 else 0), str(topic) + payload)

    /** Unconnected. TLS checks the certificate is for [host] (a bare SSLSocket only checks the chain) and sends SNI. */
    fun socket(host: String, tls: Boolean): Socket = if (!tls) Socket() else (SSLSocketFactory.getDefault().createSocket() as SSLSocket).apply {
        sslParameters = sslParameters.apply { endpointIdentificationAlgorithm = "HTTPS"; serverNames = listOf(SNIHostName(host)) }
    }

    /** An incoming PUBLISH: topic, payload, retain. */
    fun parsePublish(flags: Int, body: ByteArray): Triple<String, ByteArray, Boolean> {
        val len = ((body[0].toInt() and 0xFF) shl 8) or (body[1].toInt() and 0xFF)
        val start = 2 + len + if ((flags shr 1) and 3 > 0) 2 else 0 // QoS 1/2 carry a packet id
        return Triple(body.decodeToString(2, 2 + len), body.copyOfRange(start, body.size), flags and 1 == 1)
    }
}

/**
 * The phone's half of MQTT client proxy: connects to the node's MQTT server on the node's behalf, publishes what the
 * node hands over (FromRadio.mqttClientProxyMessage) and passes what the server sends back to the node.
 */
object Mqtt {
    var state by mutableStateOf("") // for Node settings; empty when the phone isn't connecting for the node

    private val main = Handler(Looper.getMainLooper())
    private val writer = Executors.newSingleThreadExecutor()
    private var target: MqttTarget? = null
    @Volatile private var session = 0 // bumps on every change, so an old connection's thread knows to quit
    @Volatile private var out: OutputStream? = null
    private var socket: Socket? = null
    private var lastDown = 0L

    /** Main thread. Starts, restarts or stops the connection so it matches [t] (null = none). */
    fun sync(t: MqttTarget?) {
        if (t == target) return
        target = t
        val s = ++session
        socket?.let { runCatching { it.close() } }
        socket = null; out = null
        state = ""
        if (t != null) Thread({ run(t, s) }, "mqtt").start()
    }

    fun publish(topic: String, payload: ByteArray, retain: Boolean) {
        val o = out ?: return // offline: the node keeps its own queue and the mesh doesn't wait for us
        writer.execute { runCatching { synchronized(o) { o.write(MqttWire.publish(topic, payload, retain)) } } }
    }

    private fun live(s: Int) = s == session

    private fun run(t: MqttTarget, s: Int) {
        var backoff = 5_000L
        while (live(s)) {
            main.post { if (live(s)) state = string(R.string.mqtt_connecting, t.host) }
            var sock: Socket? = null
            try {
                sock = MqttWire.socket(t.host, t.tls)
                val opened = sock
                main.post { if (live(s)) socket = opened else runCatching { opened.close() } }
                sock.connect(InetSocketAddress(t.host, t.port), 15_000)
                sock.soTimeout = 10_000 // wake up on a quiet line to keep the keepalive going
                val o = sock.getOutputStream()
                val input = DataInputStream(sock.getInputStream())
                o.write(MqttWire.connect(t.clientId + "_%04x".format((0..0xFFFF).random()), t.user, t.pass, 60))
                var pinged = System.currentTimeMillis()
                while (live(s)) {
                    // Ping on a clock, half the keepalive: on a busy topic reads never time out, and the server drops a client that sends nothing.
                    if (System.currentTimeMillis() - pinged >= 30_000) { synchronized(o) { o.write(byteArrayOf(0xC0.toByte(), 0)) }; pinged = System.currentTimeMillis() } // PINGREQ
                    val type = try { input.readUnsignedByte() } catch (_: SocketTimeoutException) { continue }
                    var len = 0; var mul = 1
                    do { val b = input.readUnsignedByte(); len += (b and 127) * mul; mul *= 128 } while (b and 128 != 0)
                    if (len > 1 shl 20) throw Exception("packet too big") // our packets are under 1 KB; don't let a bad server exhaust memory
                    val body = ByteArray(len).also { input.readFully(it) }
                    when (type shr 4) {
                        2 -> { // CONNACK
                            if (body.size < 2 || body[1].toInt() != 0) throw Exception(string(R.string.mqtt_refused))
                            if (t.topics.isNotEmpty()) synchronized(o) { o.write(MqttWire.subscribe(1, t.topics)) }
                            out = o
                            backoff = 5_000L
                            main.post { if (live(s)) state = string(R.string.mqtt_connected, t.host) }
                        }
                        3 -> { // PUBLISH (always QoS 0: that's what we subscribe with)
                            val (topic, payload, retain) = MqttWire.parsePublish(type and 15, body)
                            // ponytail: drops downlink above 5/s so a busy server topic can't swamp the Bluetooth queue; a real queue if people miss messages
                            val now = System.currentTimeMillis()
                            if (now - lastDown >= 200) { lastDown = now; main.post { if (live(s)) Mesh.mqttDown(topic, payload, retain) } }
                        }
                    }
                }
            } catch (e: Exception) {
                out = null
                sock?.let { runCatching { it.close() } }
                if (!live(s)) return
                Log.w("Mqtt", "connection to ${t.host} failed", e)
                val why = if (e is java.io.EOFException) string(R.string.mqtt_closed) else e.message ?: e.javaClass.simpleName
                main.post { if (live(s)) state = string(R.string.mqtt_failed, t.host, why) }
                Thread.sleep(backoff)
                backoff = (backoff * 2).coerceAtMost(60_000L)
            }
        }
    }
}
