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

    func testSelectingAReplyInTheSheetQuotesItIntoTheDraft() {
        let table = open()
        openSheet(on: sampleReply(in: table))
        let quote = app.buttons["selectTextQuote"]
        XCTAssertFalse(quote.isEnabled, "nothing is selected yet")
        let document = app.textViews["selectTextDocument"]
        document.coordinate(withNormalizedOffset: .zero).withOffset(CGVector(dx: 50, dy: 30)).press(forDuration: 1.2)
        XCTAssertTrue(quote.wait(for: \.isEnabled, toEqual: true, timeout: 5), "a long press selects a word")
        // One document: everything from the first paragraph to the last can be one selection.
        app.buttons["selectTextAll"].tap()
        quote.tap()
        XCTAssertTrue(document.waitForNonExistence(timeout: 5), "quoting closes the sheet")
        let draft = app.textViews["input"].value as? String ?? ""
        XCTAssertTrue(draft.hasPrefix("> First paragraph of the sample: café, naïve and 🎉"), draft)
        for line in ["> • another list item", "> fn resolve(local: &Note, remote: &Note) -> Vec<Note> {", "> Last paragraph of the sample."] {
            XCTAssertTrue(draft.contains(line), draft)
        }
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
            openSheet(on: reply)
            app.textViews["selectTextDocument"].coordinate(withNormalizedOffset: .zero)
                .withOffset(CGVector(dx: 50, dy: 30)).press(forDuration: 1.2)
            shot("transcript-select-\(look)")
            app.terminate()
        }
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
        XCTAssertTrue(reply.waitForExistence(timeout: 20))
        // A tap in the transcript margin dismisses the keyboard without selecting anything.
        table.coordinate(withNormalizedOffset: CGVector(dx: 0.015, dy: 0.25)).tap()
        app.buttons["more"].tap()
        let latest = app.descendants(matching: .any).matching(NSPredicate(format: "label == 'Latest'")).firstMatch
        XCTAssertTrue(latest.waitForExistence(timeout: 5))
        latest.tap()
        reveal(reply, in: table)
        return reply
    }

    private func openSheet(on reply: XCUIElement) {
        // The row's margin, outside the text, where the long press belongs to the reply.
        let margin = reply.coordinate(withNormalizedOffset: CGVector(dx: 0, dy: 0.5)).withOffset(CGVector(dx: -8, dy: 0))
        margin.press(forDuration: 1)
        let select = app.buttons["Select Text…"]
        XCTAssertTrue(select.waitForExistence(timeout: 5), "the reply has no long-press menu")
        select.tap()
        XCTAssertTrue(app.textViews["selectTextDocument"].waitForExistence(timeout: 5))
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
