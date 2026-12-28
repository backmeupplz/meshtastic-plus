//! The whole app state, like the iPhone app's Mesh class: the node's rooms, nodes and messages, and what we send it.
use crate::i18n::{tr, trf};
use crate::links::{self, Event, Link, Sink};
use crate::mqtt::{Proxy, Target};
use crate::proto::{Msg, Pb, invite_link, invite_radio, invite_rooms, lat_lon};
use crate::radio::{Mismatch, PRESETS, mismatch, with_slot};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::PathBuf;
use std::time::{Duration, Instant};

#[derive(Clone, Serialize, Deserialize, PartialEq, Debug)]
pub struct Message {
    pub id: i64,
    pub name: String,
    pub text: String,
    pub time: f64, // ms since 1970, like the phone apps
    pub mine: bool,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub from: i64,
    #[serde(default)]
    pub channel: i32,
    #[serde(default)]
    pub peer: i64, // != 0: direct message with that node
    #[serde(default)]
    pub me: i64, // the node this message belongs to, so each node keeps its own history
    #[serde(default)]
    pub error: i64, // why it failed: the firmware's Routing.Error, or TX_OFF; 0 = not known
}

/// The firmware drops a text that comes within 2 s of the last one, and up to 2.7 its "too soon" reply never reaches us.
const TEXT_GAP: Duration = Duration::from_millis(2500);

const TX_OFF: i64 = -1;
const DISABLED: i64 = 34; // the firmware's ERRNO_DISABLED

impl Message {
    pub fn convo(&self) -> String {
        convo_key(self.channel, self.peer)
    }

    /// The mesh's answer to sending this: `error` 0 = it got through, else why not. "✓✓" = the recipient's node has it;
    /// "✓" = only heard passed on by another node (all a room message can get; the firmware reports it as from our own node).
    fn answered(&mut self, error: i64, by: i64, tx_off: bool) {
        // Delivered stays delivered, and once relayed a room message stays relayed: one that reached the internet can still
        // time out on the radio side. A relayed DM can still fail: nobody answers, or the recipient's node refuses it.
        if self.status == "✓✓" || self.status == "✓" && self.peer == 0 { return; }
        if error == 0 {
            (self.status, self.error) = (if self.peer != 0 && by == self.peer { "✓✓" } else { "✓" }.into(), 0);
        } else {
            // With Transmit off nothing went out: older firmware reports that as "no answer" (5), newer as "disabled" (34).
            let off = tx_off && (error == 5 || error == DISABLED);
            (self.status, self.error) = ("✗".into(), if off { TX_OFF } else { error });
        }
    }

    /// Why it failed, in words (Routing.Error in the firmware's mesh.proto); None when it's not known.
    pub fn fail_reason(&self) -> Option<String> {
        let dm = self.peer != 0;
        Some(match self.error {
            0 => return None,
            TX_OFF => tr("Your node only listens. Turn on Transmit in Node settings → Radio."),
            1 | 3 | 5 | 8 if dm => tr("No answer. They may be off or out of range."),
            1 | 3 | 5 | 8 => tr("No nearby node was heard passing it on."),
            6 if dm => tr("It reached their node, but the node couldn't decrypt it."),
            9 => tr("Your node used up its legal airtime for this hour. Try again later."),
            35 => tr("Their node doesn't have your encryption key yet. Try again in a minute."),
            38 => tr("Sent too soon after the last message. Wait a few seconds."),
            39 => tr("Your node doesn't have their encryption key yet. Try again once it hears from them."),
            code => return Some(trf("Error code {}", &[&code.to_string()])),
        }.into())
    }
}

pub fn convo_key(channel: i32, peer: i64) -> String {
    if peer != 0 { format!("dm:{peer}") } else { format!("ch:{channel}") }
}

pub fn hex_id(num: i64) -> String {
    format!("!{:08x}", num as u32)
}

pub fn now_ms() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as f64).unwrap_or(0.0)
}

fn random_id() -> i64 {
    let mut b = [0u8; 4];
    getrandom::fill(&mut b).ok();
    (u32::from_le_bytes(b).max(1)) as i64
}

#[derive(Clone, Default, Debug)]
pub struct Node {
    pub num: i64,
    pub long: String,
    pub short: String,
    pub last_heard: f64,
    pub snr: Option<f32>,
    pub hops: Option<i64>,
    pub favorite: bool,
    pub battery: Option<i64>,
    pub voltage: Option<f32>,
    pub pos: Option<(f64, f64)>,
}

impl Node {
    pub fn name(&self) -> String {
        if self.long.is_empty() { hex_id(self.num) } else { self.long.clone() }
    }
    pub fn online(&self, now: f64) -> bool {
        now - self.last_heard < 2.0 * 3600_000.0 // same 2 h rule as the official apps
    }
    /// "Battery 62% · 3.71 V" / "Plugged in · 4.18 V"
    pub fn power(&self) -> Option<String> {
        let parts: Vec<String> = [
            self.battery.map(|b| if b > 100 { tr("Plugged in").into() } else { trf("Battery {}%", &[&b.to_string()]) }),
            self.voltage.filter(|v| *v > 0.0).map(|v| format!("{v:.2} V")),
        ].into_iter().flatten().collect();
        (!parts.is_empty()).then(|| parts.join(" · "))
    }
}

/// A Meshtastic channel ("room"): anyone with its name and key can read and write it.
#[derive(Clone, Debug)]
pub struct Room {
    pub index: i32,
    pub name: String,
    pub psk: Vec<u8>,
    pub settings: Vec<u8>,
}

impl Room {
    fn new(index: i32, settings: &[u8]) -> Room {
        let m = Msg::parse(settings).unwrap_or_default();
        Room { index, name: m.str(3), psk: m.bytes(2).unwrap_or_default().to_vec(), settings: settings.to_vec() }
    }
    pub fn title(&self) -> String {
        if !self.name.is_empty() { self.name.clone() } else if self.psk == [1] { tr("Public").into() } else { tr("Primary").into() }
    }
    pub fn is_public(&self) -> bool {
        self.psk.len() <= 1 // no key, or one of the well-known default keys
    }
}

pub const BROADCAST: i64 = 0xFFFF_FFFF;
pub const MODULE: u32 = 100; // `configs` key offset for ModuleConfig sections
const TEXT_APP: i64 = 1;
const POSITION_APP: i64 = 3;
const NODEINFO_APP: i64 = 4;
const ROUTING_APP: i64 = 5;
const ADMIN_APP: i64 = 6;
const STORE_FORWARD_APP: i64 = 65;
const TELEMETRY_APP: i64 = 67;

pub const REGIONS: &[(i64, &str)] = &[
    (1, "United States, Canada, Mexico"), (3, "Europe & UK 868 MHz"), (2, "Europe & UK 433 MHz"), (6, "Australia / New Zealand"),
    (11, "New Zealand 865 MHz"), (22, "Australia / New Zealand 433 MHz"), (26, "Brazil"), (4, "China"), (10, "India"), (5, "Japan"),
    (24, "Kazakhstan 863 MHz"), (23, "Kazakhstan 433 MHz"), (7, "Korea"), (17, "Malaysia 919 MHz"), (16, "Malaysia 433 MHz"),
    (25, "Nepal"), (21, "Philippines 915 MHz"), (20, "Philippines 868 MHz"), (19, "Philippines 433 MHz"), (9, "Russia"),
    (18, "Singapore"), (8, "Taiwan"), (12, "Thailand"), (15, "Ukraine 868 MHz"), (14, "Ukraine 433 MHz"), (13, "2.4 GHz (worldwide)"),
];

pub fn region_name(code: i64) -> &'static str {
    tr(REGIONS.iter().find(|r| r.0 == code).map_or("Not set", |r| r.1))
}

/// A stored message in a Store & Forward server's reply: its text, and whether it was a DM to us.
fn stored_text(payload: &[u8]) -> Option<(Vec<u8>, bool)> {
    let sf = Msg::parse(payload)?;
    let rr = sf.long(1);
    (rr == 8 || rr == 9).then(|| sf.bytes(5).map(|t| (t.to_vec(), rr == 8))).flatten()
}

/// What's kept on this computer between runs.
#[derive(Serialize, Deserialize, Default)]
struct Store {
    messages: Vec<Message>,
    #[serde(default)]
    read: HashMap<String, f64>, // "node/conversation" -> when it was last open
    #[serde(default)]
    saved: Vec<(String, String)>, // devices used before: key ("usb:COM3", "tcp:192.168.1.20", "ble:<id>"), node name
    #[serde(default)]
    last: Option<String>, // reconnects to it on launch
    #[serde(default)]
    named: bool,
    #[serde(default = "yes")]
    filter: bool,
    #[serde(default)]
    blocked: Vec<i64>, // nodes whose messages are hidden, on every node of yours
    #[serde(default)]
    theme: u8, // 0 follows the system, 1 light, 2 dark
    #[serde(default)]
    zoom: f32, // 0: ZOOM
}

/// egui's own text is smaller than other apps' (tester feedback), so everything starts bigger.
const ZOOM: f32 = 1.25;

fn yes() -> bool {
    true
}

pub struct Mesh {
    store: Store,
    file: PathBuf,
    pub nodes: BTreeMap<i64, Node>,
    pub rooms: BTreeMap<i32, Room>, // by channel index, 0 = primary
    pub status: String,
    pub current: Option<String>, // key of the device we're on
    target: Option<String>,      // its name, for "Connecting to …"
    pub active: bool,            // a link exists: pairing, connecting or connected
    pub ready: bool,             // synced with the node at least once on this link
    pub connected: bool,         // link is up right now
    pub ask_name: bool,
    pub mismatch: Option<Mismatch>, // the invite just joined is for a group this node can't hear
    pub region: i64, // 0 = unset (the radio won't transmit), -1 = not known yet
    pub my_num: i64,
    pub my_long: String,
    pub my_short: String,
    pub firmware: String,
    pub hw_model: i64,
    pub pio_env: String, // the firmware's build target, which names the board exactly
    pub has_wifi: bool,
    /// The node's Config sections as received, by oneof field (1 device … 6 LoRa, 7 Bluetooth), and its ModuleConfig
    /// sections at MODULE + field (101 MQTT, 104 Store & Forward)
    pub configs: HashMap<u32, Vec<u8>>,
    link: Option<Link>,
    texts: VecDeque<(i64, Vec<u8>)>, // waiting their turn: message id, ToRadio
    next_text: Instant, // when the node takes the next one
    next_id: u64,
    sink: Sink,
    heartbeat: Instant,
    last_rx: Instant,
    up_at: Option<Instant>,
    restart_at: Option<Instant>, // asked the node to restart
    leave_at: Option<(Instant, String, bool)>, // let go of the node then, saying why; true: forget it in Your devices too
    pub mqtt: Proxy, // the node's MQTT through this computer, when it has no internet of its own
}

impl Mesh {
    pub fn new(sink: Sink) -> Mesh {
        let file = directories::ProjectDirs::from("app", "meshplus", "Mesh+")
            .map(|d| d.data_dir().join("state.json"))
            .unwrap_or_else(|| PathBuf::from("meshplus-state.json"));
        let store = match std::fs::read(&file) {
            Ok(b) => serde_json::from_slice(&b).unwrap_or_else(|_| {
                // Keep what we can't read instead of overwriting it with an empty history on the next save
                let _ = std::fs::rename(&file, file.with_extension("json.bad"));
                Store { filter: true, ..Default::default() }
            }),
            Err(_) => Store { filter: true, ..Default::default() },
        };
        let mut m = Mesh {
            store, file, sink, nodes: BTreeMap::new(), rooms: BTreeMap::new(), status: String::new(), current: None, target: None,
            active: false, ready: false, connected: false, ask_name: false, mismatch: None, region: -1, my_num: 0, my_long: String::new(),
            my_short: String::new(), firmware: String::new(), hw_model: 0, pio_env: String::new(), has_wifi: false, configs: HashMap::new(),
            link: None, texts: VecDeque::new(), next_text: Instant::now(), next_id: 0, heartbeat: Instant::now(), last_rx: Instant::now(), up_at: None, restart_at: None, leave_at: None,
            mqtt: Proxy::default(),
        };
        if let Some(last) = m.store.last.clone() { m.connect(&last); }
        m
    }

    fn save(&self) {
        if let Some(dir) = self.file.parent() { let _ = std::fs::create_dir_all(dir); }
        // ponytail: rewrites the whole file per message; append-only if history gets huge
        let tmp = self.file.with_extension("tmp");
        let written = serde_json::to_vec(&self.store).ok().and_then(|b| {
            let mut f = std::fs::File::create(&tmp).ok()?;
            std::io::Write::write_all(&mut f, &b).ok()?;
            f.sync_all().ok() // a power cut must not leave an empty file behind the rename
        });
        if written.is_some() {
            let _ = std::fs::rename(&tmp, &self.file);
        }
    }

    // Connections

    pub fn saved(&self) -> &[(String, String)] {
        &self.store.saved
    }

    /// Connects to a device: "usb:<port>", "tcp:<address>" or "ble:<id>". `name` shows while it connects.
    pub fn connect_named(&mut self, key: &str, name: Option<String>) {
        self.disconnect();
        self.next_id += 1;
        let (id, sink) = (self.next_id, self.sink.clone());
        let link = match key.split_once(':') {
            Some(("usb", port)) => links::usb(id, port.into(), sink),
            Some(("tcp", address)) => links::tcp(id, address.into(), sink),
            Some(("ble", device)) => links::ble(id, device.into(), self.store.saved.iter().any(|s| s.0 == key), sink),
            _ => return,
        };
        self.link = Some(link);
        self.active = true;
        self.current = Some(key.into());
        self.target = name.or_else(|| self.saved_name(key));
        self.status = self.link_status(false);
        self.store.last = Some(key.into());
        self.save();
    }

    pub fn connect(&mut self, key: &str) {
        self.connect_named(key, None);
    }

    fn saved_name(&self, key: &str) -> Option<String> {
        self.store.saved.iter().find(|s| s.0 == key && !s.1.is_empty()).map(|s| s.1.clone())
    }

    pub fn transport(&self) -> &'static str {
        match self.current.as_deref().and_then(|k| k.split_once(':')).map(|k| k.0) {
            Some("usb") => "USB",
            Some("tcp") => "Wi-Fi",
            Some("ble") => "Bluetooth",
            _ => "",
        }
    }

    fn link_status(&self, syncing: bool) -> String {
        match (&self.target, syncing) {
            (Some(to), true) => trf("Syncing with {}…", &[to]),
            (Some(to), false) => trf("Connecting to {}…", &[to]),
            (None, true) => tr("Syncing with your node…").into(),
            (None, false) => tr("Connecting to your node…").into(),
        }
    }

    pub fn disconnect(&mut self) {
        if let Some(l) = self.link.take() { l.close(); }
        self.current = None;
        self.active = false;
        self.ready = false;
        self.connected = false;
        self.send_texts(); // none left waiting for another node
        self.status.clear();
        self.rooms.clear();
        self.configs.clear();
        self.nodes.clear(); // each node has its own node list and favorites
        self.firmware.clear();
        self.hw_model = 0;
        self.pio_env.clear();
        self.has_wifi = false;
        self.my_num = 0;
        self.region = -1;
        self.up_at = None;
        self.restart_at = None;
        self.leave_at = None;
        self.mismatch = None;
    }

    /// The user disconnected: don't reconnect on the next launch either.
    pub fn forget(&mut self) {
        self.store.last = None;
        self.disconnect();
        self.save();
    }

    pub fn forget_saved(&mut self, key: &str) {
        self.store.saved.retain(|s| s.0 != key);
        self.save();
    }

    fn send(&self, to_radio: Vec<u8>) {
        if let Some(l) = &self.link { l.send(to_radio); }
    }

    fn want_config(&mut self) {
        self.last_rx = Instant::now();
        self.send(Pb::default().uint(3, random_id()).build()); // want_config_id: the node replays its state and queued messages
    }

    /// Events from the links; called by the UI every frame.
    pub fn event(&mut self, e: Event) {
        let ours = |id: u64| self.link.as_ref().is_some_and(|l| l.id == id);
        match e {
            Event::Up(id) if ours(id) => {
                self.status = if self.status == self.link_status(false) { self.link_status(true) } else { tr("Syncing…").into() };
                self.up_at = Some(Instant::now());
                self.want_config();
            }
            Event::Down(id, why) if ours(id) => {
                self.connected = false;
                self.up_at = None; // no want_config piling up while the link is down; Up asks again
                self.restart_at = None; // the node did restart, and Up resyncs
                self.status = why;
            }
            Event::Failed(id, why) if ours(id) => {
                if let Some(l) = self.link.take() { l.close(); }
                self.active = false;
                self.connected = false;
                self.status = why;
            }
            Event::MqttDown(topic, payload, retained) => if self.connected {
                // ToRadio.mqttClientProxyMessage
                self.send(Pb::default().msg(6, Pb::default().str(1, &topic).bytes(2, &payload).uint(4, retained as i64)).build());
            },
            Event::Frame(id, b) if ours(id) => {
                if let Some(fr) = Msg::parse(&b) {
                    if !fr.has(6) { self.last_rx = Instant::now(); } // debug log lines keep coming from a node that ignores us
                    self.handle(&fr);
                }
            }
            _ => {}
        }
    }

    /// Timers, called by the UI about once a second.
    pub fn tick(&mut self) {
        self.mqtt.sync(self.mqtt_target(), &self.sink); // follows the link, the MQTT settings and the rooms' internet switches
        self.send_texts();
        if self.link.is_none() { return; }
        if let Some((_, why, forget)) = self.leave_at.take_if(|l| l.0.elapsed() > Duration::from_millis(1500)) {
            if let (true, Some(key)) = (forget, self.current.clone()) { self.forget_saved(&key); }
            self.forget(); // and not back to it on the next launch: it's not there anymore
            self.status = why;
            return;
        }
        // A node that just restarted drops what arrives before its config has loaded: ask again until it answers
        if !self.connected && self.up_at.is_some_and(|t| t.elapsed() > Duration::from_secs(5)) && self.last_rx.elapsed() > Duration::from_secs(4) {
            self.want_config();
        }
        // The node restarts ~7 s after the request, and nothing may tell us: a Wi-Fi node keeps its socket open, and over
        // USB the rebooted frame can get lost. By 10 s pick it up again ourselves.
        if self.restart_at.is_some_and(|t| t.elapsed() > Duration::from_secs(10)) {
            self.restart_at = None;
            match self.transport() {
                "Wi-Fi" => if let Some(l) = &self.link { l.reset() },
                "USB" => self.resync(),
                _ => {} // Bluetooth drops the connection and reconnects
            }
        }
        let every = if self.transport() == "Wi-Fi" { 30 } else { 60 };
        if self.connected && self.heartbeat.elapsed() > Duration::from_secs(every) {
            self.heartbeat = Instant::now();
            self.send(Pb::default().msg(7, Pb::default()).build()); // keeps the API session alive
        }
    }

    /// The node restarted while the link stayed up: sync again.
    fn resync(&mut self) {
        if self.connected { self.status = tr("Reconnecting…").into(); }
        self.connected = false;
        self.up_at = Some(Instant::now());
        self.want_config();
    }

    fn handle(&mut self, fr: &Msg) {
        // FromRadio.rebooted, sent by the serial API on every boot. Behind a USB-serial chip the cable stays up while the
        // node restarts, so nothing else tells us.
        if fr.has(8) {
            self.restart_at = None;
            return self.resync();
        }
        if let Some(m) = fr.msg(3) { self.my_num = m.long(1); self.pio_env = m.str(13); }
        if let Some(ni) = fr.msg(4) {
            let num = ni.long(1);
            let n = self.nodes.entry(num).or_insert_with(|| Node { num, ..Default::default() });
            n.last_heard = n.last_heard.max(ni.long(5) as f64 * 1000.0);
            if let Some(snr) = ni.float(4) { n.snr = Some(snr); }
            if ni.has(9) { n.hops = Some(ni.long(9)); }
            n.favorite = ni.long(10) == 1;
            if let Some(dm) = ni.msg(6) { metrics(n, &dm); }
            if let Some(p) = ni.msg(3).as_ref().and_then(lat_lon) { n.pos = Some(p); }
            if let Some(u) = ni.msg(2) { self.user(num, &u); }
        }
        if let Some(c) = fr.msg(5) { // Config: one section per frame
            for &k in c.fields.keys() {
                let b = c.bytes(k).unwrap_or_default().to_vec();
                // node_info_broadcast_secs 0 means its default, 3 h: say so, so Node settings shows it picked
                let b = if k == 1 && Msg::parse(&b).is_some_and(|d| d.long(7) == 0) { [b, Pb::default().set(7, 10800).build()].concat() } else { b };
                self.configs.insert(k, b);
            }
            if let Some(lora) = c.bytes(6) { self.region = Msg::parse(lora).map_or(0, |l| l.long(7)); }
        }
        if let Some(c) = fr.msg(9) { // ModuleConfig: one section per frame
            for &k in c.fields.keys() { self.configs.insert(MODULE + k, c.bytes(k).unwrap_or_default().to_vec()); }
        }
        if let Some(md) = fr.msg(13) { // DeviceMetadata
            self.firmware = md.str(1);
            self.has_wifi = md.long(4) == 1;
            self.hw_model = md.long(9);
        }
        if let Some(c) = fr.msg(10) {
            let (index, role) = (c.long(1) as i32, c.long(3));
            if role == 0 { self.rooms.remove(&index); } else { self.rooms.insert(index, Room::new(index, c.bytes(2).unwrap_or_default())); }
        }
        if fr.has(7) { // config_complete_id
            self.connected = true;
            self.status = tr("Connected").into();
            self.heartbeat = Instant::now();
            // Nodes without GPS have no clock; without this their timestamps are garbage
            self.admin(Pb::default().fixed32(43, (now_ms() / 1000.0) as i64)); // set_time_only
            if !self.ready {
                let factory = self.my_long.strip_prefix("Meshtastic ").is_some_and(|s| s.len() == 4 && s.chars().all(|c| c.is_ascii_hexdigit()));
                self.ask_name = factory && !self.store.named;
            }
            self.ready = true;
            if let Some(key) = self.current.clone() {
                self.store.saved.retain(|s| s.0 != key);
                self.store.saved.insert(0, (key, self.my_long.clone()));
                self.save();
            }
        }
        if let Some(p) = fr.msg(2) { self.packet(&p); }
        // QueueStatus: with Transmit off, newer firmware drops a message with only this, no routing reply.
        if let Some(q) = fr.msg(11) { if q.long(1) == DISABLED && self.tx_off() { self.answered(q.long(4), DISABLED, self.my_num); } }
        // MqttClientProxyMessage: the node's uplink, for its MQTT server
        if let Some(m) = fr.msg(14) { self.mqtt.publish(&m.str(1), m.bytes(2).or(m.bytes(3)).unwrap_or_default(), m.long(4) == 1); }
    }

    fn user(&mut self, num: i64, u: &Msg) {
        let n = self.nodes.entry(num).or_insert_with(|| Node { num, ..Default::default() });
        n.long = u.str(2);
        n.short = u.str(3);
        if num == self.my_num {
            self.my_long = u.str(2);
            self.my_short = u.str(3);
        }
    }

    fn packet(&mut self, p: &Msg) {
        let from = p.long(1);
        let d = p.msg(4);
        let sf_text = d.as_ref().is_some_and(|d| d.long(1) == STORE_FORWARD_APP && stored_text(d.bytes(2).unwrap_or_default()).is_some());
        if from != self.my_num && from != 0 && !sf_text {
            let n = self.nodes.entry(from).or_insert_with(|| Node { num: from, ..Default::default() });
            n.last_heard = now_ms();
            if let Some(snr) = p.float(8) { n.snr = Some(snr); }
            if p.long(15) > 0 { n.hops = Some((p.long(15) - p.long(9)).max(0)); }
        }
        let Some(d) = d else { return }; // still encrypted: not on one of our rooms
        let payload = d.bytes(2).unwrap_or_default();
        match d.long(1) {
            TEXT_APP => {
                let dm = p.long(2) == self.my_num && from != self.my_num;
                let t = String::from_utf8_lossy(payload);
                if dm && (t.starts_with("S&F - Busy") || t.starts_with("S&F not permitted")) { return; }
                self.text(p, payload, dm);
            }
            STORE_FORWARD_APP => if let Some((t, dm)) = stored_text(payload) { self.text(p, &t, dm) },
            NODEINFO_APP => if let Some(u) = Msg::parse(payload) { self.user(from, &u) },
            POSITION_APP => if let Some(pos) = Msg::parse(payload).as_ref().and_then(lat_lon) {
                self.nodes.entry(from).or_insert_with(|| Node { num: from, ..Default::default() }).pos = Some(pos);
            },
            TELEMETRY_APP => if let (Some(dm), Some(n)) = (Msg::parse(payload).and_then(|t| t.msg(2)), self.nodes.get_mut(&from)) {
                metrics(n, &dm)
            },
            ROUTING_APP => self.answered(d.long(6), Msg::parse(payload).map_or(0, |r| r.long(3)), from),
            _ => {}
        }
    }

    fn tx_off(&self) -> bool { // Config.lora.tx_enabled
        self.configs.get(&6).and_then(|l| Msg::parse(l)).is_some_and(|l| l.long(9) == 0)
    }

    fn answered(&mut self, id: i64, error: i64, by: i64) {
        let (me, tx_off) = (self.my_num, self.tx_off());
        if let Some(m) = self.store.messages.iter_mut().find(|m| m.mine && m.me == me && m.id == id) {
            m.answered(error, by, tx_off);
            self.save();
        }
    }

    fn text(&mut self, p: &Msg, payload: &[u8], dm: bool) {
        let (from, id) = (p.long(1), p.long(6));
        let me = self.my_num;
        if self.store.blocked.contains(&from) { return; } // nothing from a blocked node is kept
        if id != 0 && self.store.messages.iter().any(|m| m.me == me && m.id == id && !m.mine) { return; } // replayed queue
        let rx = p.long(7) as f64 * 1000.0;
        let name = self.nodes.get(&from).map_or_else(|| hex_id(from), |n| n.name());
        self.store.messages.push(Message {
            id, name, text: String::from_utf8_lossy(payload).into_owned(), time: if rx > 1.6e12 { rx } else { now_ms() },
            mine: from == me, status: String::new(), from, channel: if dm { 0 } else { p.long(3) as i32 }, peer: if dm { from } else { 0 }, me, error: 0,
        });
        self.save();
    }

    // Messages

    /// History of the connected node, minus blocked nodes' room messages and DMs.
    pub fn messages(&self) -> impl Iterator<Item = &Message> {
        let (me, blocked) = (self.my_num, &self.store.blocked);
        self.store.messages.iter().filter(move |m| m.me == me && !blocked.contains(&m.from) && (m.peer == 0 || !blocked.contains(&m.peer)))
    }

    /// A room message when `peer` is 0, else a DM (the firmware picks the channel and encrypts it end to end).
    pub fn send_text(&mut self, text: &str, channel: i32, peer: i64) {
        let id = random_id();
        let data = Pb::default().uint(1, TEXT_APP).str(2, text);
        let packet = Pb::default().fixed32(2, if peer != 0 { peer } else { BROADCAST }).uint(3, channel as i64).msg(4, data).fixed32(6, id).uint(10, 1);
        self.texts.push_back((id, Pb::default().msg(1, packet).build()));
        self.store.messages.push(Message {
            id, name: self.my_long.clone(), text: text.into(), time: now_ms(), mine: true, status: "…".into(), from: self.my_num, channel, peer, me: self.my_num, error: 0,
        });
        self.mark_read(&convo_key(channel, peer));
        self.send_texts();
    }

    fn send_texts(&mut self) {
        if self.texts.is_empty() { return; }
        if !self.connected { // the node went away before their turn: offer to retry
            for (id, _) in std::mem::take(&mut self.texts) {
                if let Some(m) = self.store.messages.iter_mut().find(|m| m.mine && m.id == id) { m.status = "✗".into(); }
            }
            return self.save();
        }
        if self.next_text > Instant::now() { return; }
        if let Some((_, bytes)) = self.texts.pop_front() {
            self.send(bytes);
            self.next_text = Instant::now() + TEXT_GAP;
        }
    }

    pub fn retry(&mut self, m: &Message) {
        self.store.messages.retain(|x| x != m);
        self.send_text(&m.text, m.channel, m.peer);
    }

    pub fn unread(&self, convo: &str) -> usize {
        let since = self.store.read.get(&format!("{}/{convo}", self.my_num)).copied().unwrap_or(0.0);
        self.messages().filter(|m| !m.mine && m.convo() == convo && m.time > since).count()
    }

    pub fn mark_read(&mut self, convo: &str) {
        self.store.read.insert(format!("{}/{convo}", self.my_num), now_ms());
        self.save();
    }

    pub fn name_of(&self, num: i64) -> String {
        self.nodes.get(&num).map(|n| n.name())
            .or_else(|| self.store.messages.iter().rev().find(|m| m.from == num && !m.mine).map(|m| m.name.clone()))
            .unwrap_or_else(|| hex_id(num))
    }

    pub fn filter(&self) -> bool {
        self.store.filter
    }

    pub fn set_filter(&mut self, on: bool) {
        self.store.filter = on;
        self.save();
    }

    pub fn blocked(&self) -> &[i64] {
        &self.store.blocked
    }

    pub fn set_blocked(&mut self, num: i64, block: bool) {
        self.store.blocked.retain(|&n| n != num);
        if block && num != 0 && num != self.my_num { self.store.blocked.push(num); }
        self.save();
    }

    pub fn theme(&self) -> u8 {
        self.store.theme
    }

    pub fn set_theme(&mut self, theme: u8) {
        self.store.theme = theme;
        self.save();
    }

    pub fn zoom(&self) -> f32 {
        if self.store.zoom > 0.0 { self.store.zoom } else { ZOOM }
    }

    pub fn set_zoom(&mut self, zoom: f32) {
        self.store.zoom = zoom;
        self.save();
    }

    // Node admin

    /// An AdminMessage to our own node.
    fn admin(&self, m: Pb) {
        let packet = Pb::default().fixed32(2, self.my_num).msg(4, Pb::default().uint(1, ADMIN_APP).msg(2, m)).fixed32(6, random_id());
        self.send(Pb::default().msg(1, packet).build());
    }

    pub fn set_owner(&mut self, long: &str, short: &str) {
        let (long, short) = (fit_bytes(long, 39), fit_bytes(short, 4)); // the firmware's field sizes
        let (long, short) = (long.as_str(), short.as_str());
        self.name_asked();
        if long == self.my_long && short == self.my_short { return; } // the node ignores an unchanged name: no restart
        self.admin(Pb::default().msg(32, Pb::default().str(2, long).str(3, short))); // set_owner
        self.my_long = long.into();
        self.my_short = short.into();
        let me = self.my_num;
        let n = self.nodes.entry(me).or_insert_with(|| Node { num: me, ..Default::default() });
        n.long = long.into();
        n.short = short.into();
        self.restarting();
    }

    fn restarting(&mut self) {
        self.status = tr("Restarting to apply changes…").into();
        self.restart_at = Some(Instant::now());
    }

    pub fn name_asked(&mut self) {
        self.ask_name = false;
        self.store.named = true;
        self.save();
    }

    /// tx_power 0 = the new region's maximum: the firmware clamped it to the old region's limit and saved that.
    /// A frequency slot or override belongs to the old band (the firmware refuses a region without that slot).
    pub fn save_region(&mut self, code: i64) {
        if !self.configs.contains_key(&6) { return; }
        self.save_settings(BTreeMap::from([(6, Pb::default().uint(7, code).set(10, 0).set(11, 0).fixed32(14, 0).build())]));
    }

    /// Changes config fields: section (as in `configs`) -> fields to set, which override the ones the node sent
    /// (protobuf: the last value wins), keeping the rest. In an edit transaction, so the node saves everything and
    /// restarts once (firmware 2.8+ would apply a bare LoRa change live and never save it).
    pub fn save_settings(&mut self, changes: BTreeMap<u32, Vec<u8>>) {
        let wifi_before = self.wifi_joins();
        self.admin(Pb::default().uint(64, 1)); // begin_edit_settings
        for (section, fields) in changes {
            let config = [self.configs.get(&section).cloned().unwrap_or_default(), fields].concat();
            // set_module_config / set_config
            self.admin(Pb::default().msg(if section > MODULE { 35 } else { 34 }, Pb::default().bytes(section % MODULE, &config)));
            self.configs.insert(section, config);
        }
        self.admin(Pb::default().uint(65, 1)); // commit_edit_settings: save and restart
        if let Some(lora) = self.configs.get(&6).and_then(|l| Msg::parse(l)) { self.region = lora.long(7); }
        self.restarting();
        // ESP32 firmware turns Bluetooth off while it's on Wi-Fi, and Wi-Fi off brings it back on Bluetooth only
        match (self.transport(), wifi_before, self.wifi_joins()) {
            ("Bluetooth", false, true) => self.leave(tr("The node is joining Wi-Fi, which turns its Bluetooth off. Connect to it over Wi-Fi, with the address on its screen."), false),
            ("Wi-Fi", true, false) => self.leave(tr("The node's Wi-Fi is off now, so it's back on Bluetooth. Connect with Bluetooth."), false),
            _ => {}
        }
    }

    /// The node will join a Wi-Fi network (as saved).
    fn wifi_joins(&self) -> bool {
        self.has_wifi && self.configs.get(&4).and_then(|c| Msg::parse(c)).is_some_and(|w| w.long(1) == 1 && !w.str(3).is_empty())
    }

    /// Lets go of the node in a moment (once the request has reached it), saying why.
    fn leave(&mut self, why: &str, forget: bool) {
        self.leave_at = Some((Instant::now(), why.into(), forget));
    }

    /// 100 = clear the node list (favorites stay), 99 = settings back to defaults, 94 = erase everything, keys and
    /// Bluetooth pairings too. Every one restarts the node.
    pub fn reset(&mut self, kind: u32) {
        self.admin(Pb::default().uint(kind, 1)); // nodedb_reset / factory_reset_config / factory_reset_device
        self.restarting();
        self.status = if kind == 100 { tr("Clearing the node list…") } else { tr("Resetting the node…") }.into();
        if kind == 100 {
            let me = self.my_num;
            self.nodes.retain(|&n, node| node.favorite || n == me);
        } else {
            self.store.named = false; // its name is back to the default: offer to pick one again
            self.save();
        }
        match (kind, self.transport()) {
            (99 | 94, "Wi-Fi") => self.leave(tr("The node's Wi-Fi is off now, so it's back on Bluetooth. Connect with Bluetooth."), false),
            // the node erased its half of the pairing, so this device entry is dead
            (94, "Bluetooth") => self.leave(tr("Factory reset sent. Remove the node in your computer's Bluetooth settings, then find it again and pair it with the new PIN."), true),
            _ => {}
        }
    }

    pub fn set_favorite(&mut self, num: i64, favorite: bool) {
        self.admin(Pb::default().uint(if favorite { 39 } else { 40 }, num)); // set_favorite_node / remove_favorite_node
        if let Some(n) = self.nodes.get_mut(&num) { n.favorite = favorite; }
    }

    /// The room goes to and comes from the internet over the node's MQTT (ChannelSettings uplink and downlink).
    pub fn online(room: &Room) -> bool {
        Msg::parse(&room.settings).is_some_and(|s| s.long(5) == 1 || s.long(6) == 1)
    }

    pub fn set_online(&mut self, room: &Room, on: bool) {
        let settings = [room.settings.clone(), Pb::default().set(5, on as i64).set(6, on as i64).build()].concat();
        self.set_room(room.index, &settings, if room.index == 0 { 1 } else { 2 });
    }

    pub fn mqtt_config(&self) -> Option<Msg> {
        self.configs.get(&(MODULE + 1)).and_then(|m| Msg::parse(m))
    }

    /// The node's MQTT module is on (as saved on it).
    pub fn mqtt_on(&self) -> bool {
        self.mqtt_config().is_some_and(|m| m.long(1) == 1)
    }

    /// The topic name the firmware uses for a room: its name, or the preset's for the unnamed primary room.
    fn global_id(&self, room: &Room) -> String {
        if !room.name.is_empty() { return room.name.clone(); }
        match self.configs.get(&6).and_then(|l| Msg::parse(l)) {
            Some(l) if l.long(1) == 1 => PRESETS.get(l.long(2) as usize).map(|p| p.0).filter(|p| !p.is_empty()).unwrap_or("Invalid").to_string(),
            _ => "Custom".into(),
        }
    }

    /// Where this computer connects for the node in client proxy mode, or None when it shouldn't. Mirrors the
    /// firmware's PubSubConfig, as the phones do.
    fn mqtt_target(&self) -> Option<Target> {
        let m = self.mqtt_config()?;
        if self.link.is_none() || !self.connected || m.long(1) != 1 || m.long(9) != 1 || !self.rooms.values().any(Mesh::online) { return None; }
        let tls = m.long(7) == 1;
        let address = m.str(2);
        let (host, port) = match address.rsplit_once(':').and_then(|(h, p)| Some((h, p.parse::<u16>().ok()?))) {
            Some((h, p)) => (h.to_string(), p),
            None if address.is_empty() => ("mqtt.meshtastic.org".into(), if tls { 8883 } else { 1883 }),
            None => (address.clone(), if tls { 8883 } else { 1883 }),
        };
        let (user, pass) = if address.is_empty() { ("meshdev".into(), "large4cats".into()) } else { (m.str(3), m.str(4)) };
        let root = format!("{}/2/e/", if m.str(8).is_empty() { "msh".into() } else { m.str(8) });
        let mut topics: Vec<String> = self.rooms.values().filter(|r| Msg::parse(&r.settings).is_some_and(|s| s.long(6) == 1))
            .map(|r| format!("{root}{}/+", self.global_id(r))).collect(); // rooms is by index
        if !topics.is_empty() { topics.push(format!("{root}PKI/+")); }
        Some(Target { host, port, tls, user, pass, client_id: format!("MeshPlus_{:08x}", self.my_num as u32), topics })
    }

    /// What Node settings and the top bar say about the node's internet, and whether it's up (None: the node's own
    /// connection, which it doesn't report).
    pub fn mqtt_note(&self) -> Option<(String, Option<bool>)> {
        if !self.mqtt_on() { return None; }
        if !self.rooms.values().any(Mesh::online) { return Some((tr("No room is connected to the internet yet. Open a room and click Connect room to the internet.").into(), Some(false))); }
        if self.mqtt_config().is_some_and(|m| m.long(9) == 1) {
            return self.mqtt.active().then(|| self.mqtt.state()).filter(|s| !s.0.is_empty()).map(|(t, up)| (t, Some(up)));
        }
        let wifi = self.has_wifi && self.configs.get(&4).and_then(|n| Msg::parse(n)).is_some_and(|n| n.long(1) == 1);
        Some((if wifi { tr("The node connects over its own Wi-Fi.") } else { tr("The node connects to the server by itself.") }.into(), None))
    }

    fn set_room(&mut self, index: i32, settings: &[u8], role: i64) {
        self.admin(Pb::default().msg(33, Pb::default().uint(1, index as i64).bytes(2, settings).uint(3, role))); // set_channel
        if role == 0 { self.rooms.remove(&index); } else { self.rooms.insert(index, Room::new(index, settings)); }
    }

    fn free_slot(&self) -> Option<i32> {
        (1..=7).find(|i| !self.rooms.contains_key(i))
    }

    /// A private room with a random 256-bit key. Its index, or None when all 8 slots are taken.
    pub fn create_room(&mut self, name: &str) -> Option<i32> {
        let name = &fit_bytes(&name.replace(' ', ""), 11); // channel names: up to 11 bytes, no spaces
        let index = self.free_slot()?;
        let mut psk = [0u8; 32];
        getrandom::fill(&mut psk).ok()?;
        self.set_room(index, &Pb::default().bytes(2, &psk).str(3, name).build(), 2);
        Some(index)
    }

    pub fn leave_room(&mut self, index: i32) {
        if index != 0 { self.set_room(index, &[], 0); }
    }

    pub fn invite(&self, room: &Room) -> String {
        let mut set = Pb::default().bytes(1, &room.settings);
        if let Some(lora) = self.configs.get(&6) {
            // Meshtastic apps take an invite's first room for the group's primary one, whose name picks the frequency: any
            // room but the public one carries the slot this node is on.
            set = if room.index == 0 && room.name.is_empty() { set.bytes(2, lora) } else { set.bytes(2, &with_slot(lora, &self.primary_name(), &self.firmware)) };
        }
        invite_link(&set.build())
    }

    fn primary_name(&self) -> String {
        self.rooms.get(&0).map(|r| r.name.clone()).unwrap_or_default()
    }

    /// Adds the rooms in an invite link: a message for the user and the first room joined. When the group's radio settings
    /// keep this node from hearing it, `mismatch` says so for the user to decide.
    pub fn join(&mut self, link: &str) -> (String, Option<i32>) {
        let settings = invite_rooms(link);
        if settings.is_empty() { return (tr("That doesn't look like a Meshtastic invite").into(), None); }
        let (mut first, mut said) = (None, tr("Joined"));
        for s in settings {
            let r = Room::new(0, &s);
            if let Some(existing) = self.rooms.values().find(|x| x.name == r.name && x.psk == r.psk) {
                first = first.or(Some(existing.index));
                continue;
            }
            let Some(index) = self.free_slot() else { said = tr("Your node already has 8 rooms. Leave one first."); break };
            self.set_room(index, &s, 2);
            first = first.or(Some(index));
        }
        if first.is_some() {
            self.mismatch = invite_radio(link).zip(self.configs.get(&6))
                .and_then(|((lora, name), own)| mismatch((&lora, &name), own, &self.primary_name(), &self.firmware));
        }
        (said.into(), first)
    }
}

/// Trims to fit a protobuf string field of `max` UTF-8 bytes (firmware limits).
pub fn fit_bytes(s: &str, max: usize) -> String {
    let mut s = s.to_string();
    while s.len() > max { s.pop(); }
    s
}

fn metrics(n: &mut Node, m: &Msg) {
    if m.has(1) { n.battery = Some(m.long(1)); }
    if let Some(v) = m.float(2) { n.voltage = Some(v); }
}

/// Words masked while the filter is on (Settings). Whole words only, so "class" or "Scunthorpe" stay as they are.
const OBJECTIONABLE: &[&str] = &[
    "fuck", "fucks", "fucked", "fucker", "fuckers", "fucking", "fuckin", "motherfucker", "motherfuckers", "motherfucking", "shit", "shits",
    "shitty", "shitting", "bullshit", "bitch", "bitches", "bitchy", "cunt", "cunts", "dick", "dicks", "dickhead", "dickheads", "cock", "cocks",
    "cocksucker", "pussy", "pussies", "asshole", "assholes", "bastard", "bastards", "whore", "whores", "slut", "sluts", "wank", "wanker",
    "wankers", "twat", "twats", "prick", "pricks", "piss", "pissed", "retard", "retards", "retarded", "nigga", "niggas", "nigger", "niggers",
    "fag", "fags", "faggot", "faggots", "kike", "kikes", "spic", "spics", "chink", "chinks", "wetback", "wetbacks", "tranny", "trannies",
    "dyke", "dykes", "rape", "raped", "rapes", "rapist", "rapists", "porn", "kys", "nazi", "nazis", "heil",
];

/// The message as shown: objectionable words become bullets.
pub fn clean(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut word = String::new();
    let flush = |word: &mut String, out: &mut String| {
        if OBJECTIONABLE.contains(&word.to_lowercase().as_str()) { out.extend(word.chars().map(|_| '•')) } else { out.push_str(word) }
        word.clear();
    };
    for c in text.chars() {
        if c.is_alphanumeric() || c == '_' { word.push(c) } else { flush(&mut word, &mut out); out.push(c) }
    }
    flush(&mut word, &mut out);
    out.replace("kill yourself", "•••• ••••••••").replace("Kill yourself", "•••• ••••••••")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_whole_words() {
        assert_eq!(clean("Shit, Scunthorpe class"), "••••, Scunthorpe class");
    }

    #[test]
    fn fits_bytes() {
        assert_eq!(fit_bytes("ПРИВ", 4), "ПР");
        assert_eq!(fit_bytes("Bob", 4), "Bob");
    }

    /// A state file from before blocking and themes still loads, instead of being set aside as unreadable.
    #[test]
    fn old_state_loads() {
        let s: Store = serde_json::from_str(r#"{"messages":[],"read":{},"saved":[["tcp:10.0.0.2","Base"]],"last":null,"named":true,"filter":false}"#).unwrap();
        assert!(s.blocked.is_empty() && s.theme == 0 && !s.filter && s.saved.len() == 1);
    }

    /// Same checks as the phone apps' FailReasonTest(s); an old message without `error` loads.
    #[test]
    fn answers() {
        let by = |error, peer, was: &str, by, tx_off| {
            let mut m: Message = serde_json::from_str(r#"{"id":1,"name":"","text":"hi","time":0,"mine":true}"#).unwrap();
            (m.peer, m.status) = (peer, was.into());
            m.answered(error, by, tx_off);
            (m.status.clone(), m.error, m.fail_reason())
        };
        let after = |error, peer, was: &str, tx_off| by(error, peer, was, 2, tx_off);
        // Only the recipient's own node can say a DM got there; 2 is our node, reporting a relay.
        assert_eq!(after(0, 7, "…", false), ("✓".into(), 0, None));
        assert_eq!(by(0, 7, "…", 7, false).0, "✓✓");
        assert_eq!(by(0, 7, "✓", 7, false).0, "✓✓");
        assert_eq!(after(0, 7, "✓✓", false).0, "✓✓");
        assert_eq!(after(5, 7, "✓✓", false).0, "✓✓");
        assert_eq!(by(0, 0, "…", 7, false).0, "✓");
        assert_eq!(after(5, 7, "…", false).2.unwrap(), "No answer. They may be off or out of range.");
        assert_eq!(after(5, 0, "…", false).2.unwrap(), "No nearby node was heard passing it on.");
        assert_eq!(after(5, 7, "…", true).1, TX_OFF);
        assert_eq!(after(34, 0, "…", true).1, TX_OFF);
        assert_eq!(after(9, 7, "…", true).1, 9);
        // A relayed room message stays relayed; a DM a relay confirmed can still be refused by the recipient's node.
        assert_eq!(after(5, 0, "✓", false).0, "✓");
        assert_eq!(after(35, 7, "✓", false), ("✗".into(), 35, Some("Their node doesn't have your encryption key yet. Try again in a minute.".into())));
        assert_eq!(after(99, 7, "…", false).2.unwrap(), "Error code 99");
    }

    #[test]
    fn node_power() {
        let n = Node { battery: Some(101), voltage: Some(4.18), ..Default::default() };
        assert_eq!(n.power().unwrap(), "Plugged in · 4.18 V");
        assert_eq!(hex_id(0xA1B2C3D4), "!a1b2c3d4");
    }
}

/// Against a real node or `meshtasticd` (Docker image meshtastic/meshtasticd, its TCP API published on a port):
///   MESHPLUS_NODE=tcp:127.0.0.1:14403 cargo test -- --ignored live_node
/// Syncs, sets the region if unset, creates a room and sends a message to it.
#[test]
#[ignore]
fn live_node() {
    let key = std::env::var("MESHPLUS_NODE").expect("MESHPLUS_NODE=tcp:host:port or usb:/dev/...");
    let (tx, rx) = std::sync::mpsc::channel();
    let mut mesh = Mesh::new(std::sync::Arc::new(move |e| { let _ = tx.send(e); }));
    mesh.file = std::env::temp_dir().join("meshplus-live-test.json");
    mesh.store = Store { filter: true, ..Default::default() };
    let wait = |mesh: &mut Mesh, what: &str, done: &dyn Fn(&Mesh) -> bool| {
        let start = Instant::now();
        while !done(mesh) {
            assert!(start.elapsed() < Duration::from_secs(60), "timed out waiting for {what}: {}", mesh.status);
            if let Ok(e) = rx.recv_timeout(Duration::from_millis(200)) { mesh.event(e); }
            mesh.tick();
        }
    };
    mesh.connect(&key);
    wait(&mut mesh, "sync", &|m| m.connected);
    println!("synced: {} ({}), firmware {}, region {}, rooms {:?}", mesh.my_long, hex_id(mesh.my_num), mesh.firmware, mesh.region,
        mesh.rooms.values().map(|r| r.title()).collect::<Vec<_>>());
    assert!(mesh.my_num != 0 && mesh.rooms.contains_key(&0));
    if mesh.region == 0 {
        mesh.save_region(3);
        wait(&mut mesh, "the restart", &|m| !m.connected);
        wait(&mut mesh, "the resync", &|m| m.connected);
        assert_eq!(mesh.region, 3);
    }
    // a Config field and a ModuleConfig field, saved together, are on the node after its restart
    let field = |m: &Mesh, section: u32| m.configs.get(&section).and_then(|c| Msg::parse(c)).unwrap_or_default();
    let flip = 1 - field(&mesh, 5).long(5);
    let topic = if field(&mesh, MODULE + 1).str(8) == "msh/desktop" { "msh/desktop2" } else { "msh/desktop" };
    mesh.save_settings(crate::settings::changes_for(&mesh, &[((5, 5), Ok(flip)), ((MODULE + 1, 8), Err(topic))])); // as Save does
    wait(&mut mesh, "the restart", &|m| !m.connected);
    wait(&mut mesh, "the resync", &|m| m.connected);
    assert_eq!(field(&mesh, 5).long(5), flip, "display.flip_screen not saved");
    assert_eq!(field(&mesh, MODULE + 1).str(8), topic, "mqtt.root not saved");
    let index = mesh.rooms.values().find(|r| r.name == "Test").map(|r| r.index).or_else(|| mesh.create_room("Test")).expect("a free slot");
    let link = mesh.invite(&mesh.rooms[&index].clone());
    assert!(!mesh.join(&link).0.is_empty() && mesh.rooms.len() < 8);
    mesh.send_text("hello from the desktop test", index, 0);
    wait(&mut mesh, "a reply or a while", &|m| m.messages().count() > 0);
    let start = Instant::now();
    wait(&mut mesh, "the node to take it", &|_| start.elapsed() > Duration::from_secs(3));
    // the room survives a fresh sync
    mesh.disconnect();
    mesh.connect(&key);
    wait(&mut mesh, "resync", &|m| m.connected);
    assert!(mesh.rooms.values().any(|r| r.name == "Test"), "room not saved on the node");
    println!("ok: region {}, rooms {:?}", region_name(mesh.region), mesh.rooms.values().map(|r| r.title()).collect::<Vec<_>>());
    mesh.leave_room(index);
}

/// MQTT through this computer, against `meshtasticd` (no Wi-Fi, so turning MQTT on in Node settings picks this
/// computer): `MESHPLUS_NODE=tcp:127.0.0.1:14403 cargo test -- --ignored live_mqtt_proxy`. The node's primary room goes
/// online, the app reaches the public server for it, and the node hears nodes from the internet through it.
#[test]
#[ignore]
fn live_mqtt_proxy() {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let key = std::env::var("MESHPLUS_NODE").expect("MESHPLUS_NODE=tcp:host:port");
    let (tx, rx) = std::sync::mpsc::channel();
    let mut mesh = Mesh::new(std::sync::Arc::new(move |e| { let _ = tx.send(e); }));
    mesh.file = std::env::temp_dir().join("meshplus-live-test.json");
    mesh.store = Store { filter: true, ..Default::default() };
    let wait = |mesh: &mut Mesh, what: &str, secs: u64, done: &dyn Fn(&Mesh) -> bool| {
        let start = Instant::now();
        while !done(mesh) {
            assert!(start.elapsed() < Duration::from_secs(secs), "timed out waiting for {what}: {} / {:?}", mesh.status, mesh.mqtt_note());
            if let Ok(e) = rx.recv_timeout(Duration::from_millis(200)) { mesh.event(e); }
            mesh.tick();
        }
    };
    mesh.connect(&key);
    wait(&mut mesh, "sync", 60, &|m| m.connected);
    let ignores = |m: &Mesh| m.configs.get(&6).and_then(|l| Msg::parse(l)).is_some_and(|l| l.long(104) == 1); // Ignore internet messages
    let proxied = |m: &Mesh| m.mqtt_config().is_some_and(|c| c.long(9) == 1);
    if mesh.region == 0 || !mesh.mqtt_on() || !proxied(&mesh) || ignores(&mesh) {
        let mut edits = vec![((MODULE + 1, 1), Ok(1)), ((MODULE + 1, 9), Ok(1)), ((6, 104), Ok(0))];
        if mesh.region == 0 { edits.push(((6, 7), Ok(3))); }
        mesh.save_settings(crate::settings::changes_for(&mesh, &edits)); // as Save does
        wait(&mut mesh, "the restart", 60, &|m| !m.connected);
        wait(&mut mesh, "the resync", 60, &|m| m.connected);
    }
    assert!(mesh.mqtt_config().is_some_and(|m| m.long(1) == 1 && m.long(9) == 1), "MQTT not on through this computer");
    let primary = mesh.rooms[&0].clone();
    if !Mesh::online(&primary) { mesh.set_online(&primary, true); }
    wait(&mut mesh, "the server", 60, &|m| m.mqtt_note().is_some_and(|n| n.1 == Some(true)));
    println!("{:?}, topics {:?}", mesh.mqtt_note(), mesh.mqtt_target().map(|t| t.topics));
    let since = now_ms();
    wait(&mut mesh, "a node from the internet", 300, &|m| m.nodes.values().any(|n| n.num != m.my_num && n.last_heard > since));
    println!("ok: heard {}", mesh.nodes.values().filter(|n| n.last_heard > since).map(|n| n.name()).collect::<Vec<_>>().join(", "));
}

/// Joins a group on other radio settings: MESHPLUS_NODE is a node, MESHPLUS_INVITE an invite made for another one, which
/// answers what it hears ("ping") with "pong".
///   MESHPLUS_NODE=tcp:127.0.0.1:14403 MESHPLUS_INVITE=https://meshtastic.org/e/#... cargo test -- --ignored live_invite
#[test]
#[ignore]
fn live_invite() {
    let (key, link) = (std::env::var("MESHPLUS_NODE").expect("MESHPLUS_NODE=tcp:host:port"), std::env::var("MESHPLUS_INVITE").expect("MESHPLUS_INVITE"));
    let (tx, rx) = std::sync::mpsc::channel();
    let mut mesh = Mesh::new(std::sync::Arc::new(move |e| { let _ = tx.send(e); }));
    mesh.file = std::env::temp_dir().join("meshplus-live-test.json");
    mesh.store = Store { filter: true, ..Default::default() };
    let wait = |mesh: &mut Mesh, what: &str, done: &dyn Fn(&Mesh) -> bool| {
        let start = Instant::now();
        while !done(mesh) {
            assert!(start.elapsed() < Duration::from_secs(60), "timed out waiting for {what}: {}", mesh.status);
            if let Ok(e) = rx.recv_timeout(Duration::from_millis(200)) { mesh.event(e); }
            mesh.tick();
        }
    };
    mesh.connect(&key);
    wait(&mut mesh, "sync", &|m| m.connected);
    let (said, room) = mesh.join(&link);
    let room = room.expect(&said);
    let Some(Mismatch::Radio { mine, theirs, change }) = mesh.mismatch.take() else { panic!("no switch offered") };
    println!("{} -> {}", crate::settings::radio_name(&mine), crate::settings::radio_name(&theirs));
    mesh.save_settings(BTreeMap::from([(6, change)]));
    wait(&mut mesh, "the restart", &|m| !m.connected);
    wait(&mut mesh, "the resync", &|m| m.connected);
    assert!(mesh.join(&link).1 == Some(room) && mesh.mismatch.is_none(), "not on the group's settings: {:?}", mesh.mismatch);
    mesh.send_text("ping", room, 0);
    wait(&mut mesh, "the answer", &|m| m.messages().any(|x| !x.mine && x.channel == room && x.text == "pong"));
}
