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
        XCTAssertTrue(model.waitForExistence(timeout: 20))
        XCTAssertTrue(model.wait(for: \.isEnabled, toEqual: true, timeout: 10))
        shot("19-composer-selectors")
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
        XCTAssertTrue(picker.waitForNonExistence(timeout: 10), "the sheet stayed open after choosing")
        XCTAssertTrue(model.wait(for: \.label, toEqual: "Model: Lab 58", timeout: 10))
    }

    func testComposerSelectorsSitUnderAnAlignedDraft() {
        launch()
        open("release-docs")
        let input = app.textViews["input"]
        XCTAssertTrue(input.waitForExistence(timeout: 20))
        let attach = app.buttons["attach"]
        let model = app.buttons["model"]
        let thinking = app.buttons["thinking"]
        XCTAssertTrue(thinking.waitForExistence(timeout: 10))
        XCTAssertTrue(thinking.wait(for: \.isEnabled, toEqual: true, timeout: 10))
        XCTAssertTrue(attach.isHittable && model.isHittable && thinking.isHittable)
        XCTAssertGreaterThanOrEqual(attach.frame.width, 44, "the paperclip is cramped: \(attach.frame)")
        XCTAssertEqual(input.frame.minX, attach.frame.maxX, accuracy: 1, "the draft drifts from the paperclip")
        XCTAssertEqual(input.frame.midY, attach.frame.midY, accuracy: 1, "the draft and paperclip are not level")
        XCTAssertGreaterThanOrEqual(model.frame.minY, input.frame.maxY - 1, "Model is not under the draft")
        XCTAssertLessThanOrEqual(model.frame.maxX, thinking.frame.minX + 1, "the selectors overlap")
        shot("26e-composer-selectors")

        thinking.tap()
        app.buttons["Low"].tap()
        XCTAssertTrue(thinking.wait(for: \.label, toEqual: "Thinking: low", timeout: 10))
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
        let leave = menuItem(NSPredicate(format: "label == %@", "Leave focus mode"))
        shot("23-mode-on")
        leave.tap()
        let commands = app.buttons["Commands…"]
        for _ in 0..<10 {
            app.buttons["attach"].tap()
            XCTAssertTrue(commands.waitForExistence(timeout: 5))
            if !leave.exists { return }
            dismissMenu()
        }
        XCTFail("the mode did not turn off")
    }

    func testQueueSteerAndMultilineEditor() {
        launch()
        open("notes-sync")
        minimizeQuestion()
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
        send.press(forDuration: 1.0)
        let steerNow = app.buttons.matching(NSPredicate(format: "label BEGINSWITH %@", "Steer now")).firstMatch
        XCTAssertTrue(steerNow.waitForExistence(timeout: 5), "touch and hold on Send does not offer Steer")
        shot("25-send-menu")
        dismissMenu()
        menuItem(NSPredicate(format: "label BEGINSWITH %@", "Queue after this turn")).tap()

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
        let clear = app.buttons["clearQueueSheet"]
        if clear.exists && clear.isHittable {
            clear.tap()
        } else {
            app.buttons["TopOverflowBarButtonItem"].tap()
            app.descendants(matching: .any).matching(NSPredicate(format: "label == 'Clear All'")).firstMatch.tap()
        }
        XCTAssertTrue(picker.waitForNonExistence(timeout: 10), "Clear All did not close the queue sheet")
        XCTAssertTrue(queue.waitForNonExistence(timeout: 15), "Clear All left the queue")
    }

    func testTakeBackNewestKeepsAnExistingDraft() {
        launch()
        open("notes-sync")
        minimizeQuestion()
        let input = app.textViews["input"]
        XCTAssertTrue(input.waitForExistence(timeout: 20))
        input.tap()
        input.typeText("steer first")
        let send = app.buttons["send"]
        send.tap()
        input.tap()
        input.typeText("follow-up newest")
        send.press(forDuration: 1.0)
        let after = menuItem(NSPredicate(format: "label BEGINSWITH %@", "Queue after this turn"))
        XCTAssertTrue(after.waitForExistence(timeout: 10))
        after.tap()
        input.tap()
        input.typeText("unsent scratch draft")
        let queue = app.buttons["queue"]
        XCTAssertTrue(queue.waitForExistence(timeout: 10))
        queue.tap()
        let take = app.buttons["takeNewestQueued"]
        XCTAssertTrue(take.waitForExistence(timeout: 10))
        shot("phase5-queue-take-back")
        take.tap()
        let recovered = app.buttons["restoredDrafts"]
        XCTAssertTrue(recovered.waitForExistence(timeout: 10))
        XCTAssertEqual(input.value as? String, "unsent scratch draft")
        recovered.tap()
        app.staticTexts["follow-up newest"].tap()
        let newest = NSPredicate(format: "value == %@", "follow-up newest")
        XCTAssertEqual(XCTWaiter.wait(for: [XCTNSPredicateExpectation(predicate: newest, object: input)], timeout: 10), .completed)
        recovered.tap()
        app.staticTexts["unsent scratch draft"].tap()
        let scratch = NSPredicate(format: "value == %@", "unsent scratch draft")
        XCTAssertEqual(XCTWaiter.wait(for: [XCTNSPredicateExpectation(predicate: scratch, object: input)], timeout: 10), .completed)
        XCTAssertTrue(queue.label.contains("steer first"))
        XCTAssertFalse(queue.label.contains("follow-up newest"))
    }

    func testSessionDetailsAndTypedSessionActions() {
        launch()
        open("release-docs")
        let input = app.textViews["input"]
        let send = app.buttons["send"]
        let context = app.buttons["contextUsage"]
        XCTAssertTrue(context.waitForExistence(timeout: 20))
        XCTAssertTrue(context.label.contains("%"))

        func command(_ text: String) {
            input.tap()
            input.typeText(text)
            XCTAssertTrue(send.wait(for: \.isEnabled, toEqual: true, timeout: 10))
            send.tap()
        }
        func notice(_ text: String) -> XCUIElement {
            app.tables["transcript"].textViews.matching(NSPredicate(format: "value == %@", text)).firstMatch
        }
        command("/cd /home/demo/code/toolbox/docs")
        command("/refresh status")
        XCTAssertTrue(notice("Status refreshed").waitForExistence(timeout: 10))
        command("/reload")
        XCTAssertTrue(notice("Configuration reloaded").waitForExistence(timeout: 10))
        command("/compact keep test results")
        XCTAssertTrue(notice("Context compacted: keep test results").waitForExistence(timeout: 10))
        command("/session")
        XCTAssertTrue(app.navigationBars["Session Details"].waitForExistence(timeout: 10))
        shot("phase5-session-details")
        let directory = app.staticTexts["pick-session-directory"]
        let usage = app.staticTexts["pick-session-context"]
        XCTAssertTrue(directory.staticTexts["/home/demo/code/toolbox/docs"].exists)
        XCTAssertTrue(usage.staticTexts.matching(NSPredicate(format: "label CONTAINS %@", "tokens")).firstMatch.exists)
    }

    func testBusyComposerKeepsSelectorsBelowDraft() {
        launch()
        open("notes-sync")
        minimizeQuestion()
        let input = app.textViews["input"]
        XCTAssertTrue(input.waitForExistence(timeout: 20))
        input.tap()
        input.typeText("Keep both copies, then tell the person which edit was made on which device")
        let attach = app.buttons["attach"]
        let send = app.buttons["send"]
        let stop = app.buttons["interrupt"]
        XCTAssertTrue(attach.isHittable && send.isHittable && stop.isHittable)
        XCTAssertEqual(send.frame.width, send.frame.height, accuracy: 1, "Send is not round: \(send.frame)")
        XCTAssertGreaterThanOrEqual(stop.frame.minY, input.frame.maxY - 1, "Stop crowds the draft")
        XCTAssertGreaterThan(input.frame.width, app.tables["transcript"].frame.width * 0.6, "controls crowd the draft: \(input.frame)")
        for id in ["queueAfterTurn", "mode"] {
            XCTAssertFalse(app.buttons[id].exists, "\(id) is still outside the menu")
        }
        XCTAssertTrue(app.buttons["model"].isHittable && app.buttons["thinking"].isHittable)
        XCTAssertTrue(app.navigationBars.buttons["review"].isHittable)
        shot("26b-composer-busy")
        _ = menuItem(NSPredicate(format: "label BEGINSWITH %@", "Queue after this turn"))
        shot("26c-composer-menu")
    }

    func testIdleComposerHasNoRowBesideTheDraft() {
        launch()
        open("release-docs")
        let input = app.textViews["input"]
        XCTAssertTrue(input.waitForExistence(timeout: 20))
        XCTAssertTrue(app.buttons["attach"].wait(for: \.isEnabled, toEqual: true, timeout: 10))
        XCTAssertTrue(app.buttons["interrupt"].waitForNonExistence(timeout: 10))
        let transcript = app.tables["transcript"]
        XCTAssertGreaterThanOrEqual(
            transcript.frame.maxY, input.frame.maxY,
            "transcript \(transcript.frame) does not extend behind composer \(input.frame)")
        for id in ["retry", "reconnect"] {
            XCTAssertFalse(app.buttons[id].exists, "\(id) still takes a row above the idle composer")
        }
        let cells = transcript.cells
        XCTAssertGreaterThan(cells.count, 0)
        let lastCell = cells.element(boundBy: cells.count - 1)
        XCTAssertLessThanOrEqual(
            lastCell.frame.maxY, input.frame.minY,
            "last transcript row \(lastCell.frame) is covered by composer \(input.frame)")
        shot("26d-composer-idle")
        XCTAssertTrue(app.buttons["review"].isHittable)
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
        let tablet = UIDevice.current.userInterfaceIdiom == .pad
        if tablet { XCUIDevice.shared.orientation = .landscapeLeft }
        defer { if tablet { XCUIDevice.shared.orientation = .portrait } }
        open("release-docs")
        let input = app.textViews["input"]
        XCTAssertTrue(input.waitForExistence(timeout: 20))
        input.tap()
        input.typeText("release questions")
        let keyboard = app.keyboards.firstMatch
        XCTAssertTrue(keyboard.waitForExistence(timeout: 5))
        shot("28-compose")
        app.buttons["send"].tap()
        let expand = app.buttons["expandQuestion"]
        XCTAssertTrue(expand.waitForExistence(timeout: 30), "new questions stayed hidden behind the composer")
        XCTAssertTrue(keyboard.waitForNonExistence(timeout: 5))
        XCTAssertFalse(app.buttons["showPending"].exists)
        let first = app.buttons["option-0-0"]
        XCTAssertTrue(first.wait(for: \.isHittable, toEqual: true, timeout: 5))
        XCTAssertLessThanOrEqual(first.frame.maxY, app.buttons["submitRequest"].frame.minY)
        shot("29-inline-questions")
        let notes = app.links["release notes"]
        XCTAssertTrue(notes.wait(for: \.isHittable, toEqual: true, timeout: 5))
        notes.tap()
        let safari = XCUIApplication(bundleIdentifier: "com.apple.mobilesafari")
        XCTAssertTrue(safari.wait(for: .runningForeground, timeout: 10))
        app.activate()
        XCTAssertTrue(expand.wait(for: \.isHittable, toEqual: true, timeout: 10))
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
        shot("31-recorded")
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

    private func minimizeQuestion() {
        let minimize = app.buttons["minimizeQuestion"]
        XCTAssertTrue(minimize.waitForExistence(timeout: 20))
        minimize.tap()
    }

    // An open menu is a snapshot, even if a model or mode change finishes while it's visible.
    private func menuItem(_ predicate: NSPredicate) -> XCUIElement {
        let item = app.buttons.matching(predicate).firstMatch
        let attach = app.buttons["attach"]
        XCTAssertTrue(attach.waitForExistence(timeout: 20))
        for _ in 0..<10 {
            attach.tap()
            if item.waitForExistence(timeout: 3) { return item }
            dismissMenu()
        }
        XCTFail("the attachment menu never offered \(predicate)")
        return item
    }

    private func dismissMenu() {
        app.coordinate(withNormalizedOffset: CGVector(dx: 0.95, dy: 0.15)).tap()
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
