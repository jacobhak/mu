import XCTest

/// Real touches and keyboard on the offline sample workspace.
final class ComposerFlowUITests: XCTestCase {
    private var app: XCUIApplication!

    override func setUp() {
        continueAfterFailure = false
        app = XCUIApplication()
        app.launch()
    }

    func testDraftLaunchStartsCleanlyWithoutRedundantControls() {
        app.buttons["sampleWorkspace"].tap()
        let add = app.buttons["newAgent"]
        XCTAssertTrue(add.waitForExistence(timeout: 20))
        add.tap()
        XCTAssertTrue(app.textFields["draftDirectory"].waitForExistence(timeout: 10))
        XCTAssertFalse(app.buttons["draftModel"].exists)
        XCTAssertFalse(app.buttons["draftThinking"].exists)
        XCTAssertFalse(app.buttons["draftPermissions"].exists)
        app.buttons["startAgent"].tap()
        XCTAssertTrue(app.buttons["model"].waitForExistence(timeout: 15))
        XCTAssertTrue(app.buttons["thinking"].exists)
    }

    private func tapAboveQuestion() {
        let table = app.tables["transcript"]
        let top = app.otherElements["request"].frame.minY
        XCTAssertGreaterThanOrEqual(top - table.frame.minY, 44)
        table.coordinate(withNormalizedOffset: .zero).withOffset(CGVector(dx: table.frame.width / 2, dy: top - table.frame.minY - 44)).tap()
    }

    func testDockAnswerFieldAndComposerShareTheKeyboard() {
        openAgent("notes-sync")
        let dockField = app.textFields["answer-0"]
        XCTAssertTrue(dockField.waitForExistence(timeout: 20), "Conflict handling dock has no answer field")
        let input = app.textViews["input"]
        XCTAssertFalse(input.exists)
        XCTAssertFalse(app.buttons["todoProgress"].exists)
        XCTAssertFalse(app.buttons["waitingBanner"].exists)
        XCTAssertTrue(app.buttons["option-0-2"].isHittable)
        shot("10-dock")

        tapAboveQuestion()
        XCTAssertTrue(input.waitForExistence(timeout: 5))
        XCTAssertTrue(app.buttons["showPending"].exists)
        shot("10-minimized")
        input.tap()
        let keyboard = app.keyboards.firstMatch
        XCTAssertTrue(keyboard.waitForExistence(timeout: 10), "keyboard did not appear for the composer")
        input.typeText("composer text")
        shot("11-composer-keyboard")

        app.buttons["showPending"].tap()
        XCTAssertTrue(keyboard.waitForNonExistence(timeout: 5), "Returning to the question did not dismiss the composer keyboard")
        XCTAssertTrue(dockField.wait(for: \.isHittable, toEqual: true, timeout: 5))
        dockField.tap()
        dockField.typeText("dock note")
        XCTAssertEqual(dockField.value as? String, "dock note", "dock answer field did not take typed text")
        let screen = app.frame
        XCTAssertTrue(keyboard.waitForExistence(timeout: 5), "No keyboard after typing in the answer field")
        XCTAssertTrue(screen.intersects(keyboard.frame),
                      "Keyboard frames: \(app.keyboards.allElementsBoundByIndex.map(\.frame)), screen: \(screen), field: \(dockField.frame)")
        XCTAssertTrue(dockField.isHittable, "typing left the answer outside the scroll viewport")
        XCTAssertFalse(input.exists)
        let submit = app.buttons["submitRequest"]
        XCTAssertTrue(submit.isHittable, "Submit is covered while the keyboard is up")
        if keyboard.exists, submit.exists {
            XCTAssertLessThanOrEqual(submit.frame.maxY, keyboard.frame.minY + 1, "Submit sits under the keyboard")
        }
        shot("12-dock-keyboard")
        if UIDevice.current.userInterfaceIdiom == .phone {
            let request = app.otherElements["request"]
            request.swipeDown()
            XCTAssertTrue(app.buttons["minimizeQuestion"].wait(for: \.isHittable, toEqual: true, timeout: 5))
            XCTAssertTrue(submit.isHittable && screen.intersects(keyboard.frame))
            shot("12-review-choices")
            let start = request.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.65))
            let end = request.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.05))
            start.press(forDuration: 0.05, thenDragTo: end)
            XCTAssertTrue(dockField.wait(for: \.isHittable, toEqual: true, timeout: 5))
        }

        tapAboveQuestion()
        XCTAssertTrue(keyboard.waitForNonExistence(timeout: 5), "tapping the transcript did not dismiss the keyboard")
        XCTAssertEqual(input.value as? String, "composer text", "composer text lost on dismiss")
        shot("13-dismissed")
        app.buttons["showPending"].tap()
        XCTAssertEqual(dockField.value as? String, "dock note", "dock text lost on dismiss")
        submit.tap()
        XCTAssertTrue(input.waitForExistence(timeout: 10))
        XCTAssertEqual(input.value as? String, "composer text")
        XCTAssertTrue(submit.waitForNonExistence(timeout: 10))
        shot("14-answered")
    }

    private func openAgent(_ id: String) {
        shot("01-connect")
        let sample = app.buttons["sampleWorkspace"]
        XCTAssertTrue(sample.waitForExistence(timeout: 20), "Explore sample workspace is not on the Connect screen")
        sample.tap()
        let row = app.cells["agent-\(id)"]
        XCTAssertTrue(row.waitForExistence(timeout: 20), "sample agent row agent-\(id) did not appear")
        shot("02-agent-list")
        row.tap()
    }
}
