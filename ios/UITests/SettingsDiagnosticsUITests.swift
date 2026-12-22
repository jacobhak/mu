import XCTest

final class SettingsDiagnosticsUITests: XCTestCase {
    private lazy var app = XCUIApplication()

    override func setUp() {
        continueAfterFailure = false
    }

    func testDiagnosticsShowFindingsFixesAndGithub() {
        openSettingsEntry(search: "diagnostics", entry: "settingsDiagnostics")
        let list = app.tables["settingsDiagnosticsList"]
        XCTAssertTrue(list.waitForExistence(timeout: 10))
        let warning = reveal("diag-web-search-key", in: list)
        XCTAssertTrue((warning.value as? String ?? "").contains("Warning"))
        XCTAssertTrue(warning.label.contains("Web search names a provider with no key stored."))
        let fix = reveal("diag-web-search-key-fix-0", in: list)
        XCTAssertTrue((fix.value as? String ?? "").contains("Add the key under Settings, Accounts."))
        let info = reveal("diag-predict", in: list)
        XCTAssertTrue((info.value as? String ?? "").contains("Info"))
        let github = reveal("diagGithub", in: list)
        let text = github.value as? String ?? ""
        XCTAssertTrue(text.contains("Host is signed in"))
        XCTAssertTrue(text.contains("acme/orders"))
        reveal("diagCopy", in: list)
        shot("diagnostics")
    }

    func testConfigurationHidesSecretsAndFilters() {
        openSettingsEntry(search: "configuration", entry: "settingsConfiguration")
        let list = app.tables["settingsConfigList"]
        XCTAssertTrue(list.waitForExistence(timeout: 10))
        let key = reveal("config-provider.lab.api_key", in: list)
        let value = key.value as? String ?? ""
        XCTAssertTrue(value.contains("Hidden on the host"))
        XCTAssertFalse(value.contains("sk-"))
        XCTAssertEqual(app.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS 'sk-' OR value CONTAINS 'sk-'")).count, 0)
        let env = reveal("config-provider.lab.key_env", in: list)
        XCTAssertTrue((env.value as? String ?? "").contains("LAB_KEY"))

        let search = app.searchFields["settingsConfigSearch"]
        XCTAssertTrue(search.waitForExistence(timeout: 10))
        search.tap()
        search.typeText("lab")
        XCTAssertTrue(list.cells["config-provider.lab.base_url"].waitForExistence(timeout: 10))
        XCTAssertTrue(list.cells["config-provider.lab.key_env"].exists)
        XCTAssertTrue(list.cells["config-general.theme"].waitForNonExistence(timeout: 10))
        XCTAssertFalse(list.cells["config-remote.devbox.host"].exists)
        shot("config")
    }

    private func openSettingsEntry(search text: String, entry: String) {
        app.launch()
        XCTAssertTrue(app.buttons["sampleWorkspace"].waitForExistence(timeout: 20))
        app.buttons["sampleWorkspace"].tap()
        XCTAssertTrue(app.buttons["agentsSettings"].waitForExistence(timeout: 20))
        app.buttons["agentsSettings"].tap()
        let search = app.searchFields["settingsSearch"]
        XCTAssertTrue(search.waitForExistence(timeout: 10))
        search.tap()
        search.typeText(text)
        let cell = app.tables["settings"].cells[entry]
        XCTAssertTrue(cell.waitForExistence(timeout: 10))
        cell.tap()
    }

    @discardableResult
    private func reveal(_ id: String, in table: XCUIElement) -> XCUIElement {
        let cell = table.cells[id]
        XCTAssertTrue(cell.waitForExistence(timeout: 10), id)
        for _ in 0..<4 where !cell.isHittable { table.swipeUp() }
        XCTAssertTrue(cell.isHittable, id)
        return cell
    }

    private func shot(_ name: String) {
        let attachment = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
    }
}
