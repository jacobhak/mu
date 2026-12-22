import XCTest

/// Real touches: pick diff lines in Changes and quote them, with file and position, into the session's draft.
final class ReviewFeedbackUITests: XCTestCase {
    private var app: XCUIApplication!

    override func setUp() {
        continueAfterFailure = false
        app = XCUIApplication()
    }

    func testUsageAndFilePreview() {
        app.launch()
        app.buttons["sampleWorkspace"].tap()
        let usageButton = app.buttons["hostUsage"]
        XCTAssertTrue(usageButton.waitForExistence(timeout: 20))
        shot("52-agents")
        usageButton.tap()
        let usage = app.tables["inspectionUsage"]
        XCTAssertTrue(usage.staticTexts["Account limits"].waitForExistence(timeout: 10))
        XCTAssertFalse(usage.descendants(matching: .any)["inspectionLoading"].exists)
        XCTAssertTrue(usage.staticTexts["Anthropic · Max 20x"].waitForExistence(timeout: 5))
        let limits = usage.descendants(matching: .any).matching(NSPredicate(format: "value CONTAINS 'Resets in '"))
        XCTAssertTrue(limits.firstMatch.waitForExistence(timeout: 5), "usage limit should show relative reset time")
        let frames = limits.allElementsBoundByIndex.map(\.frame).sorted { $0.minY < $1.minY }
        XCTAssertGreaterThanOrEqual(frames.count, 3)
        for (above, below) in zip(frames, frames.dropFirst()) {
            XCTAssertLessThanOrEqual(above.maxY, below.minY, "Each limit should occupy its own row")
        }
        let usageTabs = app.segmentedControls["usageTabs"]
        let usageRange = app.segmentedControls["usageRange"]
        XCTAssertTrue(usageTabs.exists)
        XCTAssertFalse(usageRange.isHittable, "range picker should be hidden on Limits tab")
        shot("52-usage-limits")

        usageTabs.buttons["Cost"].tap()
        XCTAssertTrue(usage.staticTexts["Estimated cost"].waitForExistence(timeout: 5))
        XCTAssertTrue(usage.staticTexts["Daily cost (USD) · UTC"].waitForExistence(timeout: 5))
        XCTAssertTrue(usage.staticTexts["By model"].waitForExistence(timeout: 5))
        XCTAssertTrue(usageRange.waitForExistence(timeout: 5))
        shot("52-usage-cost")

        usageRange.buttons["24h"].tap()
        XCTAssertTrue(usage.staticTexts["Hourly cost (USD) · UTC"].waitForExistence(timeout: 10))

        usageTabs.buttons["Tokens"].tap()
        XCTAssertTrue(usage.staticTexts["Total tokens"].waitForExistence(timeout: 5))
        XCTAssertTrue(usage.staticTexts["Cache hit rate"].waitForExistence(timeout: 5))
        XCTAssertTrue(usage.staticTexts["Hourly tokens (millions) · UTC"].waitForExistence(timeout: 5))
        shot("52-usage-tokens")

        app.buttons["closeUsage"].tap()
        XCTAssertTrue(usage.waitForNonExistence(timeout: 5))

        let agent = app.cells["agent-release-docs"]
        XCTAssertTrue(agent.waitForExistence(timeout: 20))
        agent.tap()
        let changes = app.buttons["review"]
        XCTAssertTrue(changes.waitForExistence(timeout: 15))
        changes.tap()
        let segments = app.segmentedControls["inspectionSegments"]
        XCTAssertFalse(segments.buttons["Usage"].exists)
        segments.buttons["Files"].tap()
        let files = app.tables["inspectionFiles"]
        let readme = files.staticTexts["README.md"]
        XCTAssertTrue(readme.waitForExistence(timeout: 10))
        XCTAssertFalse(files.descendants(matching: .any)["inspectionLoading"].exists)
        shot("53-files")
        readme.tap()
        let preview = app.textViews["inspectionFileText"]
        let loaded = NSPredicate(format: "value CONTAINS 'RELEASING.md'")
        XCTAssertEqual(XCTWaiter().wait(for: [XCTNSPredicateExpectation(predicate: loaded, object: preview)], timeout: 10), .completed)
        XCTAssertFalse(app.descendants(matching: .any)["inspectionFileLoading"].exists)
        shot("54-preview")
    }

    func testQuotingChangedLinesKeepsTheDraftAndSendsNothing() {
        app.launch()
        let sample = app.buttons["sampleWorkspace"]
        XCTAssertTrue(sample.waitForExistence(timeout: 20), "Explore sample workspace is not on the Connect screen")
        sample.tap()
        let row = app.cells["agent-release-docs"]
        XCTAssertTrue(row.waitForExistence(timeout: 20), "sample agent row did not appear")
        row.tap()

        let input = app.textViews["input"]
        XCTAssertTrue(input.waitForExistence(timeout: 20), "composer did not appear")
        if UIDevice.current.userInterfaceIdiom == .pad {
            app.buttons["toggleAgents"].tap()
            XCTAssertTrue(row.waitForNonExistence(timeout: 5))
        }
        input.tap()
        input.typeText("my earlier draft")

        let changes = app.buttons["review"]
        XCTAssertTrue(changes.waitForExistence(timeout: 10))
        changes.tap()
        let file = app.buttons["reviewFile.README.md"]
        XCTAssertTrue(file.waitForExistence(timeout: 15), "the changed README is not listed")
        let summary = app.staticTexts["reviewSummary"]
        XCTAssertTrue(summary.waitForExistence(timeout: 5))
        XCTAssertTrue(summary.label.contains("Uncommitted changes"))
        app.buttons["reviewNext"].tap()
        let added = app.cells.matching(NSPredicate(format: "identifier == 'diffLine' AND label CONTAINS 'Releases are cut'")).firstMatch
        XCTAssertTrue(added.waitForExistence(timeout: 10), "the diff did not expand")
        XCTAssertFalse(app.buttons["reviewQuote"].isEnabled, "Quote is enabled with nothing picked")

        added.tap()
        let context = app.cells.matching(NSPredicate(format: "identifier == 'diffLine' AND label CONTAINS 'Contributing'")).firstMatch
        context.tap()
        let quote = app.buttons["reviewQuote"]
        XCTAssertTrue(quote.isEnabled, "picking a line did not enable Quote")
        XCTAssertTrue(quote.label.contains("Quote"))
        shot("50-review-picked")
        quote.tap()

        XCTAssertTrue(input.waitForExistence(timeout: 10), "tapping Quote did not return to the conversation")
        let text = input.value as? String ?? ""
        XCTAssertTrue(text.hasPrefix("my earlier draft"), "the existing draft was lost: \(text)")
        XCTAssertTrue(text.contains("Feedback on changes in README.md:9:"), "file and position are missing: \(text)")
        XCTAssertTrue(text.contains("Feedback on changes in README.md:5:"), "The separate context line lost its anchor: \(text)")
        if UIDevice.current.userInterfaceIdiom == .pad {
            XCTAssertTrue(app.tables["inspectionReview"].isHittable, "The side inspector closed after quoting")
        }
        XCTAssertTrue(text.contains("+Releases are cut by maintainers"), "the excerpt is missing: \(text)")
        XCTAssertFalse(app.keyboards.firstMatch.exists, "quoting raised the keyboard")
        XCTAssertEqual(app.cells.matching(NSPredicate(format: "label CONTAINS 'Feedback on changes in'")).count, 0, "feedback was sent")
        XCTAssertTrue(app.buttons["send"].exists)
        shot("51-review-draft")
    }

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
