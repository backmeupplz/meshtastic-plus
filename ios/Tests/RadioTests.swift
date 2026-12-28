import XCTest
@testable import MeshPlus

/// Same checks as the desktop app's radio.rs.
final class RadioTests: XCTestCase {
    private func lora(_ region: Int64, _ preset: Int64, _ slot: Int64 = 0) -> Pb {
        Pb().uint(1, 1).uint(2, preset).uint(7, region).uint(8, 3).uint(9, 1).uint(10, 22).uint(11, slot)
    }
    private func bits(_ mhz: Float) -> Int64 { Int64(mhz.bitPattern) }
    private func link(_ set: Pb) -> String { "https://meshtastic.org/e/#" + base64url(set.build) }

    /// An invite as the official apps make it: the group's rooms, the primary one first, with their module_settings.
    private func invite(_ rooms: [String], _ lora: Pb) -> String {
        link(rooms.reduce(Pb()) { $0.msg(1, Pb().bytes(2, Array(repeating: 7, count: 32)).str(3, $1).msg(7, Pb())) }.msg(2, lora))
    }

    private func check(_ link: String, _ own: [UInt8], _ primary: String = "") -> Mismatch? {
        inviteRadio(link).flatMap { mismatch($0, own, primary: primary, firmware: "") }
    }

    /// Switching puts the node where the group is, and changes nothing else.
    private func switched(_ link: String, _ own: [UInt8], _ primary: String = "") throws -> Msg {
        guard case .radio(_, let theirs, let change) = check(link, own, primary) else { struct NoSwitch: Error {}; throw NoSwitch() }
        let now = try XCTUnwrap(Msg(own + change.build))
        XCTAssertTrue(try XCTUnwrap(Radio(now, primary: primary, firmware: "")).hears(theirs))
        XCTAssertNil(check(link, own + change.build, primary))
        XCTAssertEqual([7, 8, 9, 10].map { now.long($0) }, [1, 3, 1, 22])
        return now
    }

    func testFrequencies() throws {
        for (region, preset, name, slot, old, want, mhz) in firmware {
            let r = try XCTUnwrap(Radio(XCTUnwrap(Msg(lora(region, preset, slot).build)), primary: name, firmware: old ? "2.7.26.54e0d8d" : "2.8.4"))
            XCTAssertEqual(r.slot, want, "\(region) \(preset) \(name)")
            XCTAssertEqual(r.mhz, mhz, accuracy: 0.001, "\(region) \(preset) \(name)")
        }
    }

    func testWhoHearsWhom() throws {
        let us = lora(1, 0).build
        // The same settings, however they're said: the public room, no region, the slot written out.
        XCTAssertNil(check(invite([""], lora(1, 0)), us))
        XCTAssertNil(check(invite(["", "Hiking"], lora(0, 0)), us))
        XCTAssertNil(check(invite(["Berlin"], lora(1, 0, 20)), us))
        XCTAssertNil(check("https://meshtastic.org/e/#CgMSAQESBggBQANIAQ", us))
        // another preset: the public room's name follows it, so no slot is needed
        var now = try switched(invite([""], lora(1, 4)), us)
        XCTAssertEqual([now.long(2), now.long(11)], [4, 0])
        // another slot
        XCTAssertEqual(try switched(invite([""], lora(1, 0, 7)), us).long(11), 7)
        // slot 0 and a primary room of its own, which this node adds as a side room: it needs the slot
        XCTAssertEqual(try switched(invite(["Berlin"], lora(1, 0)), us).long(11), Radio(try XCTUnwrap(Msg(us)), primary: "Berlin", firmware: "")?.slot)
        XCTAssertNil(check(invite(["Berlin"], lora(1, 0)), us, "Berlin"))
        // back to the public frequency from a slot and an exact frequency
        now = try switched(invite([""], lora(1, 0)), lora(1, 0, 7).fixed32(14, bits(915.5)).build)
        XCTAssertEqual(now.long(11), 0)
        XCTAssertEqual(now.float(14), 0)
        // no radio settings, or rooms only
        XCTAssertNil(inviteRadio(invite(["Berlin"], Pb())))
        XCTAssertNil(inviteRadio(link(Pb().msg(1, Pb().str(3, "Berlin")))))
        let berlin = invite(["Berlin"], lora(1, 4))
        XCTAssertNil(inviteRadio(berlin.replacingOccurrences(of: "/e/#", with: "/e/?add=true#")))
        XCTAssertNil(inviteRadio(berlin + "?add=true"))
        XCTAssertEqual(inviteRooms(berlin + "?add=true").count, 1)
        XCTAssertEqual(inviteRooms("https://meshtastic.org/e/#CgIKfw").count, 0) // a room that ends too early
    }

    func testExactAndCustom() throws {
        let us = lora(1, 0).build
        func exact(_ mhz: Float) -> String { invite([""], lora(1, 0).fixed32(14, bits(mhz))) }
        XCTAssertNil(check(exact(906.875), us)) // the public slot's frequency
        XCTAssertEqual(try switched(exact(915.5), us).float(14), 915.5)
        guard case .radio(_, let theirs, _) = check(exact(433.5), us) else { return XCTFail() }
        XCTAssertFalse(theirs.inBand)
        for junk in [Float.nan, .infinity, -1, 5000] { XCTAssertNil(check(exact(junk), us)) }
        let custom = Pb().uint(3, 125).uint(4, 9).uint(5, 8).uint(7, 1).uint(8, 3).uint(9, 1).uint(10, 22).uint(11, 30)
        let now = try switched(invite(["Berlin"], custom), us)
        XCTAssertEqual([1, 3, 4, 5, 11].map { now.long($0) }, [0, 125, 9, 8, 30])
        let odd = Pb().uint(2, -1).uint(3, 250).uint(4, 300).uint(5, 9000).uint(7, 1).uint(11, 30) // nothing odd gets to the node
        let fixed = try switched(invite(["Berlin"], odd), us)
        XCTAssertEqual([1, 2, 3, 4, 5].map { fixed.long($0) }, [0, 0, 250, 11, 5])
        XCTAssertEqual(try switched(invite(["Berlin"], Pb().uint(4, 9).uint(7, 1)), us).long(3), 250) // unset: 250 kHz
        XCTAssertEqual(try switched(invite([""], lora(1, 0)), custom.build).long(1), 1) // and back
        for bad in [lora(1, 2), lora(1, 99), lora(1, -1), lora(1, 10), lora(1, 13), Pb().uint(7, 1).uint(3, 100), Pb().uint(7, 1).uint(3, 800),
                    Pb().uint(7, 1).uint(3, -5)] {
            XCTAssertNil(check(invite([""], bad), us))
        }
    }

    func testRegions() {
        let us = lora(1, 0).build
        guard case .region(3) = check(invite([""], lora(3, 0)), us) else { return XCTFail() }
        guard case .region(99) = check(invite([""], lora(99, 0)), us) else { return XCTFail() } // one this app doesn't know
        XCTAssertNil(check(invite([""], lora(8, 0)), lora(12, 0).build)) // Taiwan and Thailand share a band
        XCTAssertNil(check(invite([""], lora(1, 0)), lora(0, 0).build)) // this node has no region yet
    }

    func testOldFirmware() throws {
        let us = lora(1, 0).build
        func on(_ preset: Int64, _ firmware: String) throws -> Mismatch? {
            mismatch(try XCTUnwrap(inviteRadio(invite([""], lora(1, preset)))), us, primary: "", firmware: firmware)
        }
        for (preset, firmware) in [(9, "2.7.15.567b8ea"), (16, "2.7.26.54e0d8d")] as [(Int64, String)] {
            guard case .firmware(let theirs) = try on(preset, firmware) else { return XCTFail(firmware) }
            XCTAssertEqual(theirs.preset, preset)
        }
        for (preset, firmware) in [(8, "2.7.15.567b8ea"), (9, "2.7.17.9058cce"), (16, "2.8.0.7239fe8"), (16, "")] as [(Int64, String)] {
            guard case .radio = try on(preset, firmware) else { return XCTFail(firmware) }
        }
        // custom settings too: 41.7 kHz, SF5
        for (khz, sf, firmware, old) in [(42, 9, "2.7.26", true), (42, 9, "2.8.0", false), (125, 5, "2.7.22", true), (125, 5, "2.7.23", false),
                                         (31, 9, "2.7.15", false)] as [(Int64, Int64, String, Bool)] {
            let link = invite(["Berlin"], Pb().uint(3, khz).uint(4, sf).uint(7, 1))
            let m = mismatch(try XCTUnwrap(inviteRadio(link)), us, primary: "", firmware: firmware)
            if case .firmware = m { XCTAssertTrue(old, firmware) } else { XCTAssertFalse(old, firmware) }
        }
        // a slot past the band's last one: 52 slots of 500 kHz
        let past = try XCTUnwrap(Msg(lora(1, 8, 100).build))
        XCTAssertEqual(Radio(past, primary: "", firmware: "2.7.26.54e0d8d")?.slot, 48)
        XCTAssertEqual(Radio(past, primary: "", firmware: "2.8.4.518d1da")?.slot, 50)
    }

    /// Mesh+ shares one room, often a side one: its name mustn't be taken for the primary room's.
    func testOwnInvites() throws {
        let us = lora(1, 0).build
        func own(_ lora: [UInt8]) -> String { link(Pb().msg(1, Pb().bytes(2, Array(repeating: 7, count: 32)).str(3, "Hiking")).bytes(2, lora)) }
        XCTAssertNil(check(own(us), us)) // up to 0.8.18
        XCTAssertNil(check(own(withSlot(us, primary: "", firmware: "")), us))
        XCTAssertEqual(try switched(own(withSlot(us, primary: "Berlin", firmware: "")), us).long(11), Radio(try XCTUnwrap(Msg(us)), primary: "Berlin", firmware: "")?.slot)
        let exact = lora(1, 0).fixed32(14, bits(915.5)).build
        XCTAssertEqual(withSlot(exact, primary: "", firmware: ""), exact)
    }

    /// Region, preset, primary room, slot set, firmware before 2.8 → slot and frequency, from the firmware's own formula
    /// (RadioInterface.cpp, 2.7.26 and 2.8.4).
    private let firmware: [(Int64, Int64, String, Int64, Bool, Int64, Double)] = [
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
    ]
}
