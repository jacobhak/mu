import XCTest

/// Real touches on the offline sample workspace: the composer of a busy agent.
final class ComposerDecisionsUITests: XCTestCase {
    private var app: XCUIApplication!

    override func setUp() {
        continueAfterFailure = false
        app = XCUIApplication()
    }

    func testBusyComposerKeepsSelectorsBelowDraft() {
        app.launch()
        open("notes-sync")
        minimizeQuestion()
        let input = app.textViews["input"]
        XCTAssertTrue(input.waitForExistence(timeout: 20))
        input.tap()
        input.typeText("Keep both copies, then tell the person which edit was made on which device")
        let attach = app.buttons["attach"]
        let send = app.buttons["send"]
        let stop = app.buttons["interrupt"]
        XCTAssertTrue(attach.isHittable && send.isHittable && stop.isHittable)
        XCTAssertEqual(send.frame.width, send.frame.height, accuracy: 1, "Send is not round: \(send.frame)")
        XCTAssertGreaterThanOrEqual(stop.frame.minY, input.frame.maxY - 1, "Stop crowds the draft")
        XCTAssertGreaterThan(input.frame.width, app.tables["transcript"].frame.width * 0.6, "controls crowd the draft: \(input.frame)")
        for id in ["queueAfterTurn", "mode"] {
            XCTAssertFalse(app.buttons[id].exists, "\(id) is still outside the menu")
        }
        XCTAssertTrue(app.buttons["model"].isHittable && app.buttons["thinking"].isHittable)
        XCTAssertTrue(app.navigationBars.buttons["review"].isHittable)
        shot("26b-composer-busy")
        _ = menuItem(NSPredicate(format: "label BEGINSWITH %@", "Queue after this turn"))
        shot("26c-composer-menu")
    }

    private func minimizeQuestion() {
        let minimize = app.buttons["minimizeQuestion"]
        XCTAssertTrue(minimize.waitForExistence(timeout: 20))
        minimize.tap()
    }

    // An open menu is a snapshot, even if a model or mode change finishes while it's visible.
    private func menuItem(_ predicate: NSPredicate) -> XCUIElement {
        let item = app.buttons.matching(predicate).firstMatch
        let attach = app.buttons["attach"]
        XCTAssertTrue(attach.waitForExistence(timeout: 20))
        for _ in 0..<10 {
            attach.tap()
            if item.waitForExistence(timeout: 3) { return item }
            dismissMenu()
        }
        XCTFail("the attachment menu never offered \(predicate)")
        return item
    }

    private func dismissMenu() {
        app.coordinate(withNormalizedOffset: CGVector(dx: 0.95, dy: 0.15)).tap()
    }

    private func open(_ id: String) {
        let sample = app.buttons["sampleWorkspace"]
        XCTAssertTrue(sample.waitForExistence(timeout: 20), "Explore sample workspace is not on the Connect screen")
        sample.tap()
        let row = app.cells["agent-\(id)"]
        XCTAssertTrue(row.waitForExistence(timeout: 20), "sample agent row agent-\(id) did not appear")
        row.tap()
    }
}
