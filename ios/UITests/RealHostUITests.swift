import XCTest

final class RealHostUITests: XCTestCase {
    func testChosenModelServesTheTurnAndSurvivesReconnect() throws {
        continueAfterFailure = false
        let env = ProcessInfo.processInfo.environment
        guard let host = env["MU_REAL_HOST"], let agent = host.split(separator: " ").last else {
            throw XCTSkip("Run with ios/scripts/real-host-uitest.sh")
        }
        let app = XCUIApplication()
        app.launchEnvironment["MU_REAL_HOST"] = host
        app.launchEnvironment["MU_SIM_IDENTITY"] = try XCTUnwrap(env["MU_SIM_IDENTITY"])
        let model = app.buttons["model"]
        let transcript = app.tables["transcript"]
        func connect(question: Bool = false) {
            app.launch()
            app.buttons["connect"].tap()
            let row = app.cells["agent-\(agent)"]
            XCTAssertTrue(row.waitForExistence(timeout: 30), "The host's agent was not listed")
            row.tap()
            if question {
                let minimize = app.buttons["minimizeQuestion"]
                XCTAssertTrue(minimize.waitForExistence(timeout: 20))
                minimize.tap()
            }
            XCTAssertTrue(model.wait(for: \.isEnabled, toEqual: true, timeout: 20))
        }
        func reply(_ turn: String) -> XCUIElement {
            transcript.textViews.matching(NSPredicate(format: "value CONTAINS %@", "\(turn) model: claude-opus-5-5")).firstMatch
        }
        func send(_ text: String) {
            let input = app.textViews["input"]
            input.tap()
            input.typeText(text)
            app.buttons["send"].tap()
        }
        app.launchArguments = ["-MuSeedAttachment", "-MuLargeAttachment"]
        connect()
        chooseDiscoveredModel(in: app)
        model.tap()
        let search = app.searchFields["pickerSearch"]
        XCTAssertTrue(search.waitForExistence(timeout: 10))
        search.tap()
        search.typeText("opus-5-5")
        let choice = app.cells["pick-anthropic/claude-opus-5-5"]
        defer {
            if ProcessInfo.processInfo.environment["MU_SKIP_SHOTS"] != "1" {
                let shot = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
                shot.name = "model-journey"
                shot.lifetime = .keepAlways
                add(shot)
            }
        }
        XCTAssertTrue(choice.waitForExistence(timeout: 15), "The host model catalogue must not depend on access to the agent's directory")
        choice.tap()
        XCTAssertTrue(app.tables["picker"].waitForNonExistence(timeout: 10))
        let selected = XCTNSPredicateExpectation(predicate: NSPredicate(format: "label CONTAINS[c] 'opus'"), object: model)
        XCTAssertEqual(XCTWaiter.wait(for: [selected], timeout: 10), .completed)
        let label = model.label
        send("which model")
        let minimize = app.buttons["minimizeQuestion"]
        XCTAssertTrue(minimize.waitForExistence(timeout: 30))
        minimize.tap()
        let image = transcript.buttons["transcriptImage"].firstMatch
        XCTAssertTrue(image.wait(for: \.label, toEqual: "View attached image", timeout: 15), "Sent image: \(image.label)")
        app.terminate()
        app.launchArguments = []
        connect(question: true)
        XCTAssertTrue(image.wait(for: \.label, toEqual: "View attached image", timeout: 15), "Mid-turn image: \(image.label)")
        if env["MU_SKIP_SHOTS"] != "1" {
            let shot = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
            shot.name = "mid-turn-image"
            shot.lifetime = .keepAlways
            add(shot)
        }
        app.buttons["showPending"].tap()
        app.buttons["option-0-0"].tap()
        app.buttons["submitRequest"].tap()
        XCTAssertTrue(reply("first").waitForExistence(timeout: 30))
        app.terminate()
        connect()
        XCTAssertTrue(reply("first").waitForExistence(timeout: 20), "Missing reply after reconnect")
        XCTAssertTrue(image.wait(for: \.label, toEqual: "View attached image", timeout: 15), "Restored image: \(image.label)")
        XCTAssertEqual(model.label, label)
        send("and again")
        XCTAssertTrue(reply("second").waitForExistence(timeout: 30))
    }
}
