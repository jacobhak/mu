import XCTest

/// The session's model switcher on the offline sample workspace.
final class ModelDiscoveryUITests: XCTestCase {
    private let app = XCUIApplication()

    override func setUp() {
        continueAfterFailure = false
        app.launchEnvironment["MU_DEMO_PACE_MS"] = "0"
        app.launchEnvironment["MU_DISABLE_ANIMATIONS"] = "1"
    }

    override func tearDown() {
        shot(name, onFailure: testRun?.hasSucceeded == false)
        super.tearDown()
    }

    func testRolesComeFirstAndAHiddenModelCanBeRestored() {
        app.launchArguments = ["-MuSampleAgent", "release-docs"]
        app.launch()
        let model = app.buttons["model"]
        XCTAssertTrue(model.waitForExistence(timeout: 20))
        XCTAssertTrue(model.wait(for: \.isEnabled, toEqual: true, timeout: 20))
        shot("model-picker-entry")
        model.tap()

        let role = app.cells["pick-@default"]
        XCTAssertTrue(role.waitForExistence(timeout: 15))
        XCTAssertTrue(app.tables["picker"].staticTexts["demo/standard:medium · main session"].exists)
        XCTAssertLessThan(role.frame.minY, app.cells["pick-demo/standard"].frame.minY)
        XCTAssertTrue(role.isHittable)
        shot("model-picker-roles")

        let edit = app.buttons["editVisibleModels"]
        edit.tap()
        let mini = app.cells["pick-demo/mini"]
        XCTAssertFalse(role.exists)
        XCTAssertTrue(mini.isSelected)
        mini.tap()
        XCTAssertTrue(mini.wait(for: \.isSelected, toEqual: false, timeout: 10))
        shot("model-picker-edit")
        edit.tap()
        XCTAssertTrue(app.cells["pick-@smol"].waitForExistence(timeout: 5))
        XCTAssertFalse(mini.exists)
        shot("model-picker-hidden")
        edit.tap()
        XCTAssertTrue(mini.wait(for: \.isEnabled, toEqual: true, timeout: 10))
        XCTAssertFalse(mini.isSelected)
        shot("model-picker-reopen")
        mini.tap()
        XCTAssertTrue(mini.wait(for: \.isSelected, toEqual: true, timeout: 10))
        XCTAssertTrue(mini.wait(for: \.isEnabled, toEqual: true, timeout: 10))
        shot("model-picker-checked")
        edit.tap()
        XCTAssertTrue(mini.exists)
        shot("model-picker-restored")
        let search = app.searchFields["pickerSearch"]
        search.tap()
        search.typeText("slow")
        shot("model-picker-search")
        app.cells["pick-@slow"].tap()
        XCTAssertTrue(app.tables["picker"].waitForNonExistence(timeout: 10))
        let selected = XCTNSPredicateExpectation(predicate: NSPredicate(format: "label CONTAINS[c] 'Lab 3'"), object: model)
        XCTAssertEqual(XCTWaiter.wait(for: [selected], timeout: 10), .completed)
        shot("model-picker-result")
    }
}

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
