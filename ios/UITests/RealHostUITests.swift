import XCTest

final class RealHostUITests: XCTestCase {
    func testRunningRequestCanBeRestartedFromTheKeyboard() throws {
        continueAfterFailure = false
        let env = ProcessInfo.processInfo.environment
        guard let host = env["MU_REAL_HOST"], let agent = host.split(separator: " ").last else {
            throw XCTSkip("Run with ios/scripts/real-host-uitest.sh --request")
        }
        let app = XCUIApplication()
        app.launchEnvironment["MU_REAL_HOST"] = host
        app.launchEnvironment["MU_SIM_IDENTITY"] = try XCTUnwrap(env["MU_SIM_IDENTITY"])
        app.launchEnvironment["MU_DISABLE_ANIMATIONS"] = "1"
        app.launch()
        app.buttons["connect"].tap()
        let row = app.cells["agent-\(agent)"]
        XCTAssertTrue(row.waitForExistence(timeout: 30))
        row.tap()
        XCTAssertTrue(app.buttons["model"].wait(for: \.isEnabled, toEqual: true, timeout: 20))
        let input = app.textViews["input"]
        let send = app.buttons["send"]
        let transcript = app.tables["transcript"]
        func shown(_ text: String) -> XCUIElement {
            transcript.textViews.matching(NSPredicate(format: "value CONTAINS %@", text)).firstMatch
        }
        let prompt = "Check the offline sync checklist before we share it with the support team."
        input.tap()
        input.typeText(prompt)
        send.tap()
        let stop = app.buttons["interrupt"]
        XCTAssertTrue(stop.waitForExistence(timeout: 10))
        transcript.tap()
        XCTAssertTrue(app.keyboards.firstMatch.waitForNonExistence(timeout: 5))
        XCTAssertFalse(app.buttons["retry"].exists)
        shot("request-01-working")
        input.tap()
        input.typeText("Include the conflict resolution steps.")
        XCTAssertTrue(app.keyboards.firstMatch.waitForExistence(timeout: 5))
        shot("request-02-draft")
        app.typeKey("y", modifierFlags: [.command, .shift])
        XCTAssertTrue(shown("The sync checklist is ready to review.").waitForExistence(timeout: 20))
        XCTAssertTrue(shown("Request: 1 retry").waitForExistence(timeout: 10))
        XCTAssertEqual(input.value as? String, "Include the conflict resolution steps.")
        let prompts = transcript.textViews.matching(identifier: "sentPrompt")
            .matching(NSPredicate(format: "value CONTAINS %@", prompt))
        XCTAssertEqual(prompts.count, 1)
        shot("request-03-settled")
    }

    func testChosenModelServesTheTurnAndSurvivesReconnect() throws {
        continueAfterFailure = false
        let env = ProcessInfo.processInfo.environment
        guard let host = env["MU_REAL_HOST"], let agent = host.split(separator: " ").last else {
            throw XCTSkip("Run with ios/scripts/real-host-uitest.sh")
        }
        let app = XCUIApplication()
        app.launchEnvironment["MU_REAL_HOST"] = host
        app.launchEnvironment["MU_SIM_IDENTITY"] = try XCTUnwrap(env["MU_SIM_IDENTITY"])
        app.launchEnvironment["MU_DISABLE_ANIMATIONS"] = "1"
        let model = app.buttons["model"]
        let transcript = app.tables["transcript"]
        func connect(question: Bool = false) {
            app.launch()
            app.buttons["connect"].tap()
            let row = app.cells["agent-\(agent)"]
            XCTAssertTrue(row.waitForExistence(timeout: 30), "The host's agent was not listed")
            XCTAssertTrue(row.wait(for: \.isHittable, toEqual: true, timeout: 10))
            row.tap()
            if question {
                let minimize = app.buttons["minimizeQuestion"]
                if !minimize.waitForExistence(timeout: 8) && row.exists && row.isHittable {
                    row.tap()
                }
                XCTAssertTrue(minimize.waitForExistence(timeout: 20))
                minimize.tap()
            } else if !model.waitForExistence(timeout: 8) && row.exists && row.isHittable {
                row.tap()
            }
            XCTAssertTrue(model.waitForExistence(timeout: 20))
            XCTAssertTrue(model.wait(for: \.isEnabled, toEqual: true, timeout: 20))
        }
        func shown(_ text: String) -> XCUIElement {
            transcript.textViews.matching(NSPredicate(format: "value CONTAINS %@", text)).firstMatch
        }
        func reply(_ turn: String) -> XCUIElement { shown("\(turn) model: claude-opus-5-5") }
        let usage = transcript.textViews.matching(NSPredicate(format: "value ENDSWITH ' this turn'"))
        let timing = transcript.staticTexts.matching(NSPredicate(format: "identifier == 'historyTiming' AND label == 'Turn'"))
        func send(_ text: String) {
            let input = app.textViews["input"]
            input.tap()
            input.typeText(text)
            app.buttons["send"].tap()
        }
        app.launchArguments = ["-MuSeedAttachment", "-MuLargeAttachment"]
        connect()
        chooseDiscoveredModel(in: app)
        model.tap()
        let search = app.searchFields["pickerSearch"]
        XCTAssertTrue(search.waitForExistence(timeout: 10))
        search.tap()
        search.typeText("opus-5-5")
        let choice = app.cells["pick-anthropic/claude-opus-5-5"]
        XCTAssertTrue(choice.waitForExistence(timeout: 15), "The host model catalogue must not depend on access to the agent's directory")
        choice.tap()
        XCTAssertTrue(app.tables["picker"].waitForNonExistence(timeout: 10))
        let selected = XCTNSPredicateExpectation(predicate: NSPredicate(format: "label CONTAINS[c] 'opus'"), object: model)
        XCTAssertEqual(XCTWaiter.wait(for: [selected], timeout: 10), .completed)
        let label = model.label
        send("which model")
        let minimize = app.buttons["minimizeQuestion"]
        XCTAssertTrue(minimize.waitForExistence(timeout: 30))
        minimize.tap()
        let image = transcript.buttons["transcriptImage"].firstMatch
        XCTAssertTrue(image.wait(for: \.label, toEqual: "View attached image", timeout: 30), "Sent image: \(image.label)")
        app.terminate()
        app.launchArguments = []
        connect(question: true)
        XCTAssertTrue(image.wait(for: \.label, toEqual: "View attached image", timeout: 15), "Mid-turn image: \(image.label)")
        shot("mid-turn-image")
        app.buttons["showPending"].tap()
        app.buttons["option-0-0"].tap()
        app.buttons["submitRequest"].tap()
        XCTAssertTrue(reply("first").waitForExistence(timeout: 30))
        XCTAssertTrue(usage.firstMatch.waitForExistence(timeout: 10))
        app.terminate()
        connect()
        XCTAssertTrue(reply("first").waitForExistence(timeout: 20), "Missing reply after reconnect")
        XCTAssertTrue(image.wait(for: \.label, toEqual: "View attached image", timeout: 15), "Restored image: \(image.label)")
        XCTAssertEqual(model.label, label)
        XCTAssertEqual(usage.count, 1, "One usage summary for the replayed reply")
        XCTAssertEqual(timing.count, 0, "No separate Turn timing after replay")
        send("and again")
        XCTAssertTrue(reply("second").waitForExistence(timeout: 30))
        XCTAssertTrue(usage.element(boundBy: 1).waitForExistence(timeout: 10))
        XCTAssertEqual(usage.count, 2, "One usage summary for each reply")
        XCTAssertTrue(app.buttons["retry"].waitForNonExistence(timeout: 10))
        XCTAssertEqual(timing.count, 0, "No separate Turn timing in the live transcript")
        shot("model-journey")

        let headers = transcript.descendants(matching: .any).matching(identifier: "toolHeader")
        let ask = headers.matching(NSPredicate(format: "label BEGINSWITH[c] 'Ask'")).firstMatch
        let navBottom = app.navigationBars.firstMatch.frame.maxY
        let input = app.textViews["input"]
        let dragStart = transcript.coordinate(withNormalizedOffset: CGVector(dx: 0.025, dy: 0.15))
        func askIsVisible() -> Bool {
            guard ask.exists, ask.isHittable, !ask.frame.isEmpty else { return false }
            return ask.frame.minY >= navBottom && ask.frame.maxY <= input.frame.minY
        }
        for step in 0..<4 {
            let distance: CGFloat = ask.exists && ask.frame.maxY > input.frame.minY ? -55 : 55
            let end = dragStart.withOffset(CGVector(dx: 0, dy: step == 0 ? 55 : distance))
            dragStart.press(forDuration: 0.05, thenDragTo: end, withVelocity: .default, thenHoldForDuration: 0.1)
            if askIsVisible() { break }
        }
        shot("model-journey-ask")
        XCTAssertTrue(askIsVisible(), "Ask must scroll clear of the toolbar and composer (\(navBottom)–\(input.frame.minY)): \(headers.allElementsBoundByIndex.map(\.debugDescription))")

        send("reply without usage")
        XCTAssertTrue(shown("Reply without usage.").waitForExistence(timeout: 30))
        XCTAssertTrue(timing.firstMatch.waitForExistence(timeout: 10), "Keep the timing fallback when there is no usage summary")
        XCTAssertEqual(timing.count, 1)
        shot("model-journey-timing")
    }

    func testUnsentDraftSurvivesTheAppBeingKilled() throws {
        continueAfterFailure = false
        let env = ProcessInfo.processInfo.environment
        guard let host = env["MU_REAL_HOST"], let agent = host.split(separator: " ").last else {
            throw XCTSkip("Run with ios/scripts/real-host-uitest.sh")
        }
        let app = XCUIApplication()
        app.launchEnvironment["MU_REAL_HOST"] = host
        app.launchEnvironment["MU_SIM_IDENTITY"] = try XCTUnwrap(env["MU_SIM_IDENTITY"])
        app.launchEnvironment["MU_DISABLE_ANIMATIONS"] = "1"
        app.launchArguments = ["-MuPersistDrafts"]
        let input = app.textViews["input"]
        func open() {
            app.launch()
            app.buttons["connect"].tap()
            let row = app.cells["agent-\(agent)"]
            XCTAssertTrue(row.waitForExistence(timeout: 30), "The host's agent was not listed")
            XCTAssertTrue(row.wait(for: \.isHittable, toEqual: true, timeout: 10))
            row.tap()
            if !input.waitForExistence(timeout: 8) && row.exists && row.isHittable { row.tap() }
            XCTAssertTrue(input.waitForExistence(timeout: 20))
        }
        let draft = "Half-written follow-up about the rollout"
        open()
        input.tap()
        input.typeText(draft)
        // Killed without a chance to background, as when the system ends a suspended app.
        app.terminate()
        open()
        let restored = XCTNSPredicateExpectation(predicate: NSPredicate(format: "value == %@", draft), object: input)
        XCTAssertEqual(XCTWaiter.wait(for: [restored], timeout: 10), .completed, "Draft after relaunch: \(input.value ?? "nil")")
        shot("draft-after-relaunch")
    }
}
