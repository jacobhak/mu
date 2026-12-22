import XCTest

final class SettingsAgentUITests: XCTestCase {
    func testFindsAgentDefaultsAndEditsTheHostProfileWithoutAConversation() {
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launch()
        XCTAssertTrue(app.buttons["sampleWorkspace"].waitForExistence(timeout: 20))
        app.buttons["sampleWorkspace"].tap()
        XCTAssertTrue(app.buttons["agentsSettings"].waitForExistence(timeout: 20))
        app.buttons["agentsSettings"].tap()
        let search = app.searchFields["settingsSearch"]
        XCTAssertTrue(search.waitForExistence(timeout: 10))
        search.tap()
        search.typeText("compaction")
        let agent = app.tables["settings"].cells["settingsAgent"]
        XCTAssertTrue(agent.waitForExistence(timeout: 10))
        XCTAssertFalse(app.tables["settings"].cells["settingsModels"].exists)
        shot("settings-search-agent")
        agent.tap()
        let form = app.tables["settingsAgentList"]
        let idle = form.cells["settingsAgentIdleStop"]
        XCTAssertTrue(idle.waitForExistence(timeout: 10))
        XCTAssertEqual(idle.value as? String, "10m")
        let compact = form.cells["settingsAgentCompactAfterIdle"]
        XCTAssertEqual(compact.value as? String, "4m")
        edit("settingsAgentIdleStop", from: "10m", to: "25m", app: app, form: form)
        waitForValue("25m", on: idle)
        let approval = form.cells["settingsAgentApprovalTimeout"]
        edit("settingsAgentApprovalTimeout", from: "0", to: "45", app: app, form: form)
        waitForValue("45 seconds", on: approval)
        edit("settingsAgentCompactAfterIdle", from: "4m", to: "off", app: app, form: form)
        waitForValue("Off", on: compact)
        shot("settings-agent-defaults")
    }

    private func edit(_ id: String, from old: String, to new: String, app: XCUIApplication, form: XCUIElement) {
        let cell = form.cells[id]
        if !cell.isHittable { form.swipeUp() }
        cell.tap()
        let field = app.alerts.textFields[id + "Input"]
        XCTAssertTrue(field.waitForExistence(timeout: 10))
        field.tap()
        field.typeText(String(repeating: XCUIKeyboardKey.delete.rawValue, count: old.count) + new)
        app.alerts.buttons["Save"].tap()
    }

    private func waitForValue(_ value: String, on element: XCUIElement) {
        let match = XCTNSPredicateExpectation(predicate: NSPredicate(format: "value == %@", value), object: element)
        XCTAssertEqual(XCTWaiter.wait(for: [match], timeout: 10), .completed)
    }

    private func shot(_ name: String) {
        let attachment = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
    }
}
