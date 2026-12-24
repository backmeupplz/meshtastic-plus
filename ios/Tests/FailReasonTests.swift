import XCTest
@testable import MeshPlus

/// Same checks as the Android app's FailReasonTest.
final class FailReasonTests: XCTestCase {
    private func after(_ error: Int, peer: Int64 = 0, was: String = "…", by: Int64 = 2, txOff: Bool = false) -> String {
        var m = Message(id: 1, name: "", text: "hi", time: 0, mine: true, status: was, peer: peer)
        m.answered(error, by: by, txOff: txOff)
        return "\(m.status)\(m.error ?? 0)"
    }

    func testAnswers() {
        // Only the recipient's own node can say a DM got there; 2 is our node, reporting a relay.
        XCTAssertEqual(after(0, peer: 7), "✓0")
        XCTAssertEqual(after(0, peer: 7, by: 7), "✓✓0")
        XCTAssertEqual(after(0, peer: 7, was: "✓", by: 7), "✓✓0")
        XCTAssertEqual(after(0, peer: 7, was: "✓✓"), "✓✓0")
        XCTAssertEqual(after(5, peer: 7, was: "✓✓"), "✓✓0")
        XCTAssertEqual(after(0, by: 7), "✓0")
        XCTAssertEqual(after(5, peer: 7), "✗5")
        XCTAssertEqual(after(5, peer: 7, txOff: true), "✗\(TX_OFF)")
        XCTAssertEqual(after(34, txOff: true), "✗\(TX_OFF)")
        XCTAssertEqual(after(9, peer: 7, txOff: true), "✗9")
        // A relayed room message stays relayed; a DM a relay confirmed can still be refused by the recipient's node.
        XCTAssertEqual(after(5, was: "✓"), "✓0")
        XCTAssertEqual(after(35, peer: 7, was: "✓"), "✗35")
    }

    func testReasons() {
        XCTAssertNil(failReason(nil, dm: true))
        XCTAssertNotEqual(failReason(5, dm: true), failReason(5, dm: false))
        XCTAssertTrue(failReason(99, dm: true)!.contains("99"))
    }

    /// History saved before reasons were kept must still load.
    func testOldHistoryLoads() throws {
        let old = #"[{"id":1,"name":"a","text":"hi","time":1,"mine":true,"status":"✗","from":2,"channel":0,"peer":7,"me":2}]"#
        XCTAssertNil(try JSONDecoder().decode([Message].self, from: Data(old.utf8))[0].error)
    }
}
