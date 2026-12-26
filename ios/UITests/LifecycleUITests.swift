import XCTest

/// Archive, Undo, reading a stored conversation, continuing it and accepting the agent's offer against a real `mu`.
final class LifecycleUITests: XCTestCase {
    func testArchiveReadContinueAndAcceptTheOffer() throws {
        continueAfterFailure = false
        let env = ProcessInfo.processInfo.environment
        guard let journey = env["MU_LIFECYCLE"]?.split(separator: "|").map(String.init), journey.count == 2 else {
            throw XCTSkip("Run with ios/scripts/real-host-uitest.sh --lifecycle")
        }
        let (session, log) = (journey[0], journey[1])
        // The host logs every command the app runs, so "nothing was started" is read, not assumed.
        func started() throws -> Int {
            try String(contentsOfFile: log, encoding: .utf8).components(separatedBy: "--resume").count - 1
        }
        let app = XCUIApplication()
        app.launchEnvironment["MU_REAL_HOST"] = try XCTUnwrap(env["MU_REAL_HOST"])
        app.launchEnvironment["MU_SIM_IDENTITY"] = try XCTUnwrap(env["MU_SIM_IDENTITY"])
        app.launchEnvironment["MU_DISABLE_ANIMATIONS"] = "1"
        app.launch()
        app.buttons["connect"].tap()

        let idle = app.cells["agent-\(session)"]
        XCTAssertTrue(idle.waitForExistence(timeout: 30), "an Active session with no agent stays listed")
        shot("lifecycle-1-list")

        func swipeLeft(to x: CGFloat) {
            let start = idle.coordinate(withNormalizedOffset: CGVector(dx: 0.9, dy: 0.5))
            let end = idle.coordinate(withNormalizedOffset: CGVector(dx: x, dy: 0.5))
            start.press(forDuration: 0.05, thenDragTo: end, withVelocity: .slow, thenHoldForDuration: 0.1)
        }
        swipeLeft(to: 0.65)
        let archive = app.buttons["Archive"]
        XCTAssertTrue(archive.waitForExistence(timeout: 10))
        shot("lifecycle-2-swipe")
        archive.tap()
        let undo = app.buttons["undoArchive"]
        XCTAssertTrue(undo.waitForExistence(timeout: 15))
        shot("lifecycle-3-undo")
        XCTAssertTrue(idle.waitForNonExistence(timeout: 10))
        undo.tap()
        XCTAssertTrue(idle.waitForExistence(timeout: 20), "Undo returns it to Idle")

        swipeLeft(to: 0.05)
        XCTAssertTrue(idle.waitForNonExistence(timeout: 15), "A full swipe archives without a tap")
        shot("lifecycle-3a-full-swipe")
        app.buttons["recentSectionToggle"].tap()
        let archived = app.cells["ended-\(session)"]
        XCTAssertTrue(archived.waitForExistence(timeout: 20))
        shot("lifecycle-4-archived-section")

        archived.tap()
        let transcript = app.tables["transcript"]
        let seeded = transcript.textViews.matching(NSPredicate(format: "value CONTAINS 'first model:'")).firstMatch
        XCTAssertTrue(seeded.waitForExistence(timeout: 30), "the stored conversation is read")
        let unarchive = app.buttons["unarchive"]
        XCTAssertTrue(unarchive.waitForExistence(timeout: 15))
        XCTAssertEqual(app.buttons["archiveSession"].label, "Unarchive")
        XCTAssertEqual(try started(), 0, "reading started an agent")
        shot("lifecycle-5-cold-archived")

        unarchive.tap()
        XCTAssertTrue(unarchive.waitForNonExistence(timeout: 20))
        XCTAssertEqual(try started(), 0, "unarchiving started an agent")

        let toolbar = app.buttons["archiveSession"]
        XCTAssertEqual(toolbar.label, "Archive")
        shot("lifecycle-5a-reading")
        toolbar.tap()
        XCTAssertTrue(undo.waitForExistence(timeout: 20))
        XCTAssertTrue(archived.waitForExistence(timeout: 20))
        undo.tap()
        XCTAssertTrue(idle.waitForExistence(timeout: 20))
        idle.tap()
        XCTAssertTrue(seeded.waitForExistence(timeout: 30))
        XCTAssertEqual(try started(), 0, "archiving, undoing or reopening started an agent")

        let input = app.textViews["input"]
        input.tap()
        input.typeText("please offer")
        shot("lifecycle-5b-draft")
        app.buttons["send"].tap()
        let offer = app.buttons["archiveOffer"]
        XCTAssertTrue(offer.waitForExistence(timeout: 60), "the agent continued and offered to archive")
        XCTAssertEqual(try started(), 1)
        shot("lifecycle-6-offer")

        offer.tap()
        // Nothing is left unsent, so the phone returns to the list.
        XCTAssertTrue(undo.waitForExistence(timeout: 20))
        shot("lifecycle-7-filed")
        XCTAssertTrue(app.cells["ended-\(session)"].waitForExistence(timeout: 20))
        XCTAssertFalse(idle.exists)
    }
}
