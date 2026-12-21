import XCTest

/// A tapped notification carries two opaque IDs. These launches enroll the sample workspace with its in-memory broker
/// (`-MuPushFixture`), then deliver the tap named by `-MuPushTap`; the app resolves it through the broker and opens the
/// exact live session, or keeps the target and says why.
final class PushTapUITests: XCTestCase {
    private func launch(tap: String) -> XCUIApplication {
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launchArguments += ["-MuPushFixture", "-MuPushTap", tap]
        app.launch()
        return app
    }

    func testTapOpensTheSessionTheEventResolvesTo() {
        let app = launch(tap: "orders")
        let progress = app.buttons["todoProgress"]
        XCTAssertTrue(progress.waitForExistence(timeout: 40), "the resolved session did not open")
        shot("60-push-tap-opened-session")
    }

    func testUnreachableBrokerKeepsTheTapAndRetryOpensIt() {
        let app = launch(tap: "flaky")
        let alert = app.alerts["Cannot open notification"]
        XCTAssertTrue(alert.waitForExistence(timeout: 40), "the failed resolve was not reported")
        XCTAssertTrue(alert.staticTexts["Couldn’t load this notification from Sample workspace. Check your network and try again."].exists)
        XCTAssertFalse(app.buttons["todoProgress"].exists, "the session opened without a resolved target")
        shot("61-push-tap-unreachable-retry")
        alert.buttons["Retry"].tap()
        XCTAssertTrue(app.buttons["todoProgress"].waitForExistence(timeout: 40), "Retry did not open the retained target")
        shot("62-push-tap-retry-opened")
    }

    func testDismissingAFailedTapDropsIt() {
        let app = launch(tap: "flaky")
        let alert = app.alerts["Cannot open notification"]
        XCTAssertTrue(alert.waitForExistence(timeout: 40))
        alert.buttons["Dismiss"].tap()
        XCTAssertTrue(alert.waitForNonExistence(timeout: 10))
        XCTAssertFalse(app.buttons["todoProgress"].exists)
        shot("63-push-tap-dismissed")
    }

    func testAnEndedSessionIsReportedAndTheListStaysUsable() {
        let app = launch(tap: "gone")
        let alert = app.alerts["Cannot open session"]
        XCTAssertTrue(alert.waitForExistence(timeout: 40), "a session that is not running was not reported")
        XCTAssertTrue(alert.staticTexts["That session is no longer running."].exists)
        shot("64-push-tap-session-not-running")
        alert.buttons["OK"].tap()
        XCTAssertTrue(app.cells["agent-orders-pagination"].waitForExistence(timeout: 10), "the live list is not shown")
    }

    private func shot(_ name: String) {
        let screenshot = XCUIScreen.main.screenshot()
        let dir = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("build/uitest/screenshots")
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        try? screenshot.pngRepresentation.write(to: dir.appendingPathComponent("\(name).png"))
        let attachment = XCTAttachment(screenshot: screenshot)
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
    }
}
