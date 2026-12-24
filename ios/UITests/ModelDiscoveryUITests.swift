import XCTest

extension RealHostUITests {
    func chooseDiscoveredModel(in app: XCUIApplication) {
        let model = app.buttons["model"]
        shot("01-session")
        model.tap()
        let picker = app.tables["picker"]
        XCTAssertTrue(picker.waitForExistence(timeout: 10))
        XCTAssertTrue(app.cells["pick-anthropic/claude-opus-5-5"].waitForExistence(timeout: 15))
        shot("02-picker")
        let search = app.searchFields["pickerSearch"]
        search.tap()
        search.typeText("claude-code")
        let row = app.cells["pick-claude-code/haiku"]
        XCTAssertTrue(row.waitForExistence(timeout: 20), "Claude Code did not appear alongside direct models")
        shot("03-search")
        row.tap()
        XCTAssertTrue(picker.waitForNonExistence(timeout: 10))
        let selected = XCTNSPredicateExpectation(predicate: NSPredicate(format: "label CONTAINS[c] 'haiku'"), object: model)
        XCTAssertEqual(XCTWaiter.wait(for: [selected], timeout: 10), .completed)
        shot("04-selection")
    }
}
