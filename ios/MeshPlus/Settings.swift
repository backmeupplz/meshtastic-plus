import SwiftUI

/// One editable field of the node's Config. `section` is the Config oneof (1 device, 2 position, 3 power, 4 network,
/// 5 display, 6 LoRa, 7 Bluetooth; MODULE + n for ModuleConfig, 101 = MQTT), `field` the field inside it (config.proto).
/// Kind: `options` = pick one, `toggle` = switch (`invert` when the field is a "disabled" flag), `pin` = 6 digits, `text` = string,
/// `number` = a whole number typed in (0 = default), `mhz` = a frequency.
struct Setting: Identifiable {
    let section: Int, field: Int, title: String, info: String
    var options: [(Int64, String)]?
    var toggle = false, invert = false, pin = false, text = false, secret = false
    var number = false, mhz = false // mhz: a float field (fixed32 bits); 0 = off
    var read: (Int64) -> Int64 = { $0 } // maps the node's value to the one shown and edited
    var max = 64 // text: longest the node accepts, in bytes (*.options max_size minus the terminator)
    var also: (Int, Int64)? // another field of the same section to set along with this one
    var visible: ((Int, Int) -> Int64) -> Bool = { _ in true }
    var id: String { "\(section)/\(field)" }
}

struct SettingGroup: Identifiable {
    let title: String, settings: [Setting]
    var note: () -> String? = { nil } // a status line under the header
    var id: String { title }
}

enum SettingValue: Equatable { case int(Int64), text(String) }

/// "3 hours", "1 day": the largest whole unit, in the phone's language.
func duration(_ s: Int64) -> String {
    if s == 0xFFFF_FFFF { return String(localized: "Always") }
    let f = DateComponentsFormatter()
    f.unitsStyle = .full
    f.allowedUnits = s % 86400 == 0 ? .day : s % 3600 == 0 ? .hour : s % 60 == 0 ? .minute : .second
    return f.string(from: TimeInterval(s)) ?? "\(s)"
}

/// Interval choices; 0 means "firmware default" and is labeled with what that default is.
private func every(_ def: Int64, _ secs: Int64..., key: Int64 = 0) -> [(Int64, String)] {
    [(key, String(localized: "Default (\(duration(def)))"))] + secs.map { ($0, duration($0)) }
}

/// LoRa power limit in dBm by region code (the firmware's regions table). The firmware saves "maximum" (0) as this number,
/// so a node at its region's limit is shown as "Maximum allowed".
let POWER_LIMITS: [Int: Int64] = [
    1: 30, 2: 10, 3: 27, 4: 19, 5: 13, 6: 30, 7: 23, 8: 27, 9: 20, 10: 30, 11: 36, 12: 27, 13: 10, 14: 10, 15: 14, 16: 20,
    17: 27, 18: 20, 19: 10, 20: 14, 21: 24, 22: 14, 23: 10, 24: 30, 25: 30, 26: 30, 29: 27, 32: 27, 27: 30, 28: 30, 33: 30,
    34: 30, 35: 30, 36: 30, 37: 30,
]

/// "Maximum allowed (27 dBm)", then the fixed levels below the region's limit, plus the node's own level if it's another.
private func powerOptions() -> [(Int64, String)] {
    let limit = POWER_LIMITS[Mesh.shared.region]
    let now = Mesh.shared.configs[6].flatMap(Msg.init)?.long(10) ?? 0
    let levels = Set(([10, 14, 17, 20, 22, 27, 30] as [Int64]).filter { limit == nil || $0 < limit! } + [now]).filter { $0 != 0 && $0 != limit }
    return [(0, String(localized: "Maximum allowed") + (limit.map { " (\($0) dBm)" } ?? ""))] + levels.sorted().map { ($0, "\($0) dBm") }
}

/// No new region waiting to be saved.
private func sameRegion(_ get: (Int, Int) -> Int64) -> Bool { get(6, 7) == Int64(Mesh.shared.region) }

/// A typed number with ASCII digits and a "." decimal point, whatever digits and separator the keyboard used ("٨٦٨٫٩").
private func ascii(_ s: String) -> String {
    String(s.trimmingCharacters(in: .whitespaces).map { c in c.wholeNumberValue.flatMap { $0 < 10 ? Character("\($0)") : nil } ?? (c == "," || c == "٫" ? "." : c) })
}

/// Override frequency (LoRaConfig.override_frequency) from its fixed32 bits: "868.919".
private func mhz(_ bits: Int64) -> String { "\(Float(bitPattern: UInt32(truncatingIfNeeded: bits)))" }

/// Radio presets by ModemPreset number.
private let SPEEDS: [(Int64, String)] = [
    (0, String(localized: "Long range, fast")), (7, String(localized: "Long range, moderate")), (9, String(localized: "Long range, turbo")),
    (3, String(localized: "Medium range, slow")), (4, String(localized: "Medium range, fast")), (5, String(localized: "Short range, slow")),
    (6, String(localized: "Short range, fast")), (8, String(localized: "Short range, turbo")),
]

/// "Long range, fast (906.875 MHz)"; "SF9, 125 kHz (906.875 MHz)" for custom settings.
func radioName(_ r: Radio) -> String {
    let speed = r.preset.map { p in SPEEDS.first { $0.0 == p }?.1 ?? PRESETS[Int(p)].name } ?? "SF\(r.sf), \(r.khz.formatted(.number.grouping(.never))) kHz"
    return speed + String(format: " (%.3f MHz)", r.mhz)
}

private let BT_WARNING = "\n\n" + String(localized: "Changing this can drop the Bluetooth connection while the node restarts.")

/// Meshtastic RegionCode values (config.proto), minus the amateur-radio bands that need a license.
let REGIONS: [(Int, String)] = [
    (1, String(localized: "United States, Canada, Mexico")), (3, String(localized: "Europe & UK 868 MHz")), (2, String(localized: "Europe & UK 433 MHz")),
    (6, String(localized: "Australia / New Zealand")), (11, String(localized: "New Zealand 865 MHz")), (22, String(localized: "Australia / New Zealand 433 MHz")),
    (26, String(localized: "Brazil")), (4, String(localized: "China")), (10, String(localized: "India")), (5, String(localized: "Japan")), (24, String(localized: "Kazakhstan 863 MHz")), (23, String(localized: "Kazakhstan 433 MHz")),
    (7, String(localized: "Korea")), (17, String(localized: "Malaysia 919 MHz")), (16, String(localized: "Malaysia 433 MHz")), (25, String(localized: "Nepal")), (21, String(localized: "Philippines 915 MHz")),
    (20, String(localized: "Philippines 868 MHz")), (19, String(localized: "Philippines 433 MHz")), (9, String(localized: "Russia")), (18, String(localized: "Singapore")), (8, String(localized: "Taiwan")),
    (12, String(localized: "Thailand")), (15, String(localized: "Ukraine 868 MHz")), (14, String(localized: "Ukraine 433 MHz")), (13, String(localized: "2.4 GHz (worldwide)")),
]

private let EU: Set<String> = [
    "AT", "BE", "BG", "HR", "CY", "CZ", "DK", "EE", "FI", "FR", "DE", "GR", "HU", "IE", "IT", "LV", "LT", "LU",
    "MT", "NL", "PL", "PT", "RO", "SK", "SI", "ES", "SE", "GB", "NO", "CH", "IS", "RS", "ME", "MK", "AL", "BA",
    "MD", "GE", "AM", "TR", "LI", "MC", "AD", "SM",
]

/// Best guess from the phone's region; the user confirms it.
func suggestedRegion(_ country: String) -> Int {
    if EU.contains(country) { return 3 }
    let map: [String: Int] = [
        "US": 1, "CA": 1, "MX": 1, "AU": 6, "NZ": 6, "BR": 26, "CN": 4, "IN": 10, "JP": 5, "KZ": 24, "KR": 7, "MY": 17,
        "NP": 25, "PH": 21, "RU": 9, "BY": 9, "SG": 18, "TW": 8, "TH": 12, "UA": 15,
    ]
    return map[country] ?? 0
}

func regionName(_ code: Int) -> String { REGIONS.first { $0.0 == code }?.1 ?? String(localized: "Not set") }

private let MQTT = MODULE + 1
private let mqttOnly: ((Int, Int) -> Int64) -> Bool = { get in get(MQTT, 1) == 1 }

/// After `edits` got an edit to `key`: switching MQTT, Wi-Fi or Ethernet turns "Through this phone" on when the edits
/// make MQTT need it (on, and no Wi-Fi or Ethernet, none or switched off) and the saved settings didn't; when they stop
/// needing it, the rule takes back only an edit it made itself (`auto`), never the user's own pick. On screen, so the user
/// can switch it off again before saving: a node on a networked Linux host has its Wi-Fi setting off and reaches its
/// server by itself. A node that can't network has it hidden and on with MQTT, whatever was saved: the firmware refuses
/// MQTT without it there. Returns whether the pending "Through this phone" edit is now the rule's.
func proxyAfterEdit(_ edits: inout [String: SettingValue], _ key: String, hasWifi: Bool, hasEthernet: Bool, auto: Bool,
                    saved: (Int, Int) -> Int64) -> Bool {
    let e = edits
    func get(_ s: Int, _ f: Int) -> Int64 { if case .int(let v) = e["\(s)/\(f)"] { return v }; return saved(s, f) }
    func need(_ get: (Int, Int) -> Int64) -> Bool { get(MQTT, 1) == 1 && !(hasWifi && get(4, 1) == 1) && !(hasEthernet && get(4, 6) == 1) }
    let on: Bool
    if key == "\(MQTT)/9" { return false } // the user's own pick
    if !hasWifi && !hasEthernet {
        guard key.hasPrefix("\(MQTT)/") else { return auto }
        on = get(MQTT, 1) == 1
    } else {
        guard key == "\(MQTT)/1" || key == "4/1" || key == "4/6" else { return auto }
        on = need(get) && !need(saved)
    }
    if on && saved(MQTT, 9) != 1 { edits["\(MQTT)/9"] = .int(1); return true }
    if on || auto { edits["\(MQTT)/9"] = nil }
    return false
}

/// Computed, so the MQTT switch can depend on whether the connected node has Wi-Fi.
var SETTINGS: [SettingGroup] { [
    SettingGroup(title: String(localized: "Role"), settings: [
        Setting(section: 1, field: 1, title: String(localized: "Role"), info:
            String(localized: "What job this node does on the mesh.\n\n• Client: the normal choice for a node you carry and chat from. It relays other people's messages too.\n• Client (mute): doesn't relay. Use it when another node of yours nearby already does.\n• Client (hidden): stays quiet and only talks when needed, for privacy or battery.\n• Client base: a home node that relays eagerly for your favorites.\n• Router / Router (late): for nodes in high, well-placed spots that exist to extend the mesh. Late waits for others to relay first.\n• Tracker / Sensor: sends its position or sensor readings first.\n• Lost and found: keeps announcing its location so you can find it.\n\nRouter roles may turn on power saving, which switches Bluetooth off most of the time."),
            options: [(0, String(localized: "Client")), (1, String(localized: "Client (mute)")), (8, String(localized: "Client (hidden)")), (12, String(localized: "Client base")), (2, String(localized: "Router")),
                      (11, String(localized: "Router (late)")), (5, String(localized: "Tracker")), (6, String(localized: "Sensor")), (9, String(localized: "Lost and found")), (7, String(localized: "TAK")), (10, String(localized: "TAK tracker"))]),
        Setting(section: 1, field: 6, title: String(localized: "Relaying"), info:
            String(localized: "Which messages this node passes along for others.\n\n• Everything: relays all it hears. Best for the mesh, and the default.\n• Everything, without reading: same, without trying to decrypt. For dedicated repeaters.\n• Local rooms only: ignores traffic from other meshes it can't read.\n• Known nodes only: ignores nodes that aren't in its node list.\n• Standard messages only: skips unusual app traffic.\n• Nothing: never relays. Only allowed for Tracker and Sensor roles."),
            options: [(0, String(localized: "Everything")), (1, String(localized: "Everything, without reading")), (2, String(localized: "Local rooms only")),
                      (3, String(localized: "Known nodes only")), (5, String(localized: "Standard messages only")), (4, String(localized: "Nothing"))]),
        Setting(section: 1, field: 7, title: String(localized: "Announce name every"), info:
            String(localized: "How often the node tells everyone its name and encryption key. Others need this to show your name and to send you direct messages. More often adds radio traffic for everyone; the default suits most people."),
            options: every(10800, 3600, 21600, 43200, 86400, key: 10800)), // see nodeInfoDefault
        Setting(section: 1, field: 12, title: String(localized: "Heartbeat LED"), info:
            String(localized: "Blinks the node's LED every few seconds to show it's running. Turn off to keep it dark or save a little battery."),
            toggle: true, invert: true),
    ]),
    SettingGroup(title: String(localized: "Radio"), settings: [
        Setting(section: 6, field: 7, title: String(localized: "Region"), info:
            String(localized: "The radio band. It has to match your country's rules, and nodes on different regions can't hear each other."),
            options: REGIONS.map { (Int64($0.0), $0.1) }),
        // Slot, override and power belong to the region: hidden while a new one waits to be saved, which resets them.
        // The firmware ignores the slot while an override is set.
        Setting(section: 6, field: 11, title: String(localized: "Frequency slot"), info:
            String(localized: "Which of your region's frequencies the node uses, counted from 1. Normally your main room's name picks it. Set one only to join a network that agreed on its own slot: every node in it needs the same one. Leave it empty for the usual slot. Changing the region clears it."),
            number: true, visible: { $0(6, 14) == 0 && sameRegion($0) }),
        Setting(section: 6, field: 14, title: String(localized: "Frequency override"), info:
            String(localized: "Sends on this exact frequency, in MHz, instead of the one your region and main room pick. Use it only to join a network that agreed on its own frequency: every node in it needs the same one, and it must be legal where you are. Leave it empty for the usual frequency. Changing the region clears it."),
            mhz: true, visible: sameRegion),
        Setting(section: 6, field: 2, title: String(localized: "Speed vs. range"), info:
            String(localized: "The radio preset: slower presets reach farther, faster ones carry more messages. Every node has to use the same preset to hear each other, so only change this if your local mesh uses a different one. Almost everyone uses Long range, fast."),
            options: SPEEDS,
            also: (1, 1)), // use_preset
        Setting(section: 6, field: 8, title: String(localized: "Max hops"), info:
            String(localized: "How many times a message may be passed along on its way. 3 is the default and plenty for most meshes; higher values add traffic for everyone."),
            options: [(0, String(localized: "Default (3)"))] + (1...7).map { (Int64($0), "\($0)") }),
        Setting(section: 6, field: 10, title: String(localized: "Transmit power"), info:
            String(localized: "How strongly the node transmits. Maximum uses the strongest power that's legal in your region and that the board supports. Lower saves battery but shortens range."),
            options: powerOptions(), read: { $0 == POWER_LIMITS[Mesh.shared.region] ? 0 : $0 }, visible: sameRegion),
        Setting(section: 6, field: 9, title: String(localized: "Transmit"), info:
            String(localized: "Lets the radio send. Off makes the node listen only: nothing you send will go out."), toggle: true),
        Setting(section: 6, field: 13, title: String(localized: "Boosted receive"), info:
            String(localized: "Makes the receiver a bit more sensitive on SX126x radios (most modern boards), for slightly more power use."), toggle: true),
        Setting(section: 6, field: 105, title: String(localized: "OK to share via internet"), info:
            String(localized: "Lets gateways that bridge the mesh to the internet (MQTT) forward your messages there. Off asks them not to."), toggle: true),
        Setting(section: 6, field: 104, title: String(localized: "Ignore internet messages"), info:
            String(localized: "Ignores messages that reached the mesh from the internet through MQTT gateways."), toggle: true),
    ], note: { String(localized: "Looking for channels? They're called rooms here: you'll find them in Chats.") }),
    SettingGroup(title: String(localized: "Location"), settings: [
        Setting(section: 2, field: 13, title: String(localized: "GPS"), info:
            String(localized: "Whether the node uses its GPS chip. Off saves a lot of battery. Choose Not present when the board has no GPS."),
            options: [(1, String(localized: "On")), (0, String(localized: "Off")), (2, String(localized: "Not present"))]),
        Setting(section: 2, field: 1, title: String(localized: "Share location every"), info: String(localized: "How often the node broadcasts its position to the mesh."),
            options: every(3600, 300, 900, 1800, 3600, 10800, 21600, 43200)),
        Setting(section: 2, field: 2, title: String(localized: "Smart sharing"), info:
            String(localized: "Also shares your location early after you've moved a good distance, and skips updates while you stay put."), toggle: true),
        Setting(section: 2, field: 5, title: String(localized: "Check GPS every"), info: String(localized: "How often the node wakes the GPS for a fix. Less often saves battery."),
            options: every(120, 30, 120, 300, 900, 3600)),
    ]),
    SettingGroup(title: String(localized: "Power"), settings: [
        Setting(section: 3, field: 1, title: String(localized: "Power saving"), info:
            String(localized: "Sleeps deeply between radio activity, for nodes on small batteries or solar. Saves a lot on ESP32 boards, but turns Bluetooth and the screen off most of the time. nRF52 boards are already efficient.") + BT_WARNING,
            toggle: true),
        Setting(section: 3, field: 2, title: String(localized: "Turn off on battery after"), info:
            String(localized: "Powers the node off this long after it's unplugged from USB or solar. Never keeps it running on battery."),
            options: [(0, String(localized: "Never"))] + ([300, 3600, 21600, 86400] as [Int64]).map { ($0, duration($0)) }),
    ]),
    SettingGroup(title: String(localized: "Screen"), settings: [
        Setting(section: 5, field: 1, title: String(localized: "Screen timeout"), info:
            String(localized: "How long the node's screen stays on after a button press or new message. Only matters for boards with a screen."),
            options: every(600, 15, 30, 60, 300, 600, 3600) + [(0xFFFF_FFFF, String(localized: "Always on"))]),
        Setting(section: 5, field: 5, title: String(localized: "Flip screen"), info: String(localized: "Turns the screen upside down, for cases that mount the board the other way."), toggle: true),
        Setting(section: 5, field: 6, title: String(localized: "Units"), info: String(localized: "Distances and altitudes on the node's screen."), options: [(0, String(localized: "Metric")), (1, String(localized: "Imperial"))]),
        Setting(section: 5, field: 12, title: String(localized: "12-hour clock"), info: String(localized: "Shows the time as 1:00 PM instead of 13:00 on the node's screen."), toggle: true),
    ]),
    SettingGroup(title: String(localized: "Bluetooth"), settings: [
        Setting(section: 7, field: 1, title: String(localized: "Bluetooth"), info:
            String(localized: "Lets phones connect to the node over Bluetooth. If you turn it off, this phone can't reach the node anymore; only a USB cable from a computer can change its settings again."),
            toggle: true),
        Setting(section: 7, field: 2, title: String(localized: "Pairing"), info:
            String(localized: "How a phone proves it's allowed to connect.\n\n• PIN on screen: shows a new random PIN each time (needs a screen).\n• Fixed PIN: always the same PIN, set below. Nodes without a screen use 123456.\n• No PIN: anyone nearby can connect and read your messages.") + BT_WARNING,
            options: [(0, String(localized: "PIN on screen")), (1, String(localized: "Fixed PIN")), (2, String(localized: "No PIN"))]),
        Setting(section: 7, field: 3, title: String(localized: "Fixed PIN"), info: String(localized: "The 6-digit PIN phones type when pairing."), pin: true, visible: { get in get(7, 2) == 1 }),
    ]),
    SettingGroup(title: String(localized: "Wi-Fi"), settings: [
        Setting(section: 4, field: 1, title: String(localized: "Wi-Fi"), info:
            String(localized: "Connects the node to a Wi-Fi network, for internet gateways. On ESP32 boards Wi-Fi turns Bluetooth off."),
            toggle: true, visible: { _ in Mesh.shared.hasWifi }),
        Setting(section: 4, field: 3, title: String(localized: "Network name"), info: String(localized: "The Wi-Fi network (SSID) to join."), text: true, visible: { _ in Mesh.shared.hasWifi }),
        Setting(section: 4, field: 4, title: String(localized: "Password"), info: String(localized: "The Wi-Fi password."), text: true, secret: true, visible: { _ in Mesh.shared.hasWifi }),
    ]),
    SettingGroup(title: String(localized: "Internet (MQTT)"), settings: [
        // Without Wi-Fi on, MQTT can only go through the phone (the firmware refuses it without the proxy on a board with no
        // Wi-Fi): switching MQTT on or the network off turns the proxy on (proxyAfterEdit).
        Setting(section: MQTT, field: 1, title: String(localized: "Internet (MQTT)"), info:
            String(localized: "Connects the node to an MQTT server on the internet, so the rooms you connect reach people far beyond radio range, and theirs reach you. After saving, open a room and tap the globe to connect it. A node without Wi-Fi goes online through this phone while Mesh+ is connected to it."),
            toggle: true),
        Setting(section: MQTT, field: 9, title: String(localized: "Through this phone"), info:
            String(localized: "Uses this phone's internet instead of the node's Wi-Fi. Works only while Mesh+ is connected to the node."),
            // Shown on any node that can network, Wi-Fi switched on or not: one that reaches its server by itself (meshtasticd on a
            // networked Linux host, whose Wi-Fi setting is off) can be switched off the phone, and back.
            toggle: true, visible: { get in Mesh.shared.hasNetwork && get(MQTT, 1) == 1 }),
        Setting(section: MQTT, field: 2, title: String(localized: "Server"), info:
            String(localized: "The MQTT server's address, with :port if it isn't the standard one. Leave it empty for the public Meshtastic server (mqtt.meshtastic.org). Many local communities run their own: ask in yours."),
            text: true, max: 63, visible: mqttOnly),
        Setting(section: MQTT, field: 3, title: String(localized: "Username"), info: String(localized: "Only for your own server. The public one needs nothing here."), text: true, max: 63, visible: mqttOnly),
        Setting(section: MQTT, field: 4, title: String(localized: "Password"), info: String(localized: "Only for your own server. The public one needs nothing here."), text: true, secret: true, max: 31, visible: mqttOnly),
        Setting(section: MQTT, field: 8, title: String(localized: "Topic"), info:
            String(localized: "Where the node's messages go on the server, and where it listens. The node sets msh/ plus your region by itself; change it only if your community uses another."),
            text: true, max: 31, visible: mqttOnly),
        Setting(section: MQTT, field: 5, title: String(localized: "Encrypted on the server"), info:
            String(localized: "Sends messages to the server still locked with the room's key, so only people in the room can read them. Off sends them readable to anyone on the server."),
            toggle: true, visible: mqttOnly),
        Setting(section: MQTT, field: 7, title: String(localized: "Secure connection (TLS)"), info:
            String(localized: "Encrypts the connection to the server. The server must support it."), toggle: true, visible: mqttOnly),
    ], note: { Mesh.shared.mqttNote }),
    SettingGroup(title: String(localized: "Store & Forward"), settings: [
        // is_server too, or only router roles run the server. The firmware runs it on ESP32 alone (with PSRAM) and replays
        // its history to the phone by itself on every connect; packet() drops what we already have.
        Setting(section: MODULE + 4, field: 1, title: String(localized: "Store & Forward"), info:
            String(localized: "Saves the messages the node hears and hands them to this phone when it connects again, so you don't miss what came in while you were away from the node. Needs an ESP32 board with PSRAM, such as a LILYGO T-Beam, T-Deck or Station G2; other boards ignore it. Without it, the node keeps only the last few messages for the phone."),
            toggle: true, also: (6, 1), visible: { _ in currentBoard()?.arch.hasPrefix("esp32") == true }),
    ]),
] }

/// A board from Meshtastic's hardware list (hardware.json, from api.meshtastic.org/resource/deviceHardware).
struct Board {
    let hwModel: Int, target: String, arch: String, name: String
    var chip: String { arch.hasPrefix("nrf52") ? "nRF52840" : arch == "portduino" ? "Linux" : arch.uppercased() }
}

// ponytail: bundled snapshot of the hardware list; refresh hardware.json (same file as the Android app's) when Meshtastic adds boards
let boards: [Board] = {
    guard let url = Bundle.main.url(forResource: "hardware", withExtension: "json"), let data = try? Data(contentsOf: url),
          let list = try? JSONSerialization.jsonObject(with: data) as? [[Any]] else { return [] }
    return list.compactMap { b in
        guard b.count == 4, let hw = b[0] as? Int, let t = b[1] as? String, let a = b[2] as? String, let n = b[3] as? String else { return nil }
        return Board(hwModel: hw, target: t, arch: a, name: n)
    }
}()

/// The connected node's board: exact build target when the firmware reports it, else the first board with its model.
func currentBoard() -> Board? {
    let mesh = Mesh.shared
    return boards.first { $0.target == mesh.pioEnv } ?? boards.first { $0.hwModel == mesh.hwModel && mesh.hwModel != 0 }
}

/// True when `latest` is a higher x.y.z than `installed` (the commit-hash suffix is ignored).
func isNewer(_ latest: String, _ installed: String) -> Bool {
    func parts(_ v: String) -> [Int] {
        let p = (v.hasPrefix("v") ? String(v.dropFirst()) : v).split(separator: ".").prefix(3).map { Int($0) ?? 0 }
        return p + Array(repeating: 0, count: 3 - p.count)
    }
    let a = parts(latest), b = parts(installed)
    guard let i = (0..<3).first(where: { a[$0] != b[$0] }) else { return false }
    return a[i] > b[i]
}

/// Firmware before 2.8.1 deadlocks halfway through a reset on boards with a screen (nested spiLock in MessageStore).
func resetFreezes() -> Bool { !Mesh.shared.firmware.isEmpty && isNewer("2.8.1", Mesh.shared.firmware) }

private let RESET_FREEZE_NOTE = "\n\n" + String(localized: "This node's firmware freezes partway through a reset (fixed in 2.8.1). When its screen stops changing, press its reset button once and it finishes. Updating the firmware first avoids this.")

struct Reset: Identifiable {
    let kind: Int, title: String, question: String, summary: String, details: String, confirm: String
    var id: Int { kind }
}

private let RESETS = [
    Reset(kind: 100, title: String(localized: "Clear node list"), question: String(localized: "Clear the node list?"), summary: String(localized: "Forget every node it has heard; favorites stay"), details:
        String(localized: "Your node forgets every other node it has heard, except favorites. They reappear as they're heard again. Handy when the list is full of nodes from far away."),
        confirm: String(localized: "Clear")),
    Reset(kind: 99, title: String(localized: "Reset settings"), question: String(localized: "Reset settings?"), summary: String(localized: "Back to factory settings; keeps its identity and pairing"), details:
        String(localized: "Every setting goes back to factory defaults: role, radio, region, name and private rooms (you'll need new invites). The node keeps its identity and Bluetooth pairing, and messages on this phone stay. It restarts, and you'll pick its region again."),
        confirm: String(localized: "Reset")),
    Reset(kind: 94, title: String(localized: "Factory reset"), question: String(localized: "Factory reset?"), summary: String(localized: "Erase everything, as if it were new"), details:
        String(localized: "Erases everything on the node: settings, rooms, node list, its encryption keys and Bluetooth pairings. Others will see it as a new node. It restarts and leaves Your devices: pair it again like a new node, with the PIN on its screen, then pick its region and name. Messages on this phone stay."),
        confirm: String(localized: "Erase everything")),
]

struct NodeSettingsView: View {
    @Environment(\.dismiss) private var dismiss
    @State private var edits: [String: SettingValue] = [:]
    @State private var autoProxy = false // the pending "Through this phone" edit is proxyAfterEdit's, not the user's
    @State private var info: Setting?
    @State private var editing: Setting?
    @State private var draft = ""
    @State private var resetting: Reset?
    @ObservedObject private var mesh = Mesh.shared
    @ObservedObject private var mqtt = Mqtt.shared // its state shows under Internet

    private func original(_ s: Setting) -> SettingValue {
        let m = mesh.configs[s.section].flatMap(Msg.init)
        return s.text ? .text(m?.str(s.field) ?? "") : .int(s.read(m?.long(s.field) ?? 0))
    }
    private func value(_ s: Setting) -> SettingValue { edits[s.id] ?? original(s) }
    private func get(_ section: Int, _ field: Int) -> Int64 {
        if case .int(let v) = edits["\(section)/\(field)"] { return v }
        return mesh.configs[section].flatMap(Msg.init)?.long(field) ?? 0
    }
    private func set(_ s: Setting, _ v: SettingValue) {
        edits[s.id] = v == original(s) ? nil : v
        autoProxy = proxyAfterEdit(&edits, s.id, hasWifi: mesh.hasWifi, hasEthernet: mesh.hasEthernet, auto: autoProxy) {
            mesh.configs[$0].flatMap(Msg.init)?.long($1) ?? 0
        }
        // A new region resets power, slot and override on save (save()), so earlier picks for the old one go.
        if s.id == "6/7", v != original(s) { for k in ["6/10", "6/11", "6/14"] { edits[k] = nil } }
        if s.id == "6/14", v != .int(0) { edits["6/11"] = nil } // the firmware ignores the slot under an override
    }

    private func save() {
        var changes: [Int: Pb] = [:]
        for s in SETTINGS.flatMap(\.settings) {
            guard let v = edits[s.id] else { continue }
            var pb = changes[s.section] ?? Pb()
            switch v { case .text(let t): pb = pb.str(s.field, t); case .int(let n): pb = s.mhz ? pb.fixed32(s.field, n) : pb.set(s.field, n) }
            if let also = s.also { pb = pb.set(also.0, also.1) }
            changes[s.section] = pb
        }
        // New region, power or frequency untouched: back to "Maximum allowed", the default slot and no override, as in Mesh.saveRegion.
        if edits["6/7"] != nil {
            if edits["6/10"] == nil { changes[6] = (changes[6] ?? Pb()).set(10, 0) }
            if edits["6/11"] == nil { changes[6] = (changes[6] ?? Pb()).set(11, 0) }
            if edits["6/14"] == nil { changes[6] = (changes[6] ?? Pb()).fixed32(14, 0) }
        }
        mesh.saveSettings(changes)
        dismiss()
    }

    private func display(_ s: Setting, _ v: SettingValue) -> String {
        switch v {
        case .int(let n) where s.mhz: return n == 0 ? String(localized: "Off") : "\(mhz(n)) MHz"
        case .int(let n) where s.number: return n == 0 ? String(localized: "Default") : "\(n)"
        case .int(let n): return s.options?.first { $0.0 == n }?.1 ?? (s.pin ? (n == 0 ? String(localized: "Not set") : "\(n)") : duration(n))
        case .text(let t): return t.isEmpty ? String(localized: "Not set") : s.secret ? "••••••••" : t
        }
    }

    var body: some View {
        List {
            Section { BoardCard() }
            if mesh.configs.isEmpty { Text("Waiting for the node's settings…").foregroundStyle(.secondary) }
            ForEach(SETTINGS) { group in
                let shown = group.settings.filter { mesh.configs[$0.section] != nil && $0.visible(get) }
                if !shown.isEmpty {
                    Section {
                        if let note = group.note() { Text(note).font(.subheadline).foregroundStyle(Color.accentColor) }
                        ForEach(shown) { row($0) }
                    } header: { Text(group.title) }
                }
            }
            if !mesh.configs.isEmpty {
                Section("Reset") {
                    ForEach(RESETS) { r in
                        Button { resetting = r } label: {
                            VStack(alignment: .leading, spacing: 2) {
                                Text(r.title).foregroundStyle(r.kind == 100 ? Color.primary : .red)
                                Text(r.summary).font(.footnote).foregroundStyle(.secondary)
                            }
                        }
                        .disabled(!mesh.connected)
                    }
                }
            }
        }
        .navigationTitle("Node settings")
        .navigationBarTitleDisplayMode(.inline)
        .safeAreaInset(edge: .bottom) {
            if !edits.isEmpty {
                HStack {
                    Button("Undo") { edits = [:] }
                    Button { save() } label: {
                        Label(String(localized: "Save \(edits.count) changes"), systemImage: "checkmark").frame(maxWidth: .infinity)
                    }
                    .buttonStyle(.borderedProminent).controlSize(.large).disabled(!mesh.connected)
                }
                .lineLimit(1).minimumScaleFactor(0.7).padding().background(.bar)
            }
        }
        .alert(info?.title ?? "", isPresented: Binding(get: { info != nil }, set: { if !$0 { info = nil } })) {
            Button("Got it") { info = nil }
        } message: { Text(info?.info ?? "") }
        .alert(editing?.title ?? "", isPresented: Binding(get: { editing != nil }, set: { if !$0 { editing = nil } })) {
            if editing?.secret == true { SecureField(editing?.title ?? "", text: $draft) }
            else { TextField(editing?.title ?? "", text: $draft).keyboardType(editing?.pin == true || editing?.number == true ? .numberPad : editing?.mhz == true ? .decimalPad : .default) }
            Button("OK") {
                guard let s = editing else { return }
                if s.mhz {
                    // Empty = off, else what the radio tunes to: a typo would stop it.
                    let t = ascii(draft)
                    if t.isEmpty { set(s, .int(0)) }
                    else if let f = Float(t), tunable(Int64(mesh.region)).contains(f) { set(s, .int(Int64(f.bitPattern))) }
                } else if s.number {
                    let t = ascii(draft)
                    if t.isEmpty { set(s, .int(0)) } else if let n = Int64(t), (1...9999).contains(n) { set(s, .int(n)) }
                } else if s.pin {
                    if draft.count == 6, draft.allSatisfy(\.isNumber), draft.first != "0", let n = Int64(draft) { set(s, .int(n)) }
                } else if draft.utf8.count <= s.max { set(s, .text(draft)) }
                editing = nil
            }
            Button("Cancel", role: .cancel) { editing = nil }
        } message: {
            Text(editing?.pin == true ? String(localized: "6 digits, not starting with 0.") : editing?.info ?? "")
        }
        .alert(resetting?.question ?? "", isPresented: Binding(get: { resetting != nil }, set: { if !$0 { resetting = nil } })) {
            Button(resetting?.confirm ?? "", role: .destructive) {
                if let r = resetting { mesh.reset(r.kind); dismiss() }
                resetting = nil
            }
            Button("Cancel", role: .cancel) { resetting = nil }
        } message: {
            Text((resetting?.details ?? "") + (resetting.map { $0.kind != 100 && resetFreezes() } == true ? RESET_FREEZE_NOTE : ""))
        }
    }

    @ViewBuilder private func row(_ s: Setting) -> some View {
        let v = value(s)
        let changed = edits[s.id] != nil
        let title = HStack(spacing: 4) {
            Text(s.title).fontWeight(changed ? .semibold : .regular)
            Button { info = s } label: { Image(systemName: "info.circle").foregroundStyle(.secondary) }
                .buttonStyle(.borderless).accessibilityLabel("About \(s.title)")
        }
        if s.toggle {
            Toggle(isOn: Binding(get: { (v == .int(1)) != s.invert }, set: { on in set(s, .int(on != s.invert ? 1 : 0)) })) { title }
        } else if let options = s.options {
            NavigationLink {
                OptionsView(title: s.title, options: options, current: v) { set(s, .int($0)) }
            } label: {
                Labeled { Text(display(s, v)).foregroundStyle(changed ? Color.accentColor : .secondary) } label: { title }
            }
        } else {
            Button {
                draft = { if case .text(let t) = v { return t }; if case .int(let n) = v, n != 0 { return s.mhz ? mhz(n) : "\(n)" }; return "" }()
                editing = s
            } label: {
                Labeled { Text(display(s, v)).foregroundStyle(changed ? Color.accentColor : .secondary) } label: { title }
            }
            .foregroundStyle(.primary)
        }
    }
}

struct OptionsView: View {
    let title: String, options: [(Int64, String)], current: SettingValue, onPick: (Int64) -> Void
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        List(options.indices, id: \.self) { i in
            let option = options[i]
            Button { onPick(option.0); dismiss() } label: {
                HStack {
                    Text(option.1).foregroundStyle(.primary)
                    Spacer()
                    if current == .int(option.0) { Image(systemName: "checkmark").foregroundStyle(Color.accentColor) }
                }
            }
        }
        .navigationTitle(title)
        .navigationBarTitleDisplayMode(.inline)
    }
}

/// Which board this is, its chip and firmware, so you can tell your nodes apart.
struct BoardCard: View {
    @ObservedObject private var mesh = Mesh.shared

    var body: some View {
        let board = currentBoard()
        let chip = [board?.chip, mesh.firmware.isEmpty ? nil : String(localized: "Firmware \(mesh.firmware)")].compactMap { $0 }.joined(separator: " · ")
        let details = [chip, String(localized: "Node ID \(hexId(mesh.myNum))"), mesh.nodes[mesh.myNum]?.power].compactMap { $0 }.joined(separator: "\n")
        HStack(alignment: .top, spacing: 14) {
            Image(systemName: "cpu").font(.title2).foregroundStyle(.secondary).accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 4) {
                Text(board?.name ?? String(localized: "Unknown board")).font(.headline)
                Text(details).font(.subheadline).foregroundStyle(.secondary)
                #if targetEnvironment(macCatalyst)
                let firmware = Text("To update its firmware, use the web flasher at flasher.meshtastic.org.")
                #else
                let firmware = Text("To update its firmware, use the web flasher at flasher.meshtastic.org on a computer.")
                #endif
                firmware
                    .font(.footnote).foregroundStyle(.secondary).padding(.top, 4)
            }
        }
        .padding(.vertical, 4)
    }
}
