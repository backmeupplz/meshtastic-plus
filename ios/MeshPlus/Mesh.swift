import CoreBluetooth
import Foundation
import Security
import UIKit
import UserNotifications

struct Message: Codable, Equatable {
    var id: Int64
    var name: String
    var text: String
    var time: Double // ms since 1970, like the Android app
    var mine: Bool
    var status = ""
    var from: Int64 = 0
    var channel = 0
    var peer: Int64 = 0 // != 0: direct message with that node
    var me: Int64 = 0 // the node this message belongs to, so each node keeps its own history
    // Why it failed: the firmware's Routing.Error, or TX_OFF. Optional, or a history saved without it wouldn't load.
    var error: Int?
    var convo: String { convoKey(channel, peer) }

    /// The mesh's answer to sending this: `error` 0 = it got through, else why not. "✓✓" = the recipient's node has it;
    /// "✓" = only heard passed on by another node (all a room message can get; the firmware reports it as from our own node).
    mutating func answered(_ error: Int, by: Int64, txOff: Bool) {
        // Delivered stays delivered, and once relayed a room message stays relayed: one that reached the internet can still
        // time out on the radio side. A relayed DM can still fail: nobody answers, or the recipient's node refuses it.
        if status == "✓✓" || status == "✓" && peer == 0 { return }
        if error == 0 { status = peer != 0 && by == peer ? "✓✓" : "✓"; self.error = nil; return }
        status = "✗"
        // With Transmit off nothing went out: older firmware reports that as "no answer" (5), newer as "disabled" (34).
        self.error = txOff && (error == 5 || error == DISABLED) ? TX_OFF : error
    }
}

// The firmware drops a text that comes within 2 s of the last one, and up to 2.7 its "too soon" reply never reaches us.
private let TEXT_GAP = 2.5

let TX_OFF = -1
private let DISABLED = 34 // the firmware's ERRNO_DISABLED

/// Why a message failed, in words (Routing.Error in the firmware's mesh.proto); nil when it's not known.
func failReason(_ error: Int?, dm: Bool) -> String? {
    switch error ?? 0 {
    case 0: return nil
    case TX_OFF: return String(localized: "Your node only listens. Turn on Transmit in Node settings → Radio.")
    case 1, 3, 5, 8: return dm ? String(localized: "No answer. They may be off or out of range.") : String(localized: "No nearby node was heard passing it on.")
    case 6 where dm: return String(localized: "It reached their node, but the node couldn't decrypt it.")
    case 9: return String(localized: "Your node used up its legal airtime for this hour. Try again later.")
    case 35: return String(localized: "Their node doesn't have your encryption key yet. Try again in a minute.")
    case 38: return String(localized: "Sent too soon after the last message. Wait a few seconds.")
    case 39: return String(localized: "Your node doesn't have their encryption key yet. Try again once it hears from them.")
    case let code: return String(localized: "Error code \(code)")
    }
}

func convoKey(_ channel: Int, _ peer: Int64) -> String { peer != 0 ? "dm:\(peer)" : "ch:\(channel)" }
/// Device config with node_info_broadcast_secs 0 ("default") made the 3-hour default it stands for: on any device save,
/// firmware raises values under its 1-hour minimum to 1 hour, so a 0 sent back would turn into hourly announcements.
func nodeInfoDefault(_ device: [UInt8]) -> [UInt8] { (Msg(device)?.long(7) ?? 0) == 0 ? device + Pb().set(7, 10800).build : device }
func hexId(_ num: Int64) -> String { String(format: "!%08x", UInt32(truncatingIfNeeded: num)) }
func nowMs() -> Double { Date().timeIntervalSince1970 * 1000 }

struct Node: Equatable {
    var num: Int64
    var long = "", short = ""
    var lastHeard: Double = 0
    var snr: Float?
    var hops: Int?
    var favorite = false
    var battery: Int?
    var voltage: Float?
    var lat: Double?, lon: Double? // last shared position (GPS or fixed)

    var name: String { long.isEmpty ? hexId(num) : long }
    func online(_ now: Double) -> Bool { now - lastHeard < 2 * 3600_000 } // same 2h rule as the official apps
    /// "Battery 62% · 3.71 V" / "Plugged in · 4.18 V": the voltage shows whether a battery is there and charging.
    var power: String? {
        let parts = [battery.map { $0 > 100 ? String(localized: "Plugged in") : String(localized: "Battery \($0)%") }, voltage.flatMap { $0 > 0 ? String(format: "%.2f V", $0) : nil }]
            .compactMap { $0 }
        return parts.isEmpty ? nil : parts.joined(separator: " · ")
    }
}

/// A Meshtastic channel ("room"): anyone with its name and key can read and write it.
struct Room: Equatable {
    let index: Int, name: String, psk: [UInt8], primary: Bool, settings: [UInt8]
    var title: String { name.isEmpty ? (psk == [1] ? String(localized: "Public") : String(localized: "Primary")) : name }
    var isPublic: Bool { psk.count <= 1 } // no key, or one of the well-known default keys
}

/// A device used before: its Bluetooth identifier and the node's name.
struct Saved: Equatable {
    let key: String
    var name: String
}

protocol RadioLink: AnyObject {
    func send(_ toRadio: [UInt8])
    func close()
}

let BROADCAST: Int64 = 0xFFFF_FFFF
private let TEXT_APP: Int64 = 1, POSITION_APP: Int64 = 3, NODEINFO_APP: Int64 = 4, ROUTING_APP: Int64 = 5, ADMIN_APP: Int64 = 6, TELEMETRY_APP: Int64 = 67
private let STORE_FORWARD_APP: Int64 = 65
private let MESH_GAP = 15 * 60_000.0 // heard nobody this long: the node was out of the mesh (or off, or away from the phone)
/// A stored message in a server's StoreAndForward reply: its text, and whether it was a DM to us (rr 8) or a room's (rr 9).
func storedText(_ payload: [UInt8]) -> ([UInt8], Bool)? {
    guard let sf = Msg(payload), let t = sf.bytes(5), (8...9).contains(sf.long(1)) else { return nil }
    return (t, sf.long(1) == 8)
}

/// Channel names the firmware gives a preset's default room; with the default key, S&F servers refuse requests there.
private let PRESET_NAMES: Set<String> = ["LongFast", "LongSlow", "LongMod", "LongTurbo", "VLongSlow", "MediumSlow", "MediumFast",
                                          "ShortSlow", "ShortFast", "ShortTurbo", "LiteFast", "LiteSlow", "NarrowFast", "NarrowSlow", "TinyFast",
                                          "TinySlow", "MediumTurbo", "Custom"]
private let INVITE = "https://meshtastic.org/e/#"
let DEMO = "demo" // `Mesh.current` while the simulated node is in use
let MODULE = 100 // `Mesh.configs` key offset for ModuleConfig sections

func randomId() -> Int64 { Int64.random(in: 1...0xFFFF_FFFF) }

/// The whole app state, like the Android app's Mesh object.
final class Mesh: ObservableObject {
    static let shared = Mesh()

    @Published private var all: [Message] = []
    @Published var nodes: [Int64: Node] = [:]
    @Published var rooms: [Int: Room] = [:] // by channel index, 0 = primary
    @Published var lastRead: [String: Double] = [:] // "node/conversation" -> time it was last open
    @Published private var muted: Set<String> = [] // "node/conversation" that don't notify
    @Published var blocked: Set<Int64> = [] // nodes whose messages are hidden on this phone
    @Published var banned: Set<Int64> = [] // nodes the developer removed after reports (meshplus.app/blocklist.json), hidden everywhere
    @Published var filter = true // mask objectionable words (Settings)
    @Published var saved: [Saved] = [] // devices used before
    @Published var current: String? // key of the device we're on, as in `saved`
    @Published var status = ""
    @Published var transport = "" // "Bluetooth" / "Demo"
    private var target: String? // name of the node being connected to, for "Connecting to …"
    @Published var active = false // a link exists: pairing, connecting or connected
    @Published var ready = false // synced with the node at least once on this link
    @Published var connected = false // link is up right now
    private var lastMeshRx = 0.0 // when we last heard another node, live or from the node's queue
    @Published var askName = false // node still has its factory name: offer to pick one
    @Published var region = -1 // LoRa region code, 0 = unset (radio won't transmit), -1 = not known yet
    @Published var myNum: Int64 = 0
    @Published var myLong = ""
    @Published var myShort = ""
    @Published var configs: [Int: [UInt8]] = [:] // the node's Config sections as received, by oneof field (6 = LoRa); ModuleConfig ones at MODULE + field (101 = MQTT)
    @Published var firmware = "" // DeviceMetadata.firmware_version
    @Published var hwModel = 0 // HardwareModel enum
    @Published var pioEnv = "" // exact firmware build target, e.g. heltec-mesh-node-t114 (firmware 2.6+)
    @Published var hasWifi = false
    @Published var hasEthernet = false
    @Published var agreedTerms = false // the community rules were accepted on this phone
    @Published var pendingConvo: String? // a notification was tapped
    var visible = false // the app is on screen
    var openConvo: String? // conversation on screen, so its messages don't notify

    private let defaults = UserDefaults.standard
    private var link: RadioLink?
    private var nextText = 0.0 // when the node takes the next text (system uptime)
    private var heartbeat: Timer?
    private let file = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
        .appendingPathComponent("messages.json")
    private var lora: [UInt8]? { configs[6] }

    /// History of the connected node only, without blocked nodes.
    var messages: [Message] {
        all.filter { $0.me == myNum && ($0.mine || !hidden($0.from)) && !hidden($0.peer) }
    }

    func hidden(_ num: Int64) -> Bool { blocked.contains(num) || banned.contains(num) }

    /// The developer's list of nodes removed after reports. Kept from the last fetch when offline.
    func fetchBanned() {
        URLSession.shared.dataTask(with: URL(string: "https://meshplus.app/blocklist.json")!) { data, _, _ in
            guard let data, let ids = try? JSONDecoder().decode([String].self, from: data) else { return }
            let nums = ids.compactMap { Int64($0.trimmingCharacters(in: CharacterSet(charactersIn: "!")), radix: 16) }
            DispatchQueue.main.async {
                self.banned = Set(nums)
                self.defaults.set(nums, forKey: "banned")
            }
        }.resume()
    }

    /// Tells the developer about a report or block (reports.meshplus.app sends it to them on Telegram). Reports wait in
    /// `reports` while the phone is offline and go out on a later try.
    func report(_ kind: String, _ num: Int64, _ messages: some Sequence<Message>) {
        let place: String? = messages.first(where: { _ in true }).map { $0.peer != 0 ? "direct message" : "room " + (rooms[$0.channel]?.title ?? "#\($0.channel)") }
        let r: [String: Any] = [
            "kind": kind, "node": hexId(num), "name": nameOf(num), "place": place ?? "", "demo": demo,
            "messages": messages.map { ["time": Date(timeIntervalSince1970: $0.time / 1000).ISO8601Format(), "text": $0.text] },
            "app": Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "", "os": osName,
        ]
        guard let data = try? JSONSerialization.data(withJSONObject: r) else { return }
        defaults.set((defaults.array(forKey: "reports") as? [Data] ?? []) + [data], forKey: "reports")
        sendReports()
    }

    func sendReports() {
        if CommandLine.arguments.contains("-uitest") { return } // UI tests file nothing
        for data in defaults.array(forKey: "reports") as? [Data] ?? [] {
            var req = URLRequest(url: URL(string: "https://reports.meshplus.app/report")!)
            req.httpMethod = "POST"
            req.setValue("application/json", forHTTPHeaderField: "Content-Type")
            req.httpBody = data
            URLSession.shared.dataTask(with: req) { _, res, _ in
                // 400: a report the server will never take, so it's dropped too
                guard let code = (res as? HTTPURLResponse)?.statusCode, code == 200 || code == 400 else { return }
                DispatchQueue.main.async {
                    self.defaults.set((self.defaults.array(forKey: "reports") as? [Data] ?? []).filter { $0 != data }, forKey: "reports")
                }
            }.resume()
        }
    }

    func setFilter(_ on: Bool) {
        filter = on
        defaults.set(on, forKey: "filter")
    }

    private init() {
        if CommandLine.arguments.contains("-uitest") { // UI tests start from a fresh install
            UserDefaults.standard.removePersistentDomain(forName: Bundle.main.bundleIdentifier!)
            try? FileManager.default.removeItem(at: file)
        }
        agreedTerms = defaults.bool(forKey: "terms")
        if let data = try? Data(contentsOf: file), let list = try? JSONDecoder().decode([Message].self, from: data) { all = list }
        lastRead = defaults.dictionary(forKey: "read") as? [String: Double] ?? [:]
        muted = Set(defaults.stringArray(forKey: "muted") ?? [])
        blocked = Set((defaults.array(forKey: "blocked") as? [Int64]) ?? [])
        banned = Set((defaults.array(forKey: "banned") as? [Int64]) ?? [])
        filter = defaults.object(forKey: "filter") as? Bool ?? true
        fetchBanned()
        sendReports()
        saved = (defaults.array(forKey: "saved") as? [[String]] ?? []).compactMap { $0.count == 2 ? Saved(key: $0[0], name: $0[1]) : nil }
        // Reconnect on launch to the last node.
        if let last = defaults.string(forKey: "ble") { connect(last) }
    }

    // MARK: Connections

    /// Connects to a device from `saved`.
    func connect(_ key: String) {
        guard let id = UUID(uuidString: key) else { return }
        disconnect()
        active = true
        transport = "Bluetooth"
        current = key
        target = savedName(key)
        status = linkStatus(syncing: false)
        Bluetooth.shared.whenOn { [self] in
            guard current == key, link == nil else { return }
            if let p = Bluetooth.shared.peripheral(id) { connectBle(p) }
            else { forgetSaved(key); disconnect(); status = String(localized: "That node isn't known to this phone anymore. Find it below to pair it again.") }
        }
    }

    func connectBle(_ p: CBPeripheral) {
        disconnect()
        active = true
        transport = "Bluetooth"
        current = p.identifier.uuidString
        defaults.set(current, forKey: "ble")
        target = savedName(p.identifier.uuidString) ?? p.name
        status = linkStatus(syncing: false)
        link = BleLink(p)
    }

    /// The simulated node: try the app without a radio (also what App Review uses).
    func connectDemo() {
        disconnect()
        active = true
        transport = "Demo"
        current = DEMO
        status = linkStatus(syncing: false)
        let demo = DemoLink()
        link = demo
        linkUp(demo)
    }

    var demo: Bool { current == DEMO }

    /// "Connecting to Maya's node…" while the link comes up, "Syncing with …" once it's up and the node sends its state.
    private func linkStatus(syncing: Bool) -> String {
        if demo { return syncing ? String(localized: "Syncing with the demo node…") : String(localized: "Connecting to the demo node…") }
        if let target { return syncing ? String(localized: "Syncing with \(target)…") : String(localized: "Connecting to \(target)…") }
        return syncing ? String(localized: "Syncing with your node…") : String(localized: "Connecting to your node…")
    }

    func agree() {
        agreedTerms = true
        defaults.set(true, forKey: "terms")
    }

    private func closeLink() {
        heartbeat?.invalidate()
        link?.close()
        link = nil
        syncMqtt()
    }

    func disconnect() {
        closeLink()
        current = nil
        active = false
        ready = false
        connected = false
        status = ""
        rooms = [:]
        configs = [:]
        firmware = ""; hwModel = 0; pioEnv = ""; hasWifi = false; hasEthernet = false
        nodes = [:] // each node has its own node list and favorites
        myNum = 0
    }

    /// User pressed Disconnect: also forget the node so we don't auto-reconnect next launch.
    func forget() {
        defaults.removeObject(forKey: "ble")
        disconnect()
    }

    private func savedName(_ key: String) -> String? { saved.first { $0.key == key }.flatMap { $0.name.isEmpty ? nil : $0.name } }

    func forgetSaved(_ key: String) {
        saved.removeAll { $0.key == key }
        saveSaved()
    }

    private func saveSaved() { defaults.set(saved.map { [$0.key, $0.name] }, forKey: "saved") }

    func linkUp(_ from: RadioLink) {
        guard from === link else { return }
        status = status == linkStatus(syncing: false) ? linkStatus(syncing: true) : String(localized: "Syncing…")
        from.send(Pb().uint(3, randomId()).build) // want_config_id: node replays its state + queued messages
        heartbeat?.invalidate()
        heartbeat = Timer.scheduledTimer(withTimeInterval: 60, repeats: true) { [weak self] _ in
            self?.link?.send(Pb().msg(7, Pb()).build) // keeps the API session alive
        }
    }

    func linkDown(_ from: RadioLink, _ reason: String) {
        guard from === link else { return }
        connected = false
        status = reason
        syncMqtt()
    }

    /// The device isn't speaking Meshtastic, or pairing failed: stop retrying, show why.
    func failed(_ from: RadioLink, _ reason: String) {
        guard from === link else { return }
        closeLink()
        active = false
        connected = false
        status = reason
    }

    func fromRadio(_ from: RadioLink, _ bytes: [UInt8]) {
        guard from === link, let fr = Msg(bytes) else { return }
        handle(fr)
    }

    private func handle(_ fr: Msg) {
        if let m = fr.msg(3) { myNum = m.long(1); pioEnv = m.str(13) }
        if let ni = fr.msg(4) {
            let num = ni.long(1)
            var n = nodes[num] ?? Node(num: num)
            n.lastHeard = max(n.lastHeard, Double(ni.long(5)) * 1000)
            if let snr = ni.float(4) { n.snr = snr }
            if ni.has(9) { n.hops = Int(ni.long(9)) }
            n.favorite = ni.long(10) == 1
            if let dm = ni.msg(6) { metrics(&n, dm) }
            if let p = ni.msg(3), let (lat, lon) = latLon(p) { n.lat = lat; n.lon = lon }
            nodes[num] = n
            if let u = ni.msg(2) { user(num, u) }
        }
        if let c = fr.msg(5) { // Config: one section per frame
            for k in c.fields.keys { configs[k] = k == 1 ? nodeInfoDefault(c.bytes(k) ?? []) : c.bytes(k) ?? [] }
            if let lora = c.bytes(6) { region = Int(Msg(lora)?.long(7) ?? 0) }
        }
        if let c = fr.msg(9) { for k in c.fields.keys { configs[MODULE + k] = c.bytes(k) ?? [] } } // ModuleConfig, one section per frame
        if let m = fr.msg(14) { Mqtt.shared.publish(m.str(1), m.bytes(2) ?? m.bytes(3) ?? [], retain: m.long(4) == 1) } // MqttClientProxyMessage
        if let md = fr.msg(13) { firmware = md.str(1); hwModel = Int(md.long(9)); hasWifi = md.long(4) == 1; hasEthernet = md.long(6) == 1 } // DeviceMetadata
        if let c = fr.msg(10) {
            let index = Int(c.long(1)), role = c.long(3)
            rooms[index] = role == 0 ? nil : room(index, c.bytes(2) ?? [], role == 1)
        }
        if fr.has(7) {
            connected = true
            status = String(localized: "Connected")
            // Nodes without GPS have no clock; without this their timestamps (last heard, message times) are garbage.
            admin(Pb().fixed32(43, Int64(Date().timeIntervalSince1970))) // set_time_only
            if !ready { askName = myLong.range(of: "^Meshtastic [0-9a-f]{4}$", options: .regularExpression) != nil && !defaults.bool(forKey: "named") }
            ready = true
            if let key = current, key != DEMO {
                saved.removeAll { $0.key == key }
                saved.insert(Saved(key: key, name: myLong), at: 0)
                saveSaved()
            }
            Notify.ask()
            syncMqtt()
        }
        if let p = fr.msg(2) { packet(p) }
        // QueueStatus: with Transmit off, newer firmware drops a message with only this, no routing reply.
        if let q = fr.msg(11), q.long(1) == DISABLED, txOff { answered(q.long(4), DISABLED, by: myNum) }
    }

    /// DeviceMetrics: battery level and voltage.
    private func metrics(_ n: inout Node, _ m: Msg) {
        if m.has(1) { n.battery = Int(m.long(1)) }
        if let v = m.float(2) { n.voltage = v }
    }

    private func room(_ index: Int, _ settings: [UInt8], _ primary: Bool) -> Room {
        let m = Msg(settings)
        return Room(index: index, name: m?.str(3) ?? "", psk: m?.bytes(2) ?? [], primary: primary, settings: settings)
    }

    private func user(_ num: Int64, _ u: Msg) {
        var n = nodes[num] ?? Node(num: num)
        n.long = u.str(2); n.short = u.str(3)
        nodes[num] = n
        if num == myNum { myLong = u.str(2); myShort = u.str(3); if hwModel == 0 { hwModel = Int(u.long(5)) } }
    }

    private func packet(_ p: Msg) {
        let from = p.long(1)
        let sfText = p.msg(4).map { $0.long(1) == STORE_FORWARD_APP && storedText($0.bytes(2) ?? []) != nil } ?? false // history: from = original sender
        if from != myNum && from != 0 && !sfText {
            if nowMs() - lastMeshRx > MESH_GAP { askHistory() }
            lastMeshRx = nowMs()
            var n = nodes[from] ?? Node(num: from)
            n.lastHeard = nowMs()
            if let snr = p.float(8) { n.snr = snr }
            let hopStart = p.long(15)
            if hopStart > 0 { n.hops = Int(hopStart - p.long(9)) }
            nodes[from] = n
        }
        guard let d = p.msg(4) else { return } // still encrypted = not on one of our channels
        let payload = d.bytes(2) ?? []
        switch d.long(1) {
        case TEXT_APP:
            let dm = p.long(2) == myNum && from != myNum
            // A server's answer to askHistory() when it's busy or the room is public: not for people.
            let t = String(decoding: payload, as: UTF8.self)
            if dm && (t.hasPrefix("S&F - Busy") || t.hasPrefix("S&F not permitted")) { return }
            text(p, payload, dm: dm)
        case STORE_FORWARD_APP:
            // StoreAndForward from a server: a stored DM to us or room message, with its original id (dedupes it) and sender.
            if let (t, dm) = storedText(payload) { text(p, t, dm: dm) }
        case NODEINFO_APP:
            if let u = Msg(payload) { user(from, u) }
        case POSITION_APP:
            if let p = Msg(payload), let (lat, lon) = latLon(p) {
                var n = nodes[from] ?? Node(num: from)
                n.lat = lat; n.lon = lon
                nodes[from] = n
            }
        case TELEMETRY_APP:
            if let dm = Msg(payload)?.msg(2), var n = nodes[from] { metrics(&n, dm); nodes[from] = n }
        case ROUTING_APP:
            answered(d.long(6), Int(Msg(payload)?.long(3) ?? 0), by: from)
        default: break
        }
    }

    private var txOff: Bool { configs[6].flatMap { Msg($0) }.map { $0.long(9) == 0 } ?? false } // Config.lora.tx_enabled

    private func answered(_ id: Int64, _ error: Int, by: Int64) {
        guard let i = all.firstIndex(where: { $0.mine && $0.me == myNum && $0.id == id }) else { return }
        all[i].answered(error, by: by, txOff: txOff)
        save()
    }

    private func text(_ p: Msg, _ payload: [UInt8], dm: Bool) {
        let from = p.long(1)
        let id = p.long(6)
        if id != 0 && all.contains(where: { $0.me == myNum && $0.id == id && !$0.mine }) { return } // node replays its queue, servers their history
        let rx = Double(p.long(7)) * 1000
        let m = Message(id: id, name: nodes[from]?.name ?? hexId(from), text: String(decoding: payload, as: UTF8.self),
                        time: rx > 1_600_000_000_000 ? rx : nowMs(), mine: from == myNum, from: from,
                        channel: dm ? 0 : Int(p.long(3)), peer: dm ? from : 0, me: myNum)
        add(m)
        if !m.mine { Notify.message(m) }
    }

    /// Back after a gap: ask Store & Forward servers for what the node missed (CLIENT_HISTORY, their own window). Broadcast,
    /// so every server that shares the room answers; they refuse a preset's default room, so the first room that isn't one.
    // ponytail: one room; a server that only shares a later room stays silent. Ask per room, spaced out, if that bites.
    private func askHistory() {
        guard connected, !demo,
              let room = rooms.values.sorted(by: { $0.index < $1.index })
                  .first(where: { !($0.psk == [1] && ($0.name.isEmpty || PRESET_NAMES.contains($0.name))) }) else { return }
        let data = Pb().uint(1, STORE_FORWARD_APP).bytes(2, Pb().uint(1, 65).build) // rr = CLIENT_HISTORY
        link?.send(Pb().msg(1, Pb().fixed32(2, BROADCAST).uint(3, Int64(room.index)).msg(4, data).fixed32(6, randomId())).build)
    }

    // MARK: Messages

    /// Channel message when `peer` is 0, else a DM (the firmware picks the channel and end-to-end encrypts it).
    func send(_ text: String, channel: Int, peer: Int64) {
        let id = randomId()
        let data = Pb().uint(1, TEXT_APP).str(2, text)
        let packet = Pb().fixed32(2, peer != 0 ? peer : BROADCAST).uint(3, Int64(channel)).msg(4, data).fixed32(6, id).uint(10, 1) // want_ack
        let bytes = Pb().msg(1, packet).build
        add(Message(id: id, name: myLong, text: text, time: nowMs(), mine: true, status: "…", from: myNum, channel: channel, peer: peer, me: myNum))
        markRead(convoKey(channel, peer))
        let to = link, now = ProcessInfo.processInfo.systemUptime, at = max(now, nextText)
        nextText = at + TEXT_GAP
        if at == now { to?.send(bytes); return }
        DispatchQueue.main.asyncAfter(deadline: .now() + (at - now)) { [self] in
            if to === link && connected { to?.send(bytes); return }
            // the node went away meanwhile: offer to retry
            if let i = all.firstIndex(where: { $0.mine && $0.id == id }) { all[i].status = "✗"; save() }
        }
    }

    func retry(_ m: Message) {
        all.removeAll { $0 == m }
        send(m.text, channel: m.channel, peer: m.peer)
    }

    func unread(_ convo: String) -> Int {
        let since = lastRead["\(myNum)/\(convo)"] ?? 0
        return messages.filter { !$0.mine && $0.convo == convo && $0.time > since }.count
    }

    /// Muted conversations still collect messages and unread counts, they just don't notify. Per node, like rooms.
    func isMuted(_ convo: String, me: Int64? = nil) -> Bool { muted.contains("\(me ?? myNum)/\(convo)") }

    func toggleMute(_ convo: String) {
        let key = "\(myNum)/\(convo)"
        if muted.remove(key) == nil { muted.insert(key) }
        defaults.set(Array(muted), forKey: "muted")
    }

    func markRead(_ convo: String) {
        lastRead["\(myNum)/\(convo)"] = nowMs()
        defaults.set(lastRead, forKey: "read")
    }

    /// Hides everything from `num` on this phone: its messages, its DMs and their notifications.
    func setBlocked(_ num: Int64, _ on: Bool) {
        if on { blocked.insert(num) } else { blocked.remove(num) }
        defaults.set(Array(blocked), forKey: "blocked")
    }

    /// The name a node had when we last saw a message from it (blocked nodes may not be in the current node list).
    func nameOf(_ num: Int64) -> String {
        nodes[num]?.name ?? all.last { $0.from == num && !$0.mine }?.name ?? hexId(num)
    }

    // MARK: Node admin

    /// Sends an AdminMessage to our own node.
    private func admin(_ m: Pb) {
        let packet = Pb().fixed32(2, myNum).msg(4, Pb().uint(1, ADMIN_APP).msg(2, m)).fixed32(6, randomId())
        link?.send(Pb().msg(1, packet).build)
    }

    func setOwner(_ long: String, _ short: String) {
        if long == myLong && short == myShort { return nameAsked() } // the node ignores an unchanged name: no restart
        admin(Pb().msg(32, Pb().str(2, long).str(3, short))) // set_owner
        myLong = long; myShort = short
        status = String(localized: "Restarting to apply changes…")
        var n = nodes[myNum] ?? Node(num: myNum)
        n.long = long; n.short = short
        nodes[myNum] = n
        nameAsked()
    }

    /// In a transaction like any other setting: firmware 2.8+ applies a bare LoRa set_config live and never restarts.
    /// Transmit power goes back to the region's maximum: the firmware clamps it to the old region's limit and saves that
    /// number, so moving to a region with a higher limit would otherwise keep the lower one. A frequency slot or override
    /// is dropped too: it belongs to the old region's band (the firmware refuses a region change to one without that slot).
    func saveRegion(_ code: Int) {
        if lora != nil { saveSettings([6: Pb().uint(7, Int64(code)).set(10, 0).set(11, 0).fixed32(14, 0)]) }
    }

    /// Changes several config fields at once: `changes` maps Config section (1 = device … 7 = bluetooth) to the fields
    /// to override. Wrapped in an edit transaction so the node saves everything and restarts once.
    func saveSettings(_ changes: [Int: Pb]) {
        admin(Pb().uint(64, 1)) // begin_edit_settings
        for (section, fields) in changes { // set_module_config / set_config
            admin(Pb().msg(section > MODULE ? 35 : 34, Pb().bytes(section % MODULE, (configs[section] ?? []) + fields.build)))
        }
        admin(Pb().uint(65, 1)) // commit_edit_settings: save + restart
        for (section, fields) in changes { configs[section] = (configs[section] ?? []) + fields.build }
        if let l = configs[6] { region = Int(Msg(l)?.long(7) ?? 0) }
        status = String(localized: "Restarting to apply changes…")
    }

    /// 100 = clear node list (favorites stay), 99 = settings back to defaults, 94 = everything incl. keys and Bluetooth pairings.
    func reset(_ kind: Int) {
        admin(Pb().uint(kind, 1)) // nodedb_reset / factory_reset_config / factory_reset_device
        status = kind == 100 ? String(localized: "Clearing the node list…") : String(localized: "Resetting the node…")
        if kind == 100 { for n in nodes.values where !n.favorite && n.num != myNum { nodes[n.num] = nil } }
        else { defaults.removeObject(forKey: "named") } // its name is back to the default: offer to pick one again
        guard kind == 94, let key = current, key != DEMO else { return }
        let freezes = resetFreezes() // before disconnect() forgets the firmware version
        // The node erased its half of the pairing, so this device entry is dead. iOS has no API to drop our half.
        DispatchQueue.main.asyncAfter(deadline: .now() + 1.5) { [self] in // let the request reach the node first
            defaults.removeObject(forKey: "ble")
            forgetSaved(key)
            disconnect()
            status = freezes
                ? String(localized: "Factory reset sent. In iOS Settings → Bluetooth, tap ⓘ next to the node and choose Forget This Device. When its screen stops changing, press its reset button once (a firmware bug fixed in 2.8.1). Then find it below and pair it with the new PIN.")
                : String(localized: "Factory reset sent. In iOS Settings → Bluetooth, tap ⓘ next to the node and choose Forget This Device. Then find it below and pair it with the new PIN.")
        }
    }

    func setFavorite(_ num: Int64, _ favorite: Bool) {
        admin(Pb().uint(favorite ? 39 : 40, num)) // set_favorite_node / remove_favorite_node, stored on the node
        nodes[num]?.favorite = favorite
    }

    private func setRoom(_ index: Int, _ settings: [UInt8], _ role: Int) {
        admin(Pb().msg(33, Pb().uint(1, Int64(index)).bytes(2, settings).uint(3, Int64(role)))) // set_channel
        rooms[index] = role == 0 ? nil : room(index, settings, role == 1)
        syncMqtt()
    }

    // MARK: Internet (MQTT)

    private var mqtt: Msg? { configs[MODULE + 1].flatMap(Msg.init) }
    /// The node's MQTT module is on (as saved on the node).
    var mqttOn: Bool { mqtt?.long(1) == 1 }
    /// The node has Wi-Fi and it's switched on (as saved): otherwise MQTT can only go through the phone.
    var wifiOn: Bool { hasWifi && configs[4].flatMap(Msg.init)?.long(1) == 1 }
    /// The node can reach a server without the phone (the firmware's HAS_NETWORKING): it refuses MQTT without the proxy otherwise.
    var hasNetwork: Bool { hasWifi || hasEthernet }
    /// The node goes online through the phone (MQTT client proxy, as saved).
    var mqttProxy: Bool { mqtt?.long(9) == 1 }

    /// The room goes to and comes from the internet (ChannelSettings uplink + downlink).
    func online(_ room: Room) -> Bool { Msg(room.settings).map { $0.long(5) == 1 || $0.long(6) == 1 } ?? false }

    func setOnline(_ room: Room, _ on: Bool) {
        setRoom(room.index, room.settings + Pb().set(5, on ? 1 : 0).set(6, on ? 1 : 0).build, room.primary ? 1 : 2)
    }

    /// The topic name the firmware uses for a room: its name, or the preset's for the unnamed primary room.
    private func globalId(_ room: Room) -> String {
        if !room.name.isEmpty { return room.name }
        guard let l = lora.flatMap(Msg.init), l.long(1) == 1 else { return "Custom" }
        let i = Int(l.long(2))
        return i < PRESETS.count && !PRESETS[i].name.isEmpty ? PRESETS[i].name : "Invalid"
    }

    /// Where the phone connects for the node in client proxy mode, or nil when it shouldn't. Mirrors the firmware's PubSubConfig.
    private func mqttTarget() -> MqttTarget? {
        guard let m = mqtt, link != nil, connected, !demo, !CommandLine.arguments.contains("-uitest"),
              m.long(1) == 1, m.long(9) == 1, rooms.values.contains(where: online) else { return nil }
        let tls = m.long(7) == 1, address = m.str(2)
        var host = address.isEmpty ? "mqtt.meshtastic.org" : address, port: UInt16 = tls ? 8883 : 1883
        if let colon = address.lastIndex(of: ":"), let p = UInt16(address[address.index(after: colon)...]) { host = String(address[..<colon]); port = p }
        let root = (m.str(8).isEmpty ? "msh" : m.str(8)) + "/2/e/"
        let down = rooms.values.filter { Msg($0.settings)?.long(6) == 1 }.sorted { $0.index < $1.index }.map { root + globalId($0) + "/+" }
        return MqttTarget(host: host, port: port, tls: tls, user: address.isEmpty ? "meshdev" : m.str(3), pass: address.isEmpty ? "large4cats" : m.str(4),
                          clientId: String(format: "MeshPlus_%08x", myNum), topics: down.isEmpty ? [] : down + [root + "PKI/+"])
    }

    private func syncMqtt() { Mqtt.shared.sync(mqttTarget()) }

    /// A message from the MQTT server for the node (ToRadio.mqttClientProxyMessage).
    func mqttDown(_ topic: String, _ payload: [UInt8], retained: Bool) {
        guard connected else { return }
        link?.send(Pb().msg(6, Pb().str(1, topic).bytes(2, payload).uint(4, retained ? 1 : 0)).build)
    }

    /// What Node settings says under Internet, for the MQTT setup saved on the node.
    var mqttNote: String? {
        if !mqttOn { return nil }
        if !rooms.values.contains(where: online) { return String(localized: "No room is connected to the internet yet. Open a room and tap the globe.") }
        if mqttProxy { return Mqtt.shared.state.isEmpty ? nil : Mqtt.shared.state }
        return wifiOn ? String(localized: "The node connects over its own Wi-Fi.") : String(localized: "The node connects to the server by itself.")
    }

    private func freeSlot() -> Int? { (1...7).first { rooms[$0] == nil } }

    /// New private room with a random 256-bit key. Returns its index, or nil when all 8 slots are used.
    func createRoom(_ name: String) -> Int? {
        guard let index = freeSlot() else { return nil }
        var psk = [UInt8](repeating: 0, count: 32)
        _ = SecRandomCopyBytes(kSecRandomDefault, psk.count, &psk)
        setRoom(index, Pb().bytes(2, psk).str(3, name).build, 2)
        return index
    }

    func leaveRoom(_ index: Int) { if index != 0 { setRoom(index, [], 0) } }

    /// Invite link in the format every Meshtastic app understands (meshtastic.org/e/#ChannelSet).
    func inviteLink(_ room: Room) -> String {
        var set = Pb().bytes(1, room.settings)
        // Meshtastic apps take an invite's first room for the group's primary one, whose name picks the frequency: any room
        // but the public one carries the slot this node is on.
        if let lora { set = set.bytes(2, room.primary && room.name.isEmpty ? lora : withSlot(lora, primary: primaryName, firmware: firmware)) }
        return INVITE + base64url(set.build)
    }

    private var primaryName: String { rooms.values.first(where: \.primary)?.name ?? "" }

    /// Why this node can't hear the group in an invite, if so: for the user to decide after joining.
    func radioMismatch(_ link: String) -> Mismatch? {
        guard let invite = inviteRadio(link), let lora else { return nil }
        return mismatch(invite, lora, primary: primaryName, firmware: firmware)
    }

    /// Adds the rooms from an invite link. Returns a message for the user and the first joined room, if any.
    func join(_ link: String) -> (String, Int?) {
        let settings = inviteRooms(link)
        if settings.isEmpty { return (String(localized: "That doesn't look like a Meshtastic invite"), nil) }
        var first: Int?
        for s in settings {
            let r = room(0, s, false)
            if let existing = rooms.values.first(where: { $0.name == r.name && $0.psk == r.psk }) { first = first ?? existing.index; continue }
            guard let index = freeSlot() else { return (String(localized: "Your node already has 8 rooms. Leave one first."), first) }
            setRoom(index, s, 2)
            first = first ?? index
        }
        return (String(localized: "Joined"), first)
    }

    func nameAsked() {
        askName = false
        defaults.set(true, forKey: "named")
    }

    private func add(_ m: Message) {
        all.append(m)
        save()
    }

    // ponytail: rewrites the whole file per message; switch to append-only if history gets huge
    private func save() {
        try? FileManager.default.createDirectory(at: file.deletingLastPathComponent(), withIntermediateDirectories: true)
        try? JSONEncoder().encode(all).write(to: file, options: .atomic)
    }
}

/// Local notifications for new messages.
enum Notify {
    static func ask() {
        if CommandLine.arguments.contains("-uitest") { return } // a permission alert would block the UI tests
        UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound, .badge]) { _, _ in }
    }

    /// A message arrived: notify unless its conversation is on screen. One notification per conversation, newest wins.
    static func message(_ m: Message) {
        let mesh = Mesh.shared
        if mesh.visible && mesh.openConvo == m.convo { return }
        if mesh.isMuted(m.convo, me: m.me) || mesh.hidden(m.from) { return }
        let content = UNMutableNotificationContent()
        let dm = m.peer != 0
        content.title = dm ? m.name : mesh.rooms[m.channel]?.title ?? String(localized: "Room")
        content.body = dm ? clean(m.text) : "\(m.name): \(clean(m.text))"
        content.sound = .default
        content.threadIdentifier = m.convo
        content.userInfo = ["convo": m.convo]
        UNUserNotificationCenter.current().add(UNNotificationRequest(identifier: m.convo, content: content, trigger: nil))
    }

    static func clear(_ convo: String) {
        UNUserNotificationCenter.current().removeDeliveredNotifications(withIdentifiers: [convo])
    }
}

/// Words masked in messages while Settings → Filter objectionable words is on (the default). Whole words only, so
/// "class" or "Scunthorpe" stay as they are.
private let objectionable = try! NSRegularExpression(pattern: "\\b(" + [
    "fuck(s|ed|er|ers|ing|in)?", "motherfuck(er|ers|ing)?", "shit(s|ty|ting)?", "bullshit", "bitch(es|y)?", "cunts?",
    "dick(s|head|heads)?", "cocks?", "cocksucker", "pussy", "pussies", "asshole(s)?", "bastard(s)?", "whore(s)?",
    "slut(s)?", "wank(er|ers)?", "twat(s)?", "prick(s)?", "piss(ed)?", "retard(s|ed)?", "nigg(a|as|er|ers)", "fag(s|got|gots)?",
    "kike(s)?", "spic(s)?", "chink(s)?", "wetback(s)?", "tranny", "trannies", "dyke(s)?", "rape(d|s)?", "rapist(s)?",
    "porn", "kys", "kill yourself", "nazi(s)?", "heil",
].joined(separator: "|") + ")\\b", options: .caseInsensitive)

/// The message as shown: objectionable words become bullets while the filter is on.
func clean(_ text: String) -> String {
    guard Mesh.shared.filter else { return text }
    let out = NSMutableString(string: text)
    for match in objectionable.matches(in: text, range: NSRange(location: 0, length: out.length)).reversed() {
        out.replaceCharacters(in: match.range, with: String(repeating: "•", count: match.range.length))
    }
    return out as String
}
