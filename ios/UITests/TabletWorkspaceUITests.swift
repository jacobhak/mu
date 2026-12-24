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

    func testAccessibleTextExpandsRows() throws {
        try XCTSkipUnless(UIDevice.current.userInterfaceIdiom == .pad, "Requires a sidebar")
        continueAfterFailure = false
        let app = XCUIApplication()
        let notes = app.cells["agent-notes-sync"]
        func launch(textSize: String) {
            app.launchArguments = ["-UIPreferredContentSizeCategoryName", textSize]
            app.launch()
            app.buttons["sampleWorkspace"].tap()
            XCTAssertTrue(notes.waitForExistence(timeout: 10))
        }
        launch(textSize: "UICTContentSizeCategoryL")
        let defaultHeight = notes.frame.height
        app.terminate()
        launch(textSize: "UICTContentSizeCategoryAccessibilityL")
        XCTAssertGreaterThan(notes.frame.height, defaultHeight)
        XCTAssertTrue(notes.isHittable)
        shot("sidebar-large-text")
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
        shot("tablet-switch")
        left.tap()
        app.buttons.matching(identifier: "send").element(boundBy: 0).tap()
        let empty = XCTNSPredicateExpectation(
            predicate: NSPredicate(format: "value == nil OR value == '' OR value == 'Message'"), object: left)
        XCTAssertEqual(XCTWaiter().wait(for: [empty], timeout: 5), .completed)
        XCTAssertEqual(right.value as? String, "unrelated draft")
    }
}
