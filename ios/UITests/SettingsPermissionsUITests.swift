import XCTest

/// Settings > Permissions on the sample workspace: the host's default mode, read-only bash, global rules and the
/// project's stored grants, each write read back from the host, and the open session's own mode.
final class SettingsPermissionsUITests: XCTestCase {
    private lazy var app = XCUIApplication()

    override func setUp() {
        continueAfterFailure = false
    }

    private func openPermissionsFromTheAgentList() {
        app.launch()
        XCTAssertTrue(app.buttons["sampleWorkspace"].waitForExistence(timeout: 20))
        app.buttons["sampleWorkspace"].tap()
        let gear = app.buttons["agentsSettings"]
        XCTAssertTrue(gear.waitForExistence(timeout: 20))
        gear.tap()
        XCTAssertTrue(app.tables["settings"].waitForExistence(timeout: 10))
        app.cells["settingsPermissions"].tap()
        XCTAssertTrue(app.tables["settingsPermissionsList"].waitForExistence(timeout: 10))
        XCTAssertFalse(app.cells["settingsPermissionsSessionMode"].exists, "no conversation is open")
    }

    func testDefaultsRulesAndGrantsAreHostAdministrationWithoutAConversation() {
        openPermissionsFromTheAgentList()
        let mode = app.cells["settingsPermissionsDefaultMode"]
        XCTAssertTrue(mode.waitForExistence(timeout: 20), "the host's permissions never loaded")
        XCTAssertEqual(mode.value as? String, "yolo")
        let toggle = app.switches["settingsPermissionsReadonlyBashSwitch"]
        XCTAssertEqual(toggle.value as? String, "1")
        reveal(app.cells["settingsPermissionsRule-bash-git push *"])
        shot("settings-permissions-1-list")

        reveal(mode, towardEnd: false)
        mode.tap()
        let edits = app.cells["pick-edits"]
        XCTAssertTrue(edits.waitForExistence(timeout: 10))
        shot("settings-permissions-2-modes")
        edits.tap()
        XCTAssertTrue(app.tables["settingsPermissionsList"].waitForExistence(timeout: 10))
        expectValue(app.cells["settingsPermissionsDefaultMode"], "edits")

        toggle.tap()
        expectValue(toggle, "0")

        let addRule = app.cells["settingsPermissionsAddRule"]
        reveal(addRule)
        addRule.tap()
        let tool = app.textFields["settingsPermissionsRuleTool"]
        XCTAssertTrue(tool.waitForExistence(timeout: 10))
        replaceText(in: tool, with: "todo")
        let pattern = app.textFields["settingsPermissionsRulePattern"]
        replaceText(in: pattern, with: "x *")
        shot("settings-permissions-3-add-rule")
        app.alerts.buttons["Deny"].tap()
        XCTAssertTrue(app.alerts["Could not add the rule"].waitForExistence(timeout: 10), "the host's refusal is shown")
        app.alerts.buttons["OK"].tap()
        XCTAssertFalse(app.cells["settingsPermissionsRule-todo-x *"].exists, "a refused rule is not stored")

        addRule.tap()
        XCTAssertTrue(tool.waitForExistence(timeout: 10))
        replaceText(in: tool, with: "bash")
        replaceText(in: pattern, with: "rm *")
        app.alerts.buttons["Ask"].tap()
        let rule = app.cells["settingsPermissionsRule-bash-rm *"]
        XCTAssertTrue(rule.waitForExistence(timeout: 10))
        expectValue(rule, "ask")

        rule.tap()
        XCTAssertTrue(app.alerts["Remove this rule?"].waitForExistence(timeout: 10))
        app.alerts.buttons["Cancel"].tap()
        XCTAssertTrue(rule.exists, "cancelling keeps the rule")
        rule.tap()
        app.alerts.buttons["Remove"].tap()
        XCTAssertTrue(rule.waitForNonExistence(timeout: 10))
        shot("settings-permissions-4-rules")

        let dir = app.cells["settingsPermissionsProjectDir"]
        reveal(dir)
        XCTAssertFalse((dir.value as? String ?? "").isEmpty, "a project directory is known with no conversation")
        let grant = app.cells["settingsPermissionsGrant-edit-src/*"]
        reveal(grant)
        shot("settings-permissions-5-grants")
        grant.tap()
        XCTAssertTrue(app.alerts["Remove this grant?"].waitForExistence(timeout: 10))
        app.alerts.buttons["Remove"].tap()
        XCTAssertTrue(app.cells["settingsPermissionsNoGrants"].waitForExistence(timeout: 10))

        let addGrant = app.cells["settingsPermissionsAddGrant"]
        reveal(addGrant)
        addGrant.tap()
        XCTAssertTrue(tool.waitForExistence(timeout: 10))
        replaceText(in: tool, with: "bash")
        replaceText(in: pattern, with: "cargo test *")
        app.alerts.buttons["Grant"].tap()
        let added = app.cells["settingsPermissionsGrant-bash-cargo test *"]
        XCTAssertTrue(added.waitForExistence(timeout: 10))
        reveal(added)
        expectValue(added, "allow")

        reveal(dir, towardEnd: false)
        dir.tap()
        let field = app.textFields["settingsPermissionsDirField"]
        XCTAssertTrue(field.waitForExistence(timeout: 10))
        replaceText(in: field, with: "relative/dir")
        app.alerts.buttons["Use"].tap()
        XCTAssertTrue(app.alerts["Could not read permissions"].waitForExistence(timeout: 10), "a relative directory is refused")
        app.alerts.buttons["OK"].tap()
        shot("settings-permissions-6-refused-dir")

        app.navigationBars.buttons.firstMatch.tap()
        app.cells["settingsPermissions"].tap()
        let again = app.cells["settingsPermissionsDefaultMode"]
        XCTAssertTrue(again.waitForExistence(timeout: 20))
        XCTAssertEqual(again.value as? String, "edits", "the host kept the change")
        XCTAssertEqual(toggle.value as? String, "0")
    }

    func testTheOpenSessionsModeIsSetFromSettingsAndFromTheSlashCommand() {
        app.launchArguments = ["-MuSampleAgent", "release-docs"]
        app.launch()
        let input = app.textViews["input"]
        XCTAssertTrue(input.waitForExistence(timeout: 20))

        input.tap()
        input.typeText("/permissions")
        app.buttons["send"].tap()
        let status = app.staticTexts["sessionStatus"]
        XCTAssertTrue(status.waitForExistence(timeout: 10))
        let shown = NSPredicate(format: "label CONTAINS %@", "permissions: yolo")
        expectation(for: shown, evaluatedWith: status)
        waitForExpectations(timeout: 10)

        input.tap()
        input.typeText("/permissions loud")
        app.buttons["send"].tap()
        XCTAssertTrue(app.alerts["Command failed"].waitForExistence(timeout: 10))
        XCTAssertTrue(app.alerts.staticTexts.containing(NSPredicate(format: "label CONTAINS %@", "/permissions ask|edits|yolo")).firstMatch.exists)
        app.alerts.buttons["OK"].tap()
        XCTAssertEqual(input.value as? String, "/permissions loud", "a refused command stays in the composer")
        replaceText(in: input, with: "/permissions ask")
        app.buttons["send"].tap()

        app.buttons["more"].tap()
        app.buttons["Settings"].tap()
        XCTAssertTrue(app.tables["settings"].waitForExistence(timeout: 10))
        app.cells["settingsPermissions"].tap()
        let session = app.cells["settingsPermissionsSessionMode"]
        XCTAssertTrue(session.waitForExistence(timeout: 20))
        expectValue(session, "ask")
        expectValue(app.cells["settingsPermissionsDefaultMode"], "yolo")
        shot("settings-permissions-7-session")

        session.tap()
        XCTAssertTrue(app.cells["pick-edits"].waitForExistence(timeout: 10))
        app.cells["pick-edits"].tap()
        expectValue(app.cells["settingsPermissionsSessionMode"], "edits")
        expectValue(app.cells["settingsPermissionsDefaultMode"], "yolo")
        reveal(app.cells["settingsPermissionsGrant-edit-src/*"])
        shot("settings-permissions-8-session-edits")
    }

    private func reveal(_ element: XCUIElement, towardEnd: Bool = true) {
        let list = app.tables["settingsPermissionsList"]
        for _ in 0..<4 {
            if element.isHittable { return }
            if towardEnd { list.swipeUp() } else { list.swipeDown() }
        }
        XCTAssertTrue(element.isHittable)
    }

    private func replaceText(in field: XCUIElement, with text: String) {
        field.coordinate(withNormalizedOffset: CGVector(dx: 0.9, dy: 0.5)).tap()
        let old = field.value as? String ?? ""
        let count = old == field.placeholderValue ? 0 : old.count
        field.typeText(String(repeating: XCUIKeyboardKey.delete.rawValue, count: count) + text)
    }

    private func expectValue(_ element: XCUIElement, _ value: String) {
        let matches = NSPredicate(format: "value == %@", value)
        expectation(for: matches, evaluatedWith: element)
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
