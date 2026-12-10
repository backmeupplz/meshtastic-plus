import XCTest
@testable import MeshPlus

/// Same checks as the Android app's MqttTest.
final class MqttTests: XCTestCase {
    func testWire() throws {
        // CONNECT, client id "a", no login, keepalive 60, clean session (MQTT 3.1.1 spec layout).
        XCTAssertEqual(MqttWire.connect("a", "", "", keepAlive: 60), [0x10, 13, 0, 4] + Array("MQTT".utf8) + [4, 2, 0, 60, 0, 1] + Array("a".utf8))
        XCTAssertEqual(MqttWire.connect("a", "u", "p", keepAlive: 60)[9], 0xC2) // username + password + clean session flags
        XCTAssertEqual(MqttWire.connect("a", "", "p", keepAlive: 60)[9], 0xC2) // a password alone still sends a (blank) username
        // Remaining length over 127 takes two bytes.
        XCTAssertEqual(Array(MqttWire.packet(0x30, [UInt8](repeating: 0, count: 200)).prefix(3)), [0x30, 0xC8, 1])
        // A PUBLISH we send parses back into the same topic, payload and retain flag.
        let pub = MqttWire.publish("msh/RU/2/e/LongFast/!bd05ca66", [1, 2, 3], retain: true)
        let (topic, payload, retain) = try XCTUnwrap(MqttWire.parsePublish(pub[0] & 15, Array(pub[2...])))
        XCTAssertEqual(topic, "msh/RU/2/e/LongFast/!bd05ca66")
        XCTAssertEqual(payload, [1, 2, 3])
        XCTAssertTrue(retain)
        XCTAssertNil(MqttWire.parsePublish(0, [0, 9, 1])) // truncated: no crash
        // SUBSCRIBE: packet id 1, each topic with QoS 0.
        XCTAssertEqual(MqttWire.subscribe(1, ["t"]), [0x82, 6, 0, 1, 0, 1, UInt8(ascii: "t"), 0])
    }

    func testDownlinkQueue() {
        // Past 200 waiting, the oldest goes; nothing is dropped below that.
        var q: [Int] = []
        for i in 1...250 { MqttWire.push(&q, i) }
        XCTAssertEqual(q.count, 200)
        XCTAssertEqual(q.first, 51)
        XCTAssertEqual(q.last, 250)
    }

    func testProxyAfterEdit() {
        // Edits as the settings screen makes them (an edit equal to the saved value goes), then the rule.
        func edits(_ hw: String, _ saved: [String: Int64], _ steps: (String, Int64)...) -> [String: SettingValue] {
            var e: [String: SettingValue] = [:], auto = false
            for (k, v) in steps {
                e[k] = v == saved[k] ?? 0 ? nil : .int(v)
                auto = proxyAfterEdit(&e, k, hasWifi: hw.contains("wifi"), hasEthernet: hw.contains("eth"), auto: auto) { saved["\($0)/\($1)"] ?? 0 }
            }
            return e
        }
        // Wi-Fi switched off: switching MQTT on turns it on, on screen; the user can switch it off again.
        XCTAssertEqual(edits("wifi", [:], ("101/1", 1)), ["101/1": .int(1), "101/9": .int(1)])
        XCTAssertEqual(edits("wifi", [:], ("101/1", 1), ("101/9", 0)), ["101/1": .int(1)])
        // Switching MQTT back off leaves nothing behind.
        XCTAssertEqual(edits("wifi", [:], ("101/1", 1), ("101/1", 0)), [:])
        // Wi-Fi on: not needed, in either order.
        XCTAssertEqual(edits("wifi", [:], ("101/1", 1), ("4/1", 1)), ["101/1": .int(1), "4/1": .int(1)])
        XCTAssertEqual(edits("wifi", [:], ("4/1", 1), ("101/1", 1)), ["101/1": .int(1), "4/1": .int(1)])
        // MQTT on: Wi-Fi switched off turns it on; anything else (role, the Wi-Fi name) leaves the user's pick alone.
        let on: [String: Int64] = ["101/1": 1, "4/1": 1]
        XCTAssertEqual(edits("wifi", on, ("4/1", 0)), ["4/1": .int(0), "101/9": .int(1)])
        XCTAssertEqual(edits("wifi", on, ("4/1", 0), ("101/9", 0), ("4/3", 1), ("1/1", 2)), ["4/1": .int(0), "4/3": .int(1), "1/1": .int(2)])
        XCTAssertEqual(edits("eth", ["101/1": 1, "101/9": 1], ("4/6", 1)), ["4/6": .int(1)]) // Ethernet on
        XCTAssertEqual(edits("wifi", ["101/9": 1], ("101/1", 1)), ["101/1": .int(1)]) // already on as saved
        // Back to as saved, nothing left: MQTT off and on again on a node that reaches its server by itself (a Linux
        // host, Wi-Fi setting off), Wi-Fi on and off.
        XCTAssertEqual(edits("wifi", ["101/1": 1], ("101/1", 0), ("101/1", 1)), [:])
        XCTAssertEqual(edits("wifi", ["101/1": 1], ("4/1", 1), ("4/1", 0)), [:])
        XCTAssertEqual(edits("wifi", ["101/1": 1], ("1/1", 2)), ["1/1": .int(2)])
        // The user's own pick stays through later MQTT, Wi-Fi and Ethernet switches that don't need the proxy.
        XCTAssertEqual(edits("wifi", ["101/1": 1], ("101/9", 1), ("4/1", 1)), ["101/9": .int(1), "4/1": .int(1)])
        XCTAssertEqual(edits("wifi", ["101/1": 1, "4/1": 1, "101/9": 1], ("101/9", 0), ("101/1", 0), ("101/1", 1)), ["101/9": .int(0)])
        XCTAssertEqual(edits("eth", ["101/1": 1], ("101/9", 1), ("4/6", 1)), ["101/9": .int(1), "4/6": .int(1)])
        // A node that can't network: on with MQTT, even after a saved state the firmware refuses; a role edit doesn't touch it.
        XCTAssertEqual(edits("", [:], ("101/1", 1)), ["101/1": .int(1), "101/9": .int(1)])
        XCTAssertEqual(edits("", ["101/1": 1], ("101/2", 5)), ["101/2": .int(5), "101/9": .int(1)])
        XCTAssertEqual(edits("", [:], ("101/1", 1), ("1/1", 2)), ["101/1": .int(1), "101/9": .int(1), "1/1": .int(2)])
        XCTAssertEqual(edits("", [:], ("101/1", 1), ("101/1", 0)), [:])
    }
}
