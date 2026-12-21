//! The three ways to reach a node. Each link runs on its own thread or task, reconnects by itself until closed, and
//! reports to the app through a `Sink`. Bytes to send are ToRadio protobufs; received ones are FromRadio protobufs.
use crate::proto::{Deframer, frame};
use crate::i18n::{tr, trf};
use btleplug::api::{Central, CentralEvent, CentralState, Manager as _, Peripheral as _, ScanFilter, WriteType};
use btleplug::platform::{Adapter, Manager, Peripheral};
use futures::StreamExt;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use uuid::Uuid;

pub enum Event {
    Up(u64),
    Down(u64, String),
    Failed(u64, String),
    Frame(u64, Vec<u8>),
    /// Bluetooth scan result: peripheral id, advertised name
    Found(String, String),
    Scan(String),
    /// Linux pairing asks for the node's PIN: send the digits, or drop the sender to cancel
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    Pin(tokio::sync::oneshot::Sender<String>),
    /// From the node's MQTT server, through the proxy (mqtt.rs): topic, payload, retained
    MqttDown(String, Vec<u8>, bool),
    /// A link main.rs's open_url gave the system didn't open: the note to show, text to copy
    Note(String, Option<String>),
}

pub type Sink = Arc<dyn Fn(Event) + Send + Sync>;

pub struct Link {
    pub id: u64,
    tx: UnboundedSender<Vec<u8>>,
    closed: Arc<AtomicBool>,
    reset: Arc<AtomicBool>,
}

impl Link {
    pub fn send(&self, to_radio: Vec<u8>) {
        let _ = self.tx.send(to_radio);
    }
    /// Drops the current connection; the link opens a new one (USB and Wi-Fi).
    pub fn reset(&self) {
        self.reset.store(true, Ordering::SeqCst);
    }
    pub fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        let _ = self.tx.send(vec![]); // wakes a writer waiting for data
    }
}

fn link(id: u64) -> (Link, UnboundedReceiver<Vec<u8>>, Arc<AtomicBool>, Arc<AtomicBool>) {
    let (tx, rx) = unbounded_channel();
    let (closed, reset) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
    (Link { id, tx, closed: closed.clone(), reset: reset.clone() }, rx, closed, reset)
}

pub const OUT_OF_REACH: &str = "Out of reach, reconnecting…";
const WAKE: [u8; 32] = [0xC3; 32]; // wakes the serial API before the first frame

/// A byte stream that speaks the serial API: a USB serial port or a TCP socket.
trait Stream: Read + Write + Send {
    fn split(&self) -> std::io::Result<Box<dyn Stream>>;
    /// Unblocks a read in progress
    fn stop(&self) {}
    /// A read timing out means the node is gone (TCP) rather than idle (serial)
    fn timeout_is_dead(&self) -> bool { false }
}
impl Stream for std::net::TcpStream {
    fn split(&self) -> std::io::Result<Box<dyn Stream>> { Ok(Box::new(self.try_clone()?)) }
    fn stop(&self) { let _ = self.shutdown(std::net::Shutdown::Both); }
    fn timeout_is_dead(&self) -> bool { true }
}
impl Stream for Box<dyn serialport::SerialPort> {
    fn split(&self) -> std::io::Result<Box<dyn Stream>> { Ok(Box::new(self.try_clone().map_err(std::io::Error::other)?)) }
}

/// Opens the stream, pumps frames both ways, and opens it again whenever it drops (the node restarts after settings
/// change, and USB boards re-enumerate when they do).
fn stream_link(id: u64, sink: Sink, open: impl Fn() -> Result<Box<dyn Stream>, String> + Send + 'static) -> Link {
    let (l, mut rx, closed, reset) = link(id);
    std::thread::spawn(move || {
        let mut was_up = false;
        while !closed.load(Ordering::SeqCst) {
            match open() {
                // Failing before it ever worked means a wrong port or address, not a node that went away
                Err(e) if !was_up => return sink(Event::Failed(id, e)),
                Err(_) => {}
                Ok(mut reader) => {
                    was_up = true;
                    let Ok(mut writer) = reader.split() else { std::thread::sleep(Duration::from_secs(3)); continue };
                    if writer.write_all(&WAKE).is_err() { std::thread::sleep(Duration::from_secs(3)); continue; }
                    sink(Event::Up(id));
                    let done = Arc::new(AtomicBool::new(false));
                    let (closed2, done2) = (closed.clone(), done.clone());
                    let sink2 = sink.clone();
                    let dead_on_timeout = reader.timeout_is_dead();
                    let reading = std::thread::spawn(move || {
                        let mut d = Deframer::default();
                        let mut buf = [0u8; 1024];
                        while !closed2.load(Ordering::SeqCst) {
                            match reader.read(&mut buf) {
                                Ok(0) => break,
                                Ok(n) => d.feed(&buf[..n], |f| sink2(Event::Frame(id, f))),
                                Err(e) if !dead_on_timeout && e.kind() == std::io::ErrorKind::TimedOut => continue,
                                Err(_) => break,
                            }
                        }
                        done2.store(true, Ordering::SeqCst);
                    });
                    reset.store(false, Ordering::SeqCst);
                    while !done.load(Ordering::SeqCst) && !closed.load(Ordering::SeqCst) && !reset.load(Ordering::SeqCst) {
                        match rx.try_recv() {
                            Ok(b) if !b.is_empty() => if writer.write_all(&frame(&b)).is_err() { break },
                            Ok(_) => {}
                            Err(_) => std::thread::sleep(Duration::from_millis(20)),
                        }
                    }
                    // What was sent right before closing (e.g. a setting) still goes out
                    while let Ok(b) = rx.try_recv() { if !b.is_empty() && writer.write_all(&frame(&b)).is_err() { break } }
                    writer.stop();
                    let _ = reading.join();
                    if closed.load(Ordering::SeqCst) { return; }
                    sink(Event::Down(id, tr(OUT_OF_REACH).into()));
                }
            }
            std::thread::sleep(Duration::from_secs(3));
        }
    });
    l
}

/// Serial ports that look like a node: USB ones first.
pub fn serial_ports() -> Vec<(String, String)> {
    let mut ports: Vec<_> = serialport::available_ports().unwrap_or_default().into_iter().filter_map(|p| match p.port_type {
        serialport::SerialPortType::UsbPort(u) => Some((p.port_name.clone(), u.product.unwrap_or_else(|| format!("USB {:04x}:{:04x}", u.vid, u.pid)))),
        _ => None,
    }).collect();
    ports.sort();
    ports
}

pub fn usb(id: u64, path: String, sink: Sink) -> Link {
    stream_link(id, sink, move || {
        let mut port = serialport::new(&path, 115_200).timeout(Duration::from_millis(500)).open()
            .map_err(|e| match e.kind {
                serialport::ErrorKind::Io(std::io::ErrorKind::PermissionDenied) if cfg!(target_os = "linux") =>
                    trf("Not allowed to open {}. Add yourself to the dialout group (sudo usermod -aG dialout $USER), then log out and back in.", &[&path]),
                _ => trf("Can't open {}: {}", &[&path, &e.to_string()]),
            })?;
        // Like the Android app: native-USB boards only talk once the host says it's there
        let _ = port.write_data_terminal_ready(true);
        let _ = port.write_request_to_send(true);
        Ok(Box::new(port) as Box<dyn Stream>)
    })
}

pub const TCP_PORT: u16 = 4403;

/// `192.168.1.20`, `node.local:4403`, `[fe80::1]:4403`, `http://192.168.1.20/` -> host and port.
pub fn tcp_endpoint(typed: &str) -> Option<(String, u16)> {
    let a = typed.trim();
    let a = a.split_once("://").map_or(a, |(_, r)| r);
    let a = a.split('/').next()?;
    let split = if a.starts_with('[') { a.contains("]:") } else { a.matches(':').count() == 1 };
    let (host, port) = if split {
        let (h, p) = a.rsplit_once(':')?;
        (h, p.parse::<u16>().ok().filter(|p| *p > 0)?)
    } else {
        (a, TCP_PORT)
    };
    let host = host.trim_start_matches('[').trim_end_matches(']');
    (!host.is_empty() && !host.contains(char::is_whitespace)).then(|| (host.to_string(), port))
}

pub fn tcp(id: u64, address: String, sink: Sink) -> Link {
    stream_link(id, sink, move || {
        use std::net::ToSocketAddrs;
        let (host, port) = tcp_endpoint(&address).ok_or(tr("That doesn't look like a node address"))?;
        let addr = (host.as_str(), port).to_socket_addrs().ok().and_then(|mut a| a.next()).ok_or(trf("Can't find {}", &[&host]))?;
        let s = std::net::TcpStream::connect_timeout(&addr, Duration::from_secs(5)).map_err(|e| trf("Can't reach {}: {}", &[&address, &e.to_string()]))?;
        s.set_nodelay(true).ok();
        // The firmware answers every heartbeat (30 s), so this much silence means the node is gone
        s.set_read_timeout(Some(Duration::from_secs(90))).ok();
        Ok(Box::new(s) as Box<dyn Stream>)
    })
}

// Bluetooth: Meshtastic BLE API. Write ToRadio, read FromRadio until empty, FromNum notifies when there's more. The
// characteristics are encrypted, so the first connection pairs, and the system asks for the node's PIN.
const SERVICE: Uuid = Uuid::from_u128(0x6ba1b218_15a8_461f_9fa8_5dcae273eafd);
const TO_RADIO: Uuid = Uuid::from_u128(0xf75c76d2_129e_4dad_a1dd_7866124401e7);
const FROM_RADIO: Uuid = Uuid::from_u128(0x2c55e69e_4993_11ed_b878_0242ac120002);
const FROM_NUM: Uuid = Uuid::from_u128(0xed9da18c_a800_4f66_a670_aa7547e34453);

fn runtime() -> &'static tokio::runtime::Runtime {
    static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RT.get_or_init(|| tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().expect("tokio"))
}

async fn adapter() -> Result<Adapter, String> {
    // Without BlueZ running, Linux reports "The name org.bluez was not provided by any .service files"
    let unavailable = |e: btleplug::Error| if cfg!(target_os = "linux") {
        trf("Bluetooth isn't running on this computer ({}). Install BlueZ and start it: sudo systemctl enable --now bluetooth", &[&e.to_string()])
    } else {
        trf("Bluetooth isn't available: {}", &[&e.to_string()])
    };
    let manager = Manager::new().await.map_err(unavailable)?;
    let adapter = manager.adapters().await.map_err(unavailable)?.into_iter().next().ok_or_else(|| tr("This device has no Bluetooth LE.").to_string())?;
    if adapter.adapter_state().await.ok() == Some(CentralState::PoweredOff) {
        return Err(tr("Bluetooth is off. Turn it on in your system settings.").into());
    }
    Ok(adapter)
}

/// Scans for nodes until `stop` is set, reporting each one as `Event::Found`.
pub fn scan(sink: Sink, stop: Arc<AtomicBool>) {
    runtime().spawn(async move {
        let central = match adapter().await {
            Ok(a) => a,
            Err(e) => return sink(Event::Scan(e)),
        };
        if let Err(e) = central.start_scan(ScanFilter { services: vec![SERVICE] }).await {
            return sink(Event::Scan(trf("Can't scan for Bluetooth devices: {}. Is Bluetooth on?", &[&e.to_string()])));
        }
        while !stop.load(Ordering::SeqCst) {
            for p in central.peripherals().await.unwrap_or_default() {
                let Ok(Some(props)) = p.properties().await else { continue };
                if props.services.contains(&SERVICE) {
                    sink(Event::Found(p.id().to_string(), props.local_name.unwrap_or_else(|| tr("Meshtastic node").into())));
                }
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        let _ = central.stop_scan().await;
    });
}

/// The peripheral with this id: known already (paired or seen), or found by scanning for up to 20 s.
async fn find(central: &Adapter, id: &str) -> Option<Peripheral> {
    let known = |ps: Vec<Peripheral>| ps.into_iter().find(|p| p.id().to_string() == id);
    if let Some(p) = known(central.peripherals().await.ok()?) { return Some(p); }
    central.start_scan(ScanFilter { services: vec![SERVICE] }).await.ok()?;
    let mut events = central.events().await.ok()?;
    let found = tokio::time::timeout(Duration::from_secs(20), async {
        while let Some(e) = events.next().await {
            if let CentralEvent::DeviceDiscovered(pid) = e {
                if pid.to_string() == id { return central.peripheral(&pid).await.ok(); }
            }
        }
        None
    }).await.ok().flatten();
    let _ = central.stop_scan().await;
    found
}

/// `known`: the node has worked from this computer before, so it keeps trying however often it fails at first.
pub fn ble(id: u64, device: String, known: bool, sink: Sink) -> Link {
    let (l, mut rx, closed, _) = link(id);
    runtime().spawn(async move {
        let central = match adapter().await {
            Ok(a) => a,
            Err(e) => return sink(Event::Failed(id, e)),
        };
        let (mut was_up, mut tries) = (false, 0);
        while !closed.load(Ordering::SeqCst) {
            let why = match session(&central, &device, id, &sink, &mut rx, &closed, &mut was_up).await {
                // After it has worked once, a failure is the node restarting or the system's Bluetooth stack hiccuping:
                // keep trying. Before that, say why, and give up after a few tries unless it worked here before (launch).
                // (an empty reason: the user cancelled pairing, which ends it whenever it happens)
                End::Fatal(e) if !was_up || e.is_empty() => return sink(Event::Failed(id, e)),
                End::Retry(e) if !was_up => {
                    tries += 1;
                    if tries >= 3 && !known { return sink(Event::Failed(id, e)); }
                    trf("{} Trying again…", &[&e])
                }
                _ => tr(OUT_OF_REACH).into(),
            };
            if closed.load(Ordering::SeqCst) { return; }
            sink(Event::Down(id, why));
            tokio::time::sleep(Duration::from_secs(3)).await;
        }
    });
    l
}

/// How a connection ended: it dropped, it failed in a way worth retrying, or it can't work until the user acts.
enum End {
    Dropped,
    Retry(String),
    Fatal(String),
}

/// A read, write or subscribe refused because the node wants pairing first (BlueZ: "Not paired", ATT errors 0x05
/// insufficient authentication, 0x0f insufficient encryption; Windows: InsufficientAuthentication / AccessDenied).
fn needs_pairing(error: &str) -> bool {
    let e = error.to_lowercase();
    ["paired", "auth", "encrypt", "error: 0x05", "error: 0x0f", "error: 0x0c", "error: 0x08", "accessdenied", "access denied"].iter().any(|k| e.contains(k))
}

fn pairing_failed(p: &Peripheral, error: &str) -> String {
    if cfg!(target_os = "linux") {
        let mac = p.address().to_string();
        trf("Pairing didn't work ({}). Pair the node in your system's Bluetooth settings, or in a terminal: run bluetoothctl, then pair {}, and type the PIN shown on the node's screen (123456 if it has none). If it was paired before, remove it first: remove {}. Then connect again.",
            &[error, &mac, &mac])
    } else {
        trf("Pairing didn't work ({}). Check the PIN and try again. If it keeps failing, remove the node in your system's Bluetooth settings and pair it there first.", &[error])
    }
}

/// Our BlueZ pairing agent: it answers the PIN requests of pairings this app starts, by asking in the app, so pairing
/// also works where the desktop has no agent of its own (bare window managers, Steam Deck game mode).
#[cfg(target_os = "linux")]
struct Agent {
    sink: Sink,
    pairing: Arc<Pairing>,
}

/// What the agent saw of one pairing
#[cfg(target_os = "linux")]
#[derive(Default)]
struct Pairing {
    /// Woken when BlueZ cancels the request or the pairing ends: the PIN dialog closes
    stop: tokio::sync::Notify,
    asked: AtomicBool,
    answered: AtomicBool,
    /// Cancelled in the app. BlueZ reports that as a failed authentication, like a wrong PIN
    cancelled: AtomicBool,
}

#[cfg(target_os = "linux")]
#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "org.bluez.Error")]
enum AgentError {
    #[zbus(error)]
    ZBus(zbus::Error),
    Canceled(String),
    Rejected(String),
}

#[cfg(target_os = "linux")]
impl Agent {
    /// The digits typed into the PIN dialog
    async fn ask(&self) -> Result<String, AgentError> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let stop = self.pairing.stop.notified();
        self.pairing.asked.store(true, Ordering::SeqCst);
        (self.sink)(Event::Pin(tx));
        tokio::select! {
            pin = rx => {
                let flag = if pin.is_ok() { &self.pairing.answered } else { &self.pairing.cancelled };
                flag.store(true, Ordering::SeqCst);
                pin.map_err(|_| AgentError::Canceled("cancelled in the app".into()))
            }
            _ = stop => Err(AgentError::Canceled("cancelled".into())),
        }
    }
}

#[cfg(target_os = "linux")]
#[zbus::interface(name = "org.bluez.Agent1")]
impl Agent {
    /// LE passkey entry, how Meshtastic nodes pair: the node shows a 6-digit PIN
    async fn request_passkey(&self, _device: zbus::zvariant::OwnedObjectPath) -> Result<u32, AgentError> {
        let pin = self.ask().await?;
        pin.parse().map_err(|_| AgentError::Rejected(format!("not a PIN: {pin}")))
    }
    async fn request_pin_code(&self, _device: zbus::zvariant::OwnedObjectPath) -> Result<String, AgentError> {
        self.ask().await
    }
    // The user picked this node in the app, which is what these ask
    fn request_confirmation(&self, _device: zbus::zvariant::OwnedObjectPath, _passkey: u32) {}
    fn request_authorization(&self, _device: zbus::zvariant::OwnedObjectPath) {}
    fn authorize_service(&self, _device: zbus::zvariant::OwnedObjectPath, _uuid: String) {}
    fn display_passkey(&self, _device: zbus::zvariant::OwnedObjectPath, _passkey: u32, _entered: u16) {}
    fn display_pin_code(&self, _device: zbus::zvariant::OwnedObjectPath, _pin: String) {}
    fn cancel(&self) {
        self.pairing.stop.notify_waiters();
    }
    fn release(&self) {}
}

/// BlueZ only pairs on its own when an agent answers, and then within btleplug's 30 s D-Bus timeout. Ask it to pair
/// first, from the connection our agent is registered on, so BlueZ asks us for the PIN (the system's agent if ours
/// can't register), with time to type it. Err if the user cancelled, typed a wrong PIN or closed the link; when our
/// agent wasn't asked, a failed authentication is passed on, so a node that turns out to need no PIN still connects.
#[cfg(target_os = "linux")]
async fn pair(p: &Peripheral, sink: &Sink, closed: &AtomicBool) -> Result<Option<String>, End> {
    use zbus::{Proxy, zvariant::ObjectPath};
    const AGENT: ObjectPath<'static> = ObjectPath::from_static_str_unchecked("/app/meshplus/Agent");
    let path = format!("/org/bluez/{}", p.id()); // btleplug's id is BlueZ's object path, minus /org/bluez/
    if closed.load(Ordering::SeqCst) { return Err(End::Dropped); } // cancelled while looking for the node
    let Ok(bus) = zbus::Connection::system().await else { return Ok(None) };
    let Ok(device) = Proxy::new(&bus, "org.bluez", path.as_str(), "org.bluez.Device1").await else { return Ok(None) };
    if device.get_property::<bool>("Paired").await.unwrap_or(false) { return Ok(None); }
    let pairing = Arc::new(Pairing::default());
    let manager = Proxy::new(&bus, "org.bluez", "/org/bluez", "org.bluez.AgentManager1").await.ok();
    let mut registered = None;
    if let Some(m) = manager && bus.object_server().at(&AGENT, Agent { sink: sink.clone(), pairing: pairing.clone() }).await.is_ok()
        && m.call::<_, _, ()>("RegisterAgent", &(&AGENT, "KeyboardDisplay")).await.is_ok() {
        registered = Some(m);
    }
    let closing = async { while !closed.load(Ordering::SeqCst) { tokio::time::sleep(Duration::from_millis(200)).await; } };
    let result = tokio::select! {
        biased;
        _ = closing => None,
        r = tokio::time::timeout(Duration::from_secs(90), device.call::<_, _, ()>("Pair", &())) => r.ok(),
    };
    if result.is_none() { let _ = device.call::<_, _, ()>("CancelPairing", &()).await; }
    pairing.stop.notify_waiters();
    if let Some(m) = registered { let _ = m.call::<_, _, ()>("UnregisterAgent", &(&AGENT,)).await; }
    let (asked, answered) = (pairing.asked.load(Ordering::SeqCst), pairing.answered.load(Ordering::SeqCst));
    match result {
        _ if closed.load(Ordering::SeqCst) => Err(End::Dropped),
        // the connect screen goes back to how it was
        _ if pairing.cancelled.load(Ordering::SeqCst) => Err(End::Fatal(String::new())),
        None if asked && !answered => Err(End::Fatal(pairing_failed(p, tr("no PIN was entered")))),
        None => Ok(None), // BlueZ never asked us (the system's agent, or stuck connecting): connecting says what's wrong
        Some(Ok(())) => Ok(None),
        Some(Err(zbus::Error::MethodError(name, message, _))) => {
            let message = message.unwrap_or_default();
            match name.as_str() {
                "org.bluez.Error.AlreadyExists" => Ok(None),
                // the last pairing with this node is still being cancelled (connected again right after cancelling)
                "org.bluez.Error.InProgress" => Err(End::Retry(trf("Can't connect to the node: {}.", &[&message]))),
                // the PIN dialog was ignored until BlueZ gave up (the kernel waits 30 s)
                "org.bluez.Error.AuthenticationCanceled" | "org.bluez.Error.AuthenticationTimeout" if asked && !answered =>
                    Err(End::Fatal(pairing_failed(p, tr("no PIN was entered")))),
                // the user cancelled or ignored the system's PIN prompt, or typed a wrong PIN into ours
                "org.bluez.Error.AuthenticationCanceled" | "org.bluez.Error.AuthenticationRejected" | "org.bluez.Error.AuthenticationTimeout" =>
                    Err(End::Fatal(pairing_failed(p, &message))),
                "org.bluez.Error.AuthenticationFailed" if asked => Err(End::Fatal(pairing_failed(p, &message))),
                // no agent answered, or a wrong PIN in the system's prompt: connecting tells which
                "org.bluez.Error.AuthenticationFailed" => Ok(Some(message)),
                _ => Ok(None), // e.g. out of reach: connecting says so
            }
        }
        Some(Err(_)) => Ok(None),
    }
}

/// One connection, until it drops or can't work.
async fn session(central: &Adapter, device: &str, id: u64, sink: &Sink, rx: &mut UnboundedReceiver<Vec<u8>>, closed: &AtomicBool,
    was_up: &mut bool) -> End {
    let Some(p) = find(central, device).await else {
        return End::Retry(tr("Can't find the node. Make sure it's on, nearby and not connected to another phone.").into());
    };
    #[cfg(target_os = "linux")]
    let pair_error = match pair(&p, sink, closed).await {
        Ok(e) => e,
        Err(end) => return end,
    };
    if closed.load(Ordering::SeqCst) { return End::Dropped; } // cancelled while the PIN prompt was up
    #[cfg(not(target_os = "linux"))]
    let pair_error: Option<String> = None;
    // An error from a read, write or subscribe: pairing needed (or pairing failed just before), or the link dropped
    let gatt = |e: btleplug::Error| {
        let e = e.to_string();
        if pair_error.is_some() || needs_pairing(&e) { End::Fatal(pairing_failed(&p, pair_error.as_deref().unwrap_or(&e))) }
        else { End::Retry(trf("Can't connect to the node: {}.", &[&e])) }
    };
    if let Err(e) = p.connect().await { return End::Retry(trf("Can't connect to the node: {}.", &[&e.to_string()])); }
    let result = async {
        p.discover_services().await.map_err(|e| End::Retry(trf("Can't connect to the node: {}.", &[&e.to_string()])))?;
        let chars = p.characteristics();
        let get = |u| chars.iter().find(|c| c.uuid == u).cloned();
        if !p.services().iter().any(|s| s.uuid == SERVICE) {
            return Err(End::Fatal(tr("No Meshtastic service: the node may be waiting in update mode.").into()));
        }
        let (Some(to), Some(from), Some(num)) = (get(TO_RADIO), get(FROM_RADIO), get(FROM_NUM)) else {
            return Err(End::Fatal(tr("This node doesn't speak the Meshtastic Bluetooth API.").into()));
        };
        let mut notes = p.notifications().await.map_err(gatt)?;
        p.subscribe(&num).await.map_err(gatt)?;
        sink(Event::Up(id));
        let drain = async || -> Result<(), End> {
            loop {
                let v = p.read(&from).await.map_err(gatt)?;
                if v.is_empty() { return Ok(()); }
                sink(Event::Frame(id, v));
            }
        };
        let mut tick = tokio::time::interval(Duration::from_secs(2));
        loop {
            tokio::select! {
                out = rx.recv() => match out {
                    Some(b) if !b.is_empty() => {
                        p.write(&to, &b, WriteType::WithResponse).await.map_err(gatt)?;
                        drain().await?;
                        *was_up = true; // the encrypted characteristics answered: paired
                    }
                    Some(_) => {}
                    None => return Ok(()),
                },
                n = notes.next() => if n.is_none() { return Err(gatt(btleplug::Error::NotConnected)) } else { drain().await? },
                _ = tick.tick() => if !p.is_connected().await.unwrap_or(false) { return Err(gatt(btleplug::Error::NotConnected)) },
            }
            if closed.load(Ordering::SeqCst) { return Ok(()); }
        }
    }.await;
    let _ = p.disconnect().await;
    result.err().unwrap_or(End::Dropped)
}

#[cfg(test)]
mod tests {
    use super::{needs_pairing, tcp_endpoint};

    /// BlueZ's calls to our agent, over a socket pair: the PIN typed in the app, cancelled in the app, cancelled by BlueZ.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn pin_agent() {
        use super::{Agent, Event, Pairing, Sink};
        use std::sync::atomic::Ordering;
        use std::sync::{Arc, Mutex};
        use tokio::sync::oneshot::Sender;
        let (a, b) = std::os::unix::net::UnixStream::pair().unwrap();
        let asked: Arc<Mutex<Vec<Sender<String>>>> = Arc::default();
        let asked2 = asked.clone();
        let sink: Sink = Arc::new(move |e| if let Event::Pin(reply) = e { asked2.lock().unwrap().push(reply) });
        let pairing = Arc::new(Pairing::default());
        let agent = Agent { sink, pairing: pairing.clone() };
        let (_server, bluez) = futures::try_join!(
            zbus::connection::Builder::async_io_unix_stream(a).server(zbus::Guid::generate()).unwrap().p2p().serve_at("/agent", agent).unwrap().build(),
            zbus::connection::Builder::async_io_unix_stream(b).p2p().build(),
        ).unwrap();
        let call = |method: &'static str| {
            let bluez = bluez.clone();
            tokio::spawn(async move {
                let path = zbus::zvariant::ObjectPath::from_static_str_unchecked("/org/bluez/hci0/dev_00_11_22_33_44_55");
                let body = if method == "Cancel" { bluez.call_method(None::<&str>, "/agent", Some("org.bluez.Agent1"), method, &()).await }
                    else { bluez.call_method(None::<&str>, "/agent", Some("org.bluez.Agent1"), method, &(path,)).await };
                body.map(|m| m.body().deserialize::<u32>().ok()).map_err(|e| match e {
                    zbus::Error::MethodError(name, _, _) => name.to_string(),
                    e => e.to_string(),
                })
            })
        };
        let next_ask = async || loop {
            if let Some(reply) = asked.lock().unwrap().pop() { return reply; }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        };

        let pending = call("RequestPasskey");
        next_ask().await.send("123456".into()).unwrap();
        assert_eq!(pending.await.unwrap(), Ok(Some(123456)));
        assert!(pairing.asked.load(Ordering::SeqCst) && pairing.answered.swap(false, Ordering::SeqCst) && !pairing.cancelled.load(Ordering::SeqCst));

        let pending = call("RequestPasskey");
        drop(next_ask().await); // Cancel in the dialog
        assert_eq!(pending.await.unwrap(), Err("org.bluez.Error.Canceled".into()));
        assert!(pairing.cancelled.swap(false, Ordering::SeqCst)); // pair() then stops instead of connecting

        let pending = call("RequestPasskey");
        let reply = next_ask().await;
        assert_eq!(call("Cancel").await.unwrap(), Ok(None));
        assert_eq!(pending.await.unwrap(), Err("org.bluez.Error.Canceled".into()));
        assert!(reply.is_closed()); // the dialog closes
        assert!(!pairing.cancelled.load(Ordering::SeqCst) && !pairing.answered.load(Ordering::SeqCst)); // BlueZ gave up
    }

    #[test]
    fn pairing_errors() {
        // BlueZ (dbus error messages, as btleplug shows them) and WinRT
        assert!(needs_pairing("Not paired"));
        assert!(needs_pairing("Operation failed with ATT error: 0x05"));
        assert!(needs_pairing("Operation failed with ATT error: 0x0f"));
        assert!(needs_pairing("Authentication Failed"));
        assert!(needs_pairing("ProtocolError: InsufficientAuthentication"));
        assert!(!needs_pairing("Software caused connection abort"));
        assert!(!needs_pairing("le-connection-abort-by-local"));
        assert!(!needs_pairing("Operation failed with ATT error: 0x0e"));
        assert!(!needs_pairing("Operation failed with ATT error: 0x0e (handle 0x0800)"));
    }

    #[test]
    fn endpoints() {
        assert_eq!(tcp_endpoint("192.168.1.20"), Some(("192.168.1.20".into(), 4403)));
        assert_eq!(tcp_endpoint("http://node.local:4000/"), Some(("node.local".into(), 4000)));
        assert_eq!(tcp_endpoint("fe80::1"), Some(("fe80::1".into(), 4403)));
        assert_eq!(tcp_endpoint("[fe80::1]:4403"), Some(("fe80::1".into(), 4403)));
        assert_eq!(tcp_endpoint("host:abc"), None);
        assert_eq!(tcp_endpoint(":4403"), None);
    }
}
