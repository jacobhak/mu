import XCTest

final class BranchUITests: XCTestCase {
    func testForkContinuesWithTheOriginalConversation() {
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launchArguments = ["-MuSampleAgent", "release-docs"]
        app.launch()
        let transcript = app.tables["transcript"].textViews
        let reply = transcript.matching(NSPredicate(format: "value CONTAINS %@", "RELEASING.md is written and linked")).firstMatch
        XCTAssertTrue(reply.waitForExistence(timeout: 20))
        let input = app.textViews["input"]
        input.tap()
        input.typeText("/fork")
        app.buttons["send"].tap()
        let notice = transcript.matching(NSPredicate(format: "value BEGINSWITH %@", "Forked: continuing in a copy")).firstMatch
        XCTAssertTrue(notice.waitForExistence(timeout: 10))
        XCTAssertTrue(reply.exists)
    }
    func testRewindRequiresConfirmationAndReturnsThePromptToTheComposer() {
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launchArguments = ["-MuSampleAgent", "release-docs"]
        app.launch()

        let input = app.textViews["input"]
        let send = app.buttons["send"]
        let reply = app.tables["transcript"].textViews.matching(
            NSPredicate(format: "value CONTAINS %@", "RELEASING.md is written and linked")).firstMatch
        XCTAssertTrue(reply.waitForExistence(timeout: 20))

        func choosePrompt() -> XCUIElement {
            input.tap()
            input.typeText("/rewind")
            send.tap()
            let prompt = app.tables["picker"].cells.containing(
                .staticText, identifier: "Write down how we cut a release, based on scripts/release.sh.").firstMatch
            XCTAssertTrue(prompt.waitForExistence(timeout: 10))
            prompt.tap()
            let alert = app.alerts["Rewind before this prompt?"]
            XCTAssertTrue(alert.waitForExistence(timeout: 10))
            return alert
        }

        choosePrompt().buttons["Cancel"].tap()
        XCTAssertTrue(reply.waitForExistence(timeout: 10))
        choosePrompt().buttons["Rewind"].tap()
        let restored = XCTNSPredicateExpectation(
            predicate: NSPredicate(format: "value == %@", "Write down how we cut a release, based on scripts/release.sh."),
            object: input)
        XCTAssertEqual(XCTWaiter().wait(for: [restored], timeout: 10), .completed)
        XCTAssertTrue(reply.waitForNonExistence(timeout: 10))
    }
}
