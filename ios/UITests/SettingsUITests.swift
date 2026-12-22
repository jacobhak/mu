import XCTest

/// Settings on the sample workspace: reachable from the agent list with no conversation open, and from a session,
/// with real rows for the device, the host's profile and the session.
final class SettingsUITests: XCTestCase {
    private lazy var app = XCUIApplication()

    override func setUp() {
        continueAfterFailure = false
    }

    func testSettingsOpenFromTheAgentListWithoutAConversation() {
        app.launch()
        XCTAssertTrue(app.buttons["sampleWorkspace"].waitForExistence(timeout: 20))
        app.buttons["sampleWorkspace"].tap()
        let gear = app.buttons["agentsSettings"]
        XCTAssertTrue(gear.waitForExistence(timeout: 20))
        gear.tap()
        XCTAssertTrue(app.tables["settings"].waitForExistence(timeout: 10))
        XCTAssertFalse(app.cells["settingsSession"].exists, "no conversation is open, so there is no session scope")
        shot("settings-1-home")

        app.cells["settingsDevice"].tap()
        let fingerprint = app.cells["settingsFingerprint"]
        XCTAssertTrue(fingerprint.waitForExistence(timeout: 10))
        XCTAssertTrue((fingerprint.value as? String ?? "").hasPrefix("SHA256:"))
        XCTAssertTrue(app.cells["settingsPublicKey"].exists)
        XCTAssertTrue(app.cells["settingsAppVersion"].exists)
        shot("settings-2-device")
        app.navigationBars.buttons.firstMatch.tap()

        app.cells["settingsHost"].tap()
        let profile = app.cells["settingsProfile"]
        XCTAssertTrue(profile.waitForExistence(timeout: 20), "the host's profile never loaded")
        XCTAssertEqual(profile.value as? String, "demo")
        XCTAssertEqual(app.cells["settingsSSHHost"].value as? String, "Sample workspace")
        XCTAssertEqual(app.cells["settingsHome"].value as? String, "/home/demo")
        XCTAssertTrue(app.cells["settingsStartupClear"].exists)
        shot("settings-3-host")
        app.navigationBars.buttons.firstMatch.tap()
        app.buttons["settingsDone"].tap()
        XCTAssertTrue(app.tables["settings"].waitForNonExistence(timeout: 10))
    }

    func testSettingsOpenFromASessionWithItsOwnScope() {
        app.launchArguments = ["-MuSampleAgent", "release-docs"]
        app.launch()
        let more = app.buttons["more"]
        XCTAssertTrue(more.waitForExistence(timeout: 20))
        more.tap()
        app.buttons["Settings"].tap()
        XCTAssertTrue(app.tables["settings"].waitForExistence(timeout: 10))
        app.cells["settingsSession"].tap()
        XCTAssertTrue(app.cells["settingsSessionDir"].waitForExistence(timeout: 10))
        XCTAssertTrue(app.cells["settingsSessionModel"].exists)
        XCTAssertTrue(app.cells["settingsSessionControl"].exists)
        shot("settings-4-session")
        app.navigationBars.buttons.firstMatch.tap()
        app.cells["settingsHost"].tap()
        XCTAssertTrue(app.cells["settingsProfile"].waitForExistence(timeout: 20))
    }

    func testSettingsAliasesOpenTheirOwnScreens() {
        launchSampleSession()
        submitAlias("settings")
        let home = app.tables["settings"]
        XCTAssertTrue(home.cells["settingsSession"].waitForExistence(timeout: 15))
        closeSettings(home)

        let destinations = [
            ("roles", "settingsRolesList", "settingsRole-default"),
            ("modelset", "settingsModelSetsList", "settingsSet-main"),
            ("web", "settingsWebList", "settingsWebProvider"),
            ("login", "settingsAccountsList", "settingsAccountChatgpt"),
            ("memory", "settingsMemoryList", "settingsMemoryFile-0"),
            ("dependencies", "settingsDependenciesList", "settingsDependency-pi"),
            ("mcp", "settingsMcpList", "settingsMcpServer-calendar"),
        ]
        for (alias, table, row) in destinations {
            submitAlias(alias)
            let screen = app.tables[table]
            let content = screen.descendants(matching: .any)[row].firstMatch
            XCTAssertTrue(content.waitForExistence(timeout: 15), "/\(alias) did not open its host settings")
            XCTAssertFalse(home.exists, "/\(alias) opened the settings home instead of its destination")
            closeSettings(screen)
        }
    }

    func testLogoutAliasListsStoredKeysWithoutRemovingThem() {
        launchSampleSession()
        submitAlias("logout")
        let screen = app.tables["settingsLogoutList"]
        let anthropic = screen.cells["settingsLogout-anthropic"]
        XCTAssertTrue(anthropic.waitForExistence(timeout: 15))
        XCTAssertFalse(screen.cells["settingsLogout-openai"].exists, "OpenAI has no stored key to remove")
        anthropic.tap()
        let status = app.cells["settingsKeyStatus"]
        XCTAssertTrue(status.waitForExistence(timeout: 10))
        XCTAssertEqual(status.value as? String, "key saved · chat")
        app.descendants(matching: .any)["settingsKeyRemove"].firstMatch.tap()
        let confirmation = app.alerts["Remove the Anthropic key?"]
        XCTAssertTrue(confirmation.waitForExistence(timeout: 10))
        confirmation.buttons["Cancel"].tap()
        XCTAssertEqual(status.value as? String, "key saved · chat")
    }

    private func launchSampleSession() {
        app.launchArguments = ["-MuSampleAgent", "release-docs"]
        app.launch()
    }

    private func submitAlias(_ name: String) {
        let input = app.textViews["input"]
        XCTAssertTrue(input.waitForExistence(timeout: 20))
        input.tap()
        input.typeText("/\(name)")
        let send = app.buttons["send"]
        let ready = XCTNSPredicateExpectation(predicate: NSPredicate(format: "enabled == true"), object: send)
        XCTAssertEqual(XCTWaiter.wait(for: [ready], timeout: 10), .completed)
        send.tap()
    }

    private func closeSettings(_ screen: XCUIElement) {
        app.buttons["settingsDone"].tap()
        XCTAssertTrue(screen.waitForNonExistence(timeout: 10))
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
