//! The computer's half of MQTT client proxy, as on the phones (Mqtt.kt): for a node with no internet of its own,
//! connects to its MQTT server on its behalf, publishes what the node hands over (FromRadio.mqttClientProxyMessage)
//! and passes what the server sends back to the node (`Event::MqttDown`).
use crate::i18n::{tr, trf};
use crate::links::{Event, Sink};
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Where to connect. `client_id` gets a random suffix per connection, so two apps on one node don't kick each other off.
#[derive(Clone, PartialEq, Debug)]
pub struct Target {
    pub host: String,
    pub port: u16,
    pub tls: bool,
    pub user: String,
    pub pass: String,
    pub client_id: String,
    pub topics: Vec<String>,
}

/// MQTT 3.1.1 packets, QoS 0 only: all the proxy needs.
fn mqtt_str(s: &str) -> Vec<u8> {
    [&(s.len() as u16).to_be_bytes()[..], s.as_bytes()].concat()
}

fn packet(kind: u8, body: &[u8]) -> Vec<u8> {
    let mut out = vec![kind];
    let mut n = body.len();
    loop { // remaining length
        out.push((n % 128) as u8 | if n >= 128 { 0x80 } else { 0 });
        n /= 128;
        if n == 0 { break; }
    }
    [out, body.to_vec()].concat()
}

fn connect_packet(client_id: &str, user: &str, pass: &str, keep_alive: u16) -> Vec<u8> {
    // a password needs a username in MQTT 3.1.1, even an empty one
    let named = !user.is_empty() || !pass.is_empty();
    let flags = 0x02 | if named { 0x80 } else { 0 } | if pass.is_empty() { 0 } else { 0x40 }; // clean session
    let mut body = [mqtt_str("MQTT"), vec![4, flags], keep_alive.to_be_bytes().to_vec(), mqtt_str(client_id)].concat();
    if named { body.extend(mqtt_str(user)); }
    if !pass.is_empty() { body.extend(mqtt_str(pass)); }
    packet(0x10, &body)
}

fn subscribe_packet(id: u16, topics: &[String]) -> Vec<u8> {
    let body: Vec<u8> = id.to_be_bytes().into_iter().chain(topics.iter().flat_map(|t| [mqtt_str(t), vec![0]].concat())).collect();
    packet(0x82, &body)
}

fn publish_packet(topic: &str, payload: &[u8], retain: bool) -> Vec<u8> {
    packet(0x30 | retain as u8, &[mqtt_str(topic), payload.to_vec()].concat())
}

/// One whole packet off the front of `buf`: its first byte and body. None until it has all arrived.
fn take_packet(buf: &mut Vec<u8>) -> Result<Option<(u8, Vec<u8>)>, String> {
    let (mut len, mut mul, mut i) = (0usize, 1usize, 1usize);
    loop {
        let Some(&b) = buf.get(i) else { return Ok(None) };
        len += (b & 127) as usize * mul;
        mul *= 128;
        i += 1;
        if b & 128 == 0 { break; }
        if i > 4 { return Err("bad packet".into()); }
    }
    if len > 1 << 20 { return Err("packet too big".into()); } // ours are under 1 KB; a bad server mustn't exhaust memory
    if buf.len() < i + len { return Ok(None); }
    let body = buf[i..i + len].to_vec();
    let kind = buf[0];
    buf.drain(..i + len);
    Ok(Some((kind, body)))
}

/// An incoming PUBLISH: topic, payload, retain.
fn parse_publish(flags: u8, body: &[u8]) -> Option<(String, Vec<u8>, bool)> {
    let len = u16::from_be_bytes([*body.first()?, *body.get(1)?]) as usize;
    let start = 2 + len + if (flags >> 1) & 3 > 0 { 2 } else { 0 }; // QoS 1/2 carry a packet id
    let topic = String::from_utf8_lossy(body.get(2..2 + len)?).into_owned();
    Some((topic, body.get(start..)?.to_vec(), flags & 1 == 1))
}

trait Conn: Read + Write + Send {}
impl<T: Read + Write + Send> Conn for T {}

/// TCP, or TLS checked against the system's certificates for `host`.
fn open(t: &Target) -> Result<Box<dyn Conn>, String> {
    // every address in turn, as TcpStream::connect does: an IPv6 one first goes nowhere on a network without IPv6
    let mut tried = Err("no address".to_string());
    for addr in (t.host.as_str(), t.port).to_socket_addrs().map_err(|e| e.to_string())? {
        tried = TcpStream::connect_timeout(&addr, Duration::from_secs(10)).map_err(|e| e.to_string());
        if tried.is_ok() { break; }
    }
    let mut tcp = tried?;
    tcp.set_write_timeout(Some(Duration::from_secs(15))).map_err(|e| e.to_string())?; // a dead link mustn't hold the thread for good
    let quick = |tcp: &TcpStream| tcp.set_read_timeout(Some(Duration::from_millis(100))).map_err(|e| e.to_string()); // to send what's queued between reads
    if !t.tls { quick(&tcp)?; return Ok(Box::new(tcp)); }
    use rustls_platform_verifier::ConfigVerifierExt;
    let config = rustls::ClientConfig::with_platform_verifier().map_err(|e| e.to_string())?;
    let name = rustls::pki_types::ServerName::try_from(t.host.clone()).map_err(|e| e.to_string())?;
    let mut conn = rustls::ClientConnection::new(Arc::new(config), name).map_err(|e| e.to_string())?;
    // the handshake with a patient timeout: a quick one would cut it short
    tcp.set_read_timeout(Some(Duration::from_secs(15))).map_err(|e| e.to_string())?;
    while conn.is_handshaking() { conn.complete_io(&mut tcp).map_err(|e| e.to_string())?; }
    quick(&tcp)?;
    Ok(Box::new(rustls::StreamOwned::new(conn, tcp)))
}

/// The connection for the node: started, restarted or stopped by `sync`.
#[derive(Default)]
pub struct Proxy {
    target: Option<Target>,
    out: Option<Sender<Vec<u8>>>,
    stop: Arc<AtomicBool>,
    /// What Node settings and the top bar show, and whether the server has us
    state: Arc<Mutex<(String, bool)>>,
}

impl Proxy {
    /// Makes the connection match `t` (None: none).
    pub fn sync(&mut self, t: Option<Target>, sink: &Sink) {
        if t == self.target { return; }
        self.stop.store(true, Ordering::SeqCst);
        self.target = t.clone();
        self.out = None;
        self.state = Default::default();
        let Some(t) = t else { return };
        let (tx, rx) = channel();
        self.out = Some(tx);
        self.stop = Arc::new(AtomicBool::new(false));
        let (stop, state, sink) = (self.stop.clone(), self.state.clone(), sink.clone());
        std::thread::spawn(move || run(t, rx, stop, state, sink));
    }

    pub fn publish(&self, topic: &str, payload: &[u8], retain: bool) {
        // offline: dropped, the node keeps its own queue and the mesh doesn't wait for us
        if let Some(out) = &self.out { let _ = out.send(publish_packet(topic, payload, retain)); }
    }

    pub fn active(&self) -> bool {
        self.target.is_some()
    }

    pub fn state(&self) -> (String, bool) {
        self.state.lock().map(|s| s.clone()).unwrap_or_default()
    }
}

fn run(t: Target, rx: Receiver<Vec<u8>>, stop: Arc<AtomicBool>, state: Arc<Mutex<(String, bool)>>, sink: Sink) {
    let say = |text: String, up: bool| if !stop.load(Ordering::SeqCst) && let Ok(mut s) = state.lock() { *s = (text, up); };
    let mut backoff = Duration::from_secs(5);
    while !stop.load(Ordering::SeqCst) {
        say(trf("Connecting to {}…", &[&t.host]), false);
        match session(&t, &rx, &stop, &say, &sink, &mut backoff) {
            Ok(()) => return, // stopped
            Err(why) => {
                if stop.load(Ordering::SeqCst) { return; }
                say(trf("Can't reach {} ({}). Trying again…", &[&t.host, &why]), false);
                let until = Instant::now() + backoff;
                while Instant::now() < until && !stop.load(Ordering::SeqCst) { std::thread::sleep(Duration::from_millis(250)); }
                while rx.try_recv().is_ok() {} // what the node sent while we were away is stale now
                backoff = (backoff * 2).min(Duration::from_secs(60));
            }
        }
    }
}

/// One connection, until it drops (Err, why) or the proxy stops (Ok). A minute logged in resets `backoff`.
fn session(t: &Target, rx: &Receiver<Vec<u8>>, stop: &AtomicBool, say: &dyn Fn(String, bool), sink: &Sink, backoff: &mut Duration) -> Result<(), String> {
    let mut conn = open(t)?;
    let mut id = [0u8; 2];
    getrandom::fill(&mut id).ok();
    let client_id = format!("{}_{:04x}", t.client_id, u16::from_le_bytes(id));
    conn.write_all(&connect_packet(&client_id, &t.user, &t.pass, 60)).map_err(|e| e.to_string())?;
    let (mut buf, mut chunk, mut up) = (vec![], [0u8; 4096], false);
    let (mut pinged, mut heard, mut last_down) = (Instant::now(), Instant::now(), Instant::now());
    let mut down = std::collections::VecDeque::new();
    let mut login: Option<Instant> = None;
    loop {
        if stop.load(Ordering::SeqCst) { return Ok(()); }
        // not at the login: a server that lets us in and then kicks us out still gets the longer waits
        if login.is_some_and(|l| l.elapsed() >= Duration::from_secs(60)) { *backoff = Duration::from_secs(5); }
        // the login, or a ping's answer, overdue: after sleep or a network change the socket can look open for minutes
        if heard.elapsed() >= Duration::from_secs(75) { return Err(tr("the server stopped answering").into()); }
        // to the node at a steady pace, so a busy topic can't swamp its queue
        if last_down.elapsed() >= Duration::from_millis(100) && let Some((topic, payload, retain)) = down.pop_front() {
            last_down = Instant::now();
            sink(Event::MqttDown(topic, payload, retain));
        }
        if up { while let Ok(p) = rx.try_recv() { conn.write_all(&p).map_err(|e| e.to_string())?; } }
        // ping on a clock, half the keepalive: the server drops a client that sends nothing
        if pinged.elapsed() >= Duration::from_secs(30) {
            conn.write_all(&[0xC0, 0]).map_err(|e| e.to_string())?; // PINGREQ
            pinged = Instant::now();
        }
        match conn.read(&mut chunk) {
            Ok(0) => return Err(tr("the server closed the connection").into()),
            Ok(n) => { buf.extend_from_slice(&chunk[..n]); heard = Instant::now(); }
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
            Err(e) => return Err(e.to_string()),
        }
        while let Some((kind, body)) = take_packet(&mut buf)? {
            match kind >> 4 {
                2 => { // CONNACK
                    if body.len() < 2 || body[1] != 0 { return Err(tr("the server refused the login").into()); }
                    if !t.topics.is_empty() { conn.write_all(&subscribe_packet(1, &t.topics)).map_err(|e| e.to_string())?; }
                    up = true;
                    login = Some(Instant::now());
                    say(trf("Connected to {} through this computer", &[&t.host]), true);
                }
                3 => if let Some(p) = parse_publish(kind & 15, &body) {
                    // ponytail: over 10/s for a long while, the oldest go; filter the node's own echoes if that bites
                    if down.len() >= 200 { down.pop_front(); }
                    down.push_back(p);
                },
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packets() {
        // remaining length over 127 takes two bytes
        let p = publish_packet("t", &[7; 200], false);
        assert_eq!(&p[..3], &[0x30, 203 % 128 | 0x80, 1]);
        let mut buf = [p.clone(), vec![0xD0]].concat(); // and the start of the next one
        let (kind, body) = take_packet(&mut buf).unwrap().unwrap();
        assert_eq!(parse_publish(kind & 15, &body), Some(("t".into(), vec![7; 200], false)));
        assert_eq!(take_packet(&mut buf).unwrap(), None);
        assert_eq!(buf, [0xD0]);
        assert_eq!(connect_packet("c", "u", "", 60), [0x10, 16, 0, 4, b'M', b'Q', b'T', b'T', 4, 0x82, 0, 60, 0, 1, b'c', 0, 1, b'u']);
        assert_eq!(connect_packet("c", "", "p", 60)[9], 0xC2); // a password alone still sends a (blank) username
        assert_eq!(subscribe_packet(1, &["a/+".into()]), [0x82, 8, 0, 1, 0, 3, b'a', b'/', b'+', 0]);
    }

    /// Against the public servers: `cargo test -- --ignored live_mqtt`. Logs in, subscribes and gets traffic, over
    /// plain TCP (Meshtastic's server, its public login, a busy room) and over TLS (EMQX's test server, our own message back).
    #[test]
    #[ignore]
    fn live_mqtt() {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let mine = format!("meshplus-test/{:08x}", crate::mesh::now_ms() as u64 as u32);
        for (host, port, tls, user, pass, topic) in [
            ("mqtt.meshtastic.org", 1883, false, "meshdev", "large4cats", "msh/US/2/e/LongFast/+".to_string()), // a room's topic, as the proxy subscribes: it refuses msh/#
            ("broker.emqx.io", 8883, true, "", "", format!("{mine}/+")),
        ] {
            let (tx, rx) = channel();
            let sink: Sink = Arc::new(move |e| if let Event::MqttDown(topic, ..) = e { let _ = tx.send(topic); });
            let mut proxy = Proxy::default();
            let t = Target { host: host.into(), port, tls, user: user.into(), pass: pass.into(), client_id: "MeshPlusTest".into(), topics: vec![topic] };
            proxy.sync(Some(t), &sink);
            if tls {
                let start = Instant::now();
                while !proxy.state().1 && start.elapsed() < Duration::from_secs(30) { std::thread::sleep(Duration::from_millis(100)); }
                std::thread::sleep(Duration::from_millis(500)); // the subscription first
                proxy.publish(&format!("{mine}/x"), b"hi", false);
            }
            let got = rx.recv_timeout(Duration::from_secs(30)).unwrap_or_else(|_| panic!("{host}: nothing came: {:?}", proxy.state()));
            let state = proxy.state();
            println!("{host}: {} ({got})", state.0);
            assert!(state.1);
            proxy.sync(None, &sink);
        }
    }
}
