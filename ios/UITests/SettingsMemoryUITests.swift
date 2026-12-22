import XCTest

final class SettingsMemoryUITests: XCTestCase {
    private lazy var app = XCUIApplication()
    private var memory: XCUIElement { app.tables["settingsMemoryList"] }

    override func setUp() {
        continueAfterFailure = false
    }

    func testMemoryFileAndProfileSettingsCanBeEditedWithoutAConversation() {
        openMemory()
        let user = memory.cells["settingsMemoryFile-0"]
        XCTAssertTrue(user.waitForExistence(timeout: 20))
        XCTAssertTrue(memory.cells["settingsMemoryNote-release-checklist"].exists)
        shot("settings-memory-1-files-and-notes")
        user.tap()
        let editor = app.textViews["settingsMemoryText"]
        expectValue(editor, contains: "Keep release notes brief.")
        shot("settings-memory-2-file-editor")
        editor.coordinate(withNormalizedOffset: CGVector(dx: 0.7, dy: 0.3)).tap()
        editor.typeText("\nMobile memory draft.")
        app.buttons["settingsMemorySave"].tap()
        XCTAssertTrue(user.waitForExistence(timeout: 10))
        user.tap()
        expectValue(editor, contains: "Mobile memory draft.")
        app.buttons["Cancel"].tap()

        let review = app.switches["settingsMemoryReviewToggle"]
        reveal(review, in: memory)
        XCTAssertEqual(review.value as? String, "1")
        review.tap()
        expectValue(review, "0")
        let limit = memory.cells["settingsMemoryLimit-0"]
        reveal(limit, in: memory)
        limit.tap()
        let field = app.textFields["settingsMemoryLimitField"]
        XCTAssertTrue(field.waitForExistence(timeout: 10))
        field.coordinate(withNormalizedOffset: CGVector(dx: 0.9, dy: 0.5)).tap()
        field.typeText(String(repeating: XCUIKeyboardKey.delete.rawValue, count: 4) + "950")
        app.alerts.buttons["Save"].tap()
        expectValue(limit, "950")
        shot("settings-memory-3-profile-configuration")
    }

    func testHistoryShowsThePatchAndRevertRestoresTheFile() {
        openMemory()
        let history = memory.cells["settingsMemoryHistory"]
        XCTAssertTrue(history.waitForExistence(timeout: 20))
        reveal(history, in: memory)
        history.tap()
        let log = app.tables["settingsMemoryHistoryList"]
        let commit = log.cells["settingsMemoryCommit-0000001"]
        XCTAssertTrue(commit.waitForExistence(timeout: 10))
        shot("settings-memory-4-history")
        commit.tap()
        let patch = app.textViews["settingsMemoryText"]
        expectValue(patch, contains: "+Keep release notes brief.")
        shot("settings-memory-5-commit-patch")

        let revert = app.buttons["settingsMemoryRevert"]
        let confirmation = app.alerts["Revert this change?"]
        revert.tap()
        XCTAssertTrue(confirmation.waitForExistence(timeout: 10))
        shot("settings-memory-6-revert-confirmation")
        confirmation.buttons["Cancel"].tap()
        XCTAssertTrue(patch.exists)
        revert.tap()
        confirmation.buttons["Revert"].tap()
        let restored = log.cells["settingsMemoryCommit-0000002"]
        XCTAssertTrue(restored.waitForExistence(timeout: 15))
        XCTAssertTrue(restored.label.hasPrefix("Revert"))
        shot("settings-memory-7-reverted-history")
        app.navigationBars["Memory History"].buttons.firstMatch.tap()
        let user = memory.cells["settingsMemoryFile-0"]
        XCTAssertTrue(user.waitForExistence(timeout: 10))
        user.tap()
        let editor = app.textViews["settingsMemoryText"]
        expectValue(editor, contains: "Prefer short summaries.")
        XCTAssertFalse((editor.value as? String ?? "").contains("Keep release notes brief."))
    }

    private func openMemory() {
        app.launch()
        XCTAssertTrue(app.buttons["sampleWorkspace"].waitForExistence(timeout: 20))
        app.buttons["sampleWorkspace"].tap()
        let gear = app.buttons["agentsSettings"]
        XCTAssertTrue(gear.waitForExistence(timeout: 20))
        gear.tap()
        let home = app.tables["settings"]
        XCTAssertTrue(home.waitForExistence(timeout: 10))
        let entry = home.cells["settingsMemory"]
        reveal(entry, in: home)
        entry.tap()
    }

    private func reveal(_ element: XCUIElement, in table: XCUIElement) {
        for _ in 0..<4 where !element.isHittable { table.swipeUp() }
        XCTAssertTrue(element.isHittable, element.debugDescription)
    }

    private func expectValue(_ element: XCUIElement, _ value: String) {
        expectation(for: NSPredicate(format: "value == %@", value), evaluatedWith: element)
        waitForExpectations(timeout: 15)
    }

    private func expectValue(_ element: XCUIElement, contains value: String) {
        expectation(for: NSPredicate(format: "value CONTAINS %@", value), evaluatedWith: element)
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
