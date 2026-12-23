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

    func testAgentShowsLinkedPullRequest() {
        app.launch()
        let sample = app.buttons["sampleWorkspace"]
        XCTAssertTrue(sample.waitForExistence(timeout: 20))
        sample.tap()
        let row = app.cells["agent-orders-pagination"]
        XCTAssertTrue(row.waitForExistence(timeout: 20))
        waitForLabel("Pull request 318, checks failing", on: row)
        XCTAssertFalse(app.cells["agent-notes-sync"].label.contains("Pull request"))
        shot("01-agents")
        row.tap()
        let chip = app.buttons["sessionPrChip"]
        XCTAssertTrue(chip.waitForExistence(timeout: 20))
        waitForLabel("Pull request 318, checks failing", on: chip)
        shot("02-session")
    }

    func testClosedChipOverridesFailingChecks() {
        app.launchArguments = ["-MuSampleAgent", "orders-pagination"]
        app.launch()
        let chip = app.buttons["sessionPrChip"]
        XCTAssertTrue(chip.waitForExistence(timeout: 20))
        chip.tap()
        let title = app.tables["pullRequestDetail"].cells["prTitle"]
        XCTAssertTrue(title.waitForExistence(timeout: 10))
        choose("Close pull request", then: "Close")
        waitForValue("Closed", on: title)
        shot("03-detail")
        app.buttons["prDone"].tap()
        waitForLabel("Pull request 318, closed", on: chip)
        shot("04-session")
    }

    func testTheChipOpensTheSessionsPullRequest() {
        app.launchArguments = ["-MuSampleAgent", "orders-pagination"]
        app.launch()
        let chip = app.buttons["sessionPrChip"]
        XCTAssertTrue(chip.waitForExistence(timeout: 20))
        let labelled = XCTNSPredicateExpectation(predicate: NSPredicate(format: "label == %@", "Pull request 318, checks failing"), object: chip)
        XCTAssertEqual(XCTWaiter.wait(for: [labelled], timeout: 10), .completed, chip.label)
        XCTAssertGreaterThanOrEqual(chip.frame.height, 44)
        XCTAssertGreaterThanOrEqual(chip.frame.width, 44)
        shot("pr-chip")
        chip.tap()
        let detail = app.tables["pullRequestDetail"]
        XCTAssertTrue(detail.cells["prTitle"].waitForExistence(timeout: 10))
        XCTAssertEqual(detail.cells["prTitle"].label, "Cursor pagination for /orders")
        shot("pr-detail-sheet")
        app.buttons["prDone"].tap()
        XCTAssertTrue(detail.waitForNonExistence(timeout: 10))
    }

    func testMergedChipAndAgentOverridePassingChecks() {
        app.launch()
        let sample = app.buttons["sampleWorkspace"]
        XCTAssertTrue(sample.waitForExistence(timeout: 20))
        sample.tap()
        let row = app.cells["agent-release-docs"]
        XCTAssertTrue(row.waitForExistence(timeout: 20))
        waitForLabel("Pull request 305, checks passing", on: row)
        row.tap()
        let chip = app.buttons["sessionPrChip"]
        XCTAssertTrue(chip.waitForExistence(timeout: 20))
        waitForLabel("Pull request 305, checks passing", on: chip)
        shot("05-session")
        chip.tap()
        let detail = app.tables["pullRequestDetail"]
        XCTAssertTrue(detail.cells["prTitle"].waitForExistence(timeout: 10))
        mergePullRequest(in: detail)
        app.buttons["prDone"].tap()
        waitForLabel("Pull request 305, merged", on: chip)
        shot("06-session")
        if UIDevice.current.userInterfaceIdiom == .phone { app.navigationBars.buttons.element(boundBy: 0).tap() }
        XCTAssertTrue(row.waitForExistence(timeout: 10))
        waitForLabel("Pull request 305, merged", on: row)
        shot("07-agents")
    }

    func testMergingDeletesTheBranch() {
        let detail = openOwn(305)
        mergePullRequest(in: detail)
        XCTAssertFalse(detail.cells["prMerge"].exists)
        app.buttons["prMore"].tap()
        XCTAssertFalse(app.buttons["Delete branch"].exists)
    }

    private func mergePullRequest(in detail: XCUIElement) {
        reveal(detail.cells["prMerge"], in: detail).tap()
        let merge = app.buttons["prMergeNow"]
        XCTAssertTrue(merge.waitForExistence(timeout: 10))
        XCTAssertEqual(app.switches["prMergeDeleteBranch"].value as? String, "1")
        XCTAssertTrue(app.textFields["prMergeTitle"].exists)
        shot("pr-merge-form")
        merge.tap()
        let confirm = app.alerts["githubConfirm"]
        XCTAssertTrue(confirm.waitForExistence(timeout: 10))
        XCTAssertTrue(says(confirm, "head branch is then deleted"))
        shot("pr-merge-confirm")
        confirm.buttons["Merge"].tap()
        waitForValue("Merged", on: detail.cells["prTitle"])
    }

    func testABlockedMergeSaysWhy() {
        let detail = openDetail(318)
        let row = reveal(detail.cells["prMerge"], in: detail)
        XCTAssertTrue((row.value as? String ?? "").contains("required reviews or checks"))
        row.tap()
        let why = app.staticTexts["prMergeBlocked"]
        XCTAssertTrue(why.waitForExistence(timeout: 10))
        XCTAssertTrue(why.label.contains("required reviews or checks"))
        XCTAssertFalse(app.buttons["prMergeNow"].exists)
        XCTAssertTrue(app.buttons["prAutoMergeOn"].exists)
        shot("pr-merge-blocked")
    }

    func testAStackRebaseIsSentToTheAgent() {
        app.launchArguments = ["-MuSampleAgent", "orders-pagination"]
        app.launch()
        XCTAssertTrue(app.buttons["sessionPrChip"].waitForExistence(timeout: 20))
        let input = app.textViews["input"]
        input.tap()
        input.typeText("/settings")
        app.buttons["send"].tap()
        let list = searchPullRequests()
        app.buttons["Mine"].tap()
        XCTAssertTrue(list.cells["pr-322"].waitForExistence(timeout: 10))
        list.cells["pr-322"].tap()
        let detail = app.tables["pullRequestDetail"]
        XCTAssertTrue(detail.waitForExistence(timeout: 10))

        let bottom = reveal(detail.cells["prStack-321"], in: detail)
        XCTAssertTrue((detail.cells["prStack-322"].value as? String ?? "").contains("This pull request"))
        _ = reveal(detail.cells["prRebaseStack"], in: detail)
        shot("pr-stack")
        reveal(detail.cells["prMergeStack"], in: detail).tap()
        let methods = app.alerts["prStackMethods"]
        XCTAssertTrue(methods.waitForExistence(timeout: 10))
        XCTAssertTrue(says(methods, "#321 Add an outbox table"))
        methods.buttons["Squash and merge"].tap()
        let confirm = app.alerts["githubConfirm"]
        XCTAssertTrue(confirm.waitForExistence(timeout: 10))
        XCTAssertTrue(says(confirm, "#321, #322"))
        confirm.buttons["Cancel"].tap()

        reveal(bottom, in: detail).tap()
        XCTAssertTrue(app.navigationBars["#321"].waitForExistence(timeout: 10))
        app.navigationBars["#321"].buttons.element(boundBy: 0).tap()

        reveal(detail.cells["prRebaseStack"], in: detail).tap()
        let prompt = app.alerts["prRebaseConfirm"]
        XCTAssertTrue(prompt.waitForExistence(timeout: 10))
        XCTAssertTrue(says(prompt, "Rebase the stack #321 › #322"))
        prompt.buttons["Send to Agent"].tap()
        XCTAssertTrue(detail.waitForNonExistence(timeout: 10))
        let queued = app.buttons.matching(NSPredicate(format: "identifier == 'queue' AND label CONTAINS %@", "Rebase the stack #321")).firstMatch
        XCTAssertTrue(queued.waitForExistence(timeout: 10))
        let allow = app.buttons["allow"]
        if !allow.exists {
            app.buttons["showPending"].tap()
        }
        XCTAssertTrue(allow.waitForExistence(timeout: 10))
        allow.tap()
        let transcript = app.tables["transcript"]
        let sent = transcript.textViews.matching(NSPredicate(format: "identifier == 'sentPrompt' AND value CONTAINS %@", "Rebase the stack #321")).firstMatch
        _ = reveal(sent, in: transcript)
    }

    func testLargeTextKeepsTheChipAndStopReachable() {
        app.launchArguments = ["-MuSampleAgent", "orders-pagination", "-UIPreferredContentSizeCategoryName",
                               "UICTContentSizeCategoryAccessibilityL"]
        app.launch()
        let chip = app.buttons["sessionPrChip"]
        XCTAssertTrue(chip.waitForExistence(timeout: 20))
        XCTAssertTrue(chip.isHittable)
        XCTAssertTrue(app.buttons["interrupt"].isHittable)
        for action in [app.buttons["deny"], app.buttons["allow"]] {
            XCTAssertTrue(action.isHittable)
            XCTAssertLessThanOrEqual(action.frame.maxY, app.textViews["input"].frame.minY)
        }
        shot("pr-chip-large-text")
        chip.tap()
        XCTAssertTrue(app.tables["pullRequestDetail"].cells["prTitle"].waitForExistence(timeout: 10))
        app.buttons["prDone"].tap()
        app.buttons["approvalDetails"].tap()
        let request = app.textViews["detailText"]
        XCTAssertTrue(request.waitForExistence(timeout: 10))
        XCTAssertTrue((request.value as? String)?.contains("cargo test --test pagination") == true)
        XCTAssertTrue(app.buttons["allowDetail"].isHittable)
        shot("pr-chip-approval-details")
    }

    func testClosingAndReopening() {
        let detail = openDetail(318)
        choose("Close pull request", then: "Close")
        waitForValue("Closed", on: detail.cells["prTitle"])
        choose("Reopen pull request", then: "Reopen")
        waitForValue("Open", on: detail.cells["prTitle"])
    }

    func testEditingTheTitle() {
        let detail = openDetail(318)
        XCTAssertTrue(app.buttons["prMore"].waitForExistence(timeout: 10))
        app.buttons["prMore"].tap()
        app.buttons["Edit title and description"].tap()
        let title = app.textFields["prEditTitle"]
        XCTAssertTrue(title.waitForExistence(timeout: 10))
        replaceText(in: title, with: " ")
        app.buttons["prFormSubmit"].tap()
        let refusal = app.alerts["githubFailure"]
        XCTAssertTrue(refusal.waitForExistence(timeout: 10))
        refusal.buttons["OK"].tap()
        XCTAssertEqual(title.value as? String, " ")
        replaceText(in: title, with: "Cursor paging for /orders")
        app.buttons["prFormSubmit"].tap()
        let confirm = app.alerts["githubConfirm"]
        XCTAssertTrue(confirm.waitForExistence(timeout: 10))
        confirm.buttons["Save"].tap()
        XCTAssertTrue(detail.waitForExistence(timeout: 10))
        let renamed = XCTNSPredicateExpectation(predicate: NSPredicate(format: "label == %@", "Cursor paging for /orders"),
                                                object: detail.cells["prTitle"])
        XCTAssertEqual(XCTWaiter.wait(for: [renamed], timeout: 10), .completed)
    }

    func testEditingAndDeletingAComment() {
        let detail = openOwn(305)
        let actions = app.alerts["prCommentActions"]
        let confirm = app.alerts["githubConfirm"]
        reveal(detail.cells["prComment-IC_2"], in: detail).tap()
        XCTAssertTrue(actions.waitForExistence(timeout: 10))
        actions.buttons["Edit"].tap()
        let body = app.textViews["prFormText"]
        XCTAssertTrue(body.waitForExistence(timeout: 10))
        replaceText(in: body, with: "Backoff doubles each time.")
        app.buttons["prFormSubmit"].tap()
        XCTAssertTrue(confirm.waitForExistence(timeout: 10))
        confirm.buttons["Save"].tap()
        waitForValue("Backoff doubles", on: detail.cells["prComment-IC_2"])

        reveal(detail.cells["prComment-IC_2"], in: detail).tap()
        XCTAssertTrue(actions.waitForExistence(timeout: 10))
        actions.buttons["Delete"].tap()
        XCTAssertTrue(confirm.waitForExistence(timeout: 10))
        confirm.buttons["Delete"].tap()
        XCTAssertTrue(detail.cells["prComment-IC_2"].waitForNonExistence(timeout: 10))
    }

    func testDismissingAReview() {
        let detail = openOwn(305)
        reveal(detail.cells["prReview-mira"], in: detail).tap()
        let why = app.textViews["prFormText"]
        XCTAssertTrue(why.waitForExistence(timeout: 10))
        why.tap()
        why.typeText("The retry limit changed since.")
        app.buttons["prFormSubmit"].tap()
        let confirm = app.alerts["githubConfirm"]
        XCTAssertTrue(confirm.waitForExistence(timeout: 10))
        confirm.buttons["Dismiss"].tap()
        waitForValue("Dismissed", on: detail.cells["prReview-mira"])
    }

    func testReadingACheckLogAndRerunning() {
        let detail = openDetail(318)
        reveal(detail.cells["prCheck-test"], in: detail).tap()
        let log = app.textViews["prLog"]
        XCTAssertTrue(log.waitForExistence(timeout: 10))
        let read = XCTNSPredicateExpectation(predicate: NSPredicate(format: "value CONTAINS 'page_after_insert ... FAILED'"), object: log)
        XCTAssertEqual(XCTWaiter.wait(for: [read], timeout: 10), .completed)
        XCTAssertTrue(app.staticTexts["prLogTruncated"].exists)
        XCTAssertTrue(app.buttons["prLogSearch"].exists)
        XCTAssertTrue(app.buttons["prLogCopy"].exists)
        shot("pr-log")
        app.navigationBars["test"].buttons.element(boundBy: 0).tap()

        reveal(detail.cells["prRerun"], in: detail).tap()
        let confirm = app.alerts["githubConfirm"]
        XCTAssertTrue(confirm.waitForExistence(timeout: 10))
        confirm.buttons["Re-run"].tap()
        XCTAssertTrue(detail.cells["prRerun"].waitForNonExistence(timeout: 10))
        waitForValue("Running", on: reveal(detail.cells["prCheck-test"], in: detail))
    }

    func testScrollingToTheEndLoadsTheNextPage() {
        let list = openList()
        let search = app.searchFields["prSearch"]
        XCTAssertTrue(search.waitForExistence(timeout: 10))
        search.tap()
        search.typeText("o\n")
        XCTAssertTrue(list.cells["pr-305"].waitForExistence(timeout: 10))
        _ = reveal(list.cells["pr-322"], in: list)
        shot("pr-list-second-page")
    }

    private func openOwn(_ number: Int) -> XCUIElement {
        let list = openList()
        app.buttons["Mine"].tap()
        XCTAssertTrue(list.cells["pr-\(number)"].waitForExistence(timeout: 10))
        list.cells["pr-\(number)"].tap()
        let detail = app.tables["pullRequestDetail"]
        XCTAssertTrue(detail.waitForExistence(timeout: 10))
        return detail
    }

    private func choose(_ item: String, then action: String) {
        XCTAssertTrue(app.buttons["prMore"].waitForExistence(timeout: 10))
        app.buttons["prMore"].tap()
        XCTAssertTrue(app.buttons[item].waitForExistence(timeout: 10))
        app.buttons[item].tap()
        let confirm = app.alerts["githubConfirm"]
        XCTAssertTrue(confirm.waitForExistence(timeout: 10))
        confirm.buttons[action].tap()
        XCTAssertTrue(confirm.waitForNonExistence(timeout: 10))
    }

    private func says(_ alert: XCUIElement, _ text: String) -> Bool {
        alert.staticTexts.matching(NSPredicate(format: "label CONTAINS %@", text)).firstMatch.exists
    }

    /// Taps after the last character, then deletes back over all of them.
    private func replaceText(in element: XCUIElement, with text: String) {
        element.coordinate(withNormalizedOffset: CGVector(dx: 0.97, dy: element.elementType == .textView ? 0.9 : 0.5)).tap()
        let old = element.value as? String ?? ""
        element.typeText(String(repeating: XCUIKeyboardKey.delete.rawValue, count: old.count) + text)
        XCTAssertEqual(element.value as? String, text)
    }

    private func openList() -> XCUIElement {
        app.launch()
        XCTAssertTrue(app.buttons["sampleWorkspace"].waitForExistence(timeout: 20))
        app.buttons["sampleWorkspace"].tap()
        XCTAssertTrue(app.buttons["agentsSettings"].waitForExistence(timeout: 20))
        app.buttons["agentsSettings"].tap()
        return searchPullRequests()
    }

    private func searchPullRequests() -> XCUIElement {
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

    private func waitForLabel(_ text: String, on element: XCUIElement) {
        let match = XCTNSPredicateExpectation(predicate: NSPredicate(format: "label CONTAINS %@", text), object: element)
        XCTAssertEqual(XCTWaiter.wait(for: [match], timeout: 10), .completed, element.label)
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
