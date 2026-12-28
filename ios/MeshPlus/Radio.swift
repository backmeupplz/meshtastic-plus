import Foundation

// Which frequency, bandwidth and spreading factor a node's LoRa settings put it on, worked out as the firmware does
// (RadioInterface.cpp), and whether an invite's radio settings would let two nodes hear each other. A port of the
// desktop app's radio.rs.

/// Config.LoRaConfig.ModemPreset → the firmware's name for it (it names the unnamed primary room, so it picks its frequency
/// and its MQTT topic; none for the retired VERY_LONG_SLOW), bandwidth in kHz and spreading factor.
let PRESETS: [(name: String, khz: Double, sf: Int64)] = [
    ("LongFast", 250, 11), ("LongSlow", 125, 12), ("", 0, 0), ("MediumSlow", 250, 10), ("MediumFast", 250, 9), ("ShortSlow", 250, 8),
    ("ShortFast", 250, 7), ("LongMod", 125, 11), ("ShortTurbo", 500, 7), ("LongTurbo", 500, 11), ("LiteFast", 125, 9), ("LiteSlow", 125, 10),
    ("NarrowFast", 62.5, 7), ("NarrowSlow", 62.5, 8), ("TinyFast", 15.6, 7), ("TinySlow", 15.6, 8), ("MediumTurbo", 500, 9),
]
private let LORA_24: Int64 = 13

/// A region's band in MHz, the gap between its slots, the padding on both sides of each, and the slot it uses whatever the
/// primary room is called (0 = the name picks it).
private struct Band {
    let start: Double, end: Double
    var gap = 0.0, padding = 0.0, usual: Int64 = 0
}

private let BANDS: [Int64: Band] = [
    1: Band(start: 902, end: 928), 2: Band(start: 433, end: 434), 3: Band(start: 869.4, end: 869.65), 4: Band(start: 470, end: 510),
    5: Band(start: 920.5, end: 923.5), 6: Band(start: 915, end: 928), 7: Band(start: 920, end: 923), 8: Band(start: 920, end: 925),
    9: Band(start: 868.7, end: 869.2), 10: Band(start: 865, end: 867), 11: Band(start: 864, end: 868), 12: Band(start: 920, end: 925),
    LORA_24: Band(start: 2400, end: 2483.5), 14: Band(start: 433, end: 434.7), 15: Band(start: 868, end: 868.6), 16: Band(start: 433, end: 435),
    17: Band(start: 919, end: 924), 18: Band(start: 917, end: 925), 19: Band(start: 433, end: 434.7), 20: Band(start: 868, end: 869.4),
    21: Band(start: 915, end: 918), 22: Band(start: 433.05, end: 434.79), 23: Band(start: 433.075, end: 434.775), 24: Band(start: 863, end: 868),
    25: Band(start: 865, end: 868), 26: Band(start: 902, end: 907.5),
    27: Band(start: 144, end: 146, padding: 0.0022, usual: 26), 28: Band(start: 144, end: 148, padding: 0.0022, usual: 51),
    29: Band(start: 865.6, end: 867.6, gap: 0.4, padding: 0.0375), 32: Band(start: 869.4, end: 869.65, padding: 0.0104, usual: 1),
    33: Band(start: 144, end: 148, padding: 0.0022, usual: 33), 34: Band(start: 430, end: 440, padding: 0.01875, usual: 37),
    35: Band(start: 420, end: 450, padding: 0.01875, usual: 137), 36: Band(start: 430, end: 450, padding: 0.01875, usual: 37),
    37: Band(start: 220, end: 225, padding: 0.01875, usual: 37),
]

/// LoRaConfig.bandwidth in kHz: the ones radios have, below 1 GHz and on 2.4 GHz.
private let BANDWIDTHS: [Int64: Double] = [0: 250, 8: 7.8, 10: 10.4, 16: 15.6, 21: 20.8, 31: 31.25, 42: 41.7, 62: 62.5, 125: 125, 250: 250, 500: 500]
private let WIDE_BANDWIDTHS: [Int64: Double] = [200: 203.125, 400: 406.25, 800: 812.5, 1600: 1625]

/// Whether the region has this preset. Firmware 2.8 replaces any other, and may even change the region for it.
private func fits(_ region: Int64, _ preset: Int64) -> Bool {
    let ofRegion = switch region { case 29: 1; case 32, 34...37: 2; case 27, 28, 33: 3; default: 0 }
    let ofPreset = switch preset { case 10, 11: 1; case 12, 13: 2; case 14, 15: 3; default: 0 }
    return ofRegion == ofPreset
}

/// `firmware` (a version, "" when not known) is `version` or later.
private func since(_ version: String, _ firmware: String) -> Bool { firmware.isEmpty || !isNewer(version, firmware) }

/// What a radio in this region can tune to, in MHz: the firmware takes any number, and the radio fails on a wrong one.
func tunable(_ region: Int64) -> ClosedRange<Float> { region == LORA_24 ? 2400...2500 : 137...1020 }

/// What a node's radio is tuned to.
struct Radio: Equatable {
    let preset: Int64? // nil: custom settings
    let khz: Double, sf: Int64
    let slot: Int64 // 0: on an exact frequency instead of a slot
    let mhz: Double
    let inBand: Bool // an exact frequency can be outside the region's band

    /// `lora` is a LoRaConfig, `primary` the primary room's name. `firmware` is this node's, for an invite too, which doesn't
    /// say the sender's: before 2.8 some bands had fewer slots. Nil for settings no radio has, or a region that isn't set.
    init?(_ lora: Msg, primary: String, firmware: String) {
        let old = !since("2.8.0", firmware)
        let region = lora.long(7)
        guard let band = BANDS[region] else { return nil }
        let name: String
        if lora.long(1) == 1 {
            let p = lora.long(2)
            guard p >= 0, p < PRESETS.count, !PRESETS[Int(p)].name.isEmpty, fits(region, p) else { return nil }
            preset = p
            name = PRESETS[Int(p)].name
            khz = PRESETS[Int(p)].khz * (region == LORA_24 ? 3.25 : 1)
            sf = PRESETS[Int(p)].sf
        } else {
            guard let width = (region == LORA_24 ? WIDE_BANDWIDTHS : BANDWIDTHS)[lora.long(3)] else { return nil }
            preset = nil
            name = "Custom"
            khz = width
            sf = (5...12).contains(lora.long(4)) ? lora.long(4) : 11
        }
        guard khz / 1000 <= band.end - band.start + 1e-6 else { return nil }
        if let exact = lora.float(14), exact != 0 {
            guard tunable(region).contains(exact) else { return nil } // an invite can carry anything
            slot = 0
            mhz = Double(exact)
            inBand = (band.start...band.end).contains(mhz)
            return
        }
        let width = band.gap + band.padding * 2 + khz / 1000
        let count = (band.end - band.start + band.gap) / width
        let slots = max(1, Int64(old ? (count + 1e-4).rounded(.down) : count.rounded()))
        let set = old && lora.long(11) > 0 ? (lora.long(11) - 1) % slots + 1 : lora.long(11) // 2.8 ignores one past the last
        if (1...slots).contains(set) { slot = set }
        else if (1...slots).contains(band.usual) { slot = band.usual }
        else { slot = Int64((primary.isEmpty ? name : primary).utf8.reduce(UInt32(5381)) { $0 &* 33 &+ UInt32($1) }) % slots + 1 }
        mhz = band.start + khz / 2000 + band.padding + Double(slot - 1) * width
        inBand = true
    }

    /// The first firmware that can run these settings, "" for any.
    fileprivate var needs: String {
        if (preset ?? 0) >= 10 || khz < 62 && khz != 31.25 { return "2.8.0" }
        return sf < 7 ? "2.7.23" : preset == 9 ? "2.7.17" : ""
    }

    /// Coding rate doesn't matter (each message says its own), nor does the frequency offset (it corrects a node's crystal).
    func hears(_ other: Radio) -> Bool { khz == other.khz && sf == other.sf && abs(mhz - other.mhz) < 0.005 }
}

/// Why the node won't hear the group it was invited to.
enum Mismatch {
    /// The group is in another region (its code). Only the user can tell which region is legal where they are.
    case region(Int64)
    /// The group's settings need a later firmware than this node's.
    case firmware(Radio)
    /// `change`: the LoRaConfig fields that put this node on the group's frequency and preset.
    case radio(mine: Radio, theirs: Radio, change: Pb)
}

/// Compares an invite's LoRaConfig and primary room name (`inviteRadio`) with this node's. Nil when they'd hear each other,
/// or it can't tell.
func mismatch(_ invite: (lora: [UInt8], primary: String), _ lora: [UInt8], primary: String, firmware: String) -> Mismatch? {
    guard let own = Msg(lora), let mine = Radio(own, primary: primary, firmware: firmware), var group = Msg(invite.lora) else { return nil }
    if group.long(7) == 0 { group = Msg(invite.lora + Pb().uint(7, own.long(7)).build) ?? group } // sent without a region
    let theirs = Radio(group, primary: invite.primary, firmware: firmware)
    let old = theirs.map { !since($0.needs, firmware) } ?? false
    if let theirs, !old, theirs.hears(mine) { return nil }
    if group.long(7) != own.long(7) { return .region(group.long(7)) }
    guard let theirs else { return nil }
    if old { return .firmware(theirs) }
    let coding = (5...8).contains(group.long(5)) ? group.long(5) : 5
    var change = theirs.preset.map { Pb().set(1, 1).set(2, $0) } ?? Pb().set(1, 0).set(3, group.long(3) == 0 ? 250 : group.long(3)).set(4, theirs.sf).set(5, coding)
    change = change.set(11, 0).fixed32(14, theirs.slot == 0 ? group.long(14) : 0)
    // This node keeps its own primary room, whose name may pick another slot than the group's: then the slot is set.
    if let usual = Msg(lora + change.build).flatMap({ Radio($0, primary: primary, firmware: firmware) }), !usual.hears(theirs) { change = change.set(11, theirs.slot) }
    return .radio(mine: mine, theirs: theirs, change: change)
}

/// `lora` with the slot this node is on written out, for an invite to a room whose name wouldn't lead there.
func withSlot(_ lora: [UInt8], primary: String, firmware: String) -> [UInt8] {
    lora + Pb().uint(11, Msg(lora).flatMap { Radio($0, primary: primary, firmware: firmware) }?.slot ?? 0).build
}
