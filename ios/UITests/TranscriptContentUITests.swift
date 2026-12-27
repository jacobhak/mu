import XCTest

/// Text selection in a conversation.
final class TranscriptContentUITests: XCTestCase {
    private lazy var app = XCUIApplication()

    override func setUp() {
        continueAfterFailure = false
        app.launchEnvironment["MU_DEMO_PACE_MS"] = "0"
        app.launchEnvironment["MU_DISABLE_ANIMATIONS"] = "1"
    }

    func testCopyFinishedTerminalOutput() {
        _ = open()
        let input = app.textViews["input"]
        input.tap()
        input.typeText("run the installer")
        app.buttons["send"].tap()
        let terminal = app.buttons["terminalOpen"]
        XCTAssertTrue(terminal.waitForExistence(timeout: 15))
        shot("terminal-1")
        terminal.tap()
        let screen = app.descendants(matching: .any)["terminalView"]
        XCTAssertTrue(screen.waitForExistence(timeout: 5))
        shot("terminal-2")
        app.buttons["terminalKeyInterrupt"].tap()
        XCTAssertTrue(app.buttons["terminalClose"].wait(for: \.label, toEqual: "Done", timeout: 10))
        // Press inside “Install” at the start of the sample prompt.
        screen.coordinate(withNormalizedOffset: .zero).withOffset(CGVector(dx: 30, dy: 16)).press(forDuration: 1.2)
        XCTAssertTrue(menuItem("Copy").waitForExistence(timeout: 5))
        shot("terminal-3")
        choose("Copy")
        app.buttons["terminalHide"].tap()
        input.tap()
        input.tap()
        choose("Paste")
        XCTAssertEqual(input.value as? String, "Install")
        shot("terminal-4")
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

    func testTranscriptOpensTheTappedPullRequest() {
        let table = open()
        let reply = table.textViews.matching(NSPredicate(format: "value CONTAINS 'Orders #318'")).firstMatch
        XCTAssertTrue(reply.waitForExistence(timeout: 15))
        shot("link-1")
        reply.coordinate(withNormalizedOffset: CGVector(dx: 0, dy: 1))
            .withOffset(CGVector(dx: 24, dy: -10)).tap()

        let detail = app.tables["pullRequestDetail"]
        XCTAssertTrue(detail.waitForExistence(timeout: 10))
        let body = detail.cells["prBody"].textViews.firstMatch
        XCTAssertTrue(body.waitForExistence(timeout: 10))
        XCTAssertTrue((body.value as? String)?.contains("Cursor paging") == true)
        shot("link-2")
        app.buttons["prDone"].tap()
        XCTAssertTrue(reply.waitForExistence(timeout: 5))
        shot("link-3")
    }

    func testPullRequestDescriptionRendersMarkdown() {
        app.launchArguments = ["-MuSampleAgent", "orders-pagination"]
        app.launch()
        let chip = app.buttons["sessionPrChip"]
        XCTAssertTrue(chip.waitForExistence(timeout: 20), app.debugDescription)
        shot("pr-1")
        chip.tap()

        let detail = app.tables["pullRequestDetail"]
        XCTAssertTrue(detail.waitForExistence(timeout: 15), app.debugDescription)
        let bodyCell = detail.cells["prBody"]
        XCTAssertTrue(bodyCell.waitForExistence(timeout: 15), detail.debugDescription)
        let bodyView = bodyCell.textViews.firstMatch
        XCTAssertTrue(bodyView.waitForExistence(timeout: 5), bodyCell.debugDescription)
        let bodyText = bodyView.value as? String ?? ""
        XCTAssertTrue(bodyText.contains("Summary"), bodyText)
        XCTAssertTrue(bodyText.contains("Cursor paging"), bodyText)
        XCTAssertTrue(bodyText.contains("let page = orders.list(cursor, limit)?;"), bodyText)
        XCTAssertFalse(bodyText.contains("## Summary"), bodyText)
        XCTAssertFalse(bodyText.contains("**Cursor paging**"), bodyText)
        XCTAssertFalse(bodyText.contains("```rust"), bodyText)
        shot("pr-2")

        let commentCell = detail.cells["prComment-IC_1"]
        reveal(commentCell, in: detail)
        let commentView = commentCell.textViews.firstMatch
        XCTAssertTrue(commentView.waitForExistence(timeout: 5), commentCell.debugDescription)
        let commentText = commentView.value as? String ?? ""
        XCTAssertTrue(commentText.contains("(created_at, id)"), commentText)
        XCTAssertFalse(commentText.contains("`(created_at, id)`"), commentText)
        shot("pr-3")
    }

    private func open() -> XCUIElement {
        app.launchArguments = ["-MuSampleAgent", "release-docs", "-mu.device.foldDepth", "0"]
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
        if !item.exists { shot("missing-\(label)", onFailure: true) }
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

    private func reveal(_ element: XCUIElement, in table: XCUIElement) {
        func visible() -> Bool {
            guard element.exists, let frame = try? element.snapshot().frame, !frame.isEmpty else { return false }
            return table.frame.contains(CGPoint(x: frame.midX, y: frame.midY))
        }
        for _ in 0..<8 where !visible() { table.swipeDown() }
        for _ in 0..<12 where !visible() { table.swipeUp(velocity: .slow) }
        XCTAssertTrue(visible(), "\(element) is not on screen")
    }
}
