import XCTest

final class SettingsAccountsUITests: XCTestCase {
    private lazy var app = XCUIApplication()

    override func setUp() {
        continueAfterFailure = false
    }

    func testAccountsKeysEndpointsAndChatGPTOnTheSampleHost() {
        app.launch()
        XCTAssertTrue(app.buttons["sampleWorkspace"].waitForExistence(timeout: 20))
        app.buttons["sampleWorkspace"].tap()
        XCTAssertTrue(app.buttons["agentsSettings"].waitForExistence(timeout: 20))
        app.buttons["agentsSettings"].tap()
        row("settingsAccounts").tap()
        assertValue("settingsAccount-anthropic", "key saved · chat")
        assertValue("settingsAccount-openai", "not set", in: "settingsAccountsList")
        assertValue("settingsAccount-exa", "$EXA_API_KEY is set", in: "settingsAccountsList")
        shot("settings-accounts-1-list")

        tapRow("settingsAccount-openai", in: "settingsAccountsList", upwards: false)
        tapRow("settingsKeyReplace")
        app.buttons["Gateway"].tap()
        let key = app.secureTextFields["settingsKeyInput"]
        XCTAssertTrue(key.waitForExistence(timeout: 10))
        key.tap()
        key.typeText("bad-key\n")
        app.buttons["settingsKeySave"].tap()
        XCTAssertTrue(app.staticTexts["OpenAI rejected the key (HTTP 401). Nothing was saved."].waitForExistence(timeout: 10))
        key.tap()
        key.typeText("sample-key\n")
        app.buttons["settingsKeySave"].tap()
        alert("Key saved", action: "OK")
        assertValue("settingsKeyStatus", "key saved · not for chat")
        let routing = app.switches["settingsKeyChatToggle"]
        XCTAssertTrue(routing.waitForExistence(timeout: 10))
        routing.tap()
        assertValue("settingsKeyStatus", "key saved · chat")
        shot("settings-accounts-2-key-routing")
        tapRow("settingsKeyRemove")
        alert("Remove the OpenAI key?", action: "Remove")
        alert("Key removed", action: "OK")
        assertValue("settingsKeyStatus", "not set")
        back()

        tapRow("settingsAccountAddEndpoint", in: "settingsAccountsList")
        tapRow("settingsEndpointId")
        enter("settingsEndpointIdField", "fresh")
        tapRow("settingsEndpointURL")
        enter("settingsEndpointURLField", "https://fresh.example/v1")
        tapRow("settingsEndpointLabel")
        enter("settingsEndpointLabelField", "Fresh Lab")
        tapRow("settingsEndpointKey")
        alert("How does it take a key?", action: "No key needed")
        tapRow("settingsEndpointCheck", in: "settingsEndpoint")
        assertValue("settingsEndpointCheck", "2 listed")
        tapRow("settingsEndpointListed-org/model-a", in: "settingsEndpoint")
        assertValue("settingsEndpointModel-org/model-a", "context 128000 · output 8192 · reasoning effort", in: "settingsEndpoint")
        shot("settings-accounts-3-endpoint-models")
        tapRow("settingsEndpointSave", in: "settingsEndpoint")
        alert("Endpoint saved", action: "OK")
        tapRow("settingsAccount-fresh", in: "settingsAccountsList")
        assertValue("settingsKeyStatus", "no auth")
        tapRow("settingsKeyEditEndpoint")
        assertValue("settingsEndpointLabel", "Fresh Lab")
        tapRow("settingsEndpointLabel")
        app.alerts["Label"].textFields["settingsEndpointLabelField"].typeText(" Updated")
        alert("Label", action: "Save")
        tapRow("settingsEndpointSave", in: "settingsEndpoint")
        alert("Endpoint saved", action: "OK")
        XCTAssertTrue(app.navigationBars["Fresh Lab Updated"].waitForExistence(timeout: 10))
        back()

        tapRow("settingsAccountChatgpt", in: "settingsAccountsList", upwards: false)
        tapRow("settingsChatgptStart")
        assertValue("settingsChatgptOpen", "auth.openai.com")
        tapRow("settingsChatgptOpen")
        XCTAssertTrue(app.alerts["Open auth.openai.com?"].waitForExistence(timeout: 10))
        shot("settings-accounts-4-sign-in-link")
        alert("Open auth.openai.com?", action: "Cancel")
        tapRow("settingsChatgptPaste")
        let redirect = app.alerts["Redirect URL"].secureTextFields["settingsChatgptRedirect"]
        XCTAssertTrue(redirect.waitForExistence(timeout: 10))
        redirect.typeText("http://127.0.0.1:1455/auth/callback?code=sample")
        alert("Redirect URL", action: "Send")
        alert("Signed in", action: "OK")
        assertValue("settingsChatgptStatus", "signed in as sample@example.com · chat on your plan")
        shot("settings-accounts-5-signed-in")
        tapRow("settingsChatgptSignOut")
        alert("Sign out of ChatGPT?", action: "Sign out")
        assertValue("settingsChatgptStatus", "not signed in")
        tapRow("settingsChatgptRevoke")
        alert("Revoke the sign-in?", action: "Revoke")
        XCTAssertTrue(app.staticTexts["ChatGPT sign-in revoked."].waitForExistence(timeout: 10))
        tapRow("settingsChatgptForget")
        alert("Forget the registration?", action: "Forget")
        XCTAssertTrue(row("settingsChatgptForget").waitForNonExistence(timeout: 10))
    }

    func testGatewaySignInShowsTheLinkAndBothKindsOfPromptAndCanCancel() {
        app.launch()
        XCTAssertTrue(app.buttons["sampleWorkspace"].waitForExistence(timeout: 20))
        app.buttons["sampleWorkspace"].tap()
        XCTAssertTrue(app.buttons["agentsSettings"].waitForExistence(timeout: 20))
        app.buttons["agentsSettings"].tap()
        tapRow("settingsAccounts")
        assertValue("settingsAccountGateway-sample-provider", "Through the gateway")
        tapRow("settingsAccountGateway-sample-provider")
        tapRow("settingsGatewayLoginStart")
        assertValue("settingsGatewayLoginOpen", "gateway.example")
        tapRow("settingsGatewayLoginOpen")
        XCTAssertTrue(app.alerts["Open gateway.example?"].waitForExistence(timeout: 10))
        shot("settings-accounts-gateway-link")
        alert("Open gateway.example?", action: "Cancel")

        tapRow("settingsGatewayLoginPrompt")
        let code = app.alerts["Paste the authorization code:"].textFields["settingsGatewayLoginInput"]
        XCTAssertTrue(code.waitForExistence(timeout: 10))
        code.tap()
        code.typeText("sample-code")
        alert("Paste the authorization code:", action: "Send")
        let keyPrompt = row("settingsGatewayLoginPrompt")
        let asksKey = XCTNSPredicateExpectation(predicate: NSPredicate(format: "label == %@", "Enter your API key:"), object: keyPrompt)
        XCTAssertEqual(XCTWaiter.wait(for: [asksKey], timeout: 10), .completed)
        keyPrompt.tap()
        let key = app.alerts["Enter your API key:"].secureTextFields["settingsGatewayLoginInput"]
        XCTAssertTrue(key.waitForExistence(timeout: 10))
        key.tap()
        key.typeText("sample-key")
        alert("Enter your API key:", action: "Send")
        let complete = XCTNSPredicateExpectation(predicate: NSPredicate(format: "label == %@", "Signed in"),
                                                 object: row("settingsGatewayLoginStatus"))
        XCTAssertEqual(XCTWaiter.wait(for: [complete], timeout: 10), .completed)
        XCTAssertFalse(row("settingsGatewayLoginPrompt").exists)
        back()

        tapRow("settingsAccountGatewayPicker")
        tapRow("settingsGatewayLoginStart")
        XCTAssertTrue(row("settingsGatewayLoginNotices").waitForExistence(timeout: 10))
        XCTAssertEqual(row("settingsGatewayLoginNotices").label, "1. Sample provider")
        tapRow("settingsGatewayLoginCancel")
        assertValue("settingsGatewayLoginStatus", "the sign-in was cancelled")
        XCTAssertTrue(row("settingsGatewayLoginStart").exists)
        XCTAssertFalse(row("settingsGatewayLoginPrompt").exists)
    }

    private func row(_ identifier: String) -> XCUIElement {
        app.tables.descendants(matching: .any).matching(identifier: identifier).firstMatch
    }

    private func tapRow(_ identifier: String, in table: String? = nil, upwards: Bool = true) {
        makeVisible(row(identifier), in: table, upwards: upwards)
        row(identifier).tap()
    }

    private func makeVisible(_ element: XCUIElement, in table: String?, upwards: Bool = true) {
        if let table {
            let list = app.tables[table]
            XCTAssertTrue(list.waitForExistence(timeout: 10))
            for _ in 0..<6 where !element.isHittable {
                if upwards { list.swipeUp() } else { list.swipeDown() }
            }
        }
        XCTAssertTrue(element.waitForExistence(timeout: 10))
    }

    private func assertValue(_ identifier: String, _ value: String, in table: String? = nil) {
        let cell = row(identifier)
        makeVisible(cell, in: table)
        let shown = XCTNSPredicateExpectation(predicate: NSPredicate(format: "value == %@", value), object: cell)
        XCTAssertEqual(XCTWaiter.wait(for: [shown], timeout: 10), .completed, identifier)
    }

    private func enter(_ identifier: String, _ text: String) {
        let field = app.alerts.textFields[identifier]
        XCTAssertTrue(field.waitForExistence(timeout: 10))
        field.tap()
        field.typeText(text)
        app.alerts.buttons["Save"].tap()
    }

    private func alert(_ title: String, action: String) {
        let dialog = app.alerts[title]
        XCTAssertTrue(dialog.waitForExistence(timeout: 10), title)
        dialog.buttons[action].tap()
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
