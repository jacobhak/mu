import XCTest

final class PullRequestDiffUITests: XCTestCase {
    private lazy var app = XCUIApplication()
    private let list = "src/orders/list.rs"
    private let tests = "tests/orders_page.rs"
    private let module = "src/orders/mod.rs"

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
        // The sample's test file is already marked viewed.
        let collapsed = app.cells["prDiffCollapsed"]
        XCTAssertTrue(collapsed.waitForExistence(timeout: 10))
        collapsed.tap()
        XCTAssertTrue(app.cells["prDiffRow---3"].waitForExistence(timeout: 10))
        shot("pr-diff-tests-file")
        app.buttons["prDiffNext"].tap()
        XCTAssertTrue(app.cells["prDiffRow---2"].waitForExistence(timeout: 10))
        XCTAssertFalse(app.buttons["prDiffNext"].isEnabled)
        app.buttons["prDiffPrev"].tap()
        app.buttons["prDiffPrev"].tap()
        XCTAssertTrue(app.cells["prDiffRow---11"].waitForExistence(timeout: 10))
    }

    func testFindCountsAndStepsThroughMatchesAcrossFiles() {
        openFiles()
        openFile(list)
        XCTAssertTrue(app.cells["prDiffRow---11"].waitForExistence(timeout: 10))
        shot("pr-diff-unified")
        app.buttons["prDiffFind"].tap()
        let field = app.textFields["findField"]
        XCTAssertTrue(field.waitForExistence(timeout: 10))
        field.typeText("cursor")
        let count = app.staticTexts["findCount"]
        wait(for: count, toRead: "1 of 6")
        XCTAssertTrue(app.staticTexts.matching(NSPredicate(format: "value == 'Current match'")).firstMatch.waitForExistence(timeout: 5))
        app.buttons["findNext"].tap()
        wait(for: count, toRead: "2 of 6")
        shot("pr-diff-find")
        for _ in 0..<3 { app.buttons["findNext"].tap() }
        wait(for: count, toRead: "5 of 6")
        XCTAssertTrue(app.cells["prDiffRow---6"].waitForExistence(timeout: 10))
        app.buttons["findPrev"].tap()
        wait(for: count, toRead: "4 of 6")
        XCTAssertTrue(app.cells["prDiffRow---16"].waitForExistence(timeout: 10))
        app.buttons["findClose"].tap()
        XCTAssertTrue(field.waitForNonExistence(timeout: 10))
    }

    func testHidingWhitespaceLeavesAnUnchangedLineThatIsStillCommentedOnTheNewSide() {
        openFiles()
        openFile(module)
        XCTAssertTrue(app.cells["prDiffRow---2"].waitForExistence(timeout: 10))
        XCTAssertTrue(app.cells["prDiffRow-2--"].exists)
        app.buttons["prDiffOptions"].tap()
        XCTAssertTrue(app.buttons["Hide whitespace"].waitForExistence(timeout: 5))
        XCTAssertEqual(app.buttons["Side by side"].exists, UIDevice.current.userInterfaceIdiom == .pad)
        app.buttons["Hide whitespace"].tap()
        XCTAssertTrue(app.cells["prDiffRow-2-2"].waitForExistence(timeout: 10))
        XCTAssertFalse(app.cells["prDiffRow---2"].exists)
        XCTAssertTrue(app.staticTexts["Only whitespace changed in this file."].exists)
        shot("pr-diff-whitespace")
        app.buttons["prDiffComment-2-2"].tap()
        let target = app.staticTexts["prLineCommentTarget"]
        XCTAssertTrue(target.waitForExistence(timeout: 10))
        XCTAssertTrue(target.label.contains("Line 2, new side"))
    }

    func testMarkingAFileViewedCollapsesItAndMovesTheProgress() {
        openFiles()
        openFile(list)
        let status = app.staticTexts["prDiffStatus"]
        wait(for: status, toRead: "1 of 3 viewed")
        app.buttons["prDiffViewed"].tap()
        wait(for: status, toRead: "2 of 3 viewed")
        XCTAssertTrue(app.cells["prDiffCollapsed"].waitForExistence(timeout: 5))
        XCTAssertFalse(app.cells["prDiffRow---11"].exists)
        shot("pr-diff-viewed")
        app.cells["prDiffCollapsed"].tap()
        XCTAssertTrue(app.cells["prDiffRow---11"].waitForExistence(timeout: 10))
        app.buttons["prDiffViewed"].tap()
        wait(for: status, toRead: "1 of 3 viewed")
    }

    func testOneCommitAtATimeWithoutCommenting() {
        openFiles()
        openFile(list)
        XCTAssertTrue(app.buttons["prDiffComment---11"].waitForExistence(timeout: 10))
        app.buttons["prDiffOptions"].tap()
        app.buttons["Scope"].tap()
        let first = app.buttons.matching(NSPredicate(format: "label BEGINSWITH 'Add Cursor type'")).firstMatch
        XCTAssertTrue(first.waitForExistence(timeout: 5))
        first.tap()
        let status = app.staticTexts["prDiffStatus"]
        wait(for: status, toContain: "Commit 1 of 2")
        XCTAssertTrue(status.label.contains("Comments need the whole pull request"))
        XCTAssertFalse(app.buttons["prDiffComment---11"].isEnabled)
        XCTAssertFalse(app.buttons["prDiffPrevCommit"].isEnabled)
        shot("pr-diff-commit-scope")
        app.buttons["prDiffNextCommit"].tap()
        wait(for: status, toContain: "Commit 2 of 2")
        XCTAssertTrue(app.cells["prDiffRow---3"].waitForExistence(timeout: 10))
        XCTAssertFalse(app.buttons["prDiffNextCommit"].isEnabled)
        app.buttons["prDiffOptions"].tap()
        app.buttons["Scope"].tap()
        app.buttons["Since my last review"].tap()
        wait(for: status, toContain: "Changes since your last review")
        XCTAssertTrue(app.cells["prDiffRow---3"].waitForExistence(timeout: 10))
    }

    func testThreadJumpsCrossFilesAndOpenAViewedOne() {
        openFiles()
        openFile(list)
        XCTAssertTrue(app.cells["prDiffRow---11"].waitForExistence(timeout: 10))
        app.buttons["prDiffNextThread"].tap()
        let first = app.cells["prDiffThread-PRRT_1"]
        wait(for: first, toHaveValue: "Current thread")
        app.buttons["prDiffNextThread"].tap()
        let second = app.cells["prDiffThread-PRRT_2"]
        wait(for: second, toHaveValue: "Current thread")
        XCTAssertFalse(app.cells["prDiffCollapsed"].exists)
        app.buttons["prDiffPrevThread"].tap()
        wait(for: first, toHaveValue: "Current thread")
    }

    func testSideBySideOnAWideScreen() throws {
        try XCTSkipUnless(UIDevice.current.userInterfaceIdiom == .pad, "Regular width only")
        XCUIDevice.shared.orientation = .portrait
        defer { XCUIDevice.shared.orientation = .portrait }
        openFiles()
        XCTAssertTrue(app.cells["prDiffRow---11"].waitForExistence(timeout: 10))
        shot("pr-diff-unified")
        app.buttons["prDiffFind"].tap()
        app.textFields["findField"].typeText("cursor")
        wait(for: app.staticTexts["findCount"], toRead: "1 of 6")
        shot("pr-diff-find")
        app.buttons["findClose"].tap()
        app.buttons["prDiffOptions"].tap()
        app.buttons["Side by side"].tap()
        let row = app.cells["prDiffSplit-11-11"]
        XCTAssertTrue(row.waitForExistence(timeout: 10))
        let old = app.buttons["prDiffComment-11--"]
        let new = app.buttons["prDiffComment---11"]
        XCTAssertLessThan(old.frame.maxX, new.frame.minX)
        XCTAssertEqual(old.frame.minY, new.frame.minY, accuracy: 1)
        shot("pr-diff-side-by-side")
        let portraitWidth = row.frame.width
        XCUIDevice.shared.orientation = .landscapeLeft
        expect(row, NSPredicate { _, _ in row.frame.width > portraitWidth })
        shot("pr-diff-side-by-side-landscape")
        app.buttons["prDiffOptions"].tap()
        app.buttons["Scope"].tap()
        app.buttons.matching(NSPredicate(format: "label BEGINSWITH 'Add Cursor type'")).firstMatch.tap()
        wait(for: app.staticTexts["prDiffStatus"], toContain: "Commit 1 of 2")
        shot("pr-diff-commit-scope")
    }

    private func wait(for element: XCUIElement, toRead label: String) {
        expect(element, NSPredicate(format: "label == %@", label))
    }

    private func wait(for element: XCUIElement, toContain text: String) {
        expect(element, NSPredicate(format: "label CONTAINS %@", text))
    }

    private func wait(for element: XCUIElement, toHaveValue value: String) {
        expect(element, NSPredicate(format: "value == %@", value))
    }

    private func expect(_ element: XCUIElement, _ predicate: NSPredicate) {
        let met = XCTNSPredicateExpectation(predicate: predicate, object: element)
        XCTAssertEqual(XCTWaiter().wait(for: [met], timeout: 10), .completed, "\(predicate) for \(element)")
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
