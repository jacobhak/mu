import XCTest

final class AgentMessageUITests: XCTestCase {
    func testMessageAnotherAgentKeepsTheCurrentConversation() {
        let app = XCUIApplication()
        app.launchArguments = ["-MuSampleAgent", "release-docs"]
        app.launch()
        let current = app.tables["transcript"].textViews.matching(
            NSPredicate(format: "value CONTAINS %@", "RELEASING.md is written and linked")).firstMatch
        XCTAssertTrue(current.waitForExistence(timeout: 20))
        let input = app.textViews["input"]
        input.tap()
        input.typeText("/message")
        app.buttons["send"].tap()
        let row = app.cells["pick-history-audit"]
        XCTAssertTrue(row.waitForExistence(timeout: 10))
        XCTAssertFalse(app.cells["pick-release-docs"].exists)
        row.tap()
        let draft = app.textViews["agentMessageText"]
        XCTAssertTrue(draft.waitForExistence(timeout: 10))
        draft.tap()
        draft.typeText("The release checklist is ready for your audit.")
        let shot = XCTAttachment(screenshot: app.screenshot())
        shot.name = "message-agent-composer"
        shot.lifetime = .keepAlways
        add(shot)
        app.buttons["sendAgentMessage"].tap()
        XCTAssertTrue(draft.waitForNonExistence(timeout: 10))
        XCTAssertTrue(current.exists)
        XCTAssertTrue(input.exists)
        XCTAssertFalse(app.tables["transcript"].staticTexts["The release checklist is ready for your audit."].exists)
    }
}
