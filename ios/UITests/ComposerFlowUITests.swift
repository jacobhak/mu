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

    func testDraftLaunchUsesTheSelectedModelThinkingAndPermissions() {
        app.buttons["sampleWorkspace"].tap()
        let add = app.buttons["newAgent"]
        XCTAssertTrue(add.waitForExistence(timeout: 20))
        add.tap()
        XCTAssertTrue(app.textFields["draftDirectory"].waitForExistence(timeout: 10))
        for (control, choice, value) in [
            ("draftModel", "demo/mini", "demo/mini"), ("draftThinking", "high", "High"),
            ("draftPermissions", "ask", "Ask"),
        ] {
            let button = app.buttons[control]
            XCTAssertEqual(button.value as? String, "Host Default")
            button.tap()
            let row = app.cells["pick-\(choice)"]
            XCTAssertTrue(row.waitForExistence(timeout: 10))
            row.tap()
            let selected = XCTNSPredicateExpectation(predicate: NSPredicate(format: "value == %@", value), object: button)
            XCTAssertEqual(XCTWaiter().wait(for: [selected], timeout: 5), .completed)
        }
        app.buttons["startAgent"].tap()
        let sessionModel = app.buttons["model"]
        let selected = XCTNSPredicateExpectation(predicate: NSPredicate(format: "label == %@", "Model: Sample Mini"),
                                                 object: sessionModel)
        XCTAssertEqual(XCTWaiter().wait(for: [selected], timeout: 15), .completed)
        XCTAssertEqual(app.buttons["thinking"].label, "Thinking: high")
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
        XCTAssertTrue(app.textViews["input"].waitForExistence(timeout: 5))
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

    /// The composer and the dock's answer field both take the keyboard; tapping the transcript dismisses it.
    func testDockAnswerFieldAndComposerShareTheKeyboard() {
        openAgent("notes-sync")
        let dockField = app.textFields["answer-0"]
        XCTAssertTrue(dockField.waitForExistence(timeout: 20), "Conflict handling dock has no answer field")
        let input = app.textViews["input"]
        XCTAssertTrue(input.exists, "composer is missing while the dock is showing")
        shot("10-dock")

        input.tap()
        let keyboard = app.keyboards.firstMatch
        XCTAssertTrue(keyboard.waitForExistence(timeout: 10), "keyboard did not appear for the composer")
        input.typeText("composer text")
        shot("11-composer-keyboard")

        app.buttons["showPending"].tap()
        XCTAssertTrue(dockField.waitForExistence(timeout: 5))
        dockField.tap()
        dockField.typeText("dock note")
        XCTAssertEqual(dockField.value as? String, "dock note", "dock answer field did not take typed text")
        XCTAssertTrue(dockField.isHittable, "typing left the answer outside the scroll viewport")
        XCTAssertEqual(input.value as? String, "composer text", "composer text changed when typing in the dock")
        let submit = app.buttons["submitRequest"]
        XCTAssertTrue(submit.isHittable, "Submit is covered while the keyboard is up")
        if keyboard.exists, submit.exists {
            XCTAssertLessThanOrEqual(submit.frame.maxY, keyboard.frame.minY + 1, "Submit sits under the keyboard")
        }
        shot("12-dock-keyboard")

        app.tables["transcript"].tap()
        XCTAssertTrue(keyboard.waitForNonExistence(timeout: 5), "tapping the transcript did not dismiss the keyboard")
        XCTAssertEqual(input.value as? String, "composer text", "composer text lost on dismiss")
        XCTAssertEqual(dockField.value as? String, "dock note", "dock text lost on dismiss")
        shot("13-dismissed")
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
