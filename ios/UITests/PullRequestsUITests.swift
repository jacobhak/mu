import XCTest

final class PullRequestsUITests: XCTestCase {
    private lazy var app = XCUIApplication()

    override func setUp() {
        continueAfterFailure = false
    }

    func testListsReviewRequestedAndOwnPullRequests() {
        let list = openList()
        XCTAssertTrue(list.cells["pr-318"].waitForExistence(timeout: 20))
        XCTAssertEqual(list.cells["pr-318"].label, "Cursor pagination for /orders")
        XCTAssertTrue((list.cells["pr-318"].value as? String ?? "").contains("acme/orders#318"))
        XCTAssertTrue((list.cells["pr-318"].value as? String ?? "").contains("Checks failing"))
        XCTAssertFalse(list.cells["pr-305"].exists)
        XCTAssertTrue(list.cells["prHostStatus"].exists)
        shot("pr-list")

        app.buttons["Mine"].tap()
        XCTAssertTrue(list.cells["pr-305"].waitForExistence(timeout: 10))
        XCTAssertTrue(list.cells["pr-318"].waitForNonExistence(timeout: 10))
        shot("pr-list-mine")
    }

    func testDetailShowsTheFailingCheckAndTheThread() {
        let detail = openDetail(318)
        XCTAssertTrue(detail.cells["prFiles"].waitForExistence(timeout: 10))
        XCTAssertTrue(detail.cells["prFiles"].label.hasPrefix("Files changed"))
        XCTAssertTrue((detail.cells["prTitle"].value as? String ?? "").contains("mira/cursor-pagination → main"))
        shot("pr-detail")

        let check = reveal(detail.cells["prCheck-test"], in: detail)
        XCTAssertTrue((check.value as? String ?? "").contains("Failed"))
        XCTAssertTrue((check.value as? String ?? "").contains("Required"))
        let thread = reveal(detail.cells["prThread-PRRT_1"], in: detail)
        XCTAssertEqual(thread.label, "src/orders/list.rs:14")
        let said = thread.value as? String ?? ""
        XCTAssertTrue(said.contains("kenji:"))
        XCTAssertTrue(said.contains("mira:"))
        shot("pr-detail-threads")
    }

    func testAddingACommentAsksFirstAndCancelChangesNothing() {
        let detail = openDetail(318)
        let text = "Looks right to me"

        reveal(detail.cells["prAddComment"], in: detail).tap()
        enterIntoAlert("prCommentInput", text, button: "Continue")
        let confirm = app.alerts["githubConfirm"]
        XCTAssertTrue(confirm.waitForExistence(timeout: 10))
        XCTAssertTrue(confirm.staticTexts.matching(NSPredicate(format: "label CONTAINS %@", "acme/orders#318")).firstMatch.exists)
        shot("pr-comment-confirm")
        confirm.buttons["Cancel"].tap()
        XCTAssertTrue(confirm.waitForNonExistence(timeout: 10))
        _ = reveal(detail.cells["prComment-IC_1"], in: detail)
        XCTAssertEqual(commentCells(in: detail, containing: text).count, 0)

        reveal(detail.cells["prAddComment"], in: detail).tap()
        enterIntoAlert("prCommentInput", text, button: "Continue")
        XCTAssertTrue(confirm.waitForExistence(timeout: 10))
        confirm.buttons["Post"].tap()
        let added = commentCells(in: detail, containing: text).firstMatch
        _ = reveal(added, in: detail)
        shot("pr-comment-added")
    }

    func testReplyToAndResolveAThread() {
        let detail = openDetail(318)
        let thread = reveal(detail.cells["prThread-PRRT_1"], in: detail)
        thread.tap()
        let actions = app.alerts["prThreadActions"]
        XCTAssertTrue(actions.waitForExistence(timeout: 10))
        actions.buttons["Reply"].tap()
        enterIntoAlert("prReplyInput", "Thanks, that answers it", button: "Continue")
        let confirm = app.alerts["githubConfirm"]
        XCTAssertTrue(confirm.waitForExistence(timeout: 10))
        confirm.buttons["Send"].tap()
        waitForValue("Thanks, that answers it", on: detail.cells["prThread-PRRT_1"])
        shot("pr-thread-replied")

        reveal(detail.cells["prThread-PRRT_1"], in: detail).tap()
        XCTAssertTrue(actions.waitForExistence(timeout: 10))
        actions.buttons["Resolve"].tap()
        XCTAssertTrue(confirm.waitForExistence(timeout: 10))
        confirm.buttons["Resolve"].tap()
        waitForValue("Resolved", on: detail.cells["prThread-PRRT_1"])
        shot("pr-thread-resolved")

        reveal(detail.cells["prThread-PRRT_1"], in: detail).tap()
        XCTAssertTrue(actions.waitForExistence(timeout: 10))
        XCTAssertTrue(actions.buttons["Reopen"].exists)
        actions.buttons["Cancel"].tap()
    }

    func testRequestingChangesNeedsANote() {
        let detail = openDetail(318)
        reveal(detail.cells["prSubmitReview"], in: detail).tap()
        let changes = app.buttons["prReviewRequestChanges"]
        XCTAssertTrue(changes.waitForExistence(timeout: 10))
        XCTAssertTrue(app.buttons["prReviewApprove"].isEnabled)
        changes.tap()
        let problem = app.staticTexts["prReviewProblem"]
        XCTAssertTrue(problem.waitForExistence(timeout: 10))
        XCTAssertTrue(problem.label.contains("note"))
        XCTAssertFalse(app.alerts["githubConfirm"].exists)
        shot("pr-review-refused")

        let note = app.textViews["prReviewNote"]
        note.tap()
        note.typeText("Please cover the stale cursor in the docs too.")
        app.staticTexts["prReviewExplanation"].tap()
        changes.tap()
        let confirm = app.alerts["githubConfirm"]
        XCTAssertTrue(confirm.waitForExistence(timeout: 10))
        XCTAssertTrue(confirm.staticTexts.matching(NSPredicate(format: "label CONTAINS %@", "request changes")).firstMatch.exists)
        confirm.buttons["Submit"].tap()

        let review = reveal(detail.cells["prReview-you"], in: detail)
        waitForValue("Changes requested", on: review)
        shot("pr-review-submitted")
    }

    func testOwnPullRequestCannotBeApproved() {
        let list = openList()
        app.buttons["Mine"].tap()
        XCTAssertTrue(list.cells["pr-305"].waitForExistence(timeout: 10))
        list.cells["pr-305"].tap()
        let detail = app.tables["pullRequestDetail"]
        XCTAssertTrue(detail.waitForExistence(timeout: 10))
        reveal(detail.cells["prSubmitReview"], in: detail).tap()

        let approve = app.buttons["prReviewApprove"]
        XCTAssertTrue(approve.waitForExistence(timeout: 10))
        XCTAssertFalse(approve.isEnabled)
        XCTAssertFalse(app.buttons["prReviewRequestChanges"].isEnabled)
        XCTAssertTrue(app.buttons["prReviewComment"].isEnabled)
        let why = app.staticTexts["prReviewExplanation"]
        XCTAssertTrue(why.label.contains("your own pull request"))
        shot("pr-review-own")
    }

    private func openList() -> XCUIElement {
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
        let list = app.tables["settingsPullRequestsList"]
        XCTAssertTrue(list.waitForExistence(timeout: 10))
        return list
    }

    private func openDetail(_ number: Int) -> XCUIElement {
        let list = openList()
        let row = list.cells["pr-\(number)"]
        XCTAssertTrue(row.waitForExistence(timeout: 20))
        row.tap()
        let detail = app.tables["pullRequestDetail"]
        XCTAssertTrue(detail.waitForExistence(timeout: 10))
        return detail
    }

    private func commentCells(in table: XCUIElement, containing text: String) -> XCUIElementQuery {
        table.cells.matching(NSPredicate(format: "identifier BEGINSWITH 'prComment-' AND value CONTAINS %@", text))
    }

    private func enterIntoAlert(_ id: String, _ text: String, button: String) {
        let field = app.alerts.textFields[id]
        XCTAssertTrue(field.waitForExistence(timeout: 10), id)
        field.tap()
        field.typeText(text)
        app.alerts.buttons[button].tap()
    }

    /// Scrolls the table until `element` can be tapped, first forward and then back.
    @discardableResult
    private func reveal(_ element: XCUIElement, in table: XCUIElement) -> XCUIElement {
        for step in 0..<24 {
            if element.exists && element.isHittable { return element }
            if step == 0 { _ = element.waitForExistence(timeout: 5) }
            if step < 10 { table.swipeUp() } else { table.swipeDown() }
        }
        XCTAssertTrue(element.exists && element.isHittable, "\(element)")
        return element
    }

    private func waitForValue(_ value: String, on element: XCUIElement) {
        let match = XCTNSPredicateExpectation(predicate: NSPredicate(format: "value CONTAINS %@", value), object: element)
        XCTAssertEqual(XCTWaiter.wait(for: [match], timeout: 10), .completed, value)
    }

    private func shot(_ name: String) {
        let attachment = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
    }
}
