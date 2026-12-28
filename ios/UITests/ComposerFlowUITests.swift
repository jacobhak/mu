import XCTest

/// Real touches and keyboard on the offline sample workspace.
final class ComposerFlowUITests: XCTestCase {
    private var app: XCUIApplication!

    override func setUp() {
        continueAfterFailure = false
        app = XCUIApplication()
        app.launchEnvironment["MU_DEMO_PACE_MS"] = "0"
        app.launchEnvironment["MU_DISABLE_ANIMATIONS"] = "1"
    }

    func testDraftLaunchStartsCleanlyWithoutRedundantControls() {
        app.launch()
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

    private func minimizeQuestion() {
        let minimize = app.buttons["minimizeQuestion"]
        XCTAssertTrue(minimize.waitForExistence(timeout: 10))
        minimize.tap()
    }

    func testDockAnswerFieldAndComposerShareTheKeyboard() {
        app.launchArguments = ["-MuSampleAgent", "notes-sync"]
        app.launch()
        let dockField = app.textFields["answer-0"]
        XCTAssertTrue(dockField.waitForExistence(timeout: 20), "Conflict handling sheet has no answer field")
        XCTAssertTrue(app.otherElements["questionSheet"].exists)
        XCTAssertTrue(app.buttons["option-0-2"].isHittable)
        XCTAssertTrue(app.buttons["skipQuestion"].isHittable)
        shot("10-question-sheet")

        minimizeQuestion()
        let input = app.textViews["input"]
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
        XCTAssertEqual(dockField.value as? String, "dock note", "sheet answer field did not take typed text")
        let screen = app.frame
        let keyboardOnScreen = NSPredicate { _, _ in
            guard let frame = try? keyboard.snapshot().frame else { return false }
            return !frame.isEmpty && screen.intersects(frame)
        }
        let keyboardReady = XCTNSPredicateExpectation(predicate: keyboardOnScreen, object: nil)
        XCTAssertEqual(
            XCTWaiter.wait(for: [keyboardReady], timeout: 5),
            .completed,
            "Keyboard frames: \(app.keyboards.allElementsBoundByIndex.map(\.frame)), screen: \(screen), field: \(dockField.frame)"
        )
        XCTAssertTrue(dockField.isHittable, "typing left the answer outside the scroll viewport")
        let submit = app.buttons["submitRequest"]
        XCTAssertTrue(submit.isHittable, "Submit is covered while the keyboard is up")
        if keyboard.exists, submit.exists {
            XCTAssertLessThanOrEqual(submit.frame.maxY, keyboard.frame.minY + 1, "Submit sits under the keyboard")
        }
        XCTAssertTrue(app.buttons["minimizeQuestion"].isHittable, "Minimize button scrolled out of reach")
        shot("12-sheet-keyboard")

        minimizeQuestion()
        XCTAssertTrue(keyboard.waitForNonExistence(timeout: 5), "dismissing the sheet did not dismiss the keyboard")
        XCTAssertEqual(input.value as? String, "composer text", "composer text lost on dismiss")
        shot("13-dismissed")
        app.buttons["showPending"].tap()
        XCTAssertTrue(dockField.wait(for: \.isHittable, toEqual: true, timeout: 5))
        XCTAssertEqual(dockField.value as? String, "dock note", "sheet text lost on dismiss")
        submit.tap()
        XCTAssertTrue(input.waitForExistence(timeout: 10))
        XCTAssertEqual(input.value as? String, "composer text")
        XCTAssertTrue(submit.waitForNonExistence(timeout: 10))
        shot("14-answered")
    }

    func testMultiQuestionSheetStepsThroughQuestionsAndSkips() {
        app.launch()
        openAgent("release-docs")
        let input = app.textViews["input"]
        XCTAssertTrue(input.waitForExistence(timeout: 20))
        input.tap()
        input.typeText("release questions")
        app.buttons["send"].tap()

        let step0 = app.buttons["questionStep-0"]
        XCTAssertTrue(step0.waitForExistence(timeout: 20), "multi-question sheet did not open")
        XCTAssertTrue(app.buttons["option-0-0"].isHittable)
        XCTAssertFalse(app.buttons["prevQuestion"].isEnabled)
        XCTAssertTrue(app.buttons["nextQuestion"].isHittable)
        XCTAssertFalse(app.buttons["submitRequest"].exists)
        shot("20-multi-step-1")

        app.buttons["option-0-0"].tap()
        app.buttons["nextQuestion"].tap()

        XCTAssertTrue(app.buttons["option-1-0"].waitForExistence(timeout: 5))
        XCTAssertTrue(app.buttons["prevQuestion"].isEnabled)
        app.buttons["option-1-0"].tap()
        app.buttons["option-1-2"].tap()
        shot("21-multi-step-2")

        app.buttons["nextQuestion"].tap()
        let submit = app.buttons["submitRequest"]
        XCTAssertTrue(submit.waitForExistence(timeout: 5))
        XCTAssertFalse(submit.isEnabled, "Submit enabled before final skippable question is answered or skipped")
        XCTAssertTrue(app.buttons["skipQuestion"].isHittable)
        shot("22-multi-step-3")

        app.buttons["skipQuestion"].tap()
        XCTAssertTrue(submit.isEnabled, "Skip did not mark final skippable question complete")
        shot("23-multi-skipped-ready")

        submit.tap()
        XCTAssertTrue(submit.waitForNonExistence(timeout: 10))
        let expected = "Release checklist recorded: Stable; Unit tests + Docs build; skipped."
        let recorded = app.descendants(matching: .any).matching(
            NSPredicate(format: "label CONTAINS %@ OR value CONTAINS %@", expected, expected)
        ).firstMatch
        XCTAssertTrue(recorded.waitForExistence(timeout: 10))
        shot("24-multi-answered")
    }

    func testContextLimitMaxAndResetFromTheComposer() {
        app.launchArguments = ["-MuSampleAgent", "release-docs"]
        app.launch()
        let input = app.textViews["input"]
        XCTAssertTrue(input.waitForExistence(timeout: 20))
        input.tap()
        XCTAssertTrue(app.keyboards.firstMatch.waitForExistence(timeout: 10), "keyboard did not appear for the composer")
        input.typeText("/context")
        XCTAssertTrue(app.buttons["suggestion-context"].waitForExistence(timeout: 10))
        shot("60-context-limit-suggestion")

        var typed = "/context"
        for (step, limit, outcome) in [
            (61, "max", "Context limit for demo/mini: max · 1000000 tokens · compact at 850000"),
            (63, "reset", "Context limit for demo/mini: reset · 200000 tokens · compact at 170000"),
        ] {
            let command = "/context limit \(limit)"
            if !app.keyboards.firstMatch.exists { input.tap() }
            input.typeText(String(command.dropFirst(typed.count)))
            typed = ""
            XCTAssertEqual(input.value as? String, command)
            shot("\(step)-context-limit-\(limit)-entry")

            app.buttons["send"].tap()
            let notice = app.descendants(matching: .any).matching(
                NSPredicate(format: "label CONTAINS %@ OR value CONTAINS %@", outcome, outcome)
            ).firstMatch
            XCTAssertTrue(notice.waitForExistence(timeout: 10), "\(command) reported no outcome")
            shot("\(step + 1)-context-limit-\(limit)-outcome")
        }

        let table = app.tables["transcript"]
        let banner = app.buttons["waitingBanner"]
        XCTAssertTrue(banner.exists)
        let start = app.coordinate(withNormalizedOffset: .zero).withOffset(CGVector(
            dx: table.frame.maxX - 12, dy: max(table.frame.minY, banner.frame.maxY) + 45
        ))
        start.press(forDuration: 0.05, thenDragTo: start.withOffset(CGVector(dx: 0, dy: 64)),
                    withVelocity: .slow, thenHoldForDuration: 0.25)
        let reply = table.textViews.matching(NSPredicate(
            format: "value CONTAINS %@", "README. I did not change the script."
        )).firstMatch
        XCTAssertTrue(reply.waitForExistence(timeout: 5))
        let frame = reply.frame
        XCTAssertGreaterThan(frame.minY, max(table.frame.minY, banner.frame.maxY))
        XCTAssertLessThan(frame.maxY, app.otherElements["sessionDock"].frame.minY)
        shot("65-context-limit-scrolled")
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
