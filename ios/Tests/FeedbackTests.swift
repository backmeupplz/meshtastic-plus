import XCTest
@testable import MeshPlus

/// Same email as the Android app's FeedbackTest.
final class FeedbackTests: XCTestCase {
    func testSameEmailAsTheAndroidApp() {
        let m = FeedbackMail(platform: "iPhone", version: "0.8.16", build: "34", os: "iOS 27.0", device: "iPhone18,2", language: "en-US")
        XCTAssertEqual(m.subject, "Mesh+ feedback (iPhone 0.8.16)")
        XCTAssertEqual(m.body, "\n\n--\nApp: Mesh+ iPhone 0.8.16 (34)\nSystem: iOS 27.0\nDevice: iPhone18,2\nLanguage: en-US\n")
        XCTAssertEqual(m.url.absoluteString,
                       "mailto:support@borodutch.com?subject=Mesh%2B%20feedback%20%28iPhone%200.8.16%29"
                       + "&body=%0D%0A%0D%0A--%0D%0AApp%3A%20Mesh%2B%20iPhone%200.8.16%20%2834%29%0D%0ASystem%3A%20iOS%2027.0"
                       + "%0D%0ADevice%3A%20iPhone18%2C2%0D%0ALanguage%3A%20en-US%0D%0A")
        XCTAssertEqual(m.text, "To: support@borodutch.com\nSubject: Mesh+ feedback (iPhone 0.8.16)\n\nApp: Mesh+ iPhone 0.8.16 (34)\nSystem: iOS 27.0\nDevice: iPhone18,2\nLanguage: en-US\n")
    }

    func testEncodesEverythingButUnreserved() {
        XCTAssertEqual(FeedbackMail.encode("a-Z_0.~+ &=?#é"), "a-Z_0.~%2B%20%26%3D%3F%23%C3%A9")
    }
}
