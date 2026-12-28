//! Just enough protobuf to speak Meshtastic's mesh.proto (field numbers from meshtastic/protobufs), plus the serial
//! framing and invite links. A port of the Android app's Proto.kt.
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use std::collections::BTreeMap;

/// Message builder: `Pb::default().uint(1, 5).str(2, "hi").build()`.
#[derive(Clone, Default)]
pub struct Pb(Vec<u8>);

impl Pb {
    fn varint(mut self, mut x: u64) -> Self {
        while x >= 0x80 {
            self.0.push((x as u8 & 0x7F) | 0x80);
            x >>= 7;
        }
        self.0.push(x as u8);
        self
    }
    /// Skips 0, like protobuf does.
    pub fn uint(self, field: u32, v: i64) -> Self {
        if v == 0 { self } else { self.set(field, v) }
    }
    /// Like `uint` but also writes 0, to override an earlier value.
    pub fn set(self, field: u32, v: i64) -> Self {
        self.varint((field as u64) << 3).varint(v as u64)
    }
    pub fn fixed32(self, field: u32, v: i64) -> Self {
        let mut p = self.varint((field as u64) << 3 | 5);
        p.0.extend_from_slice(&(v as u32).to_le_bytes());
        p
    }
    pub fn bytes(self, field: u32, v: &[u8]) -> Self {
        let mut p = self.varint((field as u64) << 3 | 2).varint(v.len() as u64);
        p.0.extend_from_slice(v);
        p
    }
    pub fn str(self, field: u32, v: &str) -> Self {
        self.bytes(field, v.as_bytes())
    }
    pub fn msg(self, field: u32, m: Pb) -> Self {
        self.bytes(field, &m.0)
    }
    pub fn build(self) -> Vec<u8> {
        self.0
    }
}

#[derive(Clone, Debug)]
pub enum Val {
    Int(i64),
    Bytes(Vec<u8>),
}

/// Parsed message: field number -> values (varint/fixed as i64, length-delimited as bytes).
#[derive(Clone, Debug, Default)]
pub struct Msg {
    pub fields: BTreeMap<u32, Vec<Val>>,
}

impl Msg {
    /// None when malformed.
    pub fn parse(b: &[u8]) -> Option<Msg> {
        let mut i = 0;
        let varint = |i: &mut usize| -> Option<u64> {
            let (mut r, mut s) = (0u64, 0u32);
            while *i < b.len() {
                let x = b[*i];
                *i += 1;
                if s < 64 { r |= ((x & 0x7F) as u64) << s; }
                if x & 0x80 == 0 { return Some(r); }
                s += 7;
            }
            None
        };
        let fixed = |i: &mut usize, n: usize| -> Option<u64> {
            let s = b.get(*i..*i + n)?;
            *i += n;
            Some(s.iter().rev().fold(0u64, |r, &x| r << 8 | x as u64))
        };
        let mut m = Msg::default();
        while i < b.len() {
            let tag = varint(&mut i)?;
            if tag >> 3 == 0 || tag >> 3 >= 1 << 29 { return None; }
            let v = match tag & 7 {
                0 => Val::Int(varint(&mut i)? as i64),
                1 => Val::Int(fixed(&mut i, 8)? as i64),
                2 => {
                    let n = varint(&mut i)? as usize;
                    let s = b.get(i..i.checked_add(n)?)?.to_vec();
                    i += n;
                    Val::Bytes(s)
                }
                5 => Val::Int(fixed(&mut i, 4)? as i64),
                _ => return None,
            };
            m.fields.entry((tag >> 3) as u32).or_default().push(v);
        }
        Some(m)
    }
    pub fn has(&self, f: u32) -> bool {
        self.fields.contains_key(&f)
    }
    pub fn long(&self, f: u32) -> i64 {
        match self.fields.get(&f).and_then(|v| v.last()) { Some(Val::Int(x)) => *x, _ => 0 }
    }
    pub fn bytes(&self, f: u32) -> Option<&[u8]> {
        match self.fields.get(&f).and_then(|v| v.last()) { Some(Val::Bytes(x)) => Some(x), _ => None }
    }
    pub fn str(&self, f: u32) -> String {
        self.bytes(f).map(|b| String::from_utf8_lossy(b).into_owned()).unwrap_or_default()
    }
    pub fn msg(&self, f: u32) -> Option<Msg> {
        self.bytes(f).and_then(Msg::parse)
    }
    /// Every value of a repeated length-delimited field.
    pub fn all(&self, f: u32) -> Vec<Vec<u8>> {
        self.fields.get(&f).into_iter().flatten().filter_map(|v| match v { Val::Bytes(b) => Some(b.clone()), _ => None }).collect()
    }
    /// A float field (fixed32 bits).
    pub fn float(&self, f: u32) -> Option<f32> {
        self.has(f).then(|| f32::from_bits(self.long(f) as u32))
    }
}

/// Position.latitude_i/longitude_i: sfixed32 in 1e-7 degrees. Nodes without a fix send none, or 0,0; a broken GPS can send
/// anything up to ±214°, which would throw the map off the world.
pub fn lat_lon(p: &Msg) -> Option<(f64, f64)> {
    let (lat, lon) = (p.long(1) as i32 as f64 * 1e-7, p.long(2) as i32 as f64 * 1e-7);
    ((lat != 0.0 || lon != 0.0) && lat.abs() <= 90.0 && lon.abs() <= 180.0).then_some((lat, lon))
}

/// Serial API frame (USB and TCP): 0x94 0xC3, big-endian length, protobuf.
pub fn frame(b: &[u8]) -> Vec<u8> {
    let mut f = vec![0x94, 0xC3, (b.len() >> 8) as u8, b.len() as u8];
    f.extend_from_slice(b);
    f
}

/// Splits a serial byte stream into frames, skipping the console text the node prints between them.
#[derive(Default)]
pub struct Deframer {
    state: u8,
    len: usize,
    buf: Vec<u8>,
}

impl Deframer {
    pub fn feed(&mut self, bytes: &[u8], mut on_frame: impl FnMut(Vec<u8>)) {
        for &x in bytes {
            match self.state {
                0 => if x == 0x94 { self.state = 1 },
                1 => self.state = if x == 0xC3 { 2 } else if x == 0x94 { 1 } else { 0 },
                2 => { self.len = (x as usize) << 8; self.state = 3 }
                3 => {
                    self.len |= x as usize;
                    self.buf.clear();
                    self.state = if self.len == 0 || self.len > 512 { 0 } else { 4 }; // 512 = firmware max: bigger means lost sync
                }
                _ => {
                    self.buf.push(x);
                    if self.buf.len() == self.len {
                        self.state = 0;
                        on_frame(std::mem::take(&mut self.buf));
                    }
                }
            }
        }
    }
}

pub const INVITE: &str = "https://meshtastic.org/e/#";

/// Invite link every Meshtastic app understands: a base64url ChannelSet.
pub fn invite_link(channel_set: &[u8]) -> String {
    format!("{INVITE}{}", URL_SAFE_NO_PAD.encode(channel_set))
}

/// The ChannelSet in a meshtastic.org/e/#... invite link. Older official apps put `?add=true` after it.
fn channel_set(link: &str) -> Option<Msg> {
    let encoded = link.trim().split_once('#')?.1.split('?').next()?.replace('+', "-").replace('/', "_").replace('=', "");
    Msg::parse(&URL_SAFE_NO_PAD.decode(encoded).ok()?)
}

/// Channel settings inside an invite link.
pub fn invite_rooms(link: &str) -> Vec<Vec<u8>> {
    channel_set(link).map(|s| rooms(&s)).unwrap_or_default()
}

fn rooms(set: &Msg) -> Vec<Vec<u8>> {
    set.all(1).into_iter().filter(|r| Msg::parse(r).is_some()).collect()
}

/// The LoRaConfig in an invite link and the name of the group's primary room, the first one in it. None when it has no
/// radio settings, or only adds rooms (`add=true`): the official apps leave the radio alone then.
pub fn invite_radio(link: &str) -> Option<(Vec<u8>, String)> {
    if link.contains("add=true") { return None; }
    let set = channel_set(link)?;
    let (bytes, rooms) = (set.bytes(2)?.to_vec(), rooms(&set));
    let (lora, first) = (Msg::parse(&bytes)?, Msg::parse(rooms.first()?)?);
    if lora.fields.is_empty() { return None; }
    // Mesh+ up to 0.8.18 shares any room alone and without the slot. A room made in it has no module_settings (7), unlike the
    // official apps' and the firmware's: it's a side room, and the primary one is most likely public, without a name.
    // ponytail: a side room from another app, shared from Mesh+ that old, still passes for the primary one.
    let side = rooms.len() == 1 && !first.has(7) && lora.long(11) == 0 && lora.long(14) == 0;
    Some((bytes, if side { String::new() } else { first.str(3) }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let b = Pb::default().uint(1, 300).str(2, "hi").fixed32(6, 0xFFFF_FFFF).set(9, -1).msg(4, Pb::default().uint(1, 1)).build();
        let m = Msg::parse(&b).unwrap();
        assert_eq!(m.long(1), 300);
        assert_eq!(m.str(2), "hi");
        assert_eq!(m.long(6), 0xFFFF_FFFF);
        assert_eq!(m.long(9), -1);
        assert_eq!(m.msg(4).unwrap().long(1), 1);
        assert!(Msg::parse(&[0x0A, 0x05, 1]).is_none()); // truncated
    }

    #[test]
    fn positions() {
        let pos = |lat: i64, lon: i64| lat_lon(&Msg::parse(&Pb::default().fixed32(1, lat).fixed32(2, lon).build()).unwrap());
        let (lat, lon) = pos(525_000_000, -1_000_000).unwrap();
        assert!((lat - 52.5).abs() < 1e-9 && (lon + 0.1).abs() < 1e-9);
        assert_eq!(pos(0, 0), None); // no fix
        assert_eq!(pos(1_200_000_000, 0), None); // 120°: broken GPS
        assert_eq!(pos(0, 2_000_000_000), None);
    }

    #[test]
    fn deframes_around_console_text() {
        let mut stream = b"INFO boot\n".to_vec();
        stream.extend(frame(&[1, 2, 3]));
        stream.extend([0x94, 0x94, 0xC3, 0, 1, 7]);
        let mut d = Deframer::default();
        let mut got = vec![];
        for chunk in stream.chunks(3) { d.feed(chunk, |f| got.push(f)); }
        assert_eq!(got, vec![vec![1, 2, 3], vec![7]]);
    }

    #[test]
    fn invites() {
        let settings = Pb::default().bytes(2, &[1]).str(3, "Trail").build();
        let link = invite_link(&Pb::default().bytes(1, &settings).build());
        assert_eq!(invite_rooms(&link), vec![settings]);
        assert!(invite_rooms("nonsense").is_empty());
        assert!(invite_rooms("https://meshtastic.org/e/#CgIKfw").is_empty()); // a room that ends too early
    }
}
