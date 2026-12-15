import XCTest

/// Real touches: pick diff lines in the review and quote them, with file and position, into the session's draft.
final class ReviewFeedbackUITests: XCTestCase {
    private var app: XCUIApplication!

    override func setUp() {
        continueAfterFailure = false
        app = XCUIApplication()
    }

    func testQuotingReviewLinesKeepsTheDraftAndSendsNothing() {
        app.launch()
        let sample = app.buttons["sampleWorkspace"]
        XCTAssertTrue(sample.waitForExistence(timeout: 20), "Explore sample workspace is not on the Connect screen")
        sample.tap()
        let row = app.cells["agent-release-docs"]
        XCTAssertTrue(row.waitForExistence(timeout: 20), "sample agent row did not appear")
        row.tap()

        let input = app.textViews["input"]
        XCTAssertTrue(input.waitForExistence(timeout: 20), "composer did not appear")
        input.tap()
        input.typeText("my earlier draft")

        let review = app.buttons["review"]
        XCTAssertTrue(review.waitForExistence(timeout: 10))
        review.tap()
        let file = app.buttons["reviewFile.README.md"]
        XCTAssertTrue(file.waitForExistence(timeout: 15), "the changed README is not listed")
        file.tap()
        let added = app.cells.matching(NSPredicate(format: "identifier == 'diffLine' AND label CONTAINS 'Releases are cut'")).firstMatch
        XCTAssertTrue(added.waitForExistence(timeout: 10), "the diff did not expand")
        XCTAssertFalse(app.buttons["reviewQuote"].isEnabled, "Quote is enabled with nothing picked")

        app.buttons["reviewNext"].tap()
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
        XCTAssertTrue(text.contains("Review feedback on README.md:9:"), "file and position are missing: \(text)")
        XCTAssertTrue(text.contains("Review feedback on README.md:5:"), "The separate context line lost its anchor: \(text)")
        if UIDevice.current.userInterfaceIdiom == .pad {
            XCTAssertTrue(app.tables["inspectionReview"].isHittable, "The side inspector closed after quoting")
        }
        XCTAssertTrue(text.contains("+Releases are cut by maintainers"), "the excerpt is missing: \(text)")
        XCTAssertFalse(app.keyboards.firstMatch.exists, "quoting raised the keyboard")
        XCTAssertEqual(app.cells.matching(NSPredicate(format: "label CONTAINS 'Review feedback on'")).count, 0, "feedback was sent")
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
