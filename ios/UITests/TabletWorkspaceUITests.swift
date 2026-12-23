import XCTest

final class TabletWorkspaceUITests: XCTestCase {
    private func openBeside(_ app: XCUIApplication) {
        let title = app.navigationBars.buttons.matching(NSPredicate(format: "label ENDSWITH 'Actions Menu'")).firstMatch
        XCTAssertTrue(title.waitForExistence(timeout: 10))
        title.tap()
        let beside = app.descendants(matching: .any).matching(identifier: "beside-notes-sync").firstMatch
        XCTAssertTrue(beside.waitForExistence(timeout: 5))
        beside.tap()
    }

    func testScrollFromTranscriptMargin() throws {
        try XCTSkipUnless(UIDevice.current.userInterfaceIdiom == .pad, "Wide transcript")
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launch()
        app.buttons["sampleWorkspace"].tap()
        let notes = app.cells["agent-notes-sync"]
        XCTAssertTrue(notes.waitForExistence(timeout: 10))
        notes.tap()
        let minimize = app.buttons["minimizeQuestion"]
        if minimize.waitForExistence(timeout: 10) { minimize.tap() }
        app.buttons["toggleAgents"].tap()
        XCTAssertTrue(notes.waitForNonExistence(timeout: 5))
        XCUIDevice.shared.orientation = .landscapeLeft
        defer { XCUIDevice.shared.orientation = .portrait }
        let table = app.tables["transcript"]
        let latest = app.buttons["latest"]
        if latest.exists { latest.tap() }
        XCTAssertTrue(latest.waitForNonExistence(timeout: 5))
        shot(app, "wide-transcript")
        let first = table.textViews.matching(NSPredicate(format: "value == 'Tunnel commute on the phone'")).firstMatch
        let last = table.textViews.matching(NSPredicate(format: "value == 'Overwrites remoteBody'")).firstMatch
        let prose = table.textViews.matching(NSPredicate(format: "value BEGINSWITH 'Only the first row'")).firstMatch
        XCTAssertEqual(first.frame.minX, table.frame.minX + 16, accuracy: 1)
        XCTAssertEqual(last.frame.maxX, table.frame.maxX - 16, accuracy: 1)
        XCTAssertEqual(prose.frame.midX, table.frame.midX, accuracy: 1)
        XCTAssertEqual(prose.frame.width, 640, accuracy: 1)
        // The prose can be behind the navigation bar after the pane rotates.
        let edge = table.coordinate(withNormalizedOffset: CGVector(dx: 1, dy: 0.5)).withOffset(CGVector(dx: -60, dy: 0))
        edge.press(forDuration: 0.1, thenDragTo: edge.withOffset(CGVector(dx: 0, dy: 220)))
        XCTAssertTrue(latest.waitForExistence(timeout: 5))
        shot(app, "wide-transcript-scrolled")
    }

    func testSidebarReturnsToLatestReply() throws {
        try XCTSkipUnless(UIDevice.current.userInterfaceIdiom == .pad, "Requires a sidebar")
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launch()
        XCUIDevice.shared.orientation = .landscapeLeft
        defer { XCUIDevice.shared.orientation = .portrait }
        app.buttons["sampleWorkspace"].tap()
        let notes = app.cells["agent-notes-sync"]
        XCTAssertTrue(notes.waitForExistence(timeout: 10))
        let reply = app.tables["transcript"].textViews.matching(
            NSPredicate(format: "value BEGINSWITH 'The engine now calls'")).firstMatch
        for visit in 1...2 {
            notes.tap()
            XCTAssertTrue(app.buttons["minimizeQuestion"].waitForExistence(timeout: 10))
            XCTAssertTrue(reply.wait(for: \.isHittable, toEqual: true, timeout: 5), "Reply obscured on visit \(visit)")
            shot(app, "visit-\(visit)")
            XCTAssertFalse(app.buttons["latest"].exists)
            if visit == 1 {
                app.cells["agent-release-docs"].tap()
                XCTAssertTrue(app.buttons["waitingBanner"].waitForExistence(timeout: 10))
                shot(app, "between-visits")
            }
        }
    }

    func testSidebarSwitchesOneConversationAndRestoresSelection() throws {
        try XCTSkipUnless(UIDevice.current.userInterfaceIdiom == .pad, "Requires a sidebar")
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launch()
        app.buttons["sampleWorkspace"].tap()
        let docs = app.cells["agent-release-docs"]
        XCTAssertTrue(docs.waitForExistence(timeout: 10))
        docs.tap()
        let input = app.textViews["input"]
        XCTAssertTrue(input.waitForExistence(timeout: 10))
        XCTAssertLessThan(docs.frame.maxX, input.frame.minX)
        XCTAssertTrue(docs.isSelected)
        shot(app, "sidebar")
        app.buttons["toggleAgents"].tap()
        XCTAssertTrue(docs.waitForNonExistence(timeout: 5))
        app.buttons["toggleAgents"].tap()
        XCTAssertTrue(docs.waitForExistence(timeout: 5))
        let waiting = app.buttons["waitingBanner"]
        XCTAssertTrue(waiting.waitForExistence(timeout: 10))
        waiting.tap()
        let notes = app.cells["agent-notes-sync"]
        XCTAssertTrue(notes.isSelected)
        let minimize = app.buttons["minimizeQuestion"]
        XCTAssertTrue(minimize.waitForExistence(timeout: 10))
        minimize.tap()
        XCTAssertEqual(app.textViews.matching(identifier: "input").count, 1)
        docs.tap()
        XCTAssertTrue(docs.isSelected)
        app.terminate()
        app.launch()
        app.buttons["sampleWorkspace"].tap()
        XCTAssertTrue(input.waitForExistence(timeout: 10))
        XCTAssertTrue(docs.isSelected)
        XCUIDevice.shared.orientation = .landscapeLeft
        defer { XCUIDevice.shared.orientation = .portrait }
        XCTAssertTrue(docs.waitForExistence(timeout: 5))
        XCTAssertLessThan(docs.frame.maxX, input.frame.minX)
        shot(app, "sidebar-landscape")
    }

    func testAccessibleTextExpandsRows() throws {
        try XCTSkipUnless(UIDevice.current.userInterfaceIdiom == .pad, "Requires a sidebar")
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launchArguments += ["-UIPreferredContentSizeCategoryName", "UICTContentSizeCategoryAccessibilityL"]
        app.launch()
        app.buttons["sampleWorkspace"].tap()
        let notes = app.cells["agent-notes-sync"]
        XCTAssertTrue(notes.waitForExistence(timeout: 10))
        XCTAssertGreaterThan(notes.frame.height, 150)
        XCTAssertTrue(notes.isHittable)
        shot(app, "sidebar-large-text")
    }

    func testSwitchTypingBetweenTwoVisibleSessions() throws {
        try XCTSkipUnless(UIDevice.current.userInterfaceIdiom == .pad, "Requires two visible panes")
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launch()
        app.buttons["sampleWorkspace"].tap()
        let docs = app.cells["agent-release-docs"]
        XCTAssertTrue(docs.waitForExistence(timeout: 10))
        docs.tap()
        openBeside(app)
        let minimize = app.buttons["minimizeQuestion"]
        XCTAssertTrue(minimize.waitForExistence(timeout: 10))
        minimize.tap()
        let fields = app.textViews.matching(identifier: "input")
        let left = fields.element(boundBy: 0)
        let right = fields.element(boundBy: 1)
        XCTAssertTrue(right.waitForExistence(timeout: 10))
        XCTAssertLessThan(left.frame.maxX, right.frame.minX)
        left.tap()
        left.typeText("release draft")
        right.tap()
        right.typeText("unrelated draft")
        XCTAssertEqual(left.value as? String, "release draft")
        XCTAssertEqual(right.value as? String, "unrelated draft")
        let keyboard = app.keyboards.firstMatch
        XCTAssertTrue(keyboard.waitForExistence(timeout: 5))
        XCTAssertLessThanOrEqual(right.frame.maxY, keyboard.frame.minY + 1)
        let screenshot = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        screenshot.name = "tablet-switch"
        screenshot.lifetime = .keepAlways
        add(screenshot)
        left.tap()
        app.buttons.matching(identifier: "send").element(boundBy: 0).tap()
        let empty = XCTNSPredicateExpectation(
            predicate: NSPredicate(format: "value == nil OR value == '' OR value == 'Message'"), object: left)
        XCTAssertEqual(XCTWaiter().wait(for: [empty], timeout: 5), .completed)
        XCTAssertEqual(right.value as? String, "unrelated draft")
    }

    func testTitleMenuSwitchesThePaneItBelongsTo() throws {
        try XCTSkipUnless(UIDevice.current.userInterfaceIdiom == .pad, "Requires two visible panes")
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launch()
        app.buttons["sampleWorkspace"].tap()
        let docs = app.cells["agent-release-docs"]
        XCTAssertTrue(docs.waitForExistence(timeout: 10))
        docs.tap()
        openBeside(app)
        let minimize = app.buttons["minimizeQuestion"]
        XCTAssertTrue(minimize.waitForExistence(timeout: 10))
        minimize.tap()
        let right = app.textViews.matching(identifier: "input").element(boundBy: 1)
        XCTAssertTrue(right.waitForExistence(timeout: 10))
        right.tap()
        right.typeText("keep in the right pane")

        let docsMenu = app.navigationBars.buttons.matching(NSPredicate(
            format: "label BEGINSWITH 'Document the release process' AND label ENDSWITH 'Actions Menu'")).firstMatch
        XCTAssertTrue(docsMenu.waitForExistence(timeout: 5))
        docsMenu.tap()
        let dashboard = app.descendants(matching: .any).matching(identifier: "switch-dash-dark").firstMatch
        XCTAssertTrue(dashboard.waitForExistence(timeout: 5))
        dashboard.tap()

        let dashboardMenu = app.navigationBars.buttons.matching(NSPredicate(
            format: "label BEGINSWITH 'Plan dark mode for the dashboard' AND label ENDSWITH 'Actions Menu'")).firstMatch
        XCTAssertTrue(dashboardMenu.waitForExistence(timeout: 10))
        XCTAssertTrue(minimize.waitForExistence(timeout: 10))
        minimize.tap()
        XCTAssertLessThan(dashboardMenu.frame.midX, right.frame.midX)
        XCTAssertEqual(right.value as? String, "keep in the right pane")
    }

    /// iPhone: the list groups agents by what needs the reader and finds one by search; switching to another agent
    /// and back keeps the unsent text and the place in the transcript.
    func testListSearchAndSwitchKeepsDraftAndPosition() throws {
        try XCTSkipUnless(UIDevice.current.userInterfaceIdiom == .phone, "Compact navigation")
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launch()
        app.buttons["sampleWorkspace"].tap()
        let notes = app.cells["agent-notes-sync"]
        XCTAssertTrue(notes.waitForExistence(timeout: 20))
        let docs = app.cells["agent-release-docs"]
        XCTAssertTrue(docs.exists)
        XCTAssertLessThan(notes.frame.minY, docs.frame.minY, "waiting agents are listed before idle ones")
        XCTAssertTrue(notes.label.hasPrefix("Fix offline sync conflicts"))
        XCTAssertTrue(notes.label.contains("Needs you"))
        XCTAssertTrue(docs.label.hasPrefix("Document the release process"))
        XCTAssertGreaterThanOrEqual(notes.frame.height, 70)
        XCTAssertEqual(app.staticTexts.matching(NSPredicate(format: "label == 'Needs you · 3'")).count, 1)
        shot(app, "30-list-groups")

        let search = app.searchFields.firstMatch
        XCTAssertTrue(search.waitForExistence(timeout: 5))
        search.tap()
        search.typeText("notes")
        XCTAssertTrue(notes.waitForExistence(timeout: 5))
        XCTAssertFalse(docs.exists, "search left an unrelated agent in the list")
        shot(app, "31-search")
        notes.tap()

        let minimize = app.buttons["minimizeQuestion"]
        if minimize.waitForExistence(timeout: 10) { minimize.tap() }
        app.buttons["more"].tap()
        let top = app.buttons["Top of Transcript"]
        if top.waitForExistence(timeout: 5) { top.tap() } else { app.menuItems["Top of Transcript"].tap() }
        let table = app.tables["transcript"]
        XCTAssertTrue(app.buttons["latest"].waitForExistence(timeout: 5), "the transcript is not away from its end")
        let prompt = table.textViews.matching(NSPredicate(format: "value BEGINSWITH 'Edits I make offline'")).firstMatch
        XCTAssertTrue(prompt.isHittable)
        let input = app.textViews["input"]
        input.tap()
        input.typeText("keep this draft")

        let banner = app.buttons["waitingBanner"]
        XCTAssertTrue(banner.waitForExistence(timeout: 10))
        banner.tap()
        XCTAssertTrue(app.buttons["more"].waitForExistence(timeout: 10))
        if minimize.waitForExistence(timeout: 10) { minimize.tap() }
        XCTAssertFalse(app.textViews["input"].value as? String == "keep this draft", "the draft crossed to another agent")
        shot(app, "32-other-agent")

        app.navigationBars.firstMatch.buttons.matching(NSPredicate(format: "label ENDSWITH 'Actions Menu'")).firstMatch.tap()
        let back = app.descendants(matching: .any).matching(identifier: "switch-notes-sync").firstMatch
        if !back.waitForExistence(timeout: 5) {
            shot(app, "34-no-menu")
            let text = XCTAttachment(string: app.debugDescription)
            text.lifetime = .keepAlways
            add(text)
        }
        XCTAssertTrue(back.exists, "the title menu did not list the agent")
        back.tap()

        XCTAssertTrue(app.buttons["latest"].waitForExistence(timeout: 10), "the reader was returned to the end")
        XCTAssertTrue(prompt.isHittable, "the first prompt was no longer visible after switching back")
        XCTAssertTrue(minimize.waitForExistence(timeout: 10))
        minimize.tap()
        let restored = app.textViews["input"]
        XCTAssertTrue(restored.waitForExistence(timeout: 10))
        XCTAssertEqual(restored.value as? String, "keep this draft")
        shot(app, "33-switched-back")
    }

    func testSentUserMessageIsVisibleOnWidePane() throws {
        try XCTSkipUnless(UIDevice.current.userInterfaceIdiom == .pad, "Wide transcript")
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launch()
        app.buttons["sampleWorkspace"].tap()
        let docs = app.cells["agent-release-docs"]
        XCTAssertTrue(docs.waitForExistence(timeout: 20))
        docs.tap()
        XCUIDevice.shared.orientation = .landscapeLeft
        defer { XCUIDevice.shared.orientation = .portrait }
        let table = app.tables["transcript"]
        let input = app.textViews["input"]
        XCTAssertTrue(input.waitForExistence(timeout: 20))
        input.tap()
        let prompt = "Tell me what you need"
        input.typeText(prompt)
        let send = app.buttons["send"]
        XCTAssertTrue(send.waitForExistence(timeout: 5))
        send.tap()
        let sent = table.textViews.matching(NSPredicate(format: "value == %@", prompt)).firstMatch
        XCTAssertTrue(sent.waitForExistence(timeout: 10))
        XCTAssertGreaterThan(table.frame.width, 672)
        XCTAssertGreaterThan(sent.frame.width, 100)
        app.buttons["toggleAgents"].tap()
        XCTAssertTrue(docs.waitForNonExistence(timeout: 5))
        shot(app, "ipad-sent")
        XCTAssertGreaterThan(sent.frame.width, 100)
        XCTAssertEqual(sent.frame.maxX, table.frame.midX + 320 - 16, accuracy: 1)
    }

    private func shot(_ app: XCUIApplication, _ name: String) {
        let attachment = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
    }
}
