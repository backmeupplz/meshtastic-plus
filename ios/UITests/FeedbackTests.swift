import XCTest

/// *Send feedback* on the terms, connect and main screens (and the sidebar's foot on regular widths). `-uitest` never
/// opens the mail app, so each tap ends in the copied-details toast; FeedbackTests (unit) pins the email itself.
final class FeedbackUITests: XCTestCase {
    private let app = XCUIApplication()
    private let toast = "No email app found. Copied the details for support@borodutch.com."

    private func shot(_ name: String) {
        let a = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        a.name = name
        a.lifetime = .keepAlways
        add(a)
    }

    private func tapAndSeeToast(_ e: XCUIElement, _ name: String) {
        XCTAssert(e.waitForExistence(timeout: 10), name)
        e.tap()
        XCTAssert(app.staticTexts[toast].waitForExistence(timeout: 5), name)
        shot(name)
        XCTAssert(app.staticTexts[toast].waitForNonExistence(timeout: 8), name)
    }

    func testFeedbackEverywhere() {
        continueAfterFailure = false
        app.launchArguments = ["-uitest"]
        app.launch()
        tapAndSeeToast(app.buttons["Send feedback"], "terms")
        app.buttons["Agree"].tap()
        tapAndSeeToast(app.buttons["Send feedback"], "connect")
        app.buttons["No radio yet? Try the demo"].tap()
        XCTAssert(app.staticTexts["Hiking"].waitForExistence(timeout: 15))
        tapAndSeeToast(app.buttons["toolbarFeedback"], "toolbar")
        if app.segmentedControls.firstMatch.exists { // regular width: the sidebar's foot too
            tapAndSeeToast(app.buttons["sidebarFeedback"], "sidebar")
        }
        app.buttons["Settings"].firstMatch.tap()
        tapAndSeeToast(app.collectionViews.buttons["Send feedback"], "settings")
    }
}
