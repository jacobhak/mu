import XCTest

final class SettingsMcpUITests: XCTestCase {
    private lazy var app = XCUIApplication()

    override func setUp() {
        continueAfterFailure = false
    }

    func testOAuthSignInRefreshesTheInspectedToolList() {
        openMcp()
        tap("settingsMcpServer-calendar", in: "settingsMcpList")
        XCTAssertTrue(row("settingsMcpNoTools").waitForExistence(timeout: 10))
        tap("settingsMcpAuth", in: "settingsMcpDetails")
        tap("settingsMcpLoginStart", in: "settingsMcpLogin")
        tap("settingsMcpLoginOpen", in: "settingsMcpLogin")
        XCTAssertTrue(app.alerts["Open calendar.example?"].waitForExistence(timeout: 10))
        shot("settings-mcp-oauth-link")
        app.alerts.buttons["Cancel"].tap()
        tap("settingsMcpLoginCancel", in: "settingsMcpLogin")
        waitForLabel("settingsMcpLoginStatus", "Sign-in cancelled")
        tap("settingsMcpLoginStart", in: "settingsMcpLogin")
        tap("settingsMcpLoginPaste", in: "settingsMcpLogin")
        let redirect = app.alerts.secureTextFields["settingsMcpRedirectInput"]
        XCTAssertTrue(redirect.waitForExistence(timeout: 10))
        redirect.tap()
        redirect.typeText("http://localhost/cb?code=sample")
        app.alerts.buttons["Send"].tap()
        waitForLabel("settingsMcpLoginStatus", "Signed in · 2 tools")
        shot("settings-mcp-oauth-complete")
        back()
        tap("settingsMcpReconnect", in: "settingsMcpDetails")
        waitForValue("settingsMcpReconnect", "2 tools")
        waitForLabel("settingsMcpTool-0", "mcp__calendar_list")
        shot("settings-mcp-inspected-tools")
    }

    func testImportInspectEditAndRemoveInTheSampleProfile() {
        openMcp()
        tap("settingsMcpImport", in: "settingsMcpList")
        XCTAssertTrue(row("settingsMcpImport-tasks").waitForExistence(timeout: 10))
        shot("settings-mcp-discovered-servers")
        tap("settingsMcpImport-tasks", in: "settingsMcpImports")
        tap("settingsMcpSave", in: "settingsMcpEditor")
        respond("Import MCP server?", with: "Import")
        XCTAssertTrue(row("settingsMcpImportEmpty").waitForExistence(timeout: 10))
        back()
        tap("settingsMcpServer-tasks", in: "settingsMcpList")
        waitForValue("settingsMcpTarget", "https://tasks.example")
        tap("settingsMcpTimeout", in: "settingsMcpDetails")
        let input = app.alerts.textFields["settingsMcpTimeoutInput"]
        XCTAssertTrue(input.waitForExistence(timeout: 10))
        input.tap()
        input.typeText("8000")
        app.alerts.buttons["Save"].tap()
        waitForValue("settingsMcpTimeout", "8000 ms")
        shot("settings-mcp-edited-options")
        tap("settingsMcpRemove", in: "settingsMcpDetails")
        respond("Remove tasks?", with: "Remove")
        XCTAssertTrue(app.tables["settingsMcpList"].waitForExistence(timeout: 10))
        XCTAssertTrue(row("settingsMcpServer-tasks").waitForNonExistence(timeout: 10))
    }

    private func openMcp() {
        app.launch()
        XCTAssertTrue(app.buttons["sampleWorkspace"].waitForExistence(timeout: 20))
        app.buttons["sampleWorkspace"].tap()
        XCTAssertTrue(app.buttons["agentsSettings"].waitForExistence(timeout: 20))
        app.buttons["agentsSettings"].tap()
        tap("settingsMcp", in: "settings")
    }

    private func row(_ id: String) -> XCUIElement {
        app.tables.descendants(matching: .any).matching(identifier: id).firstMatch
    }

    private func tap(_ id: String, in table: String) {
        let list = app.tables[table]
        XCTAssertTrue(list.waitForExistence(timeout: 10))
        let cell = row(id)
        if !cell.exists { _ = cell.waitForExistence(timeout: 2) }
        for _ in 0..<4 where !cell.isHittable { list.swipeUp() }
        XCTAssertTrue(cell.isHittable, id)
        cell.tap()
    }

    private func respond(_ title: String, with action: String) {
        let alert = app.alerts[title]
        XCTAssertTrue(alert.waitForExistence(timeout: 10))
        alert.buttons[action].tap()
    }

    private func waitForLabel(_ id: String, _ label: String) {
        let result = XCTNSPredicateExpectation(predicate: NSPredicate(format: "label == %@", label), object: row(id))
        XCTAssertEqual(XCTWaiter.wait(for: [result], timeout: 10), .completed, id)
    }

    private func waitForValue(_ id: String, _ value: String) {
        let result = XCTNSPredicateExpectation(predicate: NSPredicate(format: "value == %@", value), object: row(id))
        XCTAssertEqual(XCTWaiter.wait(for: [result], timeout: 10), .completed, id)
    }

    private func back() {
        app.navigationBars.buttons.firstMatch.tap()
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
