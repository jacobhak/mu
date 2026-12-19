import XCTest

/// Real touches on the offline sample workspace: choosing models and commands, queueing and steering, long text,
/// image previews, and answering questions, plans and approvals with room to read.
final class ComposerDecisionsUITests: XCTestCase {
    private var app: XCUIApplication!

    override func setUp() {
        continueAfterFailure = false
        app = XCUIApplication()
    }

    func testModelSheetSearchesTheWholeCatalogueAndSwitches() {
        launch()
        open("release-docs")
        let model = app.buttons["model"]
        XCTAssertTrue(model.waitForExistence(timeout: 20), "model control did not appear")
        let input = app.textViews["input"]
        XCTAssertGreaterThanOrEqual(model.frame.minY, input.frame.maxY, "session settings belong below the draft")
        shot("19-session-bar")
        model.tap()
        let picker = app.tables["picker"]
        XCTAssertTrue(picker.waitForExistence(timeout: 10), "model sheet did not open")
        let search = app.searchFields.firstMatch
        XCTAssertTrue(search.waitForExistence(timeout: 10), "model sheet has no search")
        shot("20-models")
        search.tap()
        search.typeText("model-58")
        let row = app.cells["pick-lab/model-58"]
        XCTAssertTrue(row.waitForExistence(timeout: 10), "a model beyond the first 40 is not listed")
        XCTAssertFalse(app.cells["pick-demo/mini"].exists, "search did not narrow the list")
        shot("21-models-found")
        row.tap()
        let changed = NSPredicate(format: "label CONTAINS %@", "Lab 58")
        XCTAssertEqual(XCTWaiter().wait(for: [XCTNSPredicateExpectation(predicate: changed, object: model)], timeout: 15), .completed,
                       "the model control never showed the chosen model")
        XCTAssertTrue(picker.waitForNonExistence(timeout: 10), "the sheet stayed open after choosing")
    }

    func testCommandSheetRunsAModeAndLeavesIt() {
        launch()
        open("release-docs")
        let input = app.textViews["input"]
        XCTAssertTrue(input.waitForExistence(timeout: 20))
        app.buttons["attach"].tap()
        app.buttons["Commands…"].tap()
        XCTAssertTrue(app.tables["picker"].waitForExistence(timeout: 10), "command sheet did not open")
        let search = app.searchFields.firstMatch
        search.tap()
        search.typeText("foc")
        shot("22-commands")
        let focus = app.cells["pick-focus"]
        XCTAssertTrue(focus.waitForExistence(timeout: 10), "the host's mode is not listed")
        XCTAssertFalse(app.cells["pick-model"].exists, "search did not narrow the commands")
        focus.tap()
        let draft = NSPredicate(format: "value BEGINSWITH %@", "/focus")
        XCTAssertEqual(XCTWaiter().wait(for: [XCTNSPredicateExpectation(predicate: draft, object: input)], timeout: 10), .completed,
                       "a command that takes text did not land in the composer")
        app.buttons["send"].tap()
        let mode = app.buttons["mode"]
        XCTAssertTrue(mode.waitForExistence(timeout: 15), "the mode did not turn on")
        XCTAssertEqual(mode.label, "Mode: focus")
        shot("23-mode-on")
        mode.tap()
        app.buttons["Leave focus mode"].tap()
        XCTAssertTrue(mode.waitForNonExistence(timeout: 15), "the mode did not turn off")
    }

    func testQueueSteerAndMultilineEditor() {
        launch()
        open("notes-sync")
        let input = app.textViews["input"]
        XCTAssertTrue(input.waitForExistence(timeout: 20))

        app.buttons["attach"].tap()
        app.buttons["Full-Screen Editor"].tap()
        let editor = app.textViews["editorText"]
        XCTAssertTrue(editor.waitForExistence(timeout: 10), "the editor did not open")
        editor.typeText("first line\nsecond line")
        shot("24-editor")
        app.buttons["doneEditor"].tap()
        let kept = NSPredicate(format: "value CONTAINS %@", "first line\nsecond line")
        XCTAssertEqual(XCTWaiter().wait(for: [XCTNSPredicateExpectation(predicate: kept, object: input)], timeout: 10), .completed,
                       "the composer lost the edited lines")

        let send = app.buttons["send"]
        XCTAssertTrue(send.isEnabled)
        XCTAssertEqual(send.label, "Steer")
        XCTAssertTrue(app.buttons["queueAfterTurn"].isHittable)
        send.press(forDuration: 1.0)
        let steerNow = app.buttons.matching(NSPredicate(format: "label BEGINSWITH %@", "Steer now")).firstMatch
        XCTAssertTrue(steerNow.waitForExistence(timeout: 5), "touch and hold on Send does not offer Steer")
        shot("25-send-menu")
        app.buttons.matching(NSPredicate(format: "label BEGINSWITH %@", "Queue after this turn")).firstMatch.tap()

        let queue = app.buttons["queue"]
        XCTAssertTrue(queue.waitForExistence(timeout: 15), "the message was not queued")
        XCTAssertTrue(queue.label.contains("After turn: first line"))
        input.tap()
        input.typeText("one")
        send.tap()
        input.tap()
        input.typeText("two")
        send.tap()
        let ordered = NSPredicate(format: "label CONTAINS %@", "Steer: one · Steer: two · After turn: first line")
        XCTAssertEqual(XCTWaiter().wait(for: [XCTNSPredicateExpectation(predicate: ordered, object: queue)], timeout: 10), .completed)
        queue.tap()
        let picker = app.tables["picker"]
        let row = picker.staticTexts["pick-2"]
        XCTAssertTrue(row.waitForExistence(timeout: 10), "the queue sheet did not list the queued message as read-only text")
        let message = row.staticTexts.matching(NSPredicate(format: "label CONTAINS %@ AND label CONTAINS %@", "first line", "second line"))
        XCTAssertTrue(message.firstMatch.exists, "the queue sheet did not show both edited lines")
        shot("26-queue-sheet")
        app.buttons["clearQueueSheet"].tap()
        XCTAssertTrue(picker.waitForNonExistence(timeout: 10), "Clear All did not close the queue sheet")
        XCTAssertTrue(queue.waitForNonExistence(timeout: 15), "Clear All left the queue")
    }

    func testAttachmentPreviewZoomsAndRemoves() {
        launch(seedAttachment: true)
        open("release-docs")
        let thumb = app.buttons["attachment-0"]
        XCTAssertTrue(thumb.waitForExistence(timeout: 20), "the attached image has no preview control")
        shot("27-attached")
        thumb.tap()
        let image = app.images["artifactImageView"]
        XCTAssertTrue(image.waitForExistence(timeout: 10), "the preview did not open")
        XCTAssertEqual(image.value as? String, "Zoom 100%")
        app.scrollViews["artifactImage"].pinch(withScale: 3, velocity: 3)
        let zoomed = NSPredicate(format: "value != %@", "Zoom 100%")
        XCTAssertEqual(XCTWaiter().wait(for: [XCTNSPredicateExpectation(predicate: zoomed, object: image)], timeout: 10), .completed,
                       "pinching did not zoom the image")
        shot("28-zoomed")
        image.doubleTap()
        let reset = NSPredicate(format: "value == %@", "Zoom 100%")
        XCTAssertEqual(XCTWaiter().wait(for: [XCTNSPredicateExpectation(predicate: reset, object: image)], timeout: 10), .completed,
                       "double tap did not zoom back out")
        app.buttons["removeFromPreview"].tap()
        XCTAssertTrue(thumb.waitForNonExistence(timeout: 10), "Remove left the attachment")
        XCTAssertFalse(app.buttons["send"].isEnabled, "Send is enabled with nothing to send")
    }

    func testSeveralQuestionsAreAnsweredInTheirOwnSheet() {
        launch()
        open("release-docs")
        let input = app.textViews["input"]
        XCTAssertTrue(input.waitForExistence(timeout: 20))
        input.tap()
        input.typeText("release questions")
        app.buttons["send"].tap()
        // The composer still has the keyboard, which folds the question away until asked for.
        let show = app.buttons["showPending"]
        XCTAssertTrue(show.waitForExistence(timeout: 30), "the agent's questions never arrived")
        show.tap()
        let expand = app.buttons["expandQuestion"]
        XCTAssertTrue(expand.waitForExistence(timeout: 30), "three questions offer no room to answer them")
        shot("29-inline-questions")
        expand.tap()
        let sheet = app.otherElements["questionSheet"]
        XCTAssertTrue(sheet.waitForExistence(timeout: 10), "the question sheet did not open")
        app.buttons["option-0-1"].tap()
        app.buttons["option-1-0"].tap()
        app.buttons["option-1-2"].tap()
        let who = app.textFields["answer-2"]
        XCTAssertTrue(who.exists)
        who.tap()
        who.typeText("Ada")
        let submit = app.buttons["submitRequest"]
        XCTAssertTrue(submit.isHittable, "Submit is under the keyboard")
        shot("30-question-sheet")
        XCTAssertTrue(who.isHittable && who.frame.maxY <= submit.frame.minY, "Answer \(who.frame), Submit \(submit.frame)")
        XCTAssertTrue(submit.isEnabled)
        submit.tap()
        XCTAssertTrue(sheet.waitForNonExistence(timeout: 15), "the sheet stayed after answering")
        let recorded = app.descendants(matching: .any).matching(
            NSPredicate(format: "label CONTAINS %@ AND label CONTAINS %@", "Release checklist recorded", "Ada"))
        XCTAssertTrue(recorded.firstMatch.waitForExistence(timeout: 30), "the agent never got every answer")
    }

    func testPlanReviewOpensInFullAndApproves() {
        launch()
        open("dash-dark")
        let expand = app.buttons["expandQuestion"]
        XCTAssertTrue(expand.waitForExistence(timeout: 30), "a long plan offers no full view")
        expand.tap()
        XCTAssertTrue(app.otherElements["questionSheet"].waitForExistence(timeout: 10))
        shot("31-plan-sheet")
        let title = app.staticTexts["requestTitle"]
        XCTAssertTrue(title.waitForExistence(timeout: 5))
        XCTAssertLessThan(title.frame.minY - app.buttons["closeQuestion"].frame.maxY, 48, "The plan starts below an empty gap")
        app.buttons["option-0-0"].tap()
        app.buttons["submitRequest"].tap()
        XCTAssertTrue(app.otherElements["questionSheet"].waitForNonExistence(timeout: 15))
        XCTAssertTrue(app.buttons["expandQuestion"].waitForNonExistence(timeout: 30), "the plan is still waiting after approval")
    }

    func testLongApprovalIsReadInFullAndAllowed() {
        launch()
        open("orders-pagination")
        let details = app.buttons["approvalDetails"]
        XCTAssertTrue(details.waitForExistence(timeout: 30), "a long approval offers no full view")
        shot("32-approval")
        details.tap()
        let text = app.textViews["detailText"]
        XCTAssertTrue(text.waitForExistence(timeout: 10))
        XCTAssertEqual((text.value as? String)?.components(separatedBy: "cargo test --test pagination").count, 2)
        shot("33-approval-sheet")
        app.buttons["allowDetail"].tap()
        let done = app.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS %@", "Both tests pass"))
        XCTAssertTrue(done.firstMatch.waitForExistence(timeout: 30), "allowing from the sheet did not run the tests")
    }

    private func launch(seedAttachment: Bool = false) {
        if seedAttachment { app.launchArguments += ["-MuSeedAttachment"] }
        app.launch()
    }

    private func open(_ id: String) {
        let sample = app.buttons["sampleWorkspace"]
        XCTAssertTrue(sample.waitForExistence(timeout: 20), "Explore sample workspace is not on the Connect screen")
        sample.tap()
        let row = app.cells["agent-\(id)"]
        XCTAssertTrue(row.waitForExistence(timeout: 20), "sample agent row agent-\(id) did not appear")
        row.tap()
    }

    /// Also written beside the test sources' build output: the result bundle keeps only some attachments.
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
