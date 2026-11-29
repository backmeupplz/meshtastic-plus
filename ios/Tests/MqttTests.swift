import XCTest
@testable import MeshPlus

/// Same checks as the Android app's MqttTest.
final class MqttTests: XCTestCase {
    func testWire() throws {
        // CONNECT, client id "a", no login, keepalive 60, clean session (MQTT 3.1.1 spec layout).
        XCTAssertEqual(MqttWire.connect("a", "", "", keepAlive: 60), [0x10, 13, 0, 4] + Array("MQTT".utf8) + [4, 2, 0, 60, 0, 1] + Array("a".utf8))
        XCTAssertEqual(MqttWire.connect("a", "u", "p", keepAlive: 60)[9], 0xC2) // username + password + clean session flags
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
}
