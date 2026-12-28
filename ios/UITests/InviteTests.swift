import XCTest

/// Joins invites on the demo node (US, Long range, fast) for groups it can't hear.
final class InviteTests: XCTestCase {
    private let app = XCUIApplication()

    private func paste(_ invite: String) {
        UIPasteboard.general.string = invite
        app.buttons["New room"].hit()
        let button = app.buttons["Paste"].firstMatch
        XCTAssert(button.waitForExistence(timeout: 5))
        button.hit()
    }

    private func attach(_ name: String) {
        let shot = XCTAttachment(screenshot: app.screen())
        shot.name = name
        shot.lifetime = .keepAlways
        add(shot)
    }

    func testGroupOnOtherRadioSettings() {
        continueAfterFailure = false
        app.launchArguments = ["-uitest"]
        app.launch()
        app.buttons["Agree"].tap()
        app.buttons["No radio yet? Try the demo"].tap()
        XCTAssert(app.staticTexts["Hiking"].waitForExistence(timeout: 15))

        // Room "Berlin", Medium range, fast: declining still joins it, and the invite asks again.
        let berlin = "https://meshtastic.org/e/#CiwSIAcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHGgZCZXJsaW46ABIKCAEQBDgBQANIAQ"
        let ask = app.alerts["Switch to the group's radio settings?"]
        paste(berlin)
        XCTAssert(ask.waitForExistence(timeout: 5))
        XCTAssert(ask.staticTexts.containing(NSPredicate(format: "label CONTAINS 'Medium range, fast (920.375 MHz)' AND label CONTAINS 'Long range, fast (906.875 MHz)'")).firstMatch.exists)
        attach("switch")
        ask.buttons["Don't switch"].hit()
        XCTAssert(app.textFields["Message Berlin"].waitForExistence(timeout: 5) || app.textViews["Message Berlin"].exists)
        app.backToList()
        paste(berlin)
        XCTAssert(ask.waitForExistence(timeout: 5))
        ask.buttons["Switch"].hit()
        XCTAssert(app.textFields["Message Berlin"].waitForExistence(timeout: 5) || app.textViews["Message Berlin"].exists)
        app.backToList()

        // Once the node is back on its new settings, the same invite just opens the room.
        sleep(4)
        paste(berlin)
        XCTAssert(app.textFields["Message Berlin"].waitForExistence(timeout: 5) || app.textViews["Message Berlin"].exists)
        XCTAssertFalse(ask.exists)
        app.backToList()

        // Room "Oslo", Europe: never switched, only said.
        paste("https://meshtastic.org/e/#CioSIAcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHGgRPc2xvOgASCAgBOANAA0gB")
        let other = app.alerts["The group is in another region"]
        XCTAssert(other.waitForExistence(timeout: 5))
        attach("region")
        other.buttons["OK"].hit()
        XCTAssert(app.textFields["Message Oslo"].waitForExistence(timeout: 5) || app.textViews["Message Oslo"].exists)
    }
}
