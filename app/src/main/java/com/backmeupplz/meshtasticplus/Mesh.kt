package com.backmeupplz.meshtasticplus

import androidx.annotation.PluralsRes
import androidx.annotation.StringRes
import android.annotation.SuppressLint
import android.app.PendingIntent
import android.bluetooth.BluetoothDevice
import android.bluetooth.BluetoothGatt
import android.bluetooth.BluetoothGattCallback
import android.bluetooth.BluetoothGattCharacteristic
import android.bluetooth.BluetoothGattDescriptor
import android.bluetooth.BluetoothManager
import android.bluetooth.BluetoothProfile
import android.bluetooth.BluetoothStatusCodes
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageManager
import android.hardware.usb.UsbManager
import android.net.nsd.NsdManager
import android.net.nsd.NsdServiceInfo
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.ParcelFileDescriptor
import android.os.SystemClock
import android.system.Os
import android.system.OsConstants
import android.util.Log
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.core.content.ContextCompat
import androidx.core.content.IntentCompat
import androidx.core.content.edit
import com.hoho.android.usbserial.driver.UsbSerialPort
import com.hoho.android.usbserial.driver.UsbSerialProber
import com.hoho.android.usbserial.util.SerialInputOutputManager
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.util.UUID
import kotlin.random.Random

data class Message(
    val id: Long, val name: String, val text: String, val time: Long,
    val mine: Boolean, val status: String = "", val from: Long = 0,
    val channel: Int = 0, val peer: Long = 0, // peer != 0: direct message with that node
    val me: Long = 0, // the node this message belongs to, so each node keeps its own history
    val error: Int = 0, // why it failed: the firmware's Routing.Error, or TX_OFF; 0 = not known
) {
    val convo get() = convoKey(channel, peer)

    /**
     * The mesh's answer to sending this: [error] 0 = it got through, else why not. "✓✓" = the recipient's node has it;
     * "✓" = only heard passed on by another node (all a room message can get; the firmware reports it as from our own node).
     */
    fun answered(error: Int, by: Long, txOff: Boolean): Message = when {
        // Delivered stays delivered, and once relayed a room message stays relayed: one that reached the internet can still
        // time out on the radio side. A relayed DM can still fail: nobody answers, or the recipient's node refuses it.
        status == "✓✓" || status == "✓" && peer == 0L -> this
        error == 0 -> copy(status = if (peer != 0L && by == peer) "✓✓" else "✓", error = 0)
        // With Transmit off nothing went out: older firmware reports that as "no answer" (5), newer as "disabled" (34).
        else -> copy(status = "✗", error = if (txOff && (error == 5 || error == DISABLED)) TX_OFF else error)
    }
}

// The firmware drops a text that comes within 2 s of the last one, and up to 2.7 its "too soon" reply never reaches us.
private const val TEXT_GAP = 2500L

const val TX_OFF = -1
private const val DISABLED = 34 // the firmware's ERRNO_DISABLED

/** Why a message failed, in words (Routing.Error in the firmware's mesh.proto); null when it's not known. */
@StringRes fun failReason(error: Int, dm: Boolean): Int? = when (error) {
    0 -> null
    TX_OFF -> R.string.fail_tx_off
    1, 3, 5, 8 -> if (dm) R.string.fail_no_answer else R.string.fail_not_relayed
    6 -> if (dm) R.string.fail_not_decrypted else R.string.fail_code
    9 -> R.string.fail_airtime
    35 -> R.string.fail_no_key_there
    38 -> R.string.fail_too_soon
    39 -> R.string.fail_no_key_here
    else -> R.string.fail_code
}

fun convoKey(channel: Int, peer: Long) = if (peer != 0L) "dm:$peer" else "ch:$channel"

/** A UI string in the phone's language, for code outside composables. */
fun string(@StringRes id: Int, vararg args: Any): String = Mesh.appContext.getString(id, *args)

fun plural(@PluralsRes id: Int, count: Int, vararg args: Any): String = Mesh.appContext.resources.getQuantityString(id, count, *args)

/** [Mesh.transport] is a key ("Bluetooth", "USB cable", "Wi-Fi", "Demo"); this is how it reads on screen. */
fun transportName(): String = when (Mesh.transport) {
    "Bluetooth" -> string(R.string.bluetooth)
    "USB cable" -> string(R.string.usb_cable)
    "Wi-Fi" -> string(R.string.wifi)
    "Demo" -> string(R.string.demo)
    else -> Mesh.transport
}

/**
 * Device config with node_info_broadcast_secs 0 ("default") made the 3-hour default it stands for: on any device save,
 * firmware raises values under its 1-hour minimum to 1 hour, so a 0 sent back would turn into hourly announcements.
 */
fun nodeInfoDefault(device: ByteArray) = if (Msg(device).long(7) == 0L) device + Pb().set(7, 10800).build() else device

/** Blocking a node hides its room messages and the whole DM conversation with it. */
fun visible(m: Message, blocked: Collection<Long>) = m.from !in blocked && m.peer !in blocked

data class Node(
    val num: Long, val long: String = "", val short: String = "",
    val lastHeard: Long = 0, val snr: Float? = null, val hops: Int? = null,
    val favorite: Boolean = false, val battery: Int? = null, val voltage: Float? = null,
    val lat: Double? = null, val lon: Double? = null, // last shared position (GPS or fixed)
) {
    /** "Battery 62% · 3.71 V" / "Plugged in · 4.18 V": the voltage shows whether a battery is there and charging. */
    val power get() = listOfNotNull(
        battery?.let { if (it > 100) string(R.string.plugged_in) else string(R.string.battery_percent, it) },
        voltage?.takeIf { it > 0f }?.let { "%.2f V".format(it) },
    ).joinToString(" · ").ifEmpty { null }

    val name get() = long.ifEmpty { id }
    val id get() = "!%08x".format(num)
    fun online(now: Long) = now - lastHeard < 2 * 3600_000 // same 2h rule as the official apps
}

/** A Meshtastic channel ("room"): anyone with its name and key can read and write it. */
class Room(val index: Int, val name: String, val psk: ByteArray, val primary: Boolean, val settings: ByteArray) {
    val title get() = name.ifEmpty { string(if (psk.contentEquals(byteArrayOf(1))) R.string.public_ else R.string.room_primary) }
    val public get() = psk.size <= 1 // no key, or one of the well-known default keys
}

interface Link {
    fun send(toRadio: ByteArray)
    fun close()
}

const val BROADCAST = 0xFFFFFFFFL
const val MODULE = 100 // [Mesh.configs] key offset for ModuleConfig sections
private const val TEXT_APP = 1L
private const val NODEINFO_APP = 4L
private const val ROUTING_APP = 5L
private const val POSITION_APP = 3L
private const val ADMIN_APP = 6L
private const val TELEMETRY_APP = 67L
private const val STORE_FORWARD_APP = 65L
private const val MESH_GAP = 15 * 60_000L // heard nobody this long: the node was out of the mesh (or off, or away from the phone)
/** A stored message in a server's StoreAndForward reply: its text, and whether it was a DM to us (rr 8) or a room's (rr 9). */
fun storedText(payload: ByteArray): Pair<ByteArray, Boolean>? =
    runCatching { Msg(payload) }.getOrNull()?.let { sf -> sf.bytes(5)?.takeIf { sf.long(1) in 8L..9L }?.let { it to (sf.long(1) == 8L) } }

/** Where to ask S&F servers for history: the first room that isn't a preset's default one (they refuse those). */
fun historyRoom(rooms: Collection<Room>) = rooms.sortedBy { it.index }
    .firstOrNull { !(it.psk.contentEquals(byteArrayOf(1)) && (it.name.isEmpty() || it.name in PRESET_NAMES)) }

/** Channel names the firmware gives a preset's default room; with the default key, S&F servers refuse requests there. */
private val PRESET_NAMES = setOf("LongFast", "LongSlow", "LongMod", "LongTurbo", "VLongSlow", "MediumSlow", "MediumFast",
    "ShortSlow", "ShortFast", "ShortTurbo", "LiteFast", "LiteSlow", "NarrowFast", "NarrowSlow", "TinyFast", "TinySlow", "MediumTurbo", "Custom")
private const val USB_PERMISSION = "com.backmeupplz.meshtasticplus.USB_PERMISSION"
private const val INVITE = "https://meshtastic.org/e/#"
const val USB = "usb" // [Mesh.saved] key for whatever node is on the cable
const val TCP = "tcp:" // [Mesh.saved] key prefix for a node on the Wi-Fi network, followed by its address
const val TCP_PORT = 4403

/** A typed node address as saved: no scheme or path (`http://192.168.1.20/` → `192.168.1.20`). */
fun tcpAddress(typed: String) = typed.trim().substringAfter("://").substringBefore('/')

/**
 * A saved node address to host and port: `192.168.1.20`, `node.local:4403`, `fe80::1`, `[fe80::1]:4403`.
 * Null when it can't be one (`host:abc`, `host:99999`, `:4403`).
 */
fun tcpEndpoint(address: String): Pair<String, Int>? {
    // Bare IPv6 has several colons and no port: split one off only after a single colon or a bracketed host.
    val split = if (address.startsWith('[')) "]:" in address else address.count { it == ':' } == 1
    val host = (if (split) address.substringBeforeLast(':') else address).removeSurrounding("[", "]")
    val port = if (split) address.substringAfterLast(':').toIntOrNull()?.takeIf { it in 1..65535 } ?: return null else TCP_PORT
    return if (host.isEmpty() || host.any { it.isWhitespace() || it in "[]/" }) null else host to port
}

/**
 * Nodes with Wi-Fi announce their API over mDNS as _meshtastic._tcp. Calls [found] on the main thread with each one's
 * short name, address and node id (`!a1b2c3d4`) until the returned function stops it. Every node calls itself
 * "Meshtastic" there, so the short name and id come from its TXT record.
 */
@Suppress("DEPRECATION") // resolveService/host: the API 34 replacements don't exist on 31-33
fun browseWifiNodes(ctx: Context, found: (name: String, host: String, id: String) -> Unit): () -> Unit {
    val nsd = ctx.getSystemService(NsdManager::class.java)
    val main = Handler(Looper.getMainLooper())
    val pending = ArrayDeque<NsdServiceInfo>()
    var resolving = false
    var stopped = false
    fun txt(i: NsdServiceInfo, key: String) = i.attributes[key]?.let { String(it) }.orEmpty()
    fun next() { // resolves one at a time: older Android refuses a second resolve while one is running
        if (resolving || stopped) return
        val s = pending.removeFirstOrNull() ?: return
        resolving = true
        nsd.resolveService(s, object : NsdManager.ResolveListener {
            override fun onServiceResolved(i: NsdServiceInfo) = main.post {
                val host = i.host?.hostAddress
                if (host != null && !stopped) found(txt(i, "shortname").ifEmpty { i.serviceName }, host, txt(i, "id"))
                resolving = false; next()
            }.let {}
            override fun onResolveFailed(i: NsdServiceInfo, error: Int) = main.post { resolving = false; next() }.let {}
        })
    }
    val listener = object : NsdManager.DiscoveryListener {
        override fun onServiceFound(s: NsdServiceInfo) = main.post { pending += s; next() }.let {}
        override fun onServiceLost(s: NsdServiceInfo) {}
        override fun onDiscoveryStarted(type: String) {}
        override fun onDiscoveryStopped(type: String) {}
        override fun onStartDiscoveryFailed(type: String, error: Int) {}
        override fun onStopDiscoveryFailed(type: String, error: Int) {}
    }
    runCatching { nsd.discoverServices("_meshtastic._tcp", NsdManager.PROTOCOL_DNS_SD, listener) }
    return {
        main.post {
            stopped = true; pending.clear()
            runCatching { nsd.stopServiceDiscovery(listener) }
        }
    }
}
private val DEFAULT_NAME = Regex("Meshtastic [0-9a-f]{4}")

/** The whole app state. Lives as long as the process, so rotation/backgrounding keeps the connection. */
@SuppressLint("MissingPermission", "StaticFieldLeak") // permissions are requested in MainActivity; ctx is the app context
object Mesh {
    private val all = mutableStateListOf<Message>()
    /** History of the connected node only, minus blocked nodes. */
    val messages: List<Message> get() = all.filter { it.me == myNum && visible(it, blocked) }
    val nodes = mutableStateMapOf<Long, Node>()
    val rooms = mutableStateMapOf<Int, Room>() // by channel index, 0 = primary
    val lastRead = mutableStateMapOf<String, Long>() // conversation -> time it was last open
    private val muted = mutableStateListOf<String>() // "node/conversation" that don't notify
    val blocked = mutableStateListOf<Long>() // node numbers whose messages are hidden, on all your nodes
    var agreed by mutableStateOf(false) // accepted the terms of use (no objectionable content or abuse)
    var theme by mutableIntStateOf(0) // Settings → Theme: 0 follows the system, 1 light, 2 dark
        private set
    val saved = mutableStateListOf<Pair<String, String>>() // devices used before: Bluetooth address (or USB, or tcp:address) to name
    var current by mutableStateOf<String?>(null) // key of the device we're on, as in [saved]
    private val statusState = mutableStateOf("")
    var status: String
        get() = statusState.value
        set(v) { statusState.value = v; if (::ctx.isInitialized) MeshService.refresh(ctx) }
    var visible = false // an activity is on screen
    var openConvo: String? = null // conversation on screen, so its messages don't notify
    var transport by mutableStateOf("") // "Bluetooth" / "USB cable" / "Wi-Fi"
    var active by mutableStateOf(false) // a link exists: pairing, connecting or connected
    var ready by mutableStateOf(false) // synced with the node at least once on this link
    var connected by mutableStateOf(false) // link is up right now
    var askName by mutableStateOf(false) // node still has its factory name: offer to pick one
    var mismatch by mutableStateOf<Mismatch?>(null) // the invite just joined is for a group this node can't hear
    var region by mutableIntStateOf(-1) // LoRa region code, 0 = unset (radio won't transmit), -1 = not known yet
    var myNum by mutableStateOf(0L)
    var myLong by mutableStateOf("")
    var myShort by mutableStateOf("")
    val configs = mutableStateMapOf<Int, ByteArray>() // the node's Config sections as received, by oneof field (6 = LoRa); ModuleConfig ones at 100 + field (101 = MQTT)
    var firmware by mutableStateOf("") // DeviceMetadata.firmware_version
    var hwModel by mutableIntStateOf(0) // HardwareModel enum
    var pioEnv by mutableStateOf("") // exact firmware build target, e.g. heltec-mesh-node-t114 (firmware 2.6+)
    var hasWifi by mutableStateOf(false)
    var hasEthernet by mutableStateOf(false)
    var updating = false // firmware update owns the USB port: don't auto-connect to whatever enumerates

    private lateinit var ctx: Context
    private lateinit var file: File
    private val main = Handler(Looper.getMainLooper())
    private var link: Link? = null
    private val lora get() = configs[6]
    private var viaUsb = false // keep reconnecting over USB when the node re-enumerates (e.g. reboot)

    private val heartbeat = object : Runnable {
        override fun run() {
            link?.send(Pb().msg(7, Pb()).build()) // keeps the serial API session alive
            main.postDelayed(this, heartbeatMs)
        }
    }

    // Wi-Fi: often enough that a node gone dead fails it (see [TcpLink]) in well under a minute.
    private val heartbeatMs get() = if (link is TcpLink) TcpLink.HEARTBEAT_MS else 60_000L

    private var lastRx = 0L // uptime of the last FromRadio frame
    private var lastMeshRx = 0L // phone clock: when we last heard another node, live or from the node's queue
    /** Asks a node that just restarted for its state until it answers: it drops frames that arrive before its config has loaded. */
    private val resync = object : Runnable {
        override fun run() {
            val l = link ?: return
            if (connected) return
            if (SystemClock.uptimeMillis() - lastRx > 4000) l.send(Pb().uint(3, Random.nextLong(1, 0xFFFFFFFF)).build()) // want_config_id
            main.postDelayed(this, 5000)
        }
    }

    fun init(context: Context) {
        if (::ctx.isInitialized) return
        ctx = context.applicationContext
        file = File(ctx.filesDir, "messages.json")
        if (file.exists()) runCatching {
            val a = JSONArray(file.readText())
            for (i in 0 until a.length()) a.getJSONObject(i).run {
                all += Message(getLong("id"), getString("name"), getString("text"), getLong("time"),
                    getBoolean("mine"), optString("status"), optLong("from"), optInt("channel"), optLong("peer"), optLong("me"), optInt("error"))
            }
        }
        runCatching { JSONObject(prefs().getString("read", "{}")!!).run { keys().forEach { lastRead[it] = getLong(it) } } }
        muted += prefs().getStringSet("muted", emptySet())!!
        blocked += prefs().getStringSet("blocked", emptySet())!!.map { it.toLong() }
        agreed = prefs().getBoolean("terms", false)
        theme = prefs().getInt("theme", 0)
        runCatching {
            val a = JSONArray(prefs().getString("saved", "[]"))
            for (i in 0 until a.length()) a.getJSONArray(i).run { saved += getString(0) to getString(1) }
        }
        val receiver = object : BroadcastReceiver() {
            override fun onReceive(c: Context, i: Intent) {
                when (i.action) {
                    UsbManager.ACTION_USB_DEVICE_ATTACHED -> usbAttached()
                    USB_PERMISSION -> if (i.getBooleanExtra(UsbManager.EXTRA_PERMISSION_GRANTED, false)) connectUsb()
                    else status = string(R.string.usb_permission_denied)
                    BluetoothDevice.ACTION_BOND_STATE_CHANGED -> {
                        val d = IntentCompat.getParcelableExtra(i, BluetoothDevice.EXTRA_DEVICE, BluetoothDevice::class.java)
                        if (d == null || d.address != prefs().getString("ble", null)) return
                        when (i.getIntExtra(BluetoothDevice.EXTRA_BOND_STATE, 0)) {
                            BluetoothDevice.BOND_BONDED -> if (link == null) connectBle(d)
                            BluetoothDevice.BOND_NONE -> if (link == null) { active = false; status = string(R.string.pairing_failed) }
                        }
                    }
                }
            }
        }
        val filter = IntentFilter(USB_PERMISSION).apply { addAction(UsbManager.ACTION_USB_DEVICE_ATTACHED) }
        ContextCompat.registerReceiver(ctx, receiver, filter, ContextCompat.RECEIVER_NOT_EXPORTED)
        // Bond changes come from the Bluetooth app, not the system uid, so a not-exported receiver never hears them.
        // Safe to export: it's a protected broadcast other apps can't send.
        val bond = IntentFilter(BluetoothDevice.ACTION_BOND_STATE_CHANGED)
        ContextCompat.registerReceiver(ctx, receiver, bond, ContextCompat.RECEIVER_EXPORTED)

        // Reconnect on launch: last Wi-Fi or Bluetooth node, else a node already plugged in.
        val last = prefs().getString("ble", null)
        val tcp = prefs().getString("tcp", null)
        if (tcp != null) connectTcp(tcp) else if (last != null && canUseBluetooth()) connectBle(last) else connectUsb(ask = false)
    }

    val appContext: Context get() = ctx

    private fun prefs() = ctx.getSharedPreferences("mesh", Context.MODE_PRIVATE)

    /** Node number of the node last used over USB, to recognize it in a Bluetooth scan. */
    val usbNum get() = prefs().getLong("usbNum", 0)

    fun canUseBluetooth() =
        ctx.checkSelfPermission(android.Manifest.permission.BLUETOOTH_CONNECT) == PackageManager.PERMISSION_GRANTED

    /** Connects to a device from [saved]. */
    fun connect(key: String) = when {
        key == USB -> connectUsb()
        key.startsWith(TCP) -> connectTcp(key.removePrefix(TCP))
        else -> connectBle(key)
    }

    /** A node on the same Wi-Fi network, by IP address or host name. [name] shows while connecting to a new address. */
    fun connectTcp(typed: String, name: String? = null) {
        val host = tcpAddress(typed)
        disconnect()
        MeshService.start(ctx)
        active = true
        transport = "Wi-Fi"
        current = TCP + host
        prefs().edit { remove("ble"); putString("tcp", host) }
        connecting(R.string.connecting_to, R.string.syncing_with, savedName(TCP + host) ?: name ?: host)
        link = TcpLink(host, prefs().getLong("num:$TCP$host", 0))
    }

    fun connectBle(address: String) {
        ctx.getSystemService(BluetoothManager::class.java).adapter?.let { connectBle(it.getRemoteDevice(address)) }
    }

    fun connectBle(device: BluetoothDevice) {
        disconnect()
        MeshService.start(ctx)
        active = true
        transport = "Bluetooth"
        current = device.address
        prefs().edit { remove("tcp"); putString("ble", device.address) }
        if (device.bondState != BluetoothDevice.BOND_BONDED) {
            status = string(R.string.type_pin)
            device.createBond() // continues in the bond receiver above
            return
        }
        connecting(R.string.connecting_to, R.string.syncing_with, savedName(device.address) ?: device.name ?: device.address)
        link = BleLink(ctx, device)
    }

    /** The simulated node: try the app without a radio (also what app store reviewers use). */
    fun connectDemo() {
        disconnect()
        active = true
        transport = "Demo"
        current = DEMO
        connecting(R.string.connecting_demo, R.string.syncing_demo)
        link = DemoLink().also { linkUp(it) }
    }

    val demo get() = current == DEMO

    /** [ask] = show the system permission prompt if needed; false for silent auto-connect. */
    fun connectUsb(ask: Boolean = true) {
        val usb = ctx.getSystemService(UsbManager::class.java)
        val driver = UsbSerialProber.getDefaultProber().findAllDrivers(usb).firstOrNull()
        if (driver == null) {
            if (ask) status = string(R.string.no_usb_node)
            return
        }
        if (!usb.hasPermission(driver.device)) {
            if (!ask) return
            val intent = Intent(USB_PERMISSION).setPackage(ctx.packageName)
            usb.requestPermission(driver.device, PendingIntent.getBroadcast(ctx, 0, intent, PendingIntent.FLAG_MUTABLE))
            return
        }
        closeLink()
        connected = false // whatever we were on, this node hasn't synced yet
        prefs().edit { remove("ble"); remove("tcp") }
        try {
            val port = driver.ports[0]
            port.open(usb.openDevice(driver.device))
            port.setParameters(115200, 8, UsbSerialPort.STOPBITS_1, UsbSerialPort.PARITY_NONE)
            // Both lines asserted = no reset on ESP32 auto-reset circuits, and native-USB boards see a host.
            port.dtr = true
            port.rts = true
            link = UsbLink(port)
            MeshService.start(ctx)
            viaUsb = true
            transport = "USB cable"
            current = USB
            active = true
            connecting(R.string.connecting_usb, R.string.syncing_usb, savedName(USB) ?: string(R.string.your_node))
            linkUp(link!!)
        } catch (e: Exception) {
            status = string(R.string.usb_error, e.message.orEmpty())
        }
    }

    /** A node was plugged in (or came back after rebooting): pick it up if we're not busy with another link. */
    fun usbAttached() {
        if (updating) return
        (link as? UsbLink)?.takeIf { it.gone() }?.let { usbGone() }
        if (link == null && (viaUsb || !active)) connectUsb(ask = false)
    }

    /**
     * Native-USB boards (Heltec V4, T114) come back as a new USB device when they restart, and the old port doesn't
     * always report an error: let go of it so the node can be picked up again.
     */
    private fun usbGone() {
        closeLink()
        connected = false
        status = string(R.string.node_unplugged)
    }

    private fun closeLink() {
        main.removeCallbacks(heartbeat)
        main.removeCallbacks(resync)
        main.removeCallbacks(bootCheck)
        link?.let { runCatching { it.close() } }
        link = null
        syncMqtt()
    }

    fun disconnect() {
        stopFinding?.invoke(); stopFinding = null
        main.removeCallbacks(notOnWifi)
        closeLink()
        current = null
        viaUsb = false
        active = false
        ready = false
        connected = false
        status = ""
        rooms.clear()
        configs.clear()
        firmware = ""; hwModel = 0; pioEnv = ""; hasWifi = false; hasEthernet = false
        nodes.clear() // each node has its own node list and favorites
        myNum = 0
        mismatch = null
    }

    /** User pressed Disconnect: also forget the node so we don't auto-reconnect next launch. */
    fun forget() {
        prefs().edit { remove("ble"); remove("tcp") }
        disconnect()
        MeshService.stop(ctx)
    }

    /** What the status line says while connecting, and what it turns into once the link is up and syncing. */
    private var syncing: Pair<String, String>? = null

    private fun connecting(now: Int, next: Int, vararg args: Any) {
        status = string(now, *args)
        syncing = status to string(next, *args)
    }

    private fun savedName(key: String) = saved.firstOrNull { it.first == key }?.second?.ifEmpty { null }

    fun forgetSaved(address: String) {
        saved.removeAll { it.first == address }
        saveSaved()
    }

    private fun saveSaved() = prefs().edit { putString("saved", JSONArray(saved.map { JSONArray(listOf(it.first, it.second)) }).toString()) }

    fun linkUp(from: Link) = main.post {
        if (from !== link) return@post
        status = syncing?.takeIf { it.first == status }?.second ?: status.ifEmpty { string(R.string.syncing) }
        from.send(Pb().uint(3, Random.nextLong(1, 0xFFFFFFFF)).build()) // want_config_id: node replays its state + queued messages
        // A node picked up while it's still booting drops that request: ask again until it answers.
        lastRx = SystemClock.uptimeMillis()
        main.removeCallbacks(resync)
        main.postDelayed(resync, 5000)
        main.removeCallbacks(heartbeat)
        main.postDelayed(heartbeat, heartbeatMs)
    }

    /** The Wi-Fi node turned up at a new address (a new DHCP lease): keep it under that one. */
    fun tcpMoved(from: Link, host: String) = main.post {
        if (from !== link) return@post
        val old = current ?: return@post
        val key = TCP + host
        saved.removeAll { it.first == key }
        saved.indexOfFirst { it.first == old }.takeIf { it >= 0 }?.let { saved[it] = key to saved[it].second }
        saveSaved()
        current = key
        prefs().edit { putString("tcp", host); putLong("num:$key", prefs().getLong("num:$old", 0)); remove("num:$old") }
    }

    fun restartBle(from: Link, device: BluetoothDevice) = main.postDelayed({
        if (from !== link) return@postDelayed
        closeLink()
        connected = false
        status = string(R.string.reconnecting)
        link = BleLink(ctx, device)
    }, 1000)

    fun linkDown(from: Link, reason: String) = main.post {
        if (from !== link) return@post
        if (from is UsbLink) closeLink() // dead port; usbAttached() reopens it when the node is back
        main.removeCallbacks(resync) // linkUp starts it again
        connected = false
        status = reason
        syncMqtt()
    }

    /** The device isn't speaking Meshtastic (e.g. a node waiting in its bootloader): stop retrying, show why. */
    fun failed(from: Link, reason: String) = main.post {
        if (from !== link) return@post
        closeLink()
        active = false
        connected = false
        status = reason
    }

    fun fromRadio(from: Link, bytes: ByteArray) = main.post {
        if (from !== link) return@post
        try {
            handle(Msg(bytes))
        } catch (e: Exception) {
            Log.w("Mesh", "bad FromRadio", e)
        }
    }

    private fun handle(fr: Msg) {
        if (!fr.has(6)) lastRx = SystemClock.uptimeMillis() // debug log lines keep coming from a node that ignores us
        fr.msg(3)?.let { myNum = it.long(1); pioEnv = it.str(13) }
        fr.msg(4)?.let { ni ->
            val num = ni.long(1)
            val old = nodes[num] ?: Node(num)
            nodes[num] = old.copy(
                lastHeard = maxOf(old.lastHeard, ni.long(5) * 1000),
                snr = if (ni.has(4)) Float.fromBits(ni.long(4).toInt()) else old.snr,
                hops = if (ni.has(9)) ni.long(9).toInt() else old.hops,
                favorite = ni.long(10) == 1L,
                battery = ni.msg(6)?.takeIf { it.has(1) }?.long(1)?.toInt() ?: old.battery,
                voltage = ni.msg(6)?.let(::voltage) ?: old.voltage,
            )
            ni.msg(2)?.let { user(num, it) }
            ni.msg(3)?.let { position(num, it) }
        }
        fr.msg(5)?.let { c -> c.fields.keys.forEach { configs[it] = c.bytes(it)?.let { b -> if (it == 1) nodeInfoDefault(b) else b } ?: ByteArray(0) } } // Config: one section per frame
        fr.msg(5)?.bytes(6)?.let { region = Msg(it).long(7).toInt() } // Config.lora.region
        fr.msg(9)?.let { c -> c.fields.keys.forEach { configs[MODULE + it] = c.bytes(it) ?: ByteArray(0) } } // ModuleConfig, one section per frame
        fr.msg(14)?.let { Mqtt.publish(it.str(1), it.bytes(2) ?: it.bytes(3) ?: ByteArray(0), it.long(4) == 1L) } // MqttClientProxyMessage
        fr.msg(6)?.let { Log.i("NodeLog", "${it.str(3)}: ${it.str(1)}") } // LogRecord, when the node's debug log is on
        fr.msg(13)?.let { firmware = it.str(1); hwModel = it.long(9).toInt(); hasWifi = it.long(4) == 1L; hasEthernet = it.long(6) == 1L } // DeviceMetadata
        fr.msg(10)?.let { c ->
            val index = c.long(1).toInt()
            val role = c.long(3)
            if (role == 0L) rooms.remove(index) else rooms[index] = room(index, c.bytes(2) ?: ByteArray(0), role == 1L)
        }
        if (fr.has(7)) {
            connected = true
            status = string(R.string.connected)
            // Nodes without GPS have no clock; without this their timestamps (last heard, message times) are garbage.
            admin(Pb().fixed32(43, System.currentTimeMillis() / 1000)) // set_time_only
            if (!ready) askName = DEFAULT_NAME.matches(myLong) && !prefs().getBoolean("named", false)
            ready = true
            if (current == USB) prefs().edit { putLong("usbNum", myNum) }
            if (current?.startsWith(TCP) == true) prefs().edit { putLong("num:$current", myNum) } // finds it again after an address change
            current?.takeIf { it != DEMO }?.let { key ->
                saved.removeAll { it.first == key }
                saved.add(0, key to myLong)
                saveSaved()
            }
            MeshService.refresh(ctx)
            syncMqtt()
            Relay.flush() // SMS/calls that came in while the node was still connecting
        }
        fr.msg(2)?.let(::packet)
        // QueueStatus: with Transmit off, newer firmware drops a message with only this, no routing reply.
        fr.msg(11)?.let { q -> if (q.long(1) == DISABLED.toLong() && txOff()) answered(q.long(4), DISABLED, myNum) }
        // FromRadio.rebooted, sent by the node's serial API on every boot. Behind a USB-serial chip (CP210x/CH340) the
        // cable stays up while the node restarts, so nothing else tells us to sync again.
        if (fr.has(8)) {
            main.removeCallbacks(bootCheck)
            if (connected) status = string(R.string.reconnecting)
            connected = false
            lastRx = 0
            main.removeCallbacks(resync)
            main.post(resync)
        }
    }

    /** DeviceMetrics.voltage (a float, so it arrives as fixed32 bits). */
    private fun voltage(m: Msg) = if (m.has(2)) Float.fromBits(m.long(2).toInt()) else null

    private fun room(index: Int, settings: ByteArray, primary: Boolean) =
        Msg(settings).let { Room(index, it.str(3), it.bytes(2) ?: ByteArray(0), primary, settings) }

    private fun user(num: Long, u: Msg) {
        nodes[num] = (nodes[num] ?: Node(num)).copy(long = u.str(2), short = u.str(3))
        if (num == myNum) { myLong = u.str(2); myShort = u.str(3); if (hwModel == 0) hwModel = u.long(5).toInt() }
    }

    private fun position(num: Long, p: Msg) {
        val (lat, lon) = latLon(p) ?: return
        nodes[num] = (nodes[num] ?: Node(num)).copy(lat = lat, lon = lon)
    }

    private fun packet(p: Msg) {
        val from = p.long(1)
        val d = p.msg(4)
        val sfText = d?.long(1) == STORE_FORWARD_APP && storedText(d.bytes(2) ?: ByteArray(0)) != null // history: from = original sender
        if (from != myNum && from != 0L && !sfText) {
            val now = System.currentTimeMillis()
            if (now - lastMeshRx > MESH_GAP) askHistory()
            lastMeshRx = now
            val hopStart = p.long(15)
            val old = nodes[from] ?: Node(from)
            nodes[from] = old.copy(
                lastHeard = System.currentTimeMillis(),
                snr = if (p.has(8)) Float.fromBits(p.long(8).toInt()) else old.snr,
                hops = if (hopStart > 0) (hopStart - p.long(9)).toInt() else old.hops,
            )
        }
        if (d == null) return // still encrypted = not on one of our channels
        val payload = d.bytes(2) ?: ByteArray(0)
        when (d.long(1)) {
            TEXT_APP -> {
                val dm = p.long(2) == myNum && from != myNum
                // A server's answer to askHistory() when it's busy or the room is public: not for people.
                if (dm && payload.decodeToString().let { it.startsWith("S&F - Busy") || it.startsWith("S&F not permitted") }) return
                text(p, payload, dm)
            }
            // StoreAndForward from a server: a stored DM to us or room message, with its original id (dedupes it) and sender.
            STORE_FORWARD_APP -> storedText(payload)?.let { (t, dm) -> text(p, t, dm) }
            NODEINFO_APP -> user(from, Msg(payload))
            POSITION_APP -> position(from, Msg(payload))
            TELEMETRY_APP -> Msg(payload).msg(2)?.let { m -> // DeviceMetrics
                nodes[from]?.let { nodes[from] = it.copy(battery = if (m.has(1)) m.long(1).toInt() else it.battery, voltage = voltage(m) ?: it.voltage) }
            }
            ROUTING_APP -> {
                Log.i("Mesh", "routing reply for ${d.long(6)}: error ${Msg(payload).long(3)} from ${"%08x".format(from)}")
                answered(d.long(6), Msg(payload).long(3).toInt(), from)
            }
        }
    }

    private fun txOff() = configs[6]?.let { Msg(it).long(9) == 0L } == true // Config.lora.tx_enabled

    private fun answered(id: Long, error: Int, by: Long) {
        val i = all.indexOfFirst { it.mine && it.me == myNum && it.id == id }
        if (i < 0) return
        all[i] = all[i].answered(error, by, txOff())
        save()
    }

    private fun text(p: Msg, payload: ByteArray, dm: Boolean) {
        val from = p.long(1)
        if (from in blocked) return // no history, notification or relay command from a blocked node
        val id = p.long(6)
        if (id != 0L && messages.any { it.id == id && !it.mine }) return // node replays its queue, servers their history
        val rx = p.long(7) * 1000
        val time = if (rx > 1_600_000_000_000) rx else System.currentTimeMillis()
        val m = Message(id, nodes[from]?.name ?: "!%08x".format(from), payload.decodeToString(), time,
            mine = from == myNum, from = from, channel = if (dm) 0 else p.long(3).toInt(), peer = if (dm) from else 0, me = myNum)
        add(m)
        if (!m.mine) { Notify.message(m); Relay.command(m) }
    }

    /**
     * Back after a gap: ask Store & Forward servers for what the node missed (CLIENT_HISTORY, their own window). Broadcast,
     * so every server that shares the room answers; they refuse a preset's default room, so the first room that isn't one.
     */
    // ponytail: one room; a server that only shares a later room stays silent. Ask per room, spaced out, if that bites.
    private fun askHistory() {
        if (!connected || demo) return
        val room = historyRoom(rooms.values) ?: return
        val data = Pb().uint(1, STORE_FORWARD_APP).bytes(2, Pb().uint(1, 65).build()) // rr = CLIENT_HISTORY
        link?.send(Pb().msg(1, Pb().fixed32(2, BROADCAST).uint(3, room.index.toLong()).msg(4, data).fixed32(6, Random.nextLong(1, 0xFFFFFFFF))).build())
    }

    /** Channel message when [peer] is 0, else a DM (the firmware picks the channel and end-to-end encrypts it). */
    fun send(text: String, channel: Int, peer: Long) {
        val id = Random.nextLong(1, 0xFFFFFFFF)
        val data = Pb().uint(1, TEXT_APP).str(2, text)
        val packet = Pb().fixed32(2, if (peer != 0L) peer else BROADCAST).uint(3, channel.toLong())
            .msg(4, data).fixed32(6, id).uint(10, 1) // want_ack
        val bytes = Pb().msg(1, packet).build()
        add(Message(id, myLong, text, System.currentTimeMillis(), mine = true, status = "…", from = myNum, channel = channel, peer = peer, me = myNum))
        markRead(convoKey(channel, peer))
        val to = link
        val now = SystemClock.uptimeMillis()
        val at = maxOf(now, nextText)
        nextText = at + TEXT_GAP
        if (at == now) to?.send(bytes) else main.postDelayed({
            if (to === link && connected) to?.send(bytes) else { // the node went away meanwhile: offer to retry
                val i = all.indexOfFirst { it.mine && it.id == id }
                if (i >= 0) { all[i] = all[i].copy(status = "✗"); save() }
            }
        }, at - now)
    }

    private var nextText = 0L // when the node takes the next text (uptime)

    fun retry(m: Message) {
        all.remove(m)
        send(m.text, m.channel, m.peer)
    }

    /** Drops [m] from this phone's history only (e.g. a failed SMS request that was just sent again). */
    fun remove(m: Message) = all.removeAll { it.id == m.id && it.me == m.me }

    fun unread(convo: String): Int {
        val since = lastRead["$myNum/$convo"] ?: 0
        return messages.count { !it.mine && it.convo == convo && it.time > since }
    }

    /** Muted conversations still collect messages and unread counts, they just don't notify. Per node, like rooms. */
    fun isMuted(convo: String, me: Long = myNum) = "$me/$convo" in muted

    fun toggleMute(convo: String) {
        val key = "$myNum/$convo"
        if (!muted.remove(key)) muted += key
        prefs().edit { putStringSet("muted", muted.toSet()) }
    }

    /** Kept on this phone only: the node itself still hears them. */
    fun setBlocked(num: Long, block: Boolean) {
        if (!block) blocked.remove(num) else if (num !in blocked) blocked += num
        prefs().edit { putStringSet("blocked", blocked.map { it.toString() }.toSet()) }
        if (block) Notify.clear(convoKey(0, num))
    }

    fun pickTheme(t: Int) {
        theme = t
        prefs().edit { putInt("theme", t) }
    }

    fun agree() {
        agreed = true
        prefs().edit { putBoolean("terms", true) }
    }

    fun markRead(convo: String) {
        lastRead["$myNum/$convo"] = System.currentTimeMillis()
        prefs().edit { putString("read", JSONObject(lastRead.toMap()).toString()) }
    }

    /** Sends an AdminMessage to our own node. */
    private fun admin(m: Pb) {
        val packet = Pb().fixed32(2, myNum).msg(4, Pb().uint(1, ADMIN_APP).msg(2, m)).fixed32(6, Random.nextLong(1, 0xFFFFFFFF))
        link?.send(Pb().msg(1, packet).build())
    }

    fun setOwner(long: String, short: String) {
        if (long == myLong && short == myShort) return nameAsked() // the node ignores an unchanged name: no restart
        admin(Pb().msg(32, Pb().str(2, long).str(3, short))) // set_owner
        myLong = long; myShort = short
        status = string(R.string.restarting_apply)
        restarting()
        nodes[myNum] = (nodes[myNum] ?: Node(myNum)).copy(long = long, short = short)
        nameAsked()
    }

    /**
     * In a transaction like any other setting: firmware 2.8+ applies a bare LoRa set_config live and never restarts.
     * Transmit power goes back to the region's maximum: the firmware clamps it to the old region's limit and saves that
     * number, so moving to a region with a higher limit would otherwise keep the lower one. A frequency slot or override
     * is dropped too: it belongs to the old region's band (the firmware refuses a region change to one without that slot).
     */
    fun saveRegion(code: Int) {
        if (lora != null) saveSettings(mapOf(6 to Pb().uint(7, code.toLong()).set(10, 0).set(11, 0).fixed32(14, 0)))
    }

    /**
     * Changes several config fields at once: [changes] maps Config section (1 = device … 7 = bluetooth) to the fields
     * to override. Wrapped in an edit transaction so the node saves everything and restarts once.
     */
    fun saveSettings(changes: Map<Int, Pb>) {
        admin(Pb().uint(64, 1)) // begin_edit_settings
        // Appending fields overrides earlier values (protobuf last-one-wins), keeping the rest of each section.
        changes.forEach { (section, fields) ->
            val config = Pb().bytes(section % MODULE, (configs[section] ?: ByteArray(0)) + fields.build())
            admin(Pb().msg(if (section > MODULE) 35 else 34, config)) // set_module_config / set_config
        }
        admin(Pb().uint(65, 1)) // commit_edit_settings: save + restart
        restarting()
        val wifiBefore = wifiJoins()
        changes.forEach { (section, fields) -> configs[section] = (configs[section] ?: ByteArray(0)) + fields.build() }
        configs[6]?.let { region = Msg(it).long(7).toInt() }
        status = string(R.string.restarting_apply)
        // ESP32 firmware switches Bluetooth off while Wi-Fi is set up, and back on without it: follow the node.
        val key = current
        if (transport == "Bluetooth" && !wifiBefore && wifiJoins()) main.postDelayed({ if (current == key) findOnWifi() }, 1500)
        if (transport == "Wi-Fi" && wifiBefore && !wifiJoins()) backToBluetooth()
    }

    /** The node will join a Wi-Fi network (as saved): on ESP32 that also means its Bluetooth is off. */
    private fun wifiJoins() = hasWifi && configs[4]?.let(::Msg)?.let { it.long(1) == 1L && it.str(3).isNotEmpty() } == true

    private var stopFinding: (() -> Unit)? = null
    private val notOnWifi = Runnable { disconnect(); status = string(R.string.wifi_not_found) }

    /** Just turned Wi-Fi on over Bluetooth: drop the dead Bluetooth link and wait for the node to show up on the network. */
    private fun findOnWifi() {
        val id = "!%08x".format(myNum)
        val name = myLong
        closeLink()
        connected = false
        status = string(R.string.wifi_switching)
        stopFinding = browseWifiNodes(ctx) { _, host, found -> if (found == id && stopFinding != null) connectTcp(host, name) }
        main.postDelayed(notOnWifi, 120_000) // a wrong password: the node never joins (and its Bluetooth stays off)
    }

    /** Wi-Fi off (or settings reset) over Wi-Fi: the node comes back on Bluetooth only, so stop knocking at its address. */
    private fun backToBluetooth() {
        val key = current
        main.postDelayed({
            if (current != key) return@postDelayed
            disconnect()
            status = string(R.string.wifi_off_use_bluetooth)
        }, 1500) // let the request reach the node before we drop the link
    }

    /**
     * The node restarts ~7 s after the request, and over USB or Wi-Fi nothing may tell us. Over USB the `rebooted` frame
     * it sends while booting can get lost, and a native-USB board's old port can go quiet instead of failing; a node on
     * Wi-Fi keeps its socket open. By 10 s pick the node up again ourselves. Each request restarts the countdown.
     */
    private fun restarting() {
        if (link !is UsbLink && link !is TcpLink) return
        main.removeCallbacks(bootCheck)
        main.postDelayed(bootCheck, 10_000)
    }

    private val bootCheck = Runnable {
        if (updating) return@Runnable
        (link as? TcpLink)?.let { it.drop(); return@Runnable } // the link reconnects as soon as the node is back
        val l = link as? UsbLink ?: return@Runnable
        if (l.gone()) { usbGone(); connectUsb(ask = false); return@Runnable }
        connected = false
        status = string(R.string.reconnecting)
        lastRx = 0
        main.removeCallbacks(resync)
        main.post(resync)
    }

    /** nRF52: the node reboots into its bootloader, which takes new firmware over the same USB cable. */
    fun enterUpdateMode() {
        admin(Pb().uint(21, 1)) // enter_dfu_mode_request
        updating = true // the bootloader can enumerate within 0.5s: don't let usbAttached() grab it
        main.postDelayed({ pauseForUpdate() }, 300) // let the request reach the node before we let go of the port
    }

    fun pauseForUpdate() {
        updating = true
        closeLink()
        connected = false
        status = string(R.string.updating_firmware)
    }

    fun resumeAfterUpdate() {
        updating = false
        status = string(R.string.restarting_new_firmware)
        main.postDelayed({ if (link == null) current?.let { if (it == USB) connectUsb(ask = false) else connect(it) } }, 4000)
    }

    /** 100 = clear node list (favorites stay), 99 = settings back to defaults, 94 = everything incl. keys and Bluetooth pairings. */
    fun reset(kind: Int) {
        admin(Pb().uint(kind, 1)) // nodedb_reset / factory_reset_config / factory_reset_device
        restarting() // every reset restarts the node, clearing the node list too
        // T114s (2.6/2.7) often hang right after wiping, with Bluetooth already off: they only come back on a reset press.
        // The confirmation dialog says so; the status line only fits ~40 characters.
        status = if (kind == 100) string(R.string.clearing_nodes) else string(R.string.resetting_node)
        if (kind == 100) nodes.values.filter { !it.favorite && it.num != myNum }.forEach { nodes.remove(it.num) }
        else prefs().edit { remove("named") } // its name is back to the default: offer to pick one again
        val address = current
        if (kind != 100 && address?.startsWith(TCP) == true) backToBluetooth() // the reset turns Wi-Fi off
        val freezes = resetFreezes() // before disconnect() forgets the firmware version
        if (kind == 94 && address != null && address != USB && !address.startsWith(TCP)) {
            // The node erased its half of our pairing, so this device entry is dead: drop it and let the user pair the
            // node again as a new one (it shows up in the scan once it's no longer in Your devices).
            main.postDelayed({
                prefs().edit { remove("ble") } // first, so the bond receiver doesn't report the unpairing as a failure
                val unpaired = unpair(address)
                forgetSaved(address)
                disconnect()
                status = listOfNotNull(
                    string(if (unpaired) R.string.factory_reset_sent else R.string.factory_reset_sent_unpair),
                    if (freezes) string(R.string.factory_reset_freeze) else null,
                    string(R.string.factory_reset_pair_again),
                ).joinToString(" ")
            }, 1500) // let the reset request reach the node before we drop the link
        }
    }

    /** Forgets the phone's pairing with [address]. Android has no public API for this; removeBond is the hidden one. */
    private fun unpair(address: String): Boolean = runCatching {
        val d = ctx.getSystemService(BluetoothManager::class.java).adapter.getRemoteDevice(address)
        d.bondState == BluetoothDevice.BOND_NONE || d.javaClass.getMethod("removeBond").invoke(d) as Boolean
    }.getOrDefault(false)

    fun setFavorite(num: Long, favorite: Boolean) {
        admin(Pb().uint(if (favorite) 39 else 40, num)) // set_favorite_node / remove_favorite_node, stored on the node
        nodes[num]?.let { nodes[num] = it.copy(favorite = favorite) }
    }

    private fun setRoom(index: Int, settings: ByteArray, role: Int) {
        admin(Pb().msg(33, Pb().uint(1, index.toLong()).bytes(2, settings).uint(3, role.toLong()))) // set_channel
        if (role == 0) rooms.remove(index) else rooms[index] = room(index, settings, role == 1)
        syncMqtt()
    }

    private val mqtt get() = configs[MODULE + 1]?.let(::Msg)
    /** The node's MQTT module is on (as saved on the node). */
    val mqttOn get() = mqtt?.long(1) == 1L
    /** The node has Wi-Fi and it's switched on (as saved): otherwise MQTT can only go through the phone. */
    val wifiOn get() = hasWifi && configs[4]?.let { Msg(it).long(1) } == 1L
    /** The node can reach a server without the phone (the firmware's HAS_NETWORKING): it refuses MQTT without the proxy otherwise. */
    val hasNetwork get() = hasWifi || hasEthernet
    /** The node goes online through the phone (MQTT client proxy, as saved). */
    val mqttProxy get() = mqtt?.long(9) == 1L

    /** The room goes to and comes from the internet (ChannelSettings uplink + downlink). */
    fun online(room: Room) = Msg(room.settings).let { it.long(5) == 1L || it.long(6) == 1L }

    fun setOnline(room: Room, on: Boolean) {
        val v = if (on) 1L else 0L
        setRoom(room.index, room.settings + Pb().set(5, v).set(6, v).build(), if (room.primary) 1 else 2)
    }

    /** The topic name the firmware uses for a room: its name, or the preset's for the unnamed primary room. */
    private fun globalId(room: Room): String = room.name.ifEmpty {
        val l = lora?.let(::Msg)
        if (l == null || l.long(1) != 1L) "Custom"
        else PRESETS.getOrNull(l.long(2).toInt())?.name?.ifEmpty { null } ?: "Invalid"
    }

    /** Where the phone connects for the node in client proxy mode, or null when it shouldn't. Mirrors the firmware's PubSubConfig. */
    private fun mqttTarget(): MqttTarget? {
        val m = mqtt ?: return null
        if (link == null || !connected || demo || m.long(1) != 1L || m.long(9) != 1L || rooms.values.none(::online)) return null
        val tls = m.long(7) == 1L
        val address = m.str(2)
        val (host, port) = address.substringBeforeLast(':').takeIf { address.substringAfterLast(':', "").toIntOrNull() != null }
            ?.let { it to address.substringAfterLast(':').toInt() } ?: (address.ifEmpty { "mqtt.meshtastic.org" } to if (tls) 8883 else 1883)
        val (user, pass) = if (address.isEmpty()) "meshdev" to "large4cats" else m.str(3) to m.str(4)
        val root = m.str(8).ifEmpty { "msh" } + "/2/e/"
        val down = rooms.values.filter { Msg(it.settings).long(6) == 1L }.sortedBy { it.index }.map { root + globalId(it) + "/+" }
        return MqttTarget(host, port, tls, user, pass, "MeshPlus_%08x".format(myNum),
            if (down.isEmpty()) down else down + (root + "PKI/+"))
    }

    private fun syncMqtt() = Mqtt.sync(mqttTarget())

    /** A message from the MQTT server for the node (ToRadio.mqttClientProxyMessage). */
    fun mqttDown(topic: String, payload: ByteArray, retained: Boolean) {
        if (connected) link?.send(Pb().msg(6, Pb().str(1, topic).bytes(2, payload).uint(4, if (retained) 1 else 0)).build())
    }

    /** What Node settings says under Internet, for the MQTT setup saved on the node. */
    fun mqttNote(): String? = when {
        !mqttOn -> null
        rooms.values.none(::online) -> string(R.string.mqtt_no_room)
        mqttProxy -> Mqtt.state.ifEmpty { null }
        wifiOn -> string(R.string.mqtt_via_wifi)
        else -> string(R.string.mqtt_by_itself)
    }

    private fun freeSlot() = (1..7).firstOrNull { it !in rooms }

    /** New private room with a random 256-bit key. Returns its index, or null when all 8 slots are used. */
    fun createRoom(name: String): Int? {
        val index = freeSlot() ?: return null
        val psk = ByteArray(32).also { java.security.SecureRandom().nextBytes(it) }
        setRoom(index, Pb().bytes(2, psk).str(3, name).build(), 2)
        return index
    }

    fun leaveRoom(index: Int) {
        if (index != 0) setRoom(index, ByteArray(0), 0)
    }

    /** Invite link in the format every Meshtastic app understands (meshtastic.org/e/#ChannelSet). */
    fun inviteLink(room: Room): String {
        // Meshtastic apps take an invite's first room for the group's primary one, whose name picks the frequency: any room
        // but the public one carries the slot this node is on.
        val set = Pb().bytes(1, room.settings).also { p ->
            lora?.let { p.bytes(2, if (room.index == 0 && room.name.isEmpty()) it else withSlot(it, primaryName(), firmware)) }
        }
        return INVITE + java.util.Base64.getUrlEncoder().withoutPadding().encodeToString(set.build())
    }

    private fun primaryName() = rooms[0]?.name.orEmpty()

    /**
     * Adds the rooms from an invite link. Returns a message for the user and the first joined room, if any. When the group's
     * radio settings keep this node from hearing it, [mismatch] says so for the user to decide.
     */
    fun join(link: String): Pair<String, Int?> {
        val settings = inviteRooms(link)
        if (settings.isEmpty()) return string(R.string.not_an_invite) to null
        var first: Int? = null
        var said = R.string.joined
        for (s in settings) {
            val r = room(0, s, false)
            val existing = rooms.values.firstOrNull { it.name == r.name && it.psk.contentEquals(r.psk) }
            if (existing != null) { first = first ?: existing.index; continue }
            val index = freeSlot()
            if (index == null) { said = R.string.rooms_full; break }
            setRoom(index, s, 2)
            first = first ?: index
        }
        val own = lora
        if (first != null && own != null) mismatch = inviteRadio(link)?.let { mismatch(it, own, primaryName(), firmware) }
        return string(said) to first
    }

    fun nameAsked() {
        askName = false
        prefs().edit { putBoolean("named", true) }
    }

    /** Whether the history holds message [id] from node [from], whichever node is connected (myNum isn't set yet while a node syncs). */
    fun has(from: Long, id: Long) = all.any { it.from == from && it.id == id }

    private fun add(m: Message) {
        all += m
        save()
    }

    // ponytail: rewrites the whole file per message; switch to append-only if history gets huge
    private fun save() {
        val a = JSONArray()
        all.forEach {
            a.put(JSONObject().put("id", it.id).put("name", it.name).put("text", it.text).put("time", it.time)
                .put("mine", it.mine).put("status", it.status).put("from", it.from)
                .put("channel", it.channel).put("peer", it.peer).put("me", it.me).put("error", it.error))
        }
        file.writeText(a.toString())
    }
}

val SERVICE: UUID = UUID.fromString("6ba1b218-15a8-461f-9fa8-5dcae273eafd")
private val TO_RADIO = UUID.fromString("f75c76d2-129e-4dad-a1dd-7866124401e7")
private val FROM_RADIO = UUID.fromString("2c55e69e-4993-11ed-b878-0242ac120002")
private val FROM_NUM = UUID.fromString("ed9da18c-a800-4f66-a670-aa7547e34453")
private val CCCD = UUID.fromString("00002902-0000-1000-8000-00805f9b34fb")

/**
 * Meshtastic BLE API: write ToRadio, read FromRadio until empty, FromNum notifies when there's more.
 * After a drop, gatt.connect() makes Android reconnect by itself whenever the node comes back in range.
 */
@SuppressLint("MissingPermission")
@Suppress("DEPRECATION", "OVERRIDE_DEPRECATION") // pre-Android 13 GATT APIs, used only below SDK 33
class BleLink(ctx: Context, private val device: BluetoothDevice) : BluetoothGattCallback(), Link {
    private val ops = ArrayDeque<(BluetoothGatt) -> Boolean>() // GATT allows one operation in flight
    private var busy = false
    private var readQueued = false
    private var discovering = false // Android can report the MTU twice; discovering again would cancel in-flight ops
    private var opSeq = 0
    private val timer = Handler(Looper.getMainLooper())
    private var toRadio: BluetoothGattCharacteristic? = null
    private var fromRadio: BluetoothGattCharacteristic? = null
    // Direct connect is fast; after a drop, gatt.connect() waits in the background until the node is back in range.
    private val gatt = device.connectGatt(ctx, false, this, BluetoothDevice.TRANSPORT_LE)

    override fun send(toRadio: ByteArray) = enqueue { g -> this.toRadio?.let { write(g, it, toRadio) } ?: false }

    override fun close() {
        timer.removeCallbacksAndMessages(null)
        gatt.disconnect()
        gatt.close()
    }

    @Synchronized private fun enqueue(op: (BluetoothGatt) -> Boolean) {
        ops.addLast(op)
        if (!busy) next()
    }

    @Synchronized private fun next() {
        busy = false
        while (ops.isNotEmpty()) {
            if (!ops.removeFirst()(gatt)) return wedged() // Android refused it: this GATT handle is stuck busy
            busy = true
            val seq = ++opSeq
            timer.postDelayed({ synchronized(this) { if (busy && opSeq == seq) wedged() } }, 5000) // callback never came
            return
        }
    }

    /** A lost GATT callback leaves Android's handle busy forever; the only cure is a fresh connection. */
    private fun wedged() {
        Log.w("BleLink", "GATT stuck, reconnecting")
        ops.clear()
        Mesh.restartBle(this, device)
    }

    @Synchronized private fun readFromRadio() {
        if (readQueued) return
        readQueued = true
        enqueue { g -> fromRadio?.let { g.readCharacteristic(it) } ?: false }
    }

    private fun write(g: BluetoothGatt, c: BluetoothGattCharacteristic, v: ByteArray) =
        if (Build.VERSION.SDK_INT >= 33) {
            g.writeCharacteristic(c, v, BluetoothGattCharacteristic.WRITE_TYPE_DEFAULT) == BluetoothStatusCodes.SUCCESS
        } else {
            c.writeType = BluetoothGattCharacteristic.WRITE_TYPE_DEFAULT
            c.value = v
            g.writeCharacteristic(c)
        }

    override fun onConnectionStateChange(g: BluetoothGatt, status: Int, state: Int) {
        if (state == BluetoothProfile.STATE_CONNECTED) {
            discovering = false
            g.requestMtu(512)
        } else {
            synchronized(this) { ops.clear(); busy = false; readQueued = false }
            g.connect()
            Mesh.linkDown(this, string(R.string.out_of_reach))
        }
    }

    // When the link survived from an earlier session, Android answers requestMtu from cache *and* the node later
    // rejects the repeated exchange; anything sent in between is lost. So start only once MTU replies go quiet.
    // ponytail: 300ms debounce, tuned on a OnePlus 8 + nRF52 node (reject arrives ~90ms later)
    private val discover = Runnable { if (!discovering) { discovering = true; gatt.discoverServices() } }

    override fun onMtuChanged(g: BluetoothGatt, mtu: Int, status: Int) {
        timer.removeCallbacks(discover)
        timer.postDelayed(discover, 300)
    }

    override fun onServicesDiscovered(g: BluetoothGatt, status: Int) {
        val s = g.getService(SERVICE)
        if (s == null) { Mesh.failed(this, string(R.string.no_mesh_service)); return }
        g.requestConnectionPriority(BluetoothGatt.CONNECTION_PRIORITY_HIGH) // ~4x faster config download
        toRadio = s.getCharacteristic(TO_RADIO)
        fromRadio = s.getCharacteristic(FROM_RADIO)
        val num = s.getCharacteristic(FROM_NUM)
        g.setCharacteristicNotification(num, true)
        enqueue { gg ->
            val d = num.getDescriptor(CCCD)
            val on = BluetoothGattDescriptor.ENABLE_NOTIFICATION_VALUE
            if (Build.VERSION.SDK_INT >= 33) gg.writeDescriptor(d, on) == BluetoothStatusCodes.SUCCESS
            else { d.value = on; gg.writeDescriptor(d) }
        }
        Mesh.linkUp(this)
    }

    override fun onDescriptorWrite(g: BluetoothGatt, d: BluetoothGattDescriptor, status: Int) = next()

    override fun onCharacteristicWrite(g: BluetoothGatt, c: BluetoothGattCharacteristic, status: Int) {
        readFromRadio() // a write usually means the node has something for us (e.g. the config dump)
        next()
    }

    override fun onCharacteristicRead(g: BluetoothGatt, c: BluetoothGattCharacteristic, value: ByteArray, status: Int) {
        synchronized(this) { readQueued = false }
        if (status == BluetoothGatt.GATT_SUCCESS && value.isNotEmpty()) {
            Mesh.fromRadio(this, value)
            readFromRadio() // drain until empty
        }
        next()
    }

    override fun onCharacteristicRead(g: BluetoothGatt, c: BluetoothGattCharacteristic, status: Int) {
        if (Build.VERSION.SDK_INT < 33) onCharacteristicRead(g, c, c.value ?: ByteArray(0), status)
    }

    override fun onCharacteristicChanged(g: BluetoothGatt, c: BluetoothGattCharacteristic, value: ByteArray) = readFromRadio()

    override fun onCharacteristicChanged(g: BluetoothGatt, c: BluetoothGattCharacteristic) {
        if (Build.VERSION.SDK_INT < 33) readFromRadio()
    }
}

/** Meshtastic serial API over USB (CP210x on Heltec V3, native USB CDC on newer boards). */
class UsbLink(private val port: UsbSerialPort) : Link, SerialInputOutputManager.Listener {
    /** The device this port was opened on is no longer attached (it came back as a new one, or was unplugged). */
    fun gone() = Mesh.appContext.getSystemService(UsbManager::class.java).deviceList.values.none { it.deviceName == port.driver.device.deviceName }

    private val deframer = Deframer({ Mesh.fromRadio(this, it) }) { Log.i("NodeLog", it) } // boot/console text between frames
    private val io = SerialInputOutputManager(port, this)

    init {
        port.write(ByteArray(32) { 0xC3.toByte() }, 1000) // wake the serial API before the first frame
        io.start()
    }

    override fun send(toRadio: ByteArray) {
        try {
            port.write(frame(toRadio), 1000)
        } catch (e: Exception) {
            Mesh.linkDown(this, string(R.string.usb_error, e.message.orEmpty()))
        }
    }

    override fun close() {
        io.stop()
        port.close()
    }

    override fun onNewData(data: ByteArray) = deframer.feed(data)
    override fun onRunError(e: Exception) { Mesh.linkDown(this, string(R.string.node_unplugged)) }
}

/**
 * Meshtastic serial API over TCP (port 4403), for nodes on the same Wi-Fi network. Same framing as USB.
 * Keeps reconnecting until closed: the node drops the socket every time it restarts (e.g. after saving settings).
 * [num] is the node's number once known: if it stops answering at [host], it's looked up by mDNS at a new address.
 */
class TcpLink(@Volatile private var host: String, private val num: Long) : Link {
    @Volatile private var closed = false
    @Volatile private var socket: java.net.Socket? = null
    private val writer = java.util.concurrent.Executors.newSingleThreadExecutor()

    init { Thread(::run, "tcp").start() }

    private fun run() {
        var failures = 0
        while (!closed) {
            val (h, port) = tcpEndpoint(host) ?: return Mesh.failed(this, string(R.string.bad_address)).let {}
            try {
                val s = java.net.Socket()
                socket = s
                if (closed) return s.close()
                s.connect(java.net.InetSocketAddress(h, port), 5000)
                s.tcpNoDelay = true
                // The firmware answers every heartbeat (QueueStatus), so silence while its TCP stack still ACKs means the
                // node is hung: TCP_USER_TIMEOUT below can't see that, a read timeout can.
                s.soTimeout = (3 * HEARTBEAT_MS).toInt()
                failures = 0
                // A node that loses power or leaves the network never closes the socket, and Android would keep resending
                // for ~15 min. Give up on data it doesn't acknowledge for DEAD_MS instead: a heartbeat goes every HEARTBEAT_MS.
                try {
                    ParcelFileDescriptor.fromSocket(s).use { Os.setsockoptInt(it.fileDescriptor, OsConstants.IPPROTO_TCP, OsConstants.TCP_USER_TIMEOUT, DEAD_MS) }
                } catch (e: Exception) {
                    Log.w("TcpLink", "TCP_USER_TIMEOUT: ${e.message}")
                }
                val deframer = Deframer({ Mesh.fromRadio(this, it) })
                s.getOutputStream().write(ByteArray(32) { 0xC3.toByte() }) // same wake-up as the serial API
                Mesh.linkUp(this)
                val input = s.getInputStream()
                val buf = ByteArray(1024)
                while (true) {
                    val n = input.read(buf)
                    if (n < 0) break
                    deframer.feed(buf.copyOf(n))
                }
            } catch (e: Exception) {
                if (!closed) Log.w("TcpLink", "$host: ${e.message}")
                failures++
            }
            socket?.let { runCatching { it.close() } }
            if (closed) return
            Mesh.linkDown(this, string(R.string.out_of_reach))
            // Maybe it got a new address from the router: ask mDNS, right away and then every ~2 min while it's away.
            if (num != 0L && failures % 15 == 1) find()?.takeIf { it != host }?.let { host = it; Mesh.tcpMoved(this, it) }
            Thread.sleep(3000)
        }
    }

    /** The address the node with [num] announces over mDNS, if it shows up within a few seconds. */
    private fun find(): String? {
        val id = "!%08x".format(num)
        val done = java.util.concurrent.CountDownLatch(1)
        var at: String? = null
        val stop = browseWifiNodes(Mesh.appContext) { _, h, i -> if (i == id && at == null) { at = h; done.countDown() } }
        done.await(8, java.util.concurrent.TimeUnit.SECONDS)
        stop()
        return at
    }

    override fun send(toRadio: ByteArray) {
        val s = socket ?: return
        writer.execute { runCatching { s.getOutputStream().write(frame(toRadio)) } } // a dead socket: the reader notices and reconnects
    }

    /** Drops the current socket; the loop reconnects. */
    fun drop() { socket?.let { runCatching { it.close() } } }

    override fun close() {
        closed = true
        socket?.let { runCatching { it.close() } }
        writer.shutdown()
    }

    companion object {
        const val HEARTBEAT_MS = 30_000L
        const val DEAD_MS = 20_000
    }
}
