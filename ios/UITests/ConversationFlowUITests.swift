import XCTest

/// The conversation on the sample workspace with real touches: turns and work groups fold and unfold through three
/// depths, calls open to their details, JSON is compressed, markdown reads as rich text and grids, find walks matches into
/// folded groups, and blocks are selected and quoted together.
final class ConversationFlowUITests: XCTestCase {
    private var app: XCUIApplication!

    override func setUp() {
        continueAfterFailure = false
        app = XCUIApplication()
    }

    func testPromptImageOpensFromTranscript() {
        app.launchArguments = ["-MuSampleAgent", "release-docs", "-MuSeedAttachment"]
        app.launch()
        let table = app.tables["transcript"]
        let send = app.buttons["send"]
        XCTAssertTrue(send.wait(for: \.isEnabled, toEqual: true, timeout: 15))
        send.tap()
        let image = table.buttons["transcriptImage"].firstMatch
        XCTAssertTrue(image.waitForExistence(timeout: 10))
        reveal(image, in: table)
        XCTAssertTrue(image.wait(for: \.label, toEqual: "View attached image", timeout: 10))
        if app.frame.width > 760 {
            XCTAssertEqual(table.frame.midX, app.frame.midX, accuracy: 2)
            XCTAssertLessThan(table.frame.width, app.frame.width)
            XCTAssertEqual(app.buttons["attach"].frame.minX - table.frame.minX,
                           table.frame.maxX - app.buttons["send"].frame.maxX, accuracy: 3)
        }
        shot("prompt-image")
        image.tap()
        XCTAssertTrue(app.images["artifactImageView"].waitForExistence(timeout: 5))
        XCTAssertFalse(app.buttons["removeFromPreview"].exists)
    }

    /// Enters through the Connect screen and the agent list; the other tests launch straight into their agent.
    func testFailedToolDetails() {
        app.launch()
        let sample = app.buttons["sampleWorkspace"]
        XCTAssertTrue(sample.waitForExistence(timeout: 20), "Explore sample workspace is not on the Connect screen")
        sample.tap()
        let row = app.cells["agent-notes-sync"]
        XCTAssertTrue(row.waitForExistence(timeout: 20))
        row.tap()
        minimizeQuestion()
        let table = app.tables["transcript"]
        XCTAssertTrue(table.waitForExistence(timeout: 20))
        shot("19-opened")

        // The run of calls is one folded group; its heading says that one of them failed.
        let work = group(containing: "1 of 4 failed")
        reveal(work, in: table)
        XCTAssertEqual(work.value as? String, "collapsed")
        XCTAssertFalse(header(containing: "swift test").exists, "a folded group does not list its calls")
        work.tap()
        XCTAssertEqual(work.value as? String, "expanded")

        let failed = header(containing: "swift test")
        reveal(failed, in: table)
        XCTAssertEqual(failed.value as? String, "collapsed")
        XCTAssertFalse(app.textViews["toolOutput"].exists, "folded cards do not show their output")
        XCTAssertFalse(app.staticTexts["toolPreview"].exists, "a folded card shows no raw output preview")
        shot("20-folded")

        // Unfolding shows the real command output.
        failed.tap()
        let output = app.textViews["toolOutput"]
        XCTAssertTrue(output.waitForExistence(timeout: 5), "tapping a card did not show its output")
        let log = output.value as? String ?? ""
        XCTAssertTrue(log.contains("testConflictKeepsBoth"), log)
        XCTAssertTrue(log.contains("the second device's edit was lost"), "error line missing")
        XCTAssertEqual(failed.value as? String, "expanded")
        shot("21-unfolded-failure")
        failed.tap()
        XCTAssertTrue(output.waitForNonExistence(timeout: 5), "tapping again did not fold the card")
    }

    /// Ctrl+O walks compact, outline, expanded and back; a turn folds to its prompt.
    func testFoldDepthsAndGroups() {
        openNotesSync()
        let table = app.tables["transcript"]
        menu("Top of Transcript")

        // Compact: the turn is open, its work is folded into groups, and no call is listed.
        let turn = app.buttons["turnToggle"]
        XCTAssertTrue(turn.waitForExistence(timeout: 10))
        XCTAssertEqual(turn.value as? String, "expanded")
        XCTAssertTrue(turn.label.contains("tool calls"), turn.label)
        let prompt = table.textViews.matching(NSPredicate(format: "value CONTAINS 'Edits I make offline'")).firstMatch
        XCTAssertLessThanOrEqual(turn.frame.maxX, prompt.frame.minX, "response controls must be outside the prompt")
        XCTAssertTrue(turn.label.contains("failed"), "the folded turn still says something failed: \(turn.label)")
        let work = group(containing: "1 of 4 failed")
        reveal(work, in: table)
        XCTAssertEqual(work.value as? String, "collapsed")
        XCTAssertFalse(header(containing: "swift test").exists)
        shot("29-compact")

        // Outline: groups open, with an exploration nested in the work and calls still folded.
        cycleDetail(keyboard: false)
        reveal(work, in: table)
        XCTAssertEqual(work.value as? String, "expanded")
        let explore = group(containing: "Read 1 file and ran 1 search")
        reveal(explore, in: table)
        XCTAssertEqual(explore.value as? String, "expanded")
        let swiftTest = header(containing: "swift test")
        reveal(swiftTest, in: table, olderFirst: false)
        XCTAssertEqual(swiftTest.value as? String, "collapsed")
        XCTAssertFalse(app.textViews["toolOutput"].exists, "outline folds the details of calls")
        shot("30-outline")

        // Expanded: calls open to their commands and output, from the keyboard.
        cycleDetail(keyboard: true)
        XCTAssertTrue(app.staticTexts.matching(NSPredicate(format: "identifier == 'toast' AND label CONTAINS 'Expanded'"))
            .firstMatch.waitForExistence(timeout: 5), "Ctrl+O did not reach the focused conversation")
        reveal(swiftTest, in: table, olderFirst: false)
        XCTAssertEqual(swiftTest.value as? String, "expanded")
        let log = table.textViews.matching(NSPredicate(format: "identifier == 'toolOutput' AND value CONTAINS 'Building for debugging'"))
        XCTAssertTrue(log.firstMatch.waitForExistence(timeout: 5), "expanded depth opens call details")
        shot("31-expanded")

        // Back to compact: groups fold again, and so do the calls opened by the depth.
        cycleDetail(keyboard: false)
        reveal(work, in: table)
        XCTAssertEqual(work.value as? String, "collapsed")
        XCTAssertFalse(header(containing: "swift test").exists)

        // One group opens by itself, and a turn folds to its prompt.
        work.tap()
        XCTAssertEqual(work.value as? String, "expanded")
        XCTAssertTrue(header(containing: "swift test").waitForExistence(timeout: 5))
        menu("Top of Transcript")
        let reply = table.textViews.matching(NSPredicate(format: "value CONTAINS 'Let me look at how queued edits'")).firstMatch
        XCTAssertTrue(reply.waitForExistence(timeout: 5))
        turn.tap()
        XCTAssertEqual(turn.value as? String, "collapsed")
        XCTAssertTrue(reply.waitForNonExistence(timeout: 5), "a folded turn hides its response")
        XCTAssertFalse(work.exists)
        turn.tap()
        XCTAssertEqual(turn.value as? String, "expanded")
        XCTAssertTrue(reply.waitForExistence(timeout: 5))
        XCTAssertEqual(work.value as? String, "expanded", "folding the turn keeps what was opened in it")
    }

    /// Thinking folds into the work around it, and Show Thinking lays it out as plain text instead.
    func testThinking() {
        openNotesSync()
        let table = app.tables["transcript"]
        menu("Top of Transcript")
        let work = group(containing: "1 of 4 failed")
        reveal(work, in: table)
        work.tap()
        let thought = app.buttons["thoughtToggle"]
        reveal(thought, in: table)
        XCTAssertEqual(thought.value as? String, "collapsed")
        let text = table.textViews.matching(NSPredicate(format: "value CONTAINS 'Weighing a resolver hook'")).firstMatch
        XCTAssertFalse(text.exists, "folded thinking shows no text")
        thought.tap()
        XCTAssertEqual(thought.value as? String, "expanded")
        XCTAssertTrue(text.waitForExistence(timeout: 5))
        shot("32-thought-open")

        menu("Show Thinking")
        XCTAssertFalse(app.buttons["thoughtToggle"].exists, "shown thinking has no fold")
        XCTAssertTrue(text.waitForExistence(timeout: 5), "shown thinking is plain text")
        menu("Show Thinking")
        XCTAssertTrue(app.buttons["thoughtToggle"].waitForExistence(timeout: 5), "hidden thinking folds into the work again")
    }

    func testReconnectingOpensOnTheLatestResponse() {
        launch(agent: "notes-sync")
        let table = app.tables["transcript"]
        let reply = table.textViews.matching(NSPredicate(format: "value CONTAINS 'Which strategy'")).firstMatch
        XCTAssertTrue(app.buttons["minimizeQuestion"].waitForExistence(timeout: 20))
        XCTAssertTrue(reply.isHittable)
        shot("35-initial")
        XCTAssertLessThanOrEqual(reply.frame.maxY, table.frame.maxY + 1, "the decision dock obscures the latest reply")
        XCUIDevice.shared.press(.home)
        app.activate()
        XCTAssertTrue(app.buttons["attach"].wait(for: \.isEnabled, toEqual: true, timeout: 15))
        XCTAssertTrue(reply.isHittable, "reconnect started above the current reply")
        XCTAssertLessThanOrEqual(reply.frame.maxY, table.frame.maxY + 1)
        XCTAssertFalse(app.buttons["latest"].exists)
        shot("35-reconnected")
    }

    func testReconnectingKeepsTheReadersPlace() {
        openNotesSync()
        let table = app.tables["transcript"]
        cycleDetail(keyboard: false)
        menu("Top of Transcript")
        let prompt = table.textViews.matching(NSPredicate(format: "value CONTAINS 'Edits I make offline'")).firstMatch
        XCTAssertTrue(prompt.waitForExistence(timeout: 5))
        XCTAssertTrue(app.buttons["latest"].waitForExistence(timeout: 5), "the reader is not above the latest reply")
        let top = prompt.frame.minY
        XCUIDevice.shared.press(.home)
        app.activate()
        let connecting = app.activityIndicators.matching(NSPredicate(format: "label CONTAINS[c] 'connecting'")).firstMatch
        XCTAssertTrue(connecting.waitForNonExistence(timeout: 15), "did not reconnect")
        XCTAssertTrue(prompt.isHittable, "reconnecting moved the reader away")
        XCTAssertEqual(prompt.frame.minY, top, accuracy: 2)
        XCTAssertTrue(app.buttons["latest"].exists)
        shot("36-reconnected-reading")
    }

    func testLiveJobTail() {
        launch(agent: "orders-pagination")
        let card = app.buttons["liveJobToggle"]
        XCTAssertTrue(card.waitForExistence(timeout: 20))
        XCTAssertTrue(card.label.contains("dev-server"))
        let output = app.tables["transcript"].textViews.matching(NSPredicate(format: "value CONTAINS 'limit=500'")).firstMatch
        XCTAssertTrue(output.waitForExistence(timeout: 5))
        XCTAssertFalse((output.value as? String ?? "").contains("listening on"))
        card.tap()
        XCTAssertEqual(card.value as? String, "expanded")
        XCTAssertTrue((output.value as? String ?? "").contains("listening on"))
        XCTAssertTrue(app.tables["transcript"].frame.contains(CGPoint(x: output.frame.midX, y: output.frame.midY)))
        shot("34-live-job")
        cycleDetail(keyboard: false)
        menu("Latest")
        XCTAssertEqual(card.value as? String, "collapsed")
        cycleDetail(keyboard: false)
        menu("Latest")
        XCTAssertEqual(card.value as? String, "expanded")
        reveal(card, in: app.tables["transcript"])
        card.tap()
        XCTAssertEqual(card.value as? String, "collapsed")
    }

    func testSameJobGroup() {
        openNotesSync()
        let table = app.tables["transcript"]
        cycleDetail(keyboard: false)
        menu("Latest")
        let job = group(containing: "Job bg_3")
        reveal(job, in: table)
        XCTAssertEqual(job.value as? String, "expanded")
        let launch = header(containing: "swift build")
        reveal(launch, in: table, olderFirst: false)
        XCTAssertTrue(launch.label.contains("Started"), launch.label)
        launch.tap()
        XCTAssertFalse(app.textViews.matching(NSPredicate(format: "value CONTAINS 'your next turn'")).firstMatch.exists)
        launch.tap()
        reveal(job, in: table)
        job.tap()
        XCTAssertEqual(job.value as? String, "collapsed")
        XCTAssertFalse(header(containing: "swift build").exists)
        shot("33-job-group")
    }

    func testCompactJSONAndMarkdown() {
        openNotesSync()
        let table = app.tables["transcript"]
        menu("Top of Transcript")
        cycleDetail(keyboard: false)
        let curl = header(containing: "curl")
        reveal(curl, in: table, olderFirst: false)
        curl.tap()
        let json = app.textViews["toolOutput"]
        XCTAssertTrue(json.waitForExistence(timeout: 5))
        let compact = json.value as? String ?? ""
        XCTAssertTrue(compact.contains("title: Groceries"), compact)
        XCTAssertTrue(compact.contains("author: {id: u-19, name: Ada, devices: [2 items]}"), compact)
        XCTAssertFalse(compact.contains("\"updatedAt\""), "raw JSON reached the screen")
        shot("22-json-compact")
        curl.tap()

        menu("Find in Conversation")
        let field = app.textFields["findField"]
        XCTAssertTrue(field.waitForExistence(timeout: 5))
        field.typeText("what goes wrong")
        XCTAssertEqual(app.staticTexts["findCount"].label, "1 of 1")
        let prose = table.textViews.matching(NSPredicate(format: "value CONTAINS 'What goes wrong'")).firstMatch
        XCTAssertTrue(prose.waitForExistence(timeout: 5))
        let said = prose.value as? String ?? ""
        XCTAssertTrue(said.contains("versionMismatch") && said.contains("ignores the newer remote copy"), said)
        XCTAssertFalse(said.contains("##") || said.contains("`"), "markdown marks are still showing: \(said)")
        shot("23-markdown")

    }

    func testMarkdownTable() throws {
        openNotesSync()
        menu("Find in Conversation")
        let field = app.textFields["findField"]
        XCTAssertTrue(field.waitForExistence(timeout: 5))
        field.typeText("remotebody")
        XCTAssertEqual(app.staticTexts["findCount"].label, "1 of 1")
        let table = app.tables["transcript"]
        func visibleCell(_ value: String) throws -> CGRect {
            let snapshot = try table.snapshot()
            func frame(in node: XCUIElementSnapshot) -> CGRect? {
                if node.elementType == .textView, (node.value as? String) == value { return node.frame }
                for child in node.children {
                    if let rect = frame(in: child) { return rect }
                }
                return nil
            }
            let rect = try XCTUnwrap(frame(in: snapshot), value)
            XCTAssertFalse(rect.isEmpty)
            XCTAssertTrue(snapshot.frame.contains(rect), "\(value): \(rect) outside \(snapshot.frame)")
            return rect
        }
        let match = try visibleCell("Overwrites remoteBody")
        shot("23-markdown-scrolled")
        let heading = table.textViews.matching(NSPredicate(format: "value == 'What the server holds at push time'")).firstMatch
        XCTAssertTrue(heading.frame.intersects(table.frame))
        app.buttons["findClose"].tap()
        let kept = try visibleCell("Overwrites remoteBody")
        XCTAssertEqual(kept.minX, match.minX, accuracy: 1, "closing Find lost the horizontal position")
        let origin = app.coordinate(withNormalizedOffset: .zero)
        let start = origin.withOffset(CGVector(dx: table.frame.minX + 30, dy: kept.midY))
        let end = origin.withOffset(CGVector(dx: table.frame.maxX - 30, dy: kept.midY))
        start.press(forDuration: 0.05, thenDragTo: end)
        let first = try visibleCell("Tunnel commute on the phone")
        let second = table.textViews.matching(NSPredicate(format: "value BEGINSWITH 'A newer copy saved'")).firstMatch
        XCTAssertEqual(first.minY, second.frame.minY, accuracy: 1)
        XCTAssertEqual(heading.frame.minX, second.frame.minX, accuracy: 1)
        let after = table.textViews.matching(NSPredicate(format: "value BEGINSWITH 'Only the first row'")).firstMatch
        XCTAssertLessThanOrEqual(after.frame.maxX, table.frame.maxX, "the table pushed surrounding prose offscreen")
        shot("23-markdown-table")
    }

    func testFindInConversation() {
        openNotesSync()
        menu("Top of Transcript")
        menu("Find in Conversation")
        let field = app.textFields["findField"]
        XCTAssertTrue(field.waitForExistence(timeout: 5))
        field.typeText("resolver")
        let count = app.staticTexts["findCount"]
        XCTAssertTrue(count.waitForExistence(timeout: 5))
        let first = count.label
        XCTAssertTrue(first.hasPrefix("1 of "), first)
        let total = Int(first.components(separatedBy: " of ").last ?? "") ?? 0
        XCTAssertGreaterThan(total, 1, "the word is in several blocks")
        shot("24-find")
        app.buttons["findNext"].tap()
        XCTAssertEqual(count.label, "2 of \(total)")
        app.buttons["findPrev"].tap()
        app.buttons["findPrev"].tap()
        XCTAssertEqual(count.label, "\(total) of \(total)", "previous wraps to the last match")

        // The failed run's output is inside a folded group: the match opens the group and the call.
        XCTAssertFalse(header(containing: "swift test").exists, "the group is still folded before the match")
        field.clearAndType("the second device")
        XCTAssertEqual(count.label, "1 of 1")
        let output = app.textViews["toolOutput"]
        XCTAssertTrue(output.waitForExistence(timeout: 5), "a match in a folded group did not open it")
        XCTAssertTrue(output.frame.intersects(app.tables["transcript"].frame))
        XCTAssertEqual(group(containing: "1 of 4 failed").value as? String, "expanded")
        shot("28-long-match")
        field.clearAndType("zzz-not-here")
        XCTAssertEqual(count.label, "No matches")
        app.buttons["findClose"].tap()
        XCTAssertTrue(app.otherElements["findBar"].waitForNonExistence(timeout: 5) || !app.textFields["findField"].isHittable)

    }

    func testSelectQuoteAndCopy() {
        openNotesSync()
        let input = app.textViews["input"]
        input.tap()
        input.typeText("keep")
        app.tables["transcript"].tap()
        menu("Select Messages")
        let rows = app.tables["transcript"].cells
        XCTAssertTrue(rows.firstMatch.waitForExistence(timeout: 5))
        XCTAssertFalse(input.exists && input.isHittable, "the composer gives way to the selection bar")
        let viewport = app.tables["transcript"].frame
        let visible = rows.allElementsBoundByIndex.filter {
            let frame = $0.frame
            return viewport.contains(CGPoint(x: frame.midX, y: frame.midY)) && $0.isHittable
        }
        XCTAssertGreaterThanOrEqual(visible.count, 2)
        visible[0].tap()
        visible[1].tap()
        XCTAssertEqual(app.staticTexts["selectionCount"].label, "2 selected")
        shot("25-selecting")
        app.buttons["selectQuote"].tap()
        XCTAssertTrue(input.waitForExistence(timeout: 5))
        let draft = input.value as? String ?? ""
        XCTAssertTrue(draft.hasPrefix("keep\n> "), draft)
        XCTAssertTrue(draft.contains("\n>\n> "), "blocks are quoted one after the other: \(draft)")
        XCTAssertFalse(app.buttons["selectQuote"].exists, "selection ended after quoting")
        shot("26-quoted")

        // Copy leaves a confirmation and ends selection.
        app.tables["transcript"].tap()
        menu("Select Messages")
        app.buttons["selectAll"].tap()
        app.buttons["selectCopy"].tap()
        XCTAssertTrue(app.staticTexts["toast"].waitForExistence(timeout: 5), "copying gave no confirmation")
        XCTAssertEqual(input.value as? String, draft, "copying must not touch the draft")
        shot("27-copied")
    }

    /// A selected group stays selected, and open, when the depth changes under it.
    func testSelectionSurvivesFolding() {
        openNotesSync()
        let table = app.tables["transcript"]
        menu("Top of Transcript")
        let work = group(containing: "1 of 4 failed")
        reveal(work, in: table)
        menu("Select Messages")
        work.tap()
        XCTAssertEqual(app.staticTexts["selectionCount"].label, "1 selected")
        cycleDetail(keyboard: true)
        cycleDetail(keyboard: true)
        cycleDetail(keyboard: true)
        XCTAssertEqual(app.staticTexts["selectionCount"].label, "1 selected", "folding dropped the selection")
        XCTAssertTrue(work.exists, "the selected group is still on screen")
        app.buttons["selectCopy"].tap()
        XCTAssertTrue(app.staticTexts["toast"].waitForExistence(timeout: 5), "copying gave no confirmation")
    }

    private func launch(agent: String) {
        app.launchArguments = ["-MuSampleAgent", agent]
        app.launch()
    }

    private func openNotesSync() {
        launch(agent: "notes-sync")
        minimizeQuestion()
    }

    private func minimizeQuestion() {
        let minimize = app.buttons["minimizeQuestion"]
        XCTAssertTrue(minimize.waitForExistence(timeout: 20))
        minimize.tap()
        XCTAssertTrue(app.buttons["showPending"].waitForExistence(timeout: 5))
    }

    private func header(containing text: String) -> XCUIElement {
        app.buttons.matching(NSPredicate(format: "identifier == 'toolHeader' AND label CONTAINS %@", text)).firstMatch
    }

    private func group(containing text: String) -> XCUIElement {
        app.buttons.matching(NSPredicate(format: "identifier == 'groupHeader' AND label CONTAINS %@", text)).firstMatch
    }

    /// One step of compact, outline, expanded: Ctrl+O, or the same from the menu.
    private func cycleDetail(keyboard: Bool) {
        if keyboard { app.typeKey("o", modifierFlags: .control) } else { menu("Cycle Transcript Detail") }
    }

    private func reveal(_ element: XCUIElement, in table: XCUIElement, olderFirst: Bool = true,
                        file: StaticString = #filePath, line: UInt = #line) {
        func shown() -> Bool {
            guard element.exists else { return false }
            let frame = element.frame
            return !frame.isEmpty && table.frame.contains(CGPoint(x: frame.midX, y: frame.midY)) && element.isHittable
        }
        func step(older: Bool) {
            // Drag in the gutter, outside selectable text, tool context menus and the jump button.
            let from = table.coordinate(withNormalizedOffset: CGVector(dx: 0.97, dy: older ? 0.25 : 0.75))
            let to = table.coordinate(withNormalizedOffset: CGVector(dx: 0.97, dy: older ? 0.75 : 0.25))
            from.press(forDuration: 0.1, thenDragTo: to, withVelocity: .slow, thenHoldForDuration: 0.2)
        }
        for older in [olderFirst, !olderFirst] {
            for _ in 0..<5 {
                if shown() { return }
                step(older: older)
            }
        }
        if shown() { return }
        shot("99-not-found")
        XCTFail("could not scroll to \(element)", file: file, line: line)
    }

    private func menu(_ title: String) {
        app.buttons["more"].tap()
        let item = app.buttons[title]
        if item.waitForExistence(timeout: 5) { item.tap() } else { app.menuItems[title].tap() }
    }

    private func shot(_ name: String) {
        let attachment = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
    }
}

private extension XCUIElement {
    func clearAndType(_ text: String) {
        tap()
        if let current = value as? String, !current.isEmpty {
            typeText(String(repeating: XCUIKeyboardKey.delete.rawValue, count: current.count))
        }
        typeText(text)
    }
}
