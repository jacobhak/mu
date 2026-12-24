import XCTest

/// What the transcript shows inside a reply and a tool card: diffs, code, Quick Look and text selection.
final class TranscriptContentUITests: XCTestCase {
    private lazy var app = XCUIApplication()

    override func setUp() {
        continueAfterFailure = false
    }

    func testEditDiffKeepsItsMarkersInTheToolCard() {
        let table = open(depth: 2)
        let diff = output(containing: "\n+Releases are cut by maintainers")
        reveal(diff, in: table)
        let lines = diff.value as? String ?? ""
        XCTAssertTrue(lines.contains("\n-Run `scripts/check.sh`"), "the removed line keeps its marker")
        XCTAssertTrue(lines.contains("\n ## Contributing"), "context lines stay unmarked")
    }

    func testQuickLookOpensFromAToolCard() {
        let table = open(depth: 1)
        let card = header(containing: "release.sh")
        reveal(card, in: table)
        card.press(forDuration: 1)
        app.buttons["Quick Look release.sh"].tap()
        closePreview()
        card.press(forDuration: 1)
        app.buttons["Preview Output"].tap()
        closePreview()
    }

    func testQuoteSelectedReplyText() {
        let table = open()
        let reply = sampleReply(in: table)
        reply.coordinate(withNormalizedOffset: CGVector(dx: 0, dy: 0.5))
            .withOffset(CGVector(dx: -8, dy: 0)).press(forDuration: 1)
        XCTAssertFalse(menuItem("Select Text…").exists)
        shot("reply-word-1")
        // Inside "Last", the first word of the closing line.
        pressLastLine(of: reply)
        XCTAssertTrue(menuItem("Copy").waitForExistence(timeout: 5), "no native selection menu: \(app.debugDescription)")
        shot("reply-word-2")
        choose("Quote")
        XCTAssertEqual(quotedDraft().trimmingCharacters(in: .whitespacesAndNewlines), "> Last")
        shot("reply-word-3")
    }

    func testQuoteAllAcrossProseListAndCode() {
        let table = open()
        pressLastLine(of: sampleReply(in: table))
        choose("Select All")
        shot("reply-all-1")
        choose("Quote")
        let draft = quotedDraft()
        XCTAssertTrue(draft.hasPrefix("> First paragraph of the sample: café, naïve and 🎉"), draft)
        for line in ["> •\tanother list item", "> fn resolve(local: &Note, remote: &Note) -> Vec<Note> {", "> Last paragraph of the sample."] {
            XCTAssertTrue(draft.contains(line), draft)
        }
        shot("reply-all-2")
        app.textViews["input"].swipeDown()
        shot("reply-all-3")
    }

    private func selectTableWord() -> XCUIElement {
        app.launchArguments = ["-MuSampleAgent", "notes-sync", "-mu.device.foldDepth", "0"]
        app.launch()
        let table = app.tables["transcript"]
        XCTAssertTrue(table.waitForExistence(timeout: 20))
        let minimize = app.buttons["minimizeQuestion"]
        XCTAssertTrue(minimize.waitForExistence(timeout: 20))
        minimize.tap()
        app.buttons["more"].tap()
        choose("Find in Conversation")
        let field = app.textFields["findField"]
        XCTAssertTrue(field.waitForExistence(timeout: 5))
        field.typeText("Tunnel commute")
        app.buttons["findClose"].tap()
        let cell = table.textViews.matching(NSPredicate(format: "value == 'Tunnel commute on the phone'")).firstMatch
        XCTAssertTrue(cell.waitForExistence(timeout: 10), table.debugDescription)
        reveal(cell, in: table)
        shot("table-1")
        // Inside the cell's first line, past its text inset.
        cell.coordinate(withNormalizedOffset: .zero).withOffset(CGVector(dx: 30, dy: 20)).press(forDuration: 1.2)
        let showing = menuItem("Copy").waitForExistence(timeout: 5)
        shot("table-2")
        XCTAssertTrue(showing, app.debugDescription)
        return cell
    }

    func testDragAcrossTableCells() {
        let cell = selectTableWord()
        let next = app.textViews.matching(NSPredicate(format: "value BEGINSWITH 'A newer copy saved'")).firstMatch
        let handle = cell.coordinate(withNormalizedOffset: .zero).withOffset(CGVector(dx: 65, dy: 35))
        let target = next.coordinate(withNormalizedOffset: .zero).withOffset(CGVector(dx: 100, dy: 20))
        handle.press(forDuration: 0.1, thenDragTo: target)
        shot("drag-1")
        choose("Quote")
        let draft = quotedDraft()
        XCTAssertTrue(draft.hasPrefix("> Tunnel commute on the phone\tA newer"), draft)
        XCTAssertFalse(draft.contains("from the tablet"), draft)
        shot("drag-2")
    }

    func testDragToOffscreenColumn() {
        let cell = selectTableWord()
        let handle = cell.coordinate(withNormalizedOffset: .zero).withOffset(CGVector(dx: 65, dy: 35))
        let edge = app.coordinate(withNormalizedOffset: .zero)
            .withOffset(CGVector(dx: app.frame.width - 20, dy: cell.frame.minY + 20))
        handle.press(forDuration: 0.1, thenDragTo: edge, withVelocity: .slow, thenHoldForDuration: 1.5)
        shot("drag-edge")
        choose("Quote")
        let draft = quotedDraft()
        XCTAssertTrue(draft.hasPrefix("> Tunnel commute on the phone\tA newer"), draft)
        XCTAssertTrue(draft.contains("\tOverwrites"), draft)
        XCTAssertFalse(draft.contains("Airplane mode"), draft)
    }

    func testQuoteAcrossMarkdownTable() {
        _ = selectTableWord()
        choose("Select All")
        shot("table-3")
        choose("Quote")
        var rest = quotedDraft()[...]
        let draft = String(rest)
        for text in ["What goes wrong", "pushes each queued note",
                     "Tunnel commute on the phone", "A newer copy saved from the tablet", "Overwrites remoteBody",
                     "Airplane mode on the tablet", "The same copy the edit started from", "Pushes the note, and nothing is lost",
                     "Only the first row needs the resolver"] {
            guard let found = rest.range(of: text) else {
                XCTFail("\(text) is missing or out of order: \(draft)")
                break
            }
            rest = rest[found.upperBound...]
        }
        shot("table-4")
    }

    func testTranscriptContentInLightDarkAndCustom() {
        for look in ["light", "dark", "custom"] {
            let table = open(depth: 2, ["-mu.device.theme", look.capitalized])
            let diff = output(containing: "\n+Releases are cut by maintainers")
            reveal(diff, in: table)
            shot("transcript-diff-\(look)")
            let script = output(containing: "gh release")
            reveal(script, in: table)
            shot("transcript-read-\(look)")
            let reply = sampleReply(in: table)
            shot("transcript-code-\(look)")
            pressLastLine(of: reply)
            XCTAssertTrue(menuItem("Copy").waitForExistence(timeout: 5), "no native selection menu")
            shot("transcript-select-\(look)")
            app.terminate()
        }
    }

    func testRichMarkdownOpensAFileAtItsLine() {
        let table = open()
        shot("transcript-before-question")
        send("show a release note example")
        let rendered = reply(containing: "scripts/check.sh:6", in: table)
        table.coordinate(withNormalizedOffset: CGVector(dx: 0.015, dy: 0.25)).tap()
        reveal(rendered, in: table)
        let shown = rendered.value as? String ?? ""
        XCTAssertTrue(shown.hasPrefix("Important\nRun the checks"), shown)
        XCTAssertTrue(shown.contains("diff · scripts/check.sh\n@@ -6 +6 @@\n-cargo test\n+cargo test --locked"), shown)
        XCTAssertTrue(shown.contains("a13cd42"), shown)
        shot("transcript-rich-markdown")

        let link = rendered.links["scripts/check.sh:6"]
        if link.exists {
            link.tap()
        } else {
            // UIKit may expose its text view as one accessibility element instead of one per link.
            rendered.coordinate(withNormalizedOffset: CGVector(dx: 0, dy: 1))
                .withOffset(CGVector(dx: 36, dy: -10)).tap()
        }
        let file = app.textViews["inspectionFileText"]
        XCTAssertTrue(file.waitForExistence(timeout: 10), "the host file did not open")
        XCTAssertTrue((file.value as? String ?? "").contains("cargo test"))
        XCTAssertTrue(app.staticTexts["Line 6"].waitForExistence(timeout: 5), app.navigationBars.debugDescription)
        shot("transcript-host-file-line")
    }

    func testClipboardBangStaysAMessageInComposer() { verifyClipboardBang(useEditor: false) }

    func testClipboardBangStaysAMessageInEditor() { verifyClipboardBang(useEditor: true) }

    private func verifyClipboardBang(useEditor: Bool) {
        let table = open()
        send("show a literal shell example")
        let sample = reply(containing: "!printf café", in: table)
        table.coordinate(withNormalizedOffset: CGVector(dx: 0.015, dy: 0.25)).tap()
        reveal(sample, in: table)
        pressLastLine(of: sample)
        choose("Select All")
        choose("Copy")

        let input = app.textViews["input"]
        let sent = table.textViews.matching(NSPredicate(format: "identifier == 'sentPrompt' AND value == %@", "!printf café"))
        let editor: XCUIElement
        if useEditor {
            app.buttons["attach"].tap()
            app.buttons["Full-Screen Editor"].tap()
            editor = app.textViews["editorText"]
            XCTAssertTrue(editor.waitForExistence(timeout: 10))
        } else {
            editor = input
            editor.tap()
        }
        XCTAssertTrue(app.keyboards.firstMatch.waitForExistence(timeout: 5))
        let paste = app.descendants(matching: .any).matching(NSPredicate(format: "label == %@", "Paste")).firstMatch
        if !paste.exists { editor.tap() }
        XCTAssertTrue(paste.waitForExistence(timeout: 5), "the edit menu did not offer Paste")
        paste.tap()
        let pasted = NSPredicate(format: "value == %@", "!printf café")
        XCTAssertEqual(XCTWaiter.wait(for: [XCTNSPredicateExpectation(predicate: pasted, object: editor)], timeout: 5),
                       .completed, "the clipboard text did not reach the editor")
        if useEditor {
            shot("composer-pasted-editor")
            app.buttons["doneEditor"].tap()
            XCTAssertTrue(editor.waitForNonExistence(timeout: 10))
        }
        XCTAssertEqual(input.value as? String, "!printf café")
        XCTAssertFalse(sent.firstMatch.exists, "pasting or closing the editor sent the draft")
        if !useEditor { shot("composer-pasted-draft") }
        app.buttons["send"].tap()
        _ = reply(containing: "The pasted example arrived as a message.", in: table)
    }

    func testTypedBangRunsOnTheHost() {
        let table = open()
        send("!printf first")
        _ = reply(containing: "Sample shell · include output: printf first", in: table)
        send("!!printf second")
        _ = reply(containing: "Sample shell · keep output out: printf second", in: table)
    }

    private func send(_ text: String) {
        let input = app.textViews["input"]
        input.tap()
        input.typeText(text)
        app.buttons["send"].tap()
    }

    private func reply(containing text: String, in table: XCUIElement) -> XCUIElement {
        let view = table.textViews.matching(NSPredicate(format: "value CONTAINS %@ AND identifier != 'sentPrompt'", text)).firstMatch
        XCTAssertTrue(view.waitForExistence(timeout: 20), "no transcript reply containing \(text): \(table.debugDescription)")
        return view
    }

    /// `depth` is how open the work starts: 0 compact, 1 outline, 2 expanded.
    private func open(depth: Int = 0, _ arguments: [String] = []) -> XCUIElement {
        app.launchArguments = ["-MuSampleAgent", "release-docs", "-mu.device.foldDepth", "\(depth)"] + arguments
        app.launch()
        let table = app.tables["transcript"]
        XCTAssertTrue(table.waitForExistence(timeout: 20))
        XCTAssertTrue(app.textViews["input"].waitForExistence(timeout: 10))
        return table
    }

    /// Asks the sample for a reply with prose, a list and two code blocks.
    private func sampleReply(in table: XCUIElement) -> XCUIElement {
        let input = app.textViews["input"]
        input.tap()
        input.typeText("show me a code sample")
        app.buttons["send"].tap()
        let reply = table.textViews.matching(NSPredicate(format: "value CONTAINS 'Last paragraph of the sample'")).firstMatch
        XCTAssertTrue(reply.waitForExistence(timeout: 20), table.debugDescription)
        // A tap in the transcript margin dismisses the keyboard without selecting anything.
        table.coordinate(withNormalizedOffset: CGVector(dx: 0.015, dy: 0.25)).tap()
        app.buttons["more"].tap()
        let latest = app.descendants(matching: .any).matching(NSPredicate(format: "label == 'Latest'")).firstMatch
        XCTAssertTrue(latest.waitForExistence(timeout: 5))
        latest.tap()
        reveal(reply, in: table)
        return reply
    }

    private func pressLastLine(of view: XCUIElement) {
        view.coordinate(withNormalizedOffset: CGVector(dx: 0, dy: 1)).withOffset(CGVector(dx: 16, dy: -10))
            .press(forDuration: 1.2)
    }

    private func menuItem(_ label: String) -> XCUIElement {
        app.descendants(matching: .any).matching(NSPredicate(format: "label == %@", label)).firstMatch
    }

    private func choose(_ label: String) {
        let item = menuItem(label)
        // The edit menu pages the actions that do not fit.
        for _ in 0..<4 where !item.waitForExistence(timeout: 2) {
            let more = app.descendants(matching: .any)
                .matching(NSPredicate(format: "label == 'Next Page'")).firstMatch
            guard more.exists else { break }
            more.tap()
        }
        if !item.exists { shot("missing-\(label)") }
        XCTAssertTrue(item.exists, "the selection menu has no \(label): \(app.debugDescription)")
        item.tap()
    }

    private func quotedDraft() -> String {
        let input = app.textViews["input"]
        let quoted = NSPredicate(format: "value BEGINSWITH '> '")
        XCTAssertEqual(XCTWaiter.wait(for: [XCTNSPredicateExpectation(predicate: quoted, object: input)], timeout: 5),
                       .completed, "Quote did not reach the draft")
        return input.value as? String ?? ""
    }

    private func closePreview() {
        XCTAssertTrue(app.otherElements["filePreview"].waitForExistence(timeout: 15), "Quick Look did not appear")
        shot("transcript-quicklook")
        let done = app.buttons["QLOverlayDoneButtonAccessibilityIdentifier"]
        done.tap()
        XCTAssertTrue(done.waitForNonExistence(timeout: 10))
    }

    private func header(containing text: String) -> XCUIElement {
        app.buttons.matching(NSPredicate(format: "identifier == 'toolHeader' AND label CONTAINS %@", text)).firstMatch
    }

    private func output(containing text: String) -> XCUIElement {
        app.textViews.matching(NSPredicate(format: "identifier == 'toolOutput' AND value CONTAINS %@", text)).firstMatch
    }

    private func reveal(_ element: XCUIElement, in table: XCUIElement) {
        func visible() -> Bool {
            guard element.exists, let frame = try? element.snapshot().frame, !frame.isEmpty else { return false }
            return table.frame.contains(CGPoint(x: frame.midX, y: frame.midY))
        }
        for _ in 0..<8 where !visible() { table.swipeDown() }
        for _ in 0..<12 where !visible() { table.swipeUp(velocity: .slow) }
        XCTAssertTrue(visible(), "\(element) is not on screen")
    }

    private func shot(_ name: String) {
        if ProcessInfo.processInfo.environment["MU_SKIP_SHOTS"] == "1" { return }
        let attachment = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
    }
}
