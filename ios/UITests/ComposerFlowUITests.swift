import XCTest

/// Real touches and keyboard on the offline sample workspace.
final class ComposerFlowUITests: XCTestCase {
    private var app: XCUIApplication!

    override func setUp() {
        continueAfterFailure = false
        app = XCUIApplication()
        app.launch()
    }

    func testDraftFolderCanBeInspectedWithoutStartingAnAgent() {
        app.buttons["sampleWorkspace"].tap()
        let add = app.buttons["newAgent"]
        XCTAssertTrue(add.waitForExistence(timeout: 20))
        add.tap()
        let folder = app.textFields["draftDirectory"]
        XCTAssertTrue(folder.waitForExistence(timeout: 10))
        XCTAssertTrue(folder.isHittable)
        XCTAssertTrue(app.buttons["startAgent"].isHittable)
        let suggestion = app.cells["dir-/home/demo/code/"]
        XCTAssertTrue(suggestion.waitForExistence(timeout: 10))
        shot("03-new-agent")
        suggestion.tap()
        XCTAssertEqual(folder.value as? String, "/home/demo/code/")
        app.buttons["Close"].tap()
        XCTAssertTrue(folder.waitForNonExistence(timeout: 5))
        XCTAssertTrue(app.cells["agent-release-docs"].isHittable)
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


    func testSwipeBackFromChangesReturnsToConversationThenList() {
        let row = openAgent("notes-sync")
        let changes = app.buttons["review"]
        XCTAssertTrue(changes.waitForExistence(timeout: 10))
        XCTAssertEqual(changes.label, "Changes")
        changes.tap()
        XCTAssertTrue(app.tables["inspectionReview"].waitForExistence(timeout: 10))
        XCTAssertTrue(app.segmentedControls["inspectionSegments"].buttons["Changes"].isSelected)
        swipeBackFromLeftEdge()
        XCTAssertTrue(app.buttons["minimizeQuestion"].waitForExistence(timeout: 5))
        swipeBackFromLeftEdge()
        XCTAssertTrue(row.waitForExistence(timeout: 5))
    }

    /// Open an agent, type, swipe back from the left edge with the keyboard up, reopen and send the kept draft.
    /// `release-docs` is idle; an agent waiting on an approval would queue the message instead of sending it.
    func testDraftSurvivesEdgeSwipeBackAndSendsAfterReopen() {
        let draft = "keep this draft"
        let row = openAgent("release-docs")
        let input = app.textViews["input"]
        XCTAssertTrue(input.waitForExistence(timeout: 20), "composer did not appear after opening the agent")
        shot("03-opened")

        input.tap()
        let keyboard = app.keyboards.firstMatch
        XCTAssertTrue(keyboard.waitForExistence(timeout: 10), "keyboard did not appear after tapping the composer")
        shot("04-keyboard")
        input.typeText(draft)
        XCTAssertEqual(input.value as? String, draft, "typed text is not in the composer")
        let send = app.buttons["send"]
        XCTAssertTrue(send.exists && send.isEnabled, "Send is not enabled with text in the composer")
        XCTAssertTrue(send.isHittable, "Send is not hittable with the keyboard up")
        if keyboard.exists {
            XCTAssertLessThanOrEqual(input.frame.maxY, keyboard.frame.minY + 1, "composer sits under the keyboard")
        }
        shot("05-typed")

        let edge = app.coordinate(withNormalizedOffset: CGVector(dx: 0.001, dy: 0.5))
        let partial = app.coordinate(withNormalizedOffset: CGVector(dx: 0.22, dy: 0.5))
        edge.press(forDuration: 0.05, thenDragTo: partial, withVelocity: .slow, thenHoldForDuration: 0.3)
        XCTAssertTrue(send.isHittable && send.isEnabled, "cancelling a swipe detached the session")
        XCTAssertEqual(input.value as? String, draft)

        swipeBackFromLeftEdge()
        XCTAssertTrue(row.waitForExistence(timeout: 10), "left-edge swipe did not return to the agent list")
        XCTAssertTrue(app.keyboards.firstMatch.waitForNonExistence(timeout: 5), "keyboard still showing on the list")
        shot("06-list-after-swipe")

        row.tap()
        XCTAssertTrue(input.waitForExistence(timeout: 20), "composer did not appear after reopening")
        XCTAssertEqual(input.value as? String, draft, "draft was lost after reopening the agent")
        shot("07-reopened")

        send.tap()
        let sent = app.descendants(matching: .any).matching(
            NSPredicate(format: "(label CONTAINS %@ OR value CONTAINS %@) AND identifier != 'input'", draft, draft))
        XCTAssertTrue(sent.firstMatch.waitForExistence(timeout: 20), "sent message never appeared in the transcript")
        let empty = XCTNSPredicateExpectation(
            predicate: NSPredicate(format: "value == nil OR value == '' OR value == 'Message'"), object: input)
        XCTAssertEqual(XCTWaiter().wait(for: [empty], timeout: 10), .completed, "composer kept the text after sending")
        shot("08-sent")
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
        XCTAssertTrue(dockField.waitForExistence(timeout: 5))
        dockField.tap()
        let screen = app.frame
        let onscreen = NSPredicate { _, _ in keyboard.exists && screen.intersects(keyboard.frame) }
        let visible = XCTNSPredicateExpectation(predicate: onscreen, object: nil)
        XCTAssertEqual(XCTWaiter.wait(for: [visible], timeout: 5), .completed)
        dockField.typeText("dock note")
        XCTAssertEqual(dockField.value as? String, "dock note", "dock answer field did not take typed text")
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

    @discardableResult
    private func openAgent(_ id: String) -> XCUIElement {
        shot("01-connect")
        let sample = app.buttons["sampleWorkspace"]
        XCTAssertTrue(sample.waitForExistence(timeout: 20), "Explore sample workspace is not on the Connect screen")
        sample.tap()
        let row = app.cells["agent-\(id)"]
        XCTAssertTrue(row.waitForExistence(timeout: 20), "sample agent row agent-\(id) did not appear")
        shot("02-agent-list")
        row.tap()
        return row
    }

    private func swipeBackFromLeftEdge() {
        let edge = app.coordinate(withNormalizedOffset: CGVector(dx: 0.001, dy: 0.5))
        edge.press(forDuration: 0.05, thenDragTo: app.coordinate(withNormalizedOffset: CGVector(dx: 0.8, dy: 0.5)))
    }

    private func shot(_ name: String) {
        let attachment = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
    }
}
