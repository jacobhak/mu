import XCTest

final class PullRequestDiffUITests: XCTestCase {
    private lazy var app = XCUIApplication()
    private let list = "src/orders/list.rs"
    private let tests = "tests/orders_page.rs"

    override func setUp() {
        continueAfterFailure = false
    }

    func testTheDiffShowsAnAddedLineAndItsThreadAndAPendingCommentAfterConfirming() {
        openFiles()
        XCTAssertTrue(app.cells["prDiffFile-\(list)"].exists)
        XCTAssertTrue(app.cells["prDiffFile-\(tests)"].exists)
        openFile(list)

        let added = app.cells["prDiffRow---11"]
        XCTAssertTrue(added.waitForExistence(timeout: 10))
        XCTAssertTrue(added.staticTexts["+"].exists)
        let line = app.cells["prDiffRow---14"]
        let thread = app.cells["prDiffThread-PRRT_1"]
        XCTAssertTrue(thread.waitForExistence(timeout: 10))
        XCTAssertTrue(thread.label.contains("kenji"))
        XCTAssertTrue(thread.label.contains("What happens when the cursor is stale?"))
        XCTAssertGreaterThanOrEqual(thread.frame.minY, line.frame.maxY - 1)
        shot("pr-diff-list-rs")

        let before = pendingCells().count
        app.buttons["prDiffComment---11"].tap()
        let body = app.textViews["prLineCommentBody"]
        XCTAssertTrue(body.waitForExistence(timeout: 10))
        XCTAssertFalse(app.buttons["prLineCommentAdd"].isEnabled)
        body.tap()
        body.typeText("Name this variable after the cursor")
        XCTAssertTrue(app.buttons["prLineCommentAdd"].isEnabled)
        shot("pr-diff-comment-composer")
        app.buttons["prLineCommentAdd"].tap()

        let alert = confirmAlert()
        shot("pr-diff-comment-confirm")
        alert.buttons["Cancel"].tap()
        XCTAssertTrue(alert.waitForNonExistence(timeout: 10))
        XCTAssertTrue(body.exists)
        app.buttons["prLineCommentCancel"].tap()
        XCTAssertTrue(body.waitForNonExistence(timeout: 10))
        XCTAssertEqual(pendingCells().count, before)

        app.buttons["prDiffComment---11"].tap()
        XCTAssertTrue(body.waitForExistence(timeout: 10))
        body.tap()
        body.typeText("Name this variable after the cursor")
        app.buttons["prLineCommentAdd"].tap()
        confirmAlert().buttons["Add comment"].tap()

        let pending = pendingCells().firstMatch
        XCTAssertTrue(pending.waitForExistence(timeout: 15))
        XCTAssertTrue(pending.label.contains("Pending - not yet sent"))
        XCTAssertTrue(pending.label.contains("Name this variable after the cursor"))
        XCTAssertEqual(pendingCells().count, before + 1)
        shot("pr-diff-pending-comment")
    }

    func testTheFilterNarrowsTheFileList() {
        openFiles()
        let filter = app.searchFields["prDiffFilter"]
        XCTAssertTrue(filter.waitForExistence(timeout: 10))
        filter.tap()
        filter.typeText("tests")
        XCTAssertTrue(app.cells["prDiffFile-\(list)"].waitForNonExistence(timeout: 10))
        XCTAssertTrue(app.cells["prDiffFile-\(tests)"].exists)
        shot("pr-diff-filter")
        filter.typeText("zzz")
        XCTAssertTrue(app.cells["prDiffFile-\(tests)"].waitForNonExistence(timeout: 10))
        XCTAssertTrue(app.staticTexts["No files match the filter."].waitForExistence(timeout: 10))
    }

    func testARemovedLineIsCommentedOnTheLeftSideAndNamesTheFile() {
        openFiles()
        openFile(list)
        let gutter = app.buttons["prDiffComment-11--"]
        XCTAssertTrue(gutter.waitForExistence(timeout: 10))
        gutter.tap()
        XCTAssertTrue(app.staticTexts["prLineCommentTarget"].waitForExistence(timeout: 10))
        XCTAssertTrue(app.staticTexts["prLineCommentTarget"].label.contains("Line 11, removed side"))
        let body = app.textViews["prLineCommentBody"]
        body.tap()
        body.typeText("Why drop the offset?")
        app.buttons["prLineCommentAdd"].tap()
        let alert = confirmAlert()
        shot("pr-diff-removed-line-confirm")
        alert.buttons["Cancel"].tap()
        app.buttons["prLineCommentCancel"].tap()
        XCTAssertTrue(body.waitForNonExistence(timeout: 10))
    }

    func testPreviousAndNextMoveBetweenFiles() {
        openFiles()
        openFile(list)
        XCTAssertTrue(app.cells["prDiffRow---11"].waitForExistence(timeout: 10))
        XCTAssertFalse(app.buttons["prDiffPrev"].isEnabled)
        app.buttons["prDiffNext"].tap()
        XCTAssertTrue(app.cells["prDiffRow---3"].waitForExistence(timeout: 10))
        XCTAssertFalse(app.buttons["prDiffNext"].isEnabled)
        shot("pr-diff-tests-file")
        app.buttons["prDiffPrev"].tap()
        XCTAssertTrue(app.cells["prDiffRow---11"].waitForExistence(timeout: 10))
    }

    private func openFiles() {
        app.launch()
        XCTAssertTrue(app.buttons["sampleWorkspace"].waitForExistence(timeout: 20))
        app.buttons["sampleWorkspace"].tap()
        XCTAssertTrue(app.buttons["agentsSettings"].waitForExistence(timeout: 20))
        app.buttons["agentsSettings"].tap()
        let search = app.searchFields["settingsSearch"]
        XCTAssertTrue(search.waitForExistence(timeout: 10))
        search.tap()
        search.typeText("pull")
        let entry = app.tables["settings"].cells["settingsPullRequests"]
        XCTAssertTrue(entry.waitForExistence(timeout: 10))
        entry.tap()
        let request = app.cells["pr-318"]
        XCTAssertTrue(request.waitForExistence(timeout: 20))
        request.tap()
        let files = app.descendants(matching: .any)["prFiles"]
        XCTAssertTrue(files.waitForExistence(timeout: 20))
        for _ in 0..<4 where !files.isHittable { app.swipeUp() }
        files.tap()
        XCTAssertTrue(app.cells["prDiffFile-\(list)"].waitForExistence(timeout: 20))
    }

    private func openFile(_ name: String) {
        let cell = app.cells["prDiffFile-\(name)"]
        XCTAssertTrue(cell.waitForExistence(timeout: 10))
        cell.tap()
    }

    private func confirmAlert() -> XCUIElement {
        let alert = app.alerts["githubConfirm"]
        XCTAssertTrue(alert.waitForExistence(timeout: 15))
        let text = alert.staticTexts.matching(NSPredicate(format: "label CONTAINS %@ AND label CONTAINS %@", "acme/orders#318", "list.rs")).firstMatch
        XCTAssertTrue(text.exists)
        return alert
    }

    private func pendingCells() -> XCUIElementQuery {
        app.cells.matching(NSPredicate(format: "identifier BEGINSWITH %@", "prDiffPending-"))
    }

    private func shot(_ name: String) {
        let attachment = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
    }
}
