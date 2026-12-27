import XCTest

final class OnboardingUITests: XCTestCase {
    func testSetupGuideAndAFailedConnectionSayWhatToDo() {
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launch()
        let guide = app.buttons["setupGuide"]
        XCTAssertTrue(guide.waitForExistence(timeout: 20))
        shot("onboarding-01-connect")
        guide.tap()
        XCTAssertTrue(app.cells["guideAuthorize"].waitForExistence(timeout: 20))
        shot("onboarding-02-guide")
        app.navigationBars.buttons.firstMatch.tap()
        let fields = [("host", "127.0.0.1"), ("user", "tester"), ("pin", "SHA256:" + String(repeating: "A", count: 43))]
        for (id, text) in fields {
            let field = app.textFields[id]
            XCTAssertTrue(field.waitForExistence(timeout: 10))
            field.tap()
            field.typeText(text)
        }
        let port = app.textFields["port"]
        port.tap()
        port.typeText(String(repeating: XCUIKeyboardKey.delete.rawValue, count: 2) + "1")
        app.buttons["connect"].tap()
        let alert = app.alerts.firstMatch
        XCTAssertTrue(alert.waitForExistence(timeout: 30))
        XCTAssertFalse(app.staticTexts.matching(NSPredicate(format: "label CONTAINS 'Failed:' OR label CONTAINS 'Failed(message:'")).firstMatch.exists)
        XCTAssertTrue(alert.staticTexts.matching(NSPredicate(format: "label CONTAINS 'SSH server'")).firstMatch.exists)
        shot("onboarding-03-recovery")
        alert.buttons["Setup Guide"].tap()
        XCTAssertTrue(app.cells["guideInstall"].waitForExistence(timeout: 10))
    }

    private func connectNewProfile(_ name: String) throws -> XCUIApplication {
        continueAfterFailure = false
        let env = ProcessInfo.processInfo.environment
        guard let host = env["MU_REAL_HOST"] else {
            throw XCTSkip("Run with ios/scripts/real-host-uitest.sh --onboarding")
        }
        let app = XCUIApplication()
        app.launchEnvironment["MU_REAL_HOST"] = host
        app.launchEnvironment["MU_SIM_IDENTITY"] = try XCTUnwrap(env["MU_SIM_IDENTITY"])
        app.launch()
        let profile = app.textFields["profile"]
        XCTAssertTrue(profile.waitForExistence(timeout: 20))
        profile.tap()
        profile.typeText(name)
        app.buttons["connect"].tap()
        XCTAssertTrue(app.tables["hostSetup"].waitForExistence(timeout: 60), "A new profile is offered setup")
        return app
    }

    func testSessionOnlyChoiceClosesThePickerAndShowsReady() throws {
        let app = try connectNewProfile("first")
        let permissions = app.cells["setupPermissions"]
        XCTAssertTrue(permissions.waitForExistence(timeout: 30))
        permissions.tap()
        app.alerts.buttons.matching(NSPredicate(format: "label BEGINSWITH 'Ask'")).firstMatch.tap()
        XCTAssertTrue(permissions.staticTexts.matching(NSPredicate(format: "label BEGINSWITH 'Ask'"))
            .firstMatch.waitForExistence(timeout: 30))
        app.cells["setupModel"].tap()
        let search = app.searchFields["pickerSearch"]
        XCTAssertTrue(search.waitForExistence(timeout: 10))
        search.tap()
        search.typeText("sonnet-5-5")
        let model = app.staticTexts["anthropic/claude-sonnet-5-5"]
        XCTAssertTrue(model.waitForExistence(timeout: 20))
        model.tap()
        let choice = app.alerts.buttons["This Session Only"]
        XCTAssertTrue(app.keyboards.firstMatch.waitForNonExistence(timeout: 10))
        XCTAssertTrue(choice.wait(for: \.isHittable, toEqual: true, timeout: 10))
        shot("onboarding-09a-choice")
        choice.tap()
        XCTAssertTrue(choice.waitForNonExistence(timeout: 10))
        XCTAssertTrue(app.cells["setupStatus"].staticTexts["Ready for your first task"].waitForExistence(timeout: 30))
        shot("onboarding-10-ready")
        guard ProcessInfo.processInfo.environment["MU_SHOTS"] == "1" else { return }
        captureFirstReply(in: app)
    }

    private func captureFirstReply(in app: XCUIApplication) {
        app.buttons["setupDone"].tap()
        app.buttons["newAgent"].tap()
        app.buttons["startAgent"].tap()
        let input = app.textViews["input"]
        XCTAssertTrue(input.waitForExistence(timeout: 30))
        XCTAssertTrue(app.buttons["model"].wait(for: \.isEnabled, toEqual: true, timeout: 30))
        input.tap()
        input.typeText("Tell me the name of the selected model.")
        shot("onboarding-11-draft")
        app.buttons["send"].tap()
        let reply = app.tables["transcript"].textViews.matching(NSPredicate(format: "value CONTAINS 'first model: claude-sonnet-5-5'")).firstMatch
        XCTAssertTrue(reply.waitForExistence(timeout: 30))
        shot("onboarding-12-reply")
    }

    func testANewProfileIsSetUpBeforeItsFirstTaskAndKeepsTheDraft() throws {
        let app = try connectNewProfile("fresh")
        let setup = app.tables["hostSetup"]
        let permissions = app.cells["setupPermissions"]
        XCTAssertTrue(permissions.waitForExistence(timeout: 30))
        shot("onboarding-04-checklist")
        permissions.tap()
        let ask = app.alerts.buttons.matching(NSPredicate(format: "label BEGINSWITH 'Ask'")).firstMatch
        XCTAssertTrue(ask.waitForExistence(timeout: 10))
        shot("onboarding-05-permissions")
        ask.tap()
        XCTAssertTrue(permissions.staticTexts.matching(NSPredicate(format: "label BEGINSWITH 'Ask'"))
            .firstMatch.waitForExistence(timeout: 30))
        shot("onboarding-06-saved")
        if ProcessInfo.processInfo.environment["MU_SHOTS"] == "1" {
            captureSetupOptions(in: app)
        }
        app.buttons["setupDone"].tap()

        app.buttons["newAgent"].tap()
        let folder = app.textFields["draftDirectory"]
        XCTAssertTrue(folder.waitForExistence(timeout: 10))
        app.buttons["startAgent"].tap()
        let input = app.textViews["input"]
        XCTAssertTrue(input.waitForExistence(timeout: 30))
        XCTAssertTrue(app.buttons["model"].wait(for: \.isEnabled, toEqual: true, timeout: 30))
        let draft = "Summarise this project for a new teammate."
        input.tap()
        input.typeText(draft)
        app.buttons["send"].tap()
        XCTAssertTrue(setup.waitForExistence(timeout: 30), "A first task without a model opens setup")
        shot("onboarding-08-first-send")
        app.buttons["setupDone"].tap()
        XCTAssertEqual(input.value as? String, draft)
        shot("onboarding-09-draft-kept")
    }

    private func captureSetupOptions(in app: XCUIApplication) {
        app.cells["setupModel"].tap()
        XCTAssertTrue(app.navigationBars["First Model"].waitForExistence(timeout: 10))
        XCTAssertTrue(app.staticTexts["claude-code/haiku"].waitForExistence(timeout: 20))
        shot("onboarding-07-models")
        app.navigationBars["First Model"].buttons.firstMatch.tap()
        XCTAssertTrue(app.cells["setupModel"].waitForExistence(timeout: 10))
        app.cells["setupModel"].tap()
        XCTAssertTrue(app.staticTexts["claude-code/haiku"].waitForExistence(timeout: 20))
        app.staticTexts["claude-code/haiku"].tap()
        XCTAssertTrue(app.alerts.buttons["This Session Only"].waitForExistence(timeout: 10))
        XCTAssertTrue(app.alerts.buttons["Save as Default"].exists)
        shot("onboarding-07a-choice")
        app.alerts.buttons["Cancel"].tap()
        XCTAssertTrue(app.cells["setupAccounts"].waitForExistence(timeout: 10))
        app.cells["setupAccounts"].tap()
        XCTAssertTrue(app.cells["settingsAccountChatgpt"].waitForExistence(timeout: 20))
        shot("onboarding-07b-accounts")
        app.navigationBars["Accounts and endpoints"].buttons.firstMatch.tap()
        XCTAssertTrue(app.cells["setupModel"].waitForExistence(timeout: 30))
    }
}
