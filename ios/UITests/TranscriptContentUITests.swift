import XCTest

/// Text selection in a reply.
final class TranscriptContentUITests: XCTestCase {
    private lazy var app = XCUIApplication()

    override func setUp() {
        continueAfterFailure = false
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
