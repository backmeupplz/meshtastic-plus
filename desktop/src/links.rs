//! The three ways to reach a node. Each link runs on its own thread or task, reconnects by itself until closed, and
//! reports to the app through a `Sink`. Bytes to send are ToRadio protobufs; received ones are FromRadio protobufs.
use crate::proto::{Deframer, frame};
use btleplug::api::{Central, CentralEvent, Manager as _, Peripheral as _, ScanFilter, WriteType};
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
                    sink(Event::Down(id, OUT_OF_REACH.into()));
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
                    format!("Not allowed to open {path}. Add yourself to the dialout group (sudo usermod -aG dialout $USER), then log out and back in."),
                _ => format!("Can't open {path}: {e}"),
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
        let (host, port) = tcp_endpoint(&address).ok_or("That doesn't look like a node address")?;
        let addr = (host.as_str(), port).to_socket_addrs().ok().and_then(|mut a| a.next()).ok_or(format!("Can't find {host}"))?;
        let s = std::net::TcpStream::connect_timeout(&addr, Duration::from_secs(5)).map_err(|e| format!("Can't reach {address}: {e}"))?;
        s.set_nodelay(true).ok();
        // The firmware answers every heartbeat (30 s), so this much silence means the node is gone
        s.set_read_timeout(Some(Duration::from_secs(90))).ok();
        Ok(Box::new(s) as Box<dyn Stream>)
    })
}

// Bluetooth: Meshtastic BLE API. Write ToRadio, read FromRadio until empty, FromNum notifies when there's more. The
// characteristics are encrypted, so the first connection makes the system ask for the node's PIN.
const SERVICE: Uuid = Uuid::from_u128(0x6ba1b218_15a8_461f_9fa8_5dcae273eafd);
const TO_RADIO: Uuid = Uuid::from_u128(0xf75c76d2_129e_4dad_a1dd_7866124401e7);
const FROM_RADIO: Uuid = Uuid::from_u128(0x2c55e69e_4993_11ed_b878_0242ac120002);
const FROM_NUM: Uuid = Uuid::from_u128(0xed9da18c_a800_4f66_a670_aa7547e34453);

fn runtime() -> &'static tokio::runtime::Runtime {
    static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RT.get_or_init(|| tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().expect("tokio"))
}

async fn adapter() -> Result<Adapter, String> {
    let manager = Manager::new().await.map_err(|e| format!("Bluetooth isn't available: {e}"))?;
    manager.adapters().await.ok().and_then(|a| a.into_iter().next()).ok_or_else(|| "This computer has no Bluetooth.".to_string())
}

/// Scans for nodes until `stop` is set, reporting each one as `Event::Found`.
pub fn scan(sink: Sink, stop: Arc<AtomicBool>) {
    runtime().spawn(async move {
        let central = match adapter().await {
            Ok(a) => a,
            Err(e) => return sink(Event::Scan(e)),
        };
        if let Err(e) = central.start_scan(ScanFilter { services: vec![SERVICE] }).await {
            return sink(Event::Scan(format!("Can't scan for Bluetooth devices: {e}. Is Bluetooth on?")));
        }
        while !stop.load(Ordering::SeqCst) {
            for p in central.peripherals().await.unwrap_or_default() {
                let Ok(Some(props)) = p.properties().await else { continue };
                if props.services.contains(&SERVICE) {
                    sink(Event::Found(p.id().to_string(), props.local_name.unwrap_or_else(|| "Meshtastic node".into())));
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

pub fn ble(id: u64, device: String, sink: Sink) -> Link {
    let (l, mut rx, closed, _) = link(id);
    runtime().spawn(async move {
        let central = match adapter().await {
            Ok(a) => a,
            Err(e) => return sink(Event::Failed(id, e)),
        };
        let mut was_up = false;
        while !closed.load(Ordering::SeqCst) {
            match session(&central, &device, id, &sink, &mut rx, &closed, &mut was_up).await {
                Ok(()) => {}
                // After it has worked once, a failure is the system's Bluetooth stack hiccuping: keep trying
                Err(Fatal(e)) if !was_up => return sink(Event::Failed(id, e)),
                Err(_) => {}
            }
            if closed.load(Ordering::SeqCst) { return; }
            sink(Event::Down(id, OUT_OF_REACH.into()));
            tokio::time::sleep(Duration::from_secs(3)).await;
        }
    });
    l
}

struct Fatal(String);

/// One connection, until it drops (Ok) or can't work (Fatal).
async fn session(central: &Adapter, device: &str, id: u64, sink: &Sink, rx: &mut UnboundedReceiver<Vec<u8>>, closed: &AtomicBool,
    was_up: &mut bool) -> Result<(), Fatal> {
    let Some(p) = find(central, device).await else { return Ok(()) };
    if p.connect().await.is_err() { return Ok(()); }
    let result = async {
        p.discover_services().await.map_err(|_| None)?;
        let chars = p.characteristics();
        let get = |u| chars.iter().find(|c| c.uuid == u).cloned();
        if !p.services().iter().any(|s| s.uuid == SERVICE) {
            return Err(Some("No Meshtastic service: the node may be waiting in update mode.".to_string()));
        }
        let (Some(to), Some(from), Some(num)) = (get(TO_RADIO), get(FROM_RADIO), get(FROM_NUM)) else {
            return Err(Some("This node doesn't speak the Meshtastic Bluetooth API.".into()));
        };
        let mut notes = p.notifications().await.map_err(|_| None)?;
        p.subscribe(&num).await.map_err(|_| Some(
            "Pairing didn't work. Check the PIN and try again. If it keeps failing, remove the node in your system's Bluetooth settings and pair it there first.".to_string()))?;
        *was_up = true;
        sink(Event::Up(id));
        let drain = async || -> Result<(), Option<String>> {
            loop {
                let v = p.read(&from).await.map_err(|_| None)?;
                if v.is_empty() { return Ok(()); }
                sink(Event::Frame(id, v));
            }
        };
        let mut tick = tokio::time::interval(Duration::from_secs(2));
        loop {
            tokio::select! {
                out = rx.recv() => match out {
                    Some(b) if !b.is_empty() => { p.write(&to, &b, WriteType::WithResponse).await.map_err(|_| None)?; drain().await? }
                    Some(_) => {}
                    None => return Ok(()),
                },
                n = notes.next() => if n.is_none() { return Err(None) } else { drain().await? },
                _ = tick.tick() => if !p.is_connected().await.unwrap_or(false) { return Err(None) },
            }
            if closed.load(Ordering::SeqCst) { return Ok(()); }
        }
    }.await;
    let _ = p.disconnect().await;
    match result {
        Err(Some(e)) => Err(Fatal(e)),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::tcp_endpoint;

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
