import XCTest

extension RealHostUITests {
    func chooseDiscoveredModel(in app: XCUIApplication) {
        let model = app.buttons["model"]
        capture("01-session")
        model.tap()
        let picker = app.tables["picker"]
        XCTAssertTrue(picker.waitForExistence(timeout: 10))
        XCTAssertTrue(app.cells["pick-anthropic/claude-opus-5-5"].waitForExistence(timeout: 15))
        capture("02-picker")
        let search = app.searchFields["pickerSearch"]
        search.tap()
        search.typeText("claude-code")
        let row = app.cells["pick-claude-code/haiku"]
        XCTAssertTrue(row.waitForExistence(timeout: 20), "Claude Code did not appear alongside direct models")
        capture("03-search")
        row.tap()
        XCTAssertTrue(picker.waitForNonExistence(timeout: 10))
        let selected = XCTNSPredicateExpectation(predicate: NSPredicate(format: "label CONTAINS[c] 'haiku'"), object: model)
        XCTAssertEqual(XCTWaiter.wait(for: [selected], timeout: 10), .completed)
        capture("04-selection")
    }

    private func capture(_ name: String) {
        guard ProcessInfo.processInfo.environment["MU_SKIP_SHOTS"] != "1" else { return }
        let shot = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        shot.name = name
        shot.lifetime = .keepAlways
        add(shot)
    }
}
