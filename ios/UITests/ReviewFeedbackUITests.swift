import XCTest

/// Real touches: host usage limits, cost and tokens, then a file preview from a session.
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
}
