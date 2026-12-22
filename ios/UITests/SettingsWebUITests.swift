import XCTest

final class SettingsWebUITests: XCTestCase {
    private lazy var app = XCUIApplication()

    override func setUp() {
        continueAfterFailure = false
    }

    func testFreeProviderNeedsApprovalAndOffClearsIt() {
        openWebSettings()
        assertValue("settingsWebProvider", "Not configured")
        openProviders()
        tapProvider("Parallel (no key)")
        let approval = app.alerts["Approve Parallel's free endpoint?"]
        XCTAssertTrue(approval.waitForExistence(timeout: 10))
        shot("settings-web-1-approval")
        approval.buttons["Cancel"].tap()
        back(from: "Search Provider")
        assertValue("settingsWebProvider", "Not configured")

        openProviders()
        tapProvider("Parallel (no key)")
        XCTAssertTrue(approval.waitForExistence(timeout: 10))
        approval.buttons["Approve"].tap()
        assertValue("settingsWebProvider", "Parallel (no key)")
        XCTAssertTrue(row("settingsWebApproval").exists)
        shot("settings-web-2-approved")

        openProviders()
        tapProvider("Off")
        assertValue("settingsWebProvider", "Off")
        XCTAssertFalse(row("settingsWebApproval").exists)
    }

    func testAddingAndRemovingASharedKeyChangesProviderReadiness() {
        openWebSettings()
        openProviders()
        tapProvider("Exa (API key)")
        assertValue("settingsKeyStatus", "$EXA_API_KEY is set")
        tap("settingsKeyReplace")
        app.buttons["Variable"].tap()
        let field = app.textFields["settingsKeyInput"]
        XCTAssertTrue(field.waitForExistence(timeout: 10))
        field.tap()
        field.typeText("EXA_API_KEY\n")
        app.buttons["settingsKeySave"].tap()
        alert("Key saved", action: "OK")
        assertValue("settingsKeyStatus", "key saved")
        back(from: "Exa")

        tapProvider("Exa (API key)")
        assertValue("settingsWebProvider", "Exa (API key)")
        assertValue("settingsWebKey-exa", "key saved")
        tap("settingsWebKey-exa")
        tap("settingsKeyRemove")
        alert("Remove the Exa key?", action: "Remove")
        alert("Key removed", action: "OK")
        back(from: "Exa")
        assertValue("settingsWebProvider", "Exa (API key) · Key needed")
        shot("settings-web-3-key-removed")
    }

    private func openWebSettings() {
        app.launch()
        XCTAssertTrue(app.buttons["sampleWorkspace"].waitForExistence(timeout: 20))
        app.buttons["sampleWorkspace"].tap()
        XCTAssertTrue(app.buttons["agentsSettings"].waitForExistence(timeout: 20))
        app.buttons["agentsSettings"].tap()
        let home = app.tables["settings"]
        XCTAssertTrue(home.waitForExistence(timeout: 10))
        scrollTo(row("settingsWeb"), in: home)
    }

    private func openProviders() {
        tap("settingsWebProvider")
        XCTAssertTrue(row("settingsWebOption-0").waitForExistence(timeout: 10))
    }

    private func tapProvider(_ label: String) {
        let table = app.tables["settingsWebProviders"]
        let cell = table.cells.matching(NSPredicate(format: "label == %@", label)).firstMatch
        scrollTo(cell, in: table)
    }

    private func scrollTo(_ cell: XCUIElement, in table: XCUIElement) {
        for _ in 0..<6 where !cell.isHittable { table.swipeUp() }
        XCTAssertTrue(cell.isHittable)
        cell.tap()
    }

    private func row(_ identifier: String) -> XCUIElement {
        app.tables.descendants(matching: .any).matching(identifier: identifier).firstMatch
    }

    private func tap(_ identifier: String) {
        let cell = row(identifier)
        XCTAssertTrue(cell.waitForExistence(timeout: 10), identifier)
        cell.tap()
    }

    private func assertValue(_ identifier: String, _ value: String) {
        let cell = row(identifier)
        XCTAssertTrue(cell.waitForExistence(timeout: 10), identifier)
        let shown = XCTNSPredicateExpectation(predicate: NSPredicate(format: "value == %@", value), object: cell)
        XCTAssertEqual(XCTWaiter.wait(for: [shown], timeout: 10), .completed, identifier)
    }

    private func alert(_ title: String, action: String) {
        let dialog = app.alerts[title]
        XCTAssertTrue(dialog.waitForExistence(timeout: 10), title)
        dialog.buttons[action].tap()
    }

    private func back(from title: String) {
        let bar = app.navigationBars[title]
        XCTAssertTrue(bar.waitForExistence(timeout: 10), title)
        bar.buttons.firstMatch.tap()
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
