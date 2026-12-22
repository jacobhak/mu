import XCTest

final class ContextInspectionUITests: XCTestCase {
    private var app: XCUIApplication!
    private let pending = "/home/demo/shared/release-guide"

    override func setUp() {
        continueAfterFailure = false
        app = XCUIApplication()
        app.launchArguments = ["-MuSampleAgent", "release-docs"]
        app.launch()
    }

    func testSkillsAndPluginsShowHostReportsWithoutRunningThem() {
        open("skills", title: "Skills")
        XCTAssertTrue(app.staticTexts["release-notes"].waitForExistence(timeout: 10))
        XCTAssertTrue(app.staticTexts["Check the release notes before publishing."].exists)
        XCTAssertTrue(app.staticTexts["local-checklist"].exists)
        XCTAssertTrue(text(containing: "Hidden from completion").exists)
        shot("phase6-skills-inspection")
        close()

        open("plugins", title: "Plugins")
        XCTAssertTrue(app.staticTexts["mcp:docs"].waitForExistence(timeout: 10))
        XCTAssertTrue(text(containing: "Running · HTTP · agent · 3 tools").exists)
        XCTAssertTrue(app.staticTexts["predict"].exists)
        XCTAssertTrue(text(containing: "Stopped").exists)
        shot("phase6-plugins-inspection")
    }

    func testContextTrustRequiresConfirmationAndRefreshesBothLists() {
        open("context", title: "Context Trust")
        XCTAssertTrue(app.staticTexts["/home/demo/shared/style"].waitForExistence(timeout: 10))
        let grant = app.cells["grant-\(pending)"]
        let revoke = app.cells["revoke-\(pending)"]
        XCTAssertTrue(grant.waitForExistence(timeout: 10))
        XCTAssertTrue(text(containing: "checklist.md").exists)
        shot("phase6-context-blocked-import")

        grant.tap()
        let confirmation = app.alerts["Trust This Directory?"]
        XCTAssertTrue(confirmation.waitForExistence(timeout: 10))
        shot("phase6-context-confirm-trust")
        confirmation.buttons["Cancel"].tap()
        XCTAssertTrue(grant.waitForExistence(timeout: 10))
        XCTAssertFalse(revoke.exists)
        grant.tap()
        confirmation.buttons["Trust Directory"].tap()
        XCTAssertTrue(revoke.waitForExistence(timeout: 10))
        XCTAssertTrue(app.staticTexts["No blocked imports"].exists)
        shot("phase6-context-trusted-directory")

        revoke.tap()
        let removal = app.alerts["Remove Directory Trust?"]
        XCTAssertTrue(removal.waitForExistence(timeout: 10))
        removal.buttons["Remove Trust"].tap()
        XCTAssertTrue(grant.waitForExistence(timeout: 10))
        XCTAssertFalse(revoke.exists)
    }

    private func open(_ slash: String, title: String) {
        let input = app.textViews["input"]
        XCTAssertTrue(input.waitForExistence(timeout: 20))
        XCTAssertTrue(app.buttons["model"].wait(for: \.isEnabled, toEqual: true, timeout: 15))
        input.tap()
        input.typeText("/\(slash)")
        app.buttons["send"].tap()
        XCTAssertTrue(app.navigationBars[title].waitForExistence(timeout: 10))
        XCTAssertTrue(app.tables["contextInspection"].exists)
    }

    private func close() {
        app.buttons["doneContextInspection"].tap()
        XCTAssertTrue(app.tables["contextInspection"].waitForNonExistence(timeout: 10))
    }

    private func text(containing value: String) -> XCUIElement {
        app.staticTexts.matching(NSPredicate(format: "label CONTAINS %@", value)).firstMatch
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
