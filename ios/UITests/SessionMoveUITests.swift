import XCTest

/// Moves a sample session to the in-memory staging host through this device, the way two saved SSH connections move.
final class SessionMoveUITests: XCTestCase {
    private var app: XCUIApplication!

    override func setUp() {
        continueAfterFailure = false
        app = XCUIApplication()
        app.launchArguments = ["-MuSampleAgent", "history-audit"]
        app.launch()
        XCTAssertTrue(app.textViews["input"].waitForExistence(timeout: 20))
    }

    func testMovesAnIdleSessionToAnotherHostAndOpensItThere() {
        runMove()
        shot("move-1-choose")
        stagingRow.tap()
        let confirm = app.alerts["Move to Sample staging host?"]
        XCTAssertTrue(confirm.waitForExistence(timeout: 10))
        XCTAssertTrue(confirm.staticTexts.element(boundBy: 1).label.contains("hosts never connect to each other"))
        shot("move-2-confirm")
        confirm.buttons["Move Session"].tap()
        let done = app.alerts["Moved to Sample staging host"]
        XCTAssertTrue(done.waitForExistence(timeout: 20))
        XCTAssertTrue(done.staticTexts.element(boundBy: 1).label.contains("source copy is archived"))
        shot("move-3-moved")
        done.buttons["Open on Sample staging host"].tap()
        XCTAssertTrue(app.textViews["input"].waitForExistence(timeout: 20))
        shot("move-4-opened-on-destination")
    }

    func testAFailedMoveSaysTheSessionIsRunningAgainAtTheSource() {
        let input = app.textViews["input"]
        input.tap()
        input.typeText("/rename unmovable")
        app.buttons["send"].tap()
        let title = app.buttons.matching(NSPredicate(format: "label CONTAINS 'unmovable'")).firstMatch
        XCTAssertTrue(title.waitForExistence(timeout: 10))
        runMove()
        stagingRow.tap()
        app.alerts["Move to Sample staging host?"].buttons["Move Session"].tap()
        let failed = app.alerts["Move Failed"]
        XCTAssertTrue(failed.waitForExistence(timeout: 20))
        let message = failed.staticTexts.element(boundBy: 1).label
        XCTAssertTrue(message.contains("running again on the source"), message)
        shot("move-5-failed-source-kept")
        failed.buttons["OK"].tap()
    }

    private func runMove() {
        let input = app.textViews["input"]
        input.tap()
        input.typeText("/move")
        app.buttons["send"].tap()
        XCTAssertTrue(stagingRow.waitForExistence(timeout: 10))
    }

    private var stagingRow: XCUIElement { app.descendants(matching: .any)["pick-sample-staging"] }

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
