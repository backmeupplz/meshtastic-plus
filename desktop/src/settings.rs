//! Node settings: the node's role, radio, location, power, screen, Bluetooth, Wi-Fi, MQTT and Store & Forward, plus
//! resets. A port of the Android app's Settings.kt, with its English texts so the translations carry over.
use crate::i18n::{tr, trf};
use crate::mesh::{MODULE, Mesh, REGIONS, hex_id};
use crate::proto::{Msg, Pb};
use crate::radio::{PRESETS, Radio, tunable};
use eframe::egui::{self, Align, Layout, RichText};
use std::collections::BTreeMap;

const MQTT: u32 = MODULE + 1;
const STORE_FORWARD: u32 = MODULE + 4;
const ALWAYS: i64 = 0xFFFF_FFFF;

enum Kind {
    Options(Vec<(i64, String)>),
    Toggle { invert: bool }, // invert: the field is a "disabled" flag
    Pin,                     // 6 digits
    Text { secret: bool, max: usize }, // max: longest the node takes, in bytes
    Number,                  // a whole number, 0 = default
    Mhz,                     // a frequency (float bits), 0 = off
}

/// One field of the node's config: `section` as in `Mesh::configs`, `field` the field inside it (config.proto).
struct Setting {
    section: u32,
    field: u32,
    title: &'static str,
    info: String,
    kind: Kind,
    also: Option<(u32, i64)>,        // another field of the same section set along with it
    visible: fn(&View) -> bool,
}

impl Setting {
    fn key(&self) -> (u32, u32) {
        (self.section, self.field)
    }
    fn text(&self) -> bool {
        matches!(self.kind, Kind::Text { .. })
    }
}

/// `title` and `info` already translated (tr literals), so the translation checks see them
fn set(section: u32, field: u32, title: &'static str, info: &str, kind: Kind) -> Setting {
    Setting { section, field, title, info: info.into(), kind, also: None, visible: |_| true }
}

fn toggle(section: u32, field: u32, title: &'static str, info: &str) -> Setting {
    set(section, field, title, info, Kind::Toggle { invert: false })
}

fn options(section: u32, field: u32, title: &'static str, info: &str, options: Vec<(i64, String)>) -> Setting {
    set(section, field, title, info, Kind::Options(options))
}

impl Setting {
    fn shown(mut self, visible: fn(&View) -> bool) -> Setting {
        self.visible = visible;
        self
    }
    fn bt_warning(mut self) -> Setting {
        self.info = format!("{}\n\n{}", self.info, tr("If you're connected over Bluetooth, changing this can drop the connection; a USB cable always works."));
        self
    }
}

fn opts(list: &[(i64, &str)]) -> Vec<(i64, String)> {
    list.iter().map(|(v, l)| (*v, l.to_string())).collect()
}

/// "3 h", "Always": abbreviated, so no plural forms are needed.
fn duration(s: i64) -> String {
    let n = |d: i64| (s / d).to_string();
    match s {
        ALWAYS => tr("Always").into(),
        _ if s > 0 && s % 86400 == 0 => trf("{} d", &[&n(86400)]),
        _ if s > 0 && s % 3600 == 0 => trf("{} h", &[&n(3600)]),
        _ if s > 0 && s % 60 == 0 => trf("{} min", &[&n(60)]),
        _ => trf("{} s", &[&s.to_string()]),
    }
}

/// Interval choices; `key` (0 = the firmware's default) is labeled with what that default is.
fn every(default: i64, secs: &[i64], key: i64) -> Vec<(i64, String)> {
    [(key, trf("Default ({})", &[&duration(default)]))].into_iter().chain(secs.iter().map(|&s| (s, duration(s)))).collect()
}

/// LoRa power limit in dBm by region code (the firmware's regions table). The firmware saves "maximum" (0) as this
/// number, so a node at its region's limit shows "Maximum allowed".
fn power_limit(region: i64) -> Option<i64> {
    Some(match region {
        1 | 6 | 10 | 24 | 25 | 26 | 27 | 28 | 33..=37 => 30, 2 | 13 | 14 | 19 | 23 => 10, 3 | 8 | 12 | 17 | 29 | 32 => 27, 4 => 19,
        5 => 13, 7 => 23, 9 | 16 | 18 => 20, 11 => 36, 15 | 20 | 22 => 14, 21 => 24, _ => return None,
    })
}

/// "Maximum allowed (27 dBm)", the fixed levels below the region's limit, and the node's own level if it's another.
fn power_options(mesh: &Mesh) -> Vec<(i64, String)> {
    let limit = power_limit(mesh.region);
    let now = mesh.configs.get(&6).and_then(|l| Msg::parse(l)).map_or(0, |l| l.long(10));
    let mut levels: Vec<i64> = [10, 14, 17, 20, 22, 27, 30].into_iter().filter(|l| limit.is_none_or(|m| *l < m)).chain([now]).filter(|l| *l != 0 && Some(*l) != limit).collect();
    levels.sort();
    levels.dedup();
    let max = tr("Maximum allowed").to_string() + &limit.map_or(String::new(), |l| format!(" ({l} dBm)"));
    [(0, max)].into_iter().chain(levels.into_iter().map(|l| (l, format!("{l} dBm")))).collect()
}

/// A board from Meshtastic's hardware list (the phone apps' hardware.json): model number, build target, chip, name.
pub struct Board {
    arch: String,
    pub name: String,
}

impl Board {
    fn chip(&self) -> String {
        if self.arch.starts_with("nrf52") { "nRF52840".into() } else if self.arch == "portduino" { "Linux".into() } else { self.arch.to_uppercase() }
    }
}

/// The connected node's board: the exact build target when the firmware says it, else the first with its model number.
pub fn board(mesh: &Mesh) -> Option<Board> {
    // ponytail: the phone apps' bundled snapshot; refresh app/src/main/res/raw/hardware.json when Meshtastic adds boards
    static LIST: std::sync::OnceLock<Vec<(i64, String, String, String)>> = std::sync::OnceLock::new();
    let list = LIST.get_or_init(|| serde_json::from_str(include_str!("../../app/src/main/res/raw/hardware.json")).unwrap_or_default());
    let pick = |b: &(i64, String, String, String)| Board { arch: b.2.clone(), name: b.3.clone() };
    list.iter().find(|b| !mesh.pio_env.is_empty() && b.1 == mesh.pio_env)
        .or_else(|| list.iter().find(|b| mesh.hw_model != 0 && b.0 == mesh.hw_model))
        .map(pick)
}

/// True when `latest` is a higher x.y.z than `installed` (a commit hash after them is ignored).
pub fn is_newer(latest: &str, installed: &str) -> bool {
    let parts = |v: &str| { let mut p: Vec<i64> = v.trim_start_matches('v').split('.').take(3).map(|x| x.parse().unwrap_or(0)).collect(); p.resize(3, 0); p };
    parts(latest) > parts(installed)
}

/// What a setting's visibility depends on: the node, and the edits waiting to be saved.
struct View<'a> {
    mesh: &'a Mesh,
    edits: &'a BTreeMap<(u32, u32), Val>,
}

impl View<'_> {
    fn get(&self, section: u32, field: u32) -> i64 {
        match self.edits.get(&(section, field)) {
            Some(Val::Int(v)) => *v,
            _ => self.mesh.configs.get(&section).and_then(|c| Msg::parse(c))
                .map_or(0, |c| c.long(field)),
        }
    }
    /// No new region waiting to be saved: slot, override and power belong to the region, and a new one resets them.
    fn same_region(&self) -> bool {
        self.get(6, 7) == self.mesh.region
    }
}

fn presets() -> Vec<(i64, String)> {
    opts(&[(0, tr("Long range, fast")), (7, tr("Long range, moderate")), (9, tr("Long range, turbo")),
        (3, tr("Medium range, slow")), (4, tr("Medium range, fast")), (5, tr("Short range, slow")),
        (6, tr("Short range, fast")), (8, tr("Short range, turbo"))])
}

/// "Long range, fast (906.875 MHz)"; "SF9, 125 kHz (906.875 MHz)" for custom settings.
pub fn radio_name(r: &Radio) -> String {
    let speed = match r.preset {
        Some(p) => presets().into_iter().find(|o| o.0 == p).map_or(PRESETS[p as usize].0.into(), |o| o.1),
        None => format!("SF{}, {} kHz", r.sf, r.khz),
    };
    format!("{speed} ({:.3} MHz)", r.mhz)
}

fn settings(mesh: &Mesh) -> Vec<(&'static str, Vec<Setting>)> {
    let regions = REGIONS.iter().map(|r| (r.0, tr(r.1).to_string())).collect();
    let mqtt_on: fn(&View) -> bool = |v| v.get(MQTT, 1) == 1;
    vec![
        (tr("Role"), vec![
            options(1, 1, tr("Role"), tr("What job this node does on the mesh.\n\n• Client: the normal choice for a node you carry and chat from. It relays other people's messages too.\n• Client (mute): doesn't relay. Use it when another node of yours nearby already does.\n• Client (hidden): stays quiet and only talks when needed, for privacy or battery.\n• Client base: a home node that relays eagerly for your favorites.\n• Router / Router (late): for nodes in high, well-placed spots that exist to extend the mesh. Late waits for others to relay first.\n• Tracker / Sensor: sends its position or sensor readings first.\n• Lost and found: keeps announcing its location so you can find it.\n\nRouter roles may turn on power saving, which switches Bluetooth off most of the time."),
                [opts(&[(0, tr("Client")), (1, tr("Client (mute)")), (8, tr("Client (hidden)")), (12, tr("Client base")), (2, tr("Router")), (11, tr("Router (late)")), (5, tr("Tracker")), (6, tr("Sensor")), (9, tr("Lost and found"))]),
                    vec![(7, "TAK".into())], opts(&[(10, tr("TAK tracker"))])].concat()),
            options(1, 6, tr("Relaying"), tr("Which messages this node passes along for others.\n\n• Everything: relays all it hears. Best for the mesh, and the default.\n• Everything, without reading: same, without trying to decrypt. For dedicated repeaters.\n• Local rooms only: ignores traffic from other meshes it can't read.\n• Known nodes only: ignores nodes that aren't in its node list.\n• Standard messages only: skips unusual app traffic.\n• Nothing: never relays. Only allowed for Tracker and Sensor roles."),
                opts(&[(0, tr("Everything")), (1, tr("Everything, without reading")), (2, tr("Local rooms only")), (3, tr("Known nodes only")), (5, tr("Standard messages only")), (4, tr("Nothing"))])),
            options(1, 7, tr("Announce name every"), tr("How often the node tells everyone its name and encryption key. Others need this to show your name and to send you direct messages. More often adds radio traffic for everyone; the default suits most people."),
                every(10800, &[3600, 21600, 43200, 86400], 10800)), // Mesh fills in 3 h for 0
            set(1, 12, tr("Heartbeat LED"), tr("Blinks the node's LED every few seconds to show it's running. Turn off to keep it dark or save a little battery."), Kind::Toggle { invert: true }),
        ]),
        (tr("Radio"), vec![
            options(6, 7, tr("Region"), tr("The radio band. It has to match your country's rules, and nodes on different regions can't hear each other."), regions),
            // the firmware ignores the slot while an override is set
            set(6, 11, tr("Frequency slot"), tr("Which of your region's frequencies the node uses, counted from 1. Normally your main room's name picks it. Set one only to join a network that agreed on its own slot: every node in it needs the same one. Leave it empty for the usual slot. Changing the region clears it."),
                Kind::Number).shown(|v| v.get(6, 14) == 0 && v.same_region()),
            set(6, 14, tr("Frequency override"), tr("Sends on this exact frequency, in MHz, instead of the one your region and main room pick. Use it only to join a network that agreed on its own frequency: every node in it needs the same one, and it must be legal where you are. Leave it empty for the usual frequency. Changing the region clears it."),
                Kind::Mhz).shown(|v| v.same_region()),
            Setting { also: Some((1, 1)), ..options(6, 2, tr("Speed vs. range"), tr("The radio preset: slower presets reach farther, faster ones carry more messages. Every node has to use the same preset to hear each other, so only change this if your local mesh uses a different one. Almost everyone uses Long range, fast."),
                presets()) }, // use_preset
            options(6, 8, tr("Max hops"), tr("How many times a message may be passed along on its way. 3 is the default and plenty for most meshes; higher values add traffic for everyone."),
                [(0, trf(tr("Default ({})"), &["3"]))].into_iter().chain((1..=7).map(|h| (h, h.to_string()))).collect()),
            options(6, 10, tr("Transmit power"), tr("How strongly the node transmits. Maximum uses the strongest power that's legal in your region and that the board supports. Lower saves battery but shortens range."),
                power_options(mesh)).shown(|v| v.same_region()),
            toggle(6, 9, tr("Transmit"), tr("Lets the radio send. Off makes the node listen only: nothing you send will go out.")),
            toggle(6, 13, tr("Boosted receive"), tr("Makes the receiver a bit more sensitive on SX126x radios (most modern boards), for slightly more power use.")),
            toggle(6, 105, tr("OK to share via internet"), tr("Lets gateways that bridge the mesh to the internet (MQTT) forward your messages there. Off asks them not to.")),
            toggle(6, 104, tr("Ignore internet messages"), tr("Ignores messages that reached the mesh from the internet through MQTT gateways.")),
        ]),
        (tr("Location"), vec![
            options(2, 13, tr("GPS"), tr("Whether the node uses its GPS chip. Off saves a lot of battery. Choose Not present when the board has no GPS."), opts(&[(1, tr("On")), (0, tr("Off")), (2, tr("Not present"))])),
            options(2, 1, tr("Share location every"), tr("How often the node broadcasts its position to the mesh."), every(3600, &[300, 900, 1800, 3600, 10800, 21600, 43200], 0)),
            toggle(2, 2, tr("Smart sharing"), tr("Also shares your location early after you've moved a good distance, and skips updates while you stay put.")),
            options(2, 5, tr("Check GPS every"), tr("How often the node wakes the GPS for a fix. Less often saves battery."), every(120, &[30, 120, 300, 900, 3600], 0)),
        ]),
        (tr("Power"), vec![
            toggle(3, 1, tr("Power saving"), tr("Sleeps deeply between radio activity, for nodes on small batteries or solar. Saves a lot on ESP32 boards, but turns Bluetooth and the screen off most of the time. nRF52 boards are already efficient.")).bt_warning(),
            options(3, 2, tr("Turn off on battery after"), tr("Powers the node off this long after it's unplugged from USB or solar. Never keeps it running on battery."),
                [(0, tr("Never").to_string())].into_iter().chain([300, 3600, 21600, 86400].map(|s| (s, duration(s)))).collect()),
        ]),
        (tr("Screen"), vec![
            options(5, 1, tr("Screen timeout"), tr("How long the node's screen stays on after a button press or new message. Only matters for boards with a screen."),
                [every(600, &[15, 30, 60, 300, 600, 3600], 0), vec![(ALWAYS, tr("Always on").into())]].concat()),
            toggle(5, 5, tr("Flip screen"), tr("Turns the screen upside down, for cases that mount the board the other way.")),
            options(5, 6, tr("Units"), tr("Distances and altitudes on the node's screen."), opts(&[(0, tr("Metric")), (1, tr("Imperial"))])),
            toggle(5, 12, tr("12-hour clock"), tr("Shows the time as 1:00 PM instead of 13:00 on the node's screen.")),
        ]),
        (tr("Bluetooth"), vec![
            toggle(7, 1, tr("Bluetooth"), tr("Lets phones connect to the node over Bluetooth. If you turn it off, only a USB cable can reach the node's settings again.")),
            options(7, 2, tr("Pairing"), tr("How a phone proves it's allowed to connect.\n\n• PIN on screen: shows a new random PIN each time (needs a screen).\n• Fixed PIN: always the same PIN, set below. Nodes without a screen use 123456.\n• No PIN: anyone nearby can connect and read your messages."),
                opts(&[(0, tr("PIN on screen")), (1, tr("Fixed PIN")), (2, tr("No PIN"))])).bt_warning(),
            set(7, 3, tr("Fixed PIN"), tr("The 6-digit PIN phones type when pairing."), Kind::Pin).shown(|v| v.get(7, 2) == 1),
        ]),
        (tr("Wi-Fi"), vec![
            toggle(4, 1, tr("Wi-Fi"), tr("Connects the node to a Wi-Fi network, for internet gateways. On ESP32 boards Wi-Fi turns Bluetooth off.")).shown(|v| v.mesh.has_wifi),
            set(4, 3, tr("Network name"), tr("The Wi-Fi network (SSID) to join."), Kind::Text { secret: false, max: 32 }).shown(|v| v.mesh.has_wifi),
            set(4, 4, tr("Password"), tr("The Wi-Fi password."), Kind::Text { secret: true, max: 64 }).shown(|v| v.mesh.has_wifi),
        ]),
        (tr("Internet (MQTT)"), vec![
            // without Wi-Fi or Ethernet on, MQTT can only go through this computer: `changes` turns the proxy on then
            toggle(MQTT, 1, tr("Internet (MQTT)"), tr("Connects the node to an MQTT server on the internet, so the rooms you connect reach people far beyond radio range, and theirs reach you. After saving, open a room and click Connect room to the internet. A node without Wi-Fi goes online through this computer while Mesh+ is connected to it.")),
            toggle(MQTT, 9, tr("Through this computer"), tr("Uses this computer's internet instead of the node's Wi-Fi. Works only while Mesh+ is connected to the node."))
                // whenever MQTT is on: a node without Wi-Fi that has it off (set from another app) can switch it on here
                .shown(mqtt_on),
            set(MQTT, 2, tr("Server"), tr("The MQTT server's address, with :port if it isn't the standard one. Leave it empty for the public Meshtastic server (mqtt.meshtastic.org). Many local communities run their own: ask in yours."),
                Kind::Text { secret: false, max: 63 }).shown(mqtt_on),
            set(MQTT, 3, tr("Username"), tr("Only for your own server. The public one needs nothing here."), Kind::Text { secret: false, max: 63 }).shown(mqtt_on),
            set(MQTT, 4, tr("Password"), tr("Only for your own server. The public one needs nothing here."), Kind::Text { secret: true, max: 31 }).shown(mqtt_on),
            set(MQTT, 8, tr("Topic"), tr("Where the node's messages go on the server, and where it listens. The node sets msh/ plus your region by itself; change it only if your community uses another."),
                Kind::Text { secret: false, max: 31 }).shown(mqtt_on),
            toggle(MQTT, 5, tr("Encrypted on the server"), tr("Sends messages to the server still locked with the room's key, so only people in the room can read them. Off sends them readable to anyone on the server.")).shown(mqtt_on),
            toggle(MQTT, 7, tr("Secure connection (TLS)"), tr("Encrypts the connection to the server. The server must support it.")).shown(mqtt_on),
        ]),
        (tr("Store & Forward"), vec![
            // is_server too, or only router roles run it. The firmware runs it on ESP32 (with PSRAM) only.
            Setting { also: Some((6, 1)), ..toggle(STORE_FORWARD, 1, tr("Store & Forward"), tr("Saves the messages the node hears and hands them to this computer when it connects again, so you don't miss what came in while you were away from the node. Needs an ESP32 board with PSRAM, such as a LILYGO T-Beam, T-Deck or Station G2; other boards ignore it. Without it, the node keeps only the last few messages for this computer.")) }
                .shown(|v| board(v.mesh).is_some_and(|b| b.arch.starts_with("esp32"))),
        ]),
    ]
}

/// kind (the AdminMessage field), title, summary, what it does, confirm button
fn resets() -> [(u32, &'static str, &'static str, &'static str, &'static str); 3] {
    [
        (100, tr("Clear node list"), tr("Forget every node it has heard; favorites stay"),
            tr("Your node forgets every other node it has heard, except favorites. They reappear as they're heard again. Handy when the list is full of nodes from far away."), tr("Clear")),
        (99, tr("Reset settings"), tr("Back to factory settings; keeps its identity and pairing"),
            tr("Every setting goes back to factory defaults: role, radio, region, name and private rooms (you'll need new invites). The node keeps its identity and Bluetooth pairing, and messages on this computer stay. It restarts, and you'll pick its region again."), tr("Reset")),
        (94, tr("Factory reset"), tr("Erase everything, as if it were new"),
            tr("Erases everything on the node: settings, rooms, node list, its encryption keys and Bluetooth pairings. Others will see it as a new node. It restarts and leaves Your devices: pair it again like a new node, with the PIN on its screen, then pick its region and name. Messages on this computer stay."), tr("Erase everything")),
    ]
}

#[derive(Clone, PartialEq, Debug)]
enum Val {
    Int(i64),
    Text(String),
}

/// The page's state: edits waiting to be saved and the open dialog.
#[derive(Default)]
pub struct NodeSettings {
    edits: BTreeMap<(u32, u32), Val>,
    info: Option<(u32, u32)>,
    editing: Option<((u32, u32), String)>,
    resetting: Option<u32>,
    cut_off: bool, // asking before a change that takes the node off our Wi-Fi
}

impl NodeSettings {
    fn original(mesh: &Mesh, s: &Setting) -> Val {
        let c = mesh.configs.get(&s.section).and_then(|c| Msg::parse(c)).unwrap_or_default();
        if s.text() { return Val::Text(c.str(s.field)); }
        let v = c.long(s.field);
        // the firmware saves "maximum" as the region's limit
        if s.key() == (6, 10) && Some(v) == power_limit(mesh.region) { Val::Int(0) } else { Val::Int(v) }
    }

    fn value(&self, mesh: &Mesh, s: &Setting) -> Val {
        self.edits.get(&s.key()).cloned().unwrap_or_else(|| Self::original(mesh, s))
    }

    fn set(&mut self, mesh: &Mesh, s: &Setting, v: Val) {
        let changed = v != Self::original(mesh, s);
        // a new region resets power, slot and override on save, so earlier picks for the old one go
        if s.key() == (6, 7) && changed { for k in [(6, 10), (6, 11), (6, 14)] { self.edits.remove(&k); } }
        if s.key() == (6, 14) && v != Val::Int(0) { self.edits.remove(&(6, 11)); } // the firmware ignores the slot then
        if changed { self.edits.insert(s.key(), v); } else { self.edits.remove(&s.key()); }
    }

    /// Field bytes to append per section, for `Mesh::save_settings`.
    fn changes(&self, mesh: &Mesh) -> BTreeMap<u32, Vec<u8>> {
        let mut out: BTreeMap<u32, Pb> = BTreeMap::new();
        let mut put = |section: u32, f: &dyn Fn(Pb) -> Pb| { let pb = out.remove(&section).unwrap_or_default(); out.insert(section, f(pb)); };
        for s in settings(mesh).into_iter().flat_map(|g| g.1) {
            let Some(v) = self.edits.get(&s.key()) else { continue };
            let mhz = matches!(s.kind, Kind::Mhz);
            put(s.section, &|pb| match v { Val::Text(t) => pb.str(s.field, t), Val::Int(i) if mhz => pb.fixed32(s.field, *i), Val::Int(i) => pb.set(s.field, *i) });
            if let Some((f, v)) = s.also { put(s.section, &|pb| pb.set(f, v)); }
        }
        // MQTT on and no Wi-Fi or Ethernet to reach it (none, or switched off): only this computer can, whichever switch was
        // flipped (MQTT itself, or the network). Only when one was, and not over the user's own pick: a node on a
        // networked Linux host reports neither and reaches its server by itself.
        let v = View { mesh, edits: &self.edits };
        if (self.edits.contains_key(&(MQTT, 1)) || self.edits.keys().any(|k| k.0 == 4)) && !self.edits.contains_key(&(MQTT, 9)) && v.get(MQTT, 1) == 1 && !(mesh.has_wifi && v.get(4, 1) == 1) && v.get(4, 6) != 1 && v.get(MQTT, 9) != 1 { put(MQTT, &|pb| pb.set(9, 1)); }
        // a new region without a power, slot or override picked: "Maximum allowed", the usual slot, no override
        if self.edits.contains_key(&(6, 7)) {
            if !self.edits.contains_key(&(6, 10)) { put(6, &|pb| pb.set(10, 0)); }
            if !self.edits.contains_key(&(6, 11)) { put(6, &|pb| pb.set(11, 0)); }
            if !self.edits.contains_key(&(6, 14)) { put(6, &|pb| pb.fixed32(14, 0)); }
        }
        out.into_iter().map(|(k, v)| (k, v.build())).collect()
    }

    fn save(&mut self, mesh: &mut Mesh) {
        let changes = self.changes(mesh);
        mesh.save_settings(changes);
        self.edits.clear();
    }

    pub fn show(&mut self, ui: &mut egui::Ui, mesh: &mut Mesh) {
        if !self.edits.is_empty() {
            egui::Panel::bottom("save-bar").show(ui, |ui| {
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui.add_enabled(mesh.connected, egui::Button::new(RichText::new(tr("Save")).strong())).clicked() {
                        let view = View { mesh, edits: &self.edits };
                        // over Wi-Fi, turning the node's Wi-Fi off or pointing it at another network loses it
                        let leaves = self.edits.get(&(4, 1)) == Some(&Val::Int(0)) || self.edits.contains_key(&(4, 3)) || self.edits.contains_key(&(4, 4));
                        if mesh.transport() == "Wi-Fi" && leaves && view.get(4, 6) != 1 { self.cut_off = true } else { self.save(mesh) }
                    }
                    if ui.button(tr("Undo")).clicked() { self.edits.clear(); }
                });
                ui.add_space(6.0);
            });
        }
        egui::CentralPanel::default().show(ui, |ui| egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| self.page(ui, mesh)));
        self.dialogs(ui, mesh);
    }

    fn page(&mut self, ui: &mut egui::Ui, mesh: &mut Mesh) {
        ui.heading(tr("Node settings"));
        board_card(ui, mesh);
        if mesh.configs.is_empty() {
            ui.label(RichText::new(tr("Waiting for the node's settings…")).weak());
            return;
        }
        let groups = settings(mesh);
        for (title, list) in &groups {
            let view = View { mesh, edits: &self.edits };
            let shown: Vec<&Setting> = list.iter().filter(|s| mesh.configs.contains_key(&s.section) && (s.visible)(&view)).collect();
            if shown.is_empty() { continue; }
            crate::section(ui, title);
            for s in shown { self.row(ui, mesh, s); }
            if *title == tr("Radio") { ui.label(RichText::new(tr("Looking for channels? They're called rooms here: you'll find them in Chats.")).weak()); }
            if *title == tr("Internet (MQTT)") && let Some((note, _)) = mesh.mqtt_note() { ui.label(RichText::new(note).weak()); }
        }
        crate::section(ui, tr("Reset"));
        for (kind, title, summary, ..) in resets() {
            // the whole row is the button, highlighted under the pointer; each asks before it does anything
            let row = ui.add_enabled_ui(mesh.connected, |ui| {
                ui.scope_builder(egui::UiBuilder::new().id_salt(kind).sense(egui::Sense::click()), |ui| {
                    let fill = ui.style().interact(&ui.response()).bg_fill;
                    let fill = if ui.response().hovered() { fill } else { egui::Color32::TRANSPARENT };
                    egui::Frame::new().fill(fill).corner_radius(8.0).inner_margin(egui::Margin::symmetric(8, 5)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(if kind == 100 { RichText::new(title) } else { RichText::new(title).color(ui.visuals().error_fg_color) });
                        ui.label(RichText::new(summary).weak().small());
                    });
                }).response
            }).inner;
            let row = row.on_hover_cursor(egui::CursorIcon::PointingHand);
            row.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, mesh.connected, title));
            if row.clicked() { self.resetting = Some(kind); }
            ui.add_space(2.0);
        }
    }

    fn row(&mut self, ui: &mut egui::Ui, mesh: &Mesh, s: &Setting) {
        let v = self.value(mesh, s);
        let changed = self.edits.contains_key(&s.key());
        ui.horizontal(|ui| {
            let title = if changed { RichText::new(s.title).strong().color(crate::GREEN) } else { RichText::new(s.title) };
            ui.label(title);
            if ui.small_button("?").on_hover_text(&s.info).clicked() { self.info = Some(s.key()); }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let int = if let Val::Int(i) = v { i } else { 0 };
                match &s.kind {
                    Kind::Toggle { invert } => {
                        let mut on = (int == 1) != *invert;
                        if ui.checkbox(&mut on, "").changed() { self.set(mesh, s, Val::Int((on != *invert) as i64)); }
                    }
                    Kind::Options(list) => {
                        // a value the list doesn't have (set by another app): an interval reads as one
                        let interval = [(1, 7), (2, 1), (2, 5), (3, 2), (5, 1)].contains(&s.key());
                        let label = list.iter().find(|o| o.0 == int).map_or_else(|| if interval { duration(int) } else { int.to_string() }, |o| o.1.clone());
                        let mut pick = int;
                        egui::ComboBox::from_id_salt(s.key()).selected_text(label).width(220.0).show_ui(ui, |ui| {
                            for (value, label) in list { ui.selectable_value(&mut pick, *value, label); }
                        });
                        if pick != int { self.set(mesh, s, Val::Int(pick)); }
                    }
                    kind => {
                        let shown = match (&v, kind) {
                            (Val::Int(0), Kind::Mhz) => tr("Off").to_string(),
                            (Val::Int(b), Kind::Mhz) => format!("{} MHz", f32::from_bits(*b as u32)),
                            (Val::Int(0), Kind::Number) => tr("Default").into(),
                            (Val::Text(t), Kind::Text { secret: true, .. }) if !t.is_empty() => "••••••••".into(),
                            (Val::Text(t), _) if t.is_empty() => tr("Not set").into(),
                            (Val::Text(t), _) => t.clone(),
                            (Val::Int(i), _) => i.to_string(),
                        };
                        if ui.button(shown).clicked() {
                            let text = match (&v, kind) {
                                (Val::Int(0), _) => String::new(),
                                (Val::Int(b), Kind::Mhz) => f32::from_bits(*b as u32).to_string(),
                                (Val::Int(i), _) => i.to_string(),
                                (Val::Text(t), _) => t.clone(),
                            };
                            self.editing = Some((s.key(), text));
                        }
                    }
                }
            });
        });
    }

    fn dialogs(&mut self, ui: &mut egui::Ui, mesh: &mut Mesh) {
        let all: Vec<Setting> = settings(mesh).into_iter().flat_map(|g| g.1).collect();
        let ctx = ui.ctx().clone();
        if let Some(s) = self.info.and_then(|k| all.iter().find(|s| s.key() == k)) {
            let m = egui::Modal::new(egui::Id::unique("setting-info")).show(&ctx, |ui| {
                ui.set_width(420.0);
                ui.heading(s.title);
                egui::ScrollArea::vertical().id_salt(s.key()).max_height(ui.ctx().content_rect().height() * 0.6).show(ui, |ui| ui.label(&s.info));
                ui.add_space(8.0);
                ui.button(tr("Got it")).clicked()
            });
            if m.inner || m.should_close() { self.info = None; }
        }
        if let Some((key, mut text)) = self.editing.take() && let Some(s) = all.iter().find(|s| s.key() == key) {
            // MHz: only what the radio tunes to
            let ascii: String = text.trim().chars().map(|c| if c == ',' || c == '٫' { '.' } else { c }).collect();
            let (freq, n) = (ascii.parse::<f32>().ok(), ascii.parse::<i64>().ok());
            let ok = match s.kind {
                Kind::Mhz => text.trim().is_empty() || freq.is_some_and(|f| tunable(mesh.region).contains(&f)),
                Kind::Number => text.trim().is_empty() || n.is_some_and(|n| (1..=9999).contains(&n)),
                Kind::Pin => text.len() == 6 && text.bytes().all(|b| b.is_ascii_digit()) && !text.starts_with('0'),
                Kind::Text { max, .. } => text.len() <= max,
                _ => true,
            };
            let mut done: Option<Option<Val>> = None;
            let m = egui::Modal::new(egui::Id::unique("setting-edit")).show(&ctx, |ui| {
                ui.set_width(360.0);
                ui.heading(s.title);
                ui.horizontal(|ui| {
                    let field = crate::edit(ui, egui::TextEdit::singleline(&mut text).password(matches!(s.kind, Kind::Text { secret: true, .. })).desired_width(260.0));
                    if matches!(s.kind, Kind::Mhz) { ui.label("MHz"); }
                    field.request_focus();
                    if field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && ok { done = Some(None); }
                });
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.add_enabled(ok, egui::Button::new(tr("OK"))).clicked() { done = Some(None); }
                    if ui.button(tr("Cancel")).clicked() { done = Some(Some(Val::Int(-1))); }
                });
            });
            match done {
                Some(None) => {
                    let v = match s.kind {
                        Kind::Mhz => Val::Int(freq.filter(|_| !text.trim().is_empty()).map_or(0, |f| f.to_bits() as i64)),
                        Kind::Number => Val::Int(if text.trim().is_empty() { 0 } else { n.unwrap_or(0) }),
                        Kind::Pin => Val::Int(text.parse().unwrap_or(0)),
                        _ => Val::Text(text),
                    };
                    self.set(mesh, s, v);
                }
                Some(Some(_)) => {}
                None if m.should_close() => {}
                None => self.editing = Some((key, text)),
            }
        }
        if let Some((kind, title, _, details, confirm)) = self.resetting.and_then(|k| resets().into_iter().find(|r| r.0 == k)) {
            let freezes = !mesh.firmware.is_empty() && is_newer("2.8.1", &mesh.firmware); // a firmware bug fixed in 2.8.1
            let mut text = details.to_string();
            if kind != 100 && freezes { text += "\n\n"; text += tr("This node's firmware freezes partway through a reset (fixed in 2.8.1). When its screen stops changing, press its reset button once and it finishes. Updating the firmware first avoids this."); }
            if kind != 100 && mesh.transport() == "Wi-Fi" { text += "\n\n"; text += tr("You're connected over Wi-Fi, and this also erases the node's Wi-Fi settings: connect to it over Bluetooth or a USB cable afterwards."); }
            let mut close = false;
            let m = egui::Modal::new(egui::Id::unique("reset")).show(&ctx, |ui| {
                ui.set_width(420.0);
                ui.heading(trf("{}?", &[title]));
                ui.label(text);
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let red = if kind == 100 { RichText::new(confirm) } else { RichText::new(confirm).color(ui.visuals().error_fg_color) };
                    if ui.add_enabled(mesh.connected, egui::Button::new(red)).clicked() { mesh.reset(kind); self.edits.clear(); close = true; }
                    if ui.button(tr("Cancel")).clicked() { close = true; }
                });
            });
            if close || m.should_close() { self.resetting = None; }
        }
        if self.cut_off {
            let mut go = None;
            let m = egui::Modal::new(egui::Id::unique("cut-off")).show(&ctx, |ui| {
                ui.set_width(400.0);
                ui.label(tr("You're connected to this node over Wi-Fi. After this change it may leave this network, and the app can't reach it until you connect over Bluetooth or a USB cable."));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.add_enabled(mesh.connected, egui::Button::new(tr("Save"))).clicked() { go = Some(true); }
                    if ui.button(tr("Cancel")).clicked() { go = Some(false); }
                });
            });
            if go == Some(true) { self.save(mesh); }
            if go.is_some() || m.should_close() { self.cut_off = false; }
        }
    }
}

/// What Save sends for these edits (number, or text), made the way the page makes them: for `live_node`.
#[cfg(test)]
pub fn changes_for(mesh: &Mesh, edits: &[((u32, u32), Result<i64, &str>)]) -> BTreeMap<u32, Vec<u8>> {
    let mut page = NodeSettings::default();
    let all: Vec<Setting> = settings(mesh).into_iter().flat_map(|g| g.1).collect();
    for (key, v) in edits {
        let s = all.iter().find(|s| s.key() == *key).expect("a setting");
        page.set(mesh, s, match v { Ok(i) => Val::Int(*i), Err(t) => Val::Text(t.to_string()) });
    }
    page.changes(mesh)
}

/// Which board this is, its chip and firmware, so you can tell your nodes apart.
pub fn board_card(ui: &mut egui::Ui, mesh: &Mesh) {
    let board = board(mesh);
    egui::Frame::new().fill(ui.visuals().faint_bg_color).corner_radius(10.0).inner_margin(12).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new(board.as_ref().map_or(tr("Unknown board"), |b| b.name.as_str())).strong());
        let firmware = (!mesh.firmware.is_empty()).then(|| trf("Firmware {}", &[&mesh.firmware]));
        let line: Vec<String> = [board.as_ref().map(Board::chip), firmware].into_iter().flatten().collect();
        if !line.is_empty() { ui.label(RichText::new(line.join(" · ")).weak()); }
        ui.label(RichText::new(trf("Node ID {}", &[&hex_id(mesh.my_num)])).weak());
        if let Some(p) = mesh.nodes.get(&mesh.my_num).and_then(|n| n.power()) { ui.label(RichText::new(p).weak()); }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations() {
        assert_eq!(duration(10800), "3 h");
        assert_eq!(duration(90), "90 s");
        assert_eq!(duration(ALWAYS), "Always");
        assert_eq!(every(3600, &[300], 0), vec![(0, "Default (1 h)".to_string()), (300, "5 min".to_string())]);
    }

    #[test]
    fn versions() {
        assert!(is_newer("2.8.1", "2.7.15.567b8ea"));
        assert!(!is_newer("2.8.1", "2.8.1.abc"));
        assert!(!is_newer("2.8.1", "2.10.0"));
    }

    #[test]
    fn power() {
        assert_eq!(power_limit(3), Some(27));
        assert_eq!(power_limit(11), Some(36));
    }
}
