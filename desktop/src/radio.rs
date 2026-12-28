//! Which frequency, bandwidth and spreading factor a node's LoRa settings put it on, worked out as the firmware does
//! (RadioInterface.cpp), and whether an invite's radio settings would let two nodes hear each other. The phone apps
//! have the same code: Radio.kt, Radio.swift.
use crate::proto::{Msg, Pb};
use crate::settings::is_newer;

/// ModemPreset number -> the firmware's name for it (it names the unnamed primary room, so it picks its frequency and its
/// MQTT topic; none for the retired VERY_LONG_SLOW), bandwidth in kHz and spreading factor.
pub const PRESETS: &[(&str, f64, i64)] = &[
    ("LongFast", 250.0, 11), ("LongSlow", 125.0, 12), ("", 0.0, 0), ("MediumSlow", 250.0, 10), ("MediumFast", 250.0, 9),
    ("ShortSlow", 250.0, 8), ("ShortFast", 250.0, 7), ("LongMod", 125.0, 11), ("ShortTurbo", 500.0, 7), ("LongTurbo", 500.0, 11),
    ("LiteFast", 125.0, 9), ("LiteSlow", 125.0, 10), ("NarrowFast", 62.5, 7), ("NarrowSlow", 62.5, 8), ("TinyFast", 15.6, 7),
    ("TinySlow", 15.6, 8), ("MediumTurbo", 500.0, 9),
];
const LORA_24: i64 = 13;

/// A region's band in MHz, the gap between its slots, the padding on both sides of each, and the slot it uses whatever the
/// primary room is called (0 = the name picks it).
fn band(region: i64) -> Option<(f64, f64, f64, f64, i64)> {
    let std = |start, end| Some((start, end, 0.0, 0.0, 0));
    match region {
        1 => std(902.0, 928.0), 2 => std(433.0, 434.0), 3 => std(869.4, 869.65), 4 => std(470.0, 510.0), 5 => std(920.5, 923.5),
        6 => std(915.0, 928.0), 7 => std(920.0, 923.0), 8 | 12 => std(920.0, 925.0), 9 => std(868.7, 869.2), 10 => std(865.0, 867.0),
        11 => std(864.0, 868.0), LORA_24 => std(2400.0, 2483.5), 14 | 19 => std(433.0, 434.7), 15 => std(868.0, 868.6),
        16 => std(433.0, 435.0), 17 => std(919.0, 924.0), 18 => std(917.0, 925.0), 20 => std(868.0, 869.4), 21 => std(915.0, 918.0),
        22 => std(433.05, 434.79), 23 => std(433.075, 434.775), 24 => std(863.0, 868.0), 25 => std(865.0, 868.0), 26 => std(902.0, 907.5),
        27 => Some((144.0, 146.0, 0.0, 0.0022, 26)), 28 => Some((144.0, 148.0, 0.0, 0.0022, 51)), 29 => Some((865.6, 867.6, 0.4, 0.0375, 0)),
        32 => Some((869.4, 869.65, 0.0, 0.0104, 1)), 33 => Some((144.0, 148.0, 0.0, 0.0022, 33)), 34 => Some((430.0, 440.0, 0.0, 0.01875, 37)),
        35 => Some((420.0, 450.0, 0.0, 0.01875, 137)), 36 => Some((430.0, 450.0, 0.0, 0.01875, 37)), 37 => Some((220.0, 225.0, 0.0, 0.01875, 37)),
        _ => None,
    }
}

/// Whether the region has this preset. Firmware 2.8 replaces any other, and may even change the region for it.
fn fits(region: i64, preset: i64) -> bool {
    (match region { 29 => 1, 32 | 34..=37 => 2, 27 | 28 | 33 => 3, _ => 0 }) == match preset { 10 | 11 => 1, 12 | 13 => 2, 14 | 15 => 3, _ => 0 }
}

/// LoRaConfig.bandwidth in kHz; None for one no radio on this band has.
fn bandwidth(code: i64, region: i64) -> Option<f64> {
    let khz = match code {
        0 => 250.0, 8 => 7.8, 10 => 10.4, 16 => 15.6, 21 => 20.8, 31 => 31.25, 42 => 41.7, 62 => 62.5, 125 | 250 | 500 => code as f64,
        200 => 203.125, 400 => 406.25, 800 => 812.5, 1600 => 1625.0, _ => return None,
    };
    (matches!(code, 200 | 400 | 800 | 1600) == (region == LORA_24)).then_some(khz)
}

/// `firmware` (a version, "" when not known) is `version` or later.
fn since(version: &str, firmware: &str) -> bool {
    firmware.is_empty() || !is_newer(version, firmware)
}

/// What a radio in this region can tune to, in MHz: the firmware takes any number, and the radio fails on a wrong one.
pub fn tunable(region: i64) -> std::ops::RangeInclusive<f32> {
    if region == LORA_24 { 2400.0..=2500.0 } else { 137.0..=1020.0 }
}

/// What a node's radio is tuned to.
#[derive(Clone, Debug, PartialEq)]
pub struct Radio {
    pub preset: Option<i64>, // None: custom settings
    pub khz: f64,
    pub sf: i64,
    pub slot: i64, // 0: on an exact frequency instead of a slot
    pub mhz: f64,
    pub in_band: bool, // an exact frequency can be outside the region's band
}

impl Radio {
    /// `lora` is a LoRaConfig, `primary` the primary room's name. `firmware` is this node's, for an invite too, which doesn't
    /// say the sender's: before 2.8 some bands had fewer slots. None for settings no radio has, or a region that isn't set.
    pub fn new(lora: &Msg, primary: &str, firmware: &str) -> Option<Radio> {
        let old = !since("2.8.0", firmware);
        let region = lora.long(7);
        let (start, end, gap, padding, usual) = band(region)?;
        let preset = (lora.long(1) == 1).then(|| lora.long(2));
        let (name, khz, sf) = match preset {
            Some(p) => {
                let p = PRESETS.get(usize::try_from(p).ok()?).filter(|x| !x.0.is_empty() && fits(region, p))?;
                (p.0, if region == LORA_24 { p.1 * 3.25 } else { p.1 }, p.2)
            }
            None => ("Custom", bandwidth(lora.long(3), region)?, if (5..=12).contains(&lora.long(4)) { lora.long(4) } else { 11 }),
        };
        if khz / 1000.0 > end - start + 1e-6 { return None; }
        let exact = lora.float(14).unwrap_or(0.0);
        if exact != 0.0 {
            if !tunable(region).contains(&exact) { return None; } // an invite can carry anything
            return Some(Radio { preset, khz, sf, slot: 0, mhz: exact as f64, in_band: (start..=end).contains(&(exact as f64)) });
        }
        let width = gap + padding * 2.0 + khz / 1000.0;
        let slots = (end - start + gap) / width;
        let slots = (if old { (slots + 1e-4).floor() } else { slots.round() } as i64).max(1);
        let set = if old && lora.long(11) > 0 { (lora.long(11) - 1) % slots + 1 } else { lora.long(11) }; // 2.8 ignores one past the last
        let slot = if (1..=slots).contains(&set) { set } else if usual > 0 && usual <= slots { usual } else {
            let name = if primary.is_empty() { name } else { primary };
            name.bytes().fold(5381u32, |h, b| h.wrapping_mul(33).wrapping_add(b as u32)) as i64 % slots + 1
        };
        Some(Radio { preset, khz, sf, slot, mhz: start + khz / 2000.0 + padding + (slot - 1) as f64 * width, in_band: true })
    }

    /// The first firmware that can run these settings, "" for any.
    fn needs(&self) -> &'static str {
        if self.preset.is_some_and(|p| p >= 10) || self.khz < 62.0 && self.khz != 31.25 { "2.8.0" }
        else if self.sf < 7 { "2.7.23" }
        else if self.preset == Some(9) { "2.7.17" } else { "" }
    }

    /// Coding rate doesn't matter (each message says its own), nor does the frequency offset (it corrects a node's crystal).
    pub fn hears(&self, other: &Radio) -> bool {
        self.khz == other.khz && self.sf == other.sf && (self.mhz - other.mhz).abs() < 0.005
    }
}

/// Why the node won't hear the group it was invited to.
#[derive(Clone, Debug, PartialEq)]
pub enum Mismatch {
    /// The group is in another region (its code). Only the user can tell which region is legal where they are.
    Region(i64),
    /// The group's settings need a later firmware than this node's.
    Firmware(Radio),
    /// The LoRaConfig fields that put this node on the group's frequency and preset.
    Radio { mine: Radio, theirs: Radio, change: Vec<u8> },
}

/// Compares an invite's LoRaConfig and primary room name (`proto::invite_radio`) with this node's. None when they'd hear
/// each other, or it can't tell.
pub fn mismatch(invite: (&[u8], &str), lora: &[u8], primary: &str, firmware: &str) -> Option<Mismatch> {
    let own = Msg::parse(lora)?;
    let mine = Radio::new(&own, primary, firmware)?;
    let mut group = Msg::parse(invite.0)?;
    if group.long(7) == 0 { group = Msg::parse(&[invite.0, &Pb::default().uint(7, own.long(7)).build()].concat())?; } // sent without a region
    let theirs = Radio::new(&group, invite.1, firmware);
    let old = theirs.as_ref().is_some_and(|t| !since(t.needs(), firmware));
    if !old && theirs.as_ref().is_some_and(|t| t.hears(&mine)) { return None; }
    if group.long(7) != own.long(7) { return Some(Mismatch::Region(group.long(7))); }
    let theirs = theirs?;
    if old { return Some(Mismatch::Firmware(theirs)); }
    let coding = Some(group.long(5)).filter(|c| (5..=8).contains(c)).unwrap_or(5);
    let mut change = match theirs.preset {
        Some(p) => Pb::default().set(1, 1).set(2, p),
        None => Pb::default().set(1, 0).set(3, if group.long(3) == 0 { 250 } else { group.long(3) }).set(4, theirs.sf).set(5, coding),
    };
    change = change.set(11, 0).fixed32(14, if theirs.slot == 0 { group.long(14) } else { 0 });
    // This node keeps its own primary room, whose name may pick another slot than the group's: then the slot is set.
    let usual = Radio::new(&Msg::parse(&[lora, &change.clone().build()].concat())?, primary, firmware)?;
    if !usual.hears(&theirs) { change = change.set(11, theirs.slot); }
    Some(Mismatch::Radio { mine, theirs, change: change.build() })
}

/// `lora` with the slot this node is on written out, for an invite to a room whose name wouldn't lead there.
pub fn with_slot(lora: &[u8], primary: &str, firmware: &str) -> Vec<u8> {
    let slot = Msg::parse(lora).and_then(|l| Radio::new(&l, primary, firmware)).map_or(0, |r| r.slot);
    [lora, &Pb::default().uint(11, slot).build()].concat()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::{invite_link, invite_radio};

    fn lora(region: i64, preset: i64, slot: i64) -> Pb {
        Pb::default().uint(1, 1).uint(2, preset).uint(7, region).uint(8, 3).uint(9, 1).uint(10, 22).uint(11, slot)
    }

    /// An invite as the official apps make it: the group's rooms, the primary one first, with their module_settings.
    fn invite(rooms: &[&str], lora: &[u8]) -> String {
        let set = rooms.iter().fold(Pb::default(), |s, r| s.msg(1, Pb::default().bytes(2, &[7; 32]).str(3, r).msg(7, Pb::default())));
        invite_link(&set.bytes(2, lora).build())
    }

    fn check(link: &str, own: &[u8], primary: &str) -> Option<Mismatch> {
        let (lora, name) = invite_radio(link)?;
        mismatch((&lora, &name), own, primary, "")
    }

    /// Switching puts the node where the group is, and changes nothing else.
    fn switched(link: &str, own: &[u8], primary: &str) -> Msg {
        let Some(Mismatch::Radio { theirs, change, .. }) = check(link, own, primary) else { panic!("no switch offered") };
        let own = [own, &change].concat();
        let now = Msg::parse(&own).unwrap();
        assert!(Radio::new(&now, primary, "").unwrap().hears(&theirs));
        assert_eq!(check(link, &own, primary), None);
        assert_eq!((now.long(7), now.long(8), now.long(9), now.long(10)), (1, 3, 1, 22));
        now
    }

    /// Slots and frequencies from the firmware's own formula (RadioInterface.cpp, 2.7.26 for `old` and 2.8.4).
    #[test]
    fn frequencies() {
        for (region, preset, name, slot, old, want, mhz) in FIRMWARE {
            let r = Radio::new(&Msg::parse(&lora(*region, *preset, *slot).build()).unwrap(), name, if *old { "2.7.26.54e0d8d" } else { "2.8.4" }).unwrap();
            assert_eq!(r.slot, *want, "{region} {preset} {name:?} {slot} {old}");
            assert!((r.mhz - mhz).abs() < 0.001, "{region} {preset} {name:?}: {} for {mhz}", r.mhz);
        }
    }

    #[test]
    fn who_hears_whom() {
        let us = lora(1, 0, 0).build();
        // The same settings, however they're said: the public room, no region, the slot written out.
        assert_eq!(check(&invite(&[""], &us), &us, ""), None);
        assert_eq!(check(&invite(&["", "Hiking"], &lora(0, 0, 0).build()), &us, ""), None);
        assert_eq!(check(&invite(&["Berlin"], &lora(1, 0, 20).build()), &us, ""), None);
        assert_eq!(check("https://meshtastic.org/e/#CgMSAQESBggBQANIAQ", &us, ""), None);
        // another preset: the public room's name follows it, so no slot is needed
        let now = switched(&invite(&[""], &lora(1, 4, 0).build()), &us, "");
        assert_eq!((now.long(2), now.long(11)), (4, 0));
        // another slot
        assert_eq!(switched(&invite(&[""], &lora(1, 0, 7).build()), &us, "").long(11), 7);
        // slot 0 and a primary room of its own, which this node adds as a side room: it needs the slot
        let now = switched(&invite(&["Berlin"], &us), &us, "");
        assert_eq!(now.long(11), Radio::new(&Msg::parse(&us).unwrap(), "Berlin", "").unwrap().slot);
        assert_eq!(check(&invite(&["Berlin"], &us), &us, "Berlin"), None);
        // back to the public frequency from a slot and an exact frequency
        let own = lora(1, 0, 7).fixed32(14, 915.5f32.to_bits() as i64).build();
        let now = switched(&invite(&[""], &us), &own, "");
        assert_eq!((now.long(11), now.float(14)), (0, Some(0.0)));
        // no radio settings, or rooms only
        assert_eq!(check(&invite(&["Berlin"], &[]), &us, ""), None);
        assert_eq!(invite_radio(&invite_link(&Pb::default().msg(1, Pb::default().str(3, "Berlin")).build())), None);
        let link = invite(&["Berlin"], &lora(1, 4, 0).build());
        assert_eq!(invite_radio(&link.replace("/e/#", "/e/?add=true#")), None);
        assert_eq!(invite_radio(&format!("{link}?add=true")), None);
        assert_eq!(crate::proto::invite_rooms(&format!("{link}?add=true")).len(), 1);
    }

    #[test]
    fn exact_and_custom() {
        let us = lora(1, 0, 0).build();
        let exact = |mhz: f32| invite(&[""], &lora(1, 0, 0).fixed32(14, mhz.to_bits() as i64).build());
        assert_eq!(check(&exact(906.875), &us, ""), None); // the public slot's frequency
        assert_eq!(switched(&exact(915.5), &us, "").float(14), Some(915.5));
        assert!(matches!(check(&exact(433.5), &us, ""), Some(Mismatch::Radio { theirs, .. }) if !theirs.in_band));
        for junk in [f32::NAN, f32::INFINITY, -1.0, 5000.0] { assert_eq!(check(&exact(junk), &us, ""), None); }
        let custom = Pb::default().uint(3, 125).uint(4, 9).uint(5, 8).uint(7, 1).uint(8, 3).uint(9, 1).uint(10, 22).uint(11, 30).build();
        let now = switched(&invite(&["Berlin"], &custom), &us, "");
        assert_eq!([1, 3, 4, 5, 11].map(|f| now.long(f)), [0, 125, 9, 8, 30]);
        let odd = Pb::default().uint(2, -1).uint(3, 250).uint(4, 300).uint(5, 9000).uint(7, 1).uint(11, 30); // nothing odd gets to the node
        assert_eq!([1, 2, 3, 4, 5].map(|f| switched(&invite(&["Berlin"], &odd.clone().build()), &us, "").long(f)), [0, 0, 250, 11, 5]);
        assert_eq!(switched(&invite(&["Berlin"], &Pb::default().uint(4, 9).uint(7, 1).build()), &us, "").long(3), 250); // unset: 250 kHz
        assert_eq!(switched(&invite(&[""], &us), &custom, "").long(1), 1); // and back
        for bad in [lora(1, 2, 0), lora(1, 99, 0), lora(1, -1, 0), lora(1, 10, 0), lora(1, 13, 0), Pb::default().uint(7, 1).uint(3, 100), Pb::default().uint(7, 1).uint(3, 800), Pb::default().uint(7, 1).uint(3, -5)] {
            assert_eq!(check(&invite(&[""], &bad.build()), &us, ""), None);
        }
    }

    #[test]
    fn regions() {
        let us = lora(1, 0, 0).build();
        assert_eq!(check(&invite(&[""], &lora(3, 0, 0).build()), &us, ""), Some(Mismatch::Region(3)));
        assert_eq!(check(&invite(&[""], &lora(99, 0, 0).build()), &us, ""), Some(Mismatch::Region(99))); // one this app doesn't know
        assert_eq!(check(&invite(&[""], &lora(8, 0, 0).build()), &lora(12, 0, 0).build(), ""), None); // Taiwan and Thailand share a band
        assert_eq!(check(&invite(&[""], &us), &lora(0, 0, 0).build(), ""), None); // this node has no region yet
    }

    #[test]
    fn old_firmware() {
        let us = lora(1, 0, 0).build();
        let on = |preset: i64, firmware: &str| { let (l, n) = invite_radio(&invite(&[""], &lora(1, preset, 0).build())).unwrap(); mismatch((&l, &n), &us, "", firmware) };
        for (preset, firmware) in [(9, "2.7.15.567b8ea"), (16, "2.7.26.54e0d8d")] { assert!(matches!(on(preset, firmware), Some(Mismatch::Firmware(r)) if r.preset == Some(preset))); }
        for (preset, firmware) in [(8, "2.7.15.567b8ea"), (9, "2.7.17.9058cce"), (16, "2.8.0.7239fe8"), (16, "")] { assert!(matches!(on(preset, firmware), Some(Mismatch::Radio { .. }))); }
        // custom settings too: 41.7 kHz, SF5
        let custom = |khz: i64, sf: i64, firmware: &str| {
            let (l, n) = invite_radio(&invite(&["Berlin"], &Pb::default().uint(3, khz).uint(4, sf).uint(7, 1).build())).unwrap();
            matches!(mismatch((&l, &n), &us, "", firmware), Some(Mismatch::Firmware(_)))
        };
        assert_eq!([custom(42, 9, "2.7.26"), custom(42, 9, "2.8.0"), custom(125, 5, "2.7.22"), custom(125, 5, "2.7.23"), custom(31, 9, "2.7.15")], [true, false, true, false, false]);
        // a slot past the band's last one: 52 slots of 500 kHz
        let slot = |firmware: &str| Radio::new(&Msg::parse(&lora(1, 8, 100).build()).unwrap(), "", firmware).unwrap().slot;
        assert_eq!((slot("2.7.26.54e0d8d"), slot("2.8.4.518d1da")), (48, 50));
    }

    /// Mesh+ shares one room, often a side one: its name mustn't be taken for the primary room's.
    #[test]
    fn own_invites() {
        let (us, side) = (lora(1, 0, 0).build(), Pb::default().bytes(2, &[7; 32]).str(3, "Hiking").build());
        let link = |lora: &[u8]| invite_link(&Pb::default().bytes(1, &side).bytes(2, lora).build());
        assert_eq!(check(&link(&us), &us, ""), None); // up to 0.8.18
        assert_eq!(check(&link(&with_slot(&us, "", "")), &us, ""), None);
        let berlin = Radio::new(&Msg::parse(&us).unwrap(), "Berlin", "").unwrap();
        assert_eq!(switched(&link(&with_slot(&us, "Berlin", "")), &us, "").long(11), berlin.slot);
        let exact = lora(1, 0, 0).fixed32(14, 915.5f32.to_bits() as i64).build();
        assert_eq!(with_slot(&exact, "", ""), exact);
    }

    const FIRMWARE: &[(i64, i64, &str, i64, bool, i64, f64)] = &[
        (1, 0, "", 0, false, 20, 906.875),
        (1, 0, "Hiking", 0, false, 48, 913.875),
        (1, 0, "Привет", 0, false, 96, 925.875),
        (1, 8, "", 0, false, 50, 926.75),
        (1, 0, "", 7, false, 7, 903.625),
        (3, 0, "Hiking", 0, false, 1, 869.525),
        (3, 7, "Hiking", 0, false, 2, 869.5875),
        (6, 1, "", 0, false, 27, 918.3125),
        (9, 0, "Berlin", 0, false, 2, 869.075),
        (13, 0, "", 0, false, 26, 2420.7188),
        (13, 0, "", 0, true, 6, 2404.4688),
        (14, 0, "Hiking", 0, false, 1, 433.125),
        (14, 0, "Hiking", 0, true, 4, 433.875),
        (22, 4, "", 0, false, 6, 434.425),
        (22, 4, "", 0, true, 1, 433.175),
        (27, 14, "", 0, false, 26, 144.51),
        (29, 10, "", 0, false, 2, 866.2999),
        (32, 13, "", 0, false, 1, 869.4417),
        (35, 13, "Hiking", 0, false, 137, 433.65),
    ];
}
