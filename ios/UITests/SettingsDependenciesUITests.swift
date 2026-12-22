import XCTest

final class SettingsDependenciesUITests: XCTestCase {
    private lazy var app = XCUIApplication()

    override func setUp() {
        continueAfterFailure = false
    }

    func testPlanConfirmActivateAndRemoveOnTheSampleHost() {
        openDependencies()
        let pi = app.cells["settingsDependency-pi"]
        expectValue(pi, "not installed")
        shot("settings-dependencies-1-catalog")
        pi.tap()

        let state = app.cells["settingsDependencyState"]
        expectValue(state, "not installed")
        openAction("Install")
        let install = app.alerts["Install pi (gateway-pi)?"]
        XCTAssertTrue(install.waitForExistence(timeout: 10))
        XCTAssertTrue(install.staticTexts.containing(NSPredicate(format: "label CONTAINS %@", "Host: Sample workspace")).firstMatch.exists)
        XCTAssertTrue(install.staticTexts.containing(NSPredicate(format: "label CONTAINS %@", "SHA-256")).firstMatch.exists)
        shot("settings-dependencies-2-install-plan")
        install.buttons["Cancel"].tap()
        expectValue(state, "not installed")

        openAction("Install")
        XCTAssertTrue(install.waitForExistence(timeout: 10))
        install.buttons["Install"].tap()
        expectValue(state, "available 3.0.0, not in use")

        openAction("Activate")
        let activate = app.alerts["Activate pi (gateway-pi)?"]
        XCTAssertTrue(activate.waitForExistence(timeout: 10))
        shot("settings-dependencies-3-activate-plan")
        activate.buttons["Activate"].tap()
        expectValue(state, "in use 3.0.0")
        expectValue(app.cells["settingsDependencyResult"], "pi is now the sample gateway.")
        shot("settings-dependencies-4-active")

        app.navigationBars.buttons.firstMatch.tap()
        expectValue(pi, "in use 3.0.0")
        pi.tap()
        openAction("Remove")
        let remove = app.alerts["Remove pi (gateway-pi)?"]
        XCTAssertTrue(remove.waitForExistence(timeout: 10))
        shot("settings-dependencies-5-remove-plan")
        remove.buttons["Remove"].tap()
        expectValue(state, "not installed")
        expectValue(app.cells["settingsDependencyResult"], "Removed pi from the sample workspace.")
    }

    func testExternalToolsShowGuidanceWithoutAnInstaller() {
        openDependencies()
        let claude = app.cells["settingsDependency-claude"]
        expectValue(claude, "not installed")
        claude.tap()
        openAction("Install")
        let guidance = app.alerts["Installation guidance"]
        XCTAssertTrue(guidance.waitForExistence(timeout: 10))
        XCTAssertTrue(guidance.staticTexts.containing(NSPredicate(format: "label CONTAINS %@", "never by mu")).firstMatch.exists)
        XCTAssertFalse(guidance.buttons["Install"].exists)
        shot("settings-dependencies-6-external-guidance")
        guidance.buttons["OK"].tap()
        expectValue(app.cells["settingsDependencyState"], "not installed")
        let check = app.buttons["settingsDependenciesCheck"]
        XCTAssertTrue(check.isHittable)
        check.tap()
        expectValue(app.cells["settingsDependencyState"], "not installed")
    }

    private func openDependencies() {
        app.launch()
        let sample = app.buttons["sampleWorkspace"]
        XCTAssertTrue(sample.waitForExistence(timeout: 20))
        sample.tap()
        let gear = app.buttons["agentsSettings"]
        XCTAssertTrue(gear.waitForExistence(timeout: 20))
        gear.tap()
        let settings = app.tables["settings"]
        XCTAssertTrue(settings.waitForExistence(timeout: 10))
        let entry = settings.cells["settingsDependencies"]
        reveal(entry, in: settings)
        entry.tap()
        XCTAssertTrue(app.tables["settingsDependenciesList"].waitForExistence(timeout: 10))
    }

    private func openAction(_ action: String) {
        let cell = app.cells["settingsDependencyAction-\(action)"]
        XCTAssertTrue(cell.waitForExistence(timeout: 10))
        reveal(cell, in: app.tables["settingsDependencyDetail"])
        cell.tap()
    }

    private func reveal(_ element: XCUIElement, in table: XCUIElement) {
        for _ in 0..<4 {
            if element.isHittable { return }
            table.swipeUp()
        }
        XCTAssertTrue(element.isHittable)
    }

    private func expectValue(_ element: XCUIElement, _ value: String) {
        expectation(for: NSPredicate(format: "value == %@", value), evaluatedWith: element)
        waitForExpectations(timeout: 15)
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
