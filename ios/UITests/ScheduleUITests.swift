import XCTest

final class ScheduleUITests: XCTestCase {
    func testScheduleCreatesEditsPausesResumesAndRemovesASamplePrompt() {
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launchArguments = ["-MuSampleAgent", "release-docs"]
        app.launch()
        let input = app.textViews["input"]
        XCTAssertTrue(input.waitForExistence(timeout: 20))
        input.tap()
        input.typeText("/schedule")
        let send = app.buttons["send"]
        let ready = XCTNSPredicateExpectation(predicate: NSPredicate(format: "enabled == true"), object: send)
        XCTAssertEqual(XCTWaiter.wait(for: [ready], timeout: 10), .completed)
        send.tap()

        let list = app.tables["scheduleList"]
        XCTAssertTrue(list.staticTexts["No scheduled prompts"].waitForExistence(timeout: 10))
        app.buttons["scheduleAdd"].tap()
        let delay = app.textFields["scheduleDelay"]
        let prompt = app.textViews["schedulePrompt"]
        XCTAssertTrue(delay.waitForExistence(timeout: 10))
        delay.tap()
        delay.typeText("30m")
        prompt.tap()
        prompt.typeText("Review the sample notes")
        shot("schedule-create-prompt")
        app.buttons["scheduleSave"].tap()
        let row = list.cells["scheduleRow-0"]
        XCTAssertTrue(row.waitForExistence(timeout: 10))
        XCTAssertTrue(row.staticTexts["Review the sample notes"].exists)
        XCTAssertEqual(row.value as? String, "Scheduled · in 30m")

        row.tap()
        XCTAssertTrue(delay.waitForExistence(timeout: 10))
        delay.tap()
        delay.typeText(String(repeating: XCUIKeyboardKey.delete.rawValue, count: 3) + "1h")
        app.buttons["scheduleSave"].tap()
        waitForValue("Scheduled · in 1h", on: row)
        row.tap()
        tapAction("schedulePause", in: app.tables["scheduleEditor"])
        waitForValue("Paused · 1h left", on: row)
        shot("schedule-paused-prompt")

        row.tap()
        tapAction("schedulePause", in: app.tables["scheduleEditor"])
        waitForValue("Scheduled · in 1h", on: row)
        row.tap()
        tapAction("scheduleRemove", in: app.tables["scheduleEditor"])
        let confirmation = app.alerts["Remove this scheduled prompt?"]
        XCTAssertTrue(confirmation.waitForExistence(timeout: 10))
        shot("schedule-remove-confirmation")
        confirmation.buttons["Remove"].tap()
        XCTAssertTrue(list.staticTexts["No scheduled prompts"].waitForExistence(timeout: 10))
        app.buttons["scheduleDone"].tap()
        XCTAssertTrue(list.waitForNonExistence(timeout: 10))
        XCTAssertTrue(input.exists)
    }

    private func tapAction(_ id: String, in editor: XCUIElement) {
        let action = editor.cells[id]
        XCTAssertTrue(editor.waitForExistence(timeout: 10))
        if !action.isHittable { editor.swipeUp() }
        XCTAssertTrue(action.waitForExistence(timeout: 10))
        action.tap()
    }

    private func waitForValue(_ value: String, on row: XCUIElement) {
        let expected = XCTNSPredicateExpectation(predicate: NSPredicate(format: "value == %@", value), object: row)
        XCTAssertEqual(XCTWaiter.wait(for: [expected], timeout: 10), .completed)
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
