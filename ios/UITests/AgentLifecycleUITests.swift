import Vision
import XCTest

final class AgentLifecycleUITests: XCTestCase {
    func testInstallHostUpdate() throws {
        let app = sample()
        let updates = app.buttons["hostUpdates"]
        XCTAssertTrue(updates.waitForExistence(timeout: 10))
        let badge = expectation(for: NSPredicate(format: "value == '3 updates available'"), evaluatedWith: updates)
        wait(for: [badge], timeout: 10)
        func capture(_ name: String) {
            let shot = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
            shot.name = name
            shot.lifetime = .keepAlways
            add(shot)
        }
        capture("45-entry")
        updates.tap()
        let table = app.tables["softwareUpdates"]
        XCTAssertTrue(table.waitForExistence(timeout: 5))
        XCTAssertTrue(table.cells["software-mu"].exists)
        XCTAssertTrue(table.cells["software-claude"].exists)
        XCTAssertTrue(table.cells["software-codex"].exists)
        XCTAssertTrue(table.cells["software-antigravity"].exists)
        let updateAll = app.buttons["updateAllSoftware"]
        XCTAssertTrue(updateAll.waitForExistence(timeout: 5))
        capture("45-host-update")
        // UIKit can leave the loading overlay visible but absent from the accessibility tree.
        func assertResultsVisible() throws {
            let image = try XCTUnwrap(table.screenshot().image.cgImage)
            let text = VNRecognizeTextRequest()
            try VNImageRequestHandler(cgImage: image).perform([text])
            let labels = (text.results ?? []).compactMap { $0.topCandidates(1).first?.string }.joined(separator: " ")
            XCTAssertTrue(labels.contains("Claude Code"), labels)
            XCTAssertFalse(labels.localizedCaseInsensitiveContains("Checking for updates"), labels)
        }
        try assertResultsVisible()
        updateAll.tap()
        let alert = app.alerts["Install software updates?"]
        XCTAssertTrue(alert.waitForExistence(timeout: 5))
        alert.buttons["Update All"].tap()
        XCTAssertTrue(table.staticTexts.matching(NSPredicate(
            format: "label CONTAINS 'Restarted 4' AND label CONTAINS '3 waiting'"
        )).firstMatch.waitForExistence(timeout: 10))
        table.cells["checkUpdatesAgain"].tap()
        XCTAssertTrue(table.staticTexts.matching(NSPredicate(
            format: "label CONTAINS 'Up to date'"
        )).firstMatch.waitForExistence(timeout: 10))
        XCTAssertFalse(updateAll.exists)
        capture("45-result")
        try assertResultsVisible()
    }

    func testCompactAgentGroups() throws {
        let app = sample()
        let idle = app.cells["agent-release-docs"]
        XCTAssertTrue(idle.waitForExistence(timeout: 10))
        let shot = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        shot.name = "44-agent-groups"
        shot.lifetime = .keepAlways
        add(shot)
        let first = app.cells["agent-dash-dark"].frame
        let last = app.cells["agent-notes-sync"].frame
        XCTAssertLessThan(first.minY, last.minY)
        XCTAssertLessThan(last.minY, idle.frame.minY)
        XCTAssertLessThan(idle.frame.minY, app.cells["agent-history-audit"].frame.minY)
        XCTAssertLessThan(first.minY - app.navigationBars.firstMatch.frame.maxY, first.height)
        XCTAssertLessThan(idle.frame.minY - last.maxY, first.height)
        XCTAssertGreaterThanOrEqual(first.height, 44)
        XCTAssertTrue(idle.label.contains("Last active 1h ago"), idle.label)
        // A cell is one accessibility element, so what it shows is read from its pixels.
        func shown(_ cell: XCUIElement) throws -> String {
            let image = try XCTUnwrap(cell.screenshot().image.cgImage)
            let text = VNRecognizeTextRequest()
            try VNImageRequestHandler(cgImage: image).perform([text])
            return (text.results ?? []).compactMap { $0.topCandidates(1).first?.string }.joined(separator: " ")
        }
        let notes = app.cells["agent-notes-sync"]
        let waitingText = try shown(notes)
        XCTAssertTrue(waitingText.contains("Fix offline sync"), waitingText)
        XCTAssertFalse(waitingText.contains("Needs you"), "The row repeats its heading: \(waitingText)")
        XCTAssertTrue(notes.label.contains("Needs you"), notes.label)
        let idleText = try shown(idle)
        XCTAssertTrue(idleText.contains("ago"), "The age is not shown: \(idleText)")
        idle.tap()
        let title = app.navigationBars.buttons.matching(NSPredicate(
            format: "label BEGINSWITH 'Document the release process' AND label ENDSWITH 'Actions Menu'")).firstMatch
        XCTAssertTrue(title.waitForExistence(timeout: 10))
        let session = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        session.name = "44-session"
        session.lifetime = .keepAlways
        add(session)
        title.tap()
        let grouped = app.descendants(matching: .any).matching(identifier: "switch-notes-sync").firstMatch
        XCTAssertTrue(grouped.waitForExistence(timeout: 5))
        XCTAssertTrue(grouped.label.contains("Fix offline sync conflicts"), grouped.label)
        XCTAssertFalse(grouped.label.contains("Needs you"), "The menu item repeats its heading: \(grouped.label)")
        let open = app.descendants(matching: .any).matching(identifier: "switch-release-docs").firstMatch
        XCTAssertTrue(open.label.contains("Idle"), "An open pane should still show its state: \(open.label)")
        let menu = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        menu.name = "44-switcher"
        menu.lifetime = .keepAlways
        add(menu)
        grouped.tap()
        let switched = app.navigationBars.buttons.matching(NSPredicate(
            format: "label BEGINSWITH 'Fix offline sync conflicts' AND label ENDSWITH 'Actions Menu'")).firstMatch
        XCTAssertTrue(switched.waitForExistence(timeout: 10))
    }

    func testRestartRefusalKeepsTheAgentAndAnErrorInTheList() {
        let app = sample()
        let notes = app.cells["agent-notes-sync"]
        XCTAssertTrue(notes.waitForExistence(timeout: 10))
        XCTAssertTrue(notes.label.contains("Needs you"))
        search(app, for: "notes-sync")

        confirm("Restart", on: notes, in: app)

        let alert = app.alerts["Restart failed"]
        if alert.waitForExistence(timeout: 3) { alert.buttons["OK"].tap() }
        let notice = app.tables["agents"].staticTexts.matching(NSPredicate(
            format: "label CONTAINS %@", "Restart failed: the agent waits for an answer")).firstMatch
        XCTAssertTrue(notice.waitForExistence(timeout: 10), "The refusal should remain visible after dismissing the alert")
        XCTAssertTrue(notes.label.contains("Needs you"), "The failed restart changed the agent's known state")
        notes.tap()
        XCTAssertTrue(app.tables["transcript"].waitForExistence(timeout: 10))
    }

    func testRecentSectionStartsCollapsedAndToggles() {
        let app = sample()
        let toggle = app.buttons["recentSectionToggle"]
        XCTAssertTrue(toggle.waitForExistence(timeout: 10))
        XCTAssertEqual(toggle.value as? String, "collapsed")
        let recentCell = app.cells["ended-c19f7a"]
        XCTAssertFalse(recentCell.exists)

        let collapsedShot = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        collapsedShot.name = "40-recent-collapsed"
        collapsedShot.lifetime = .keepAlways
        add(collapsedShot)

        toggle.tap()
        XCTAssertEqual(toggle.value as? String, "expanded")
        XCTAssertTrue(recentCell.waitForExistence(timeout: 5))

        let expandedShot = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        expandedShot.name = "41-recent-expanded"
        expandedShot.lifetime = .keepAlways
        add(expandedShot)

        toggle.tap()
        XCTAssertEqual(toggle.value as? String, "collapsed")
        XCTAssertTrue(recentCell.waitForNonExistence(timeout: 5))
    }

    func testFindsAndResumesASessionBeyondRecentHistory() {
        let app = sample()
        let archive = app.buttons["showSessionArchive"]
        XCTAssertTrue(archive.waitForExistence(timeout: 10))
        archive.tap()
        let search = app.searchFields["searchSessionArchive"]
        XCTAssertTrue(search.waitForExistence(timeout: 5))
        let oldSession = app.tables["sessionArchive"].cells["archive-archive-ledger-v1"]
        XCTAssertFalse(oldSession.exists)
        search.tap()
        search.typeText("reconcile ArchiveLab")
        XCTAssertTrue(oldSession.waitForExistence(timeout: 10))
        oldSession.tap()
        let title = app.navigationBars.buttons.matching(NSPredicate(
            format: "label BEGINSWITH 'Reconcile the archived ledger' AND label ENDSWITH 'Actions Menu'")).firstMatch
        XCTAssertTrue(title.waitForExistence(timeout: 10), "Opening the archived session should keep its saved title")
        XCTAssertTrue(app.tables["transcript"].exists)
    }

    func testStoppedSessionMovesToRecentAndCanBeResumed() {
        let app = sample()
        let live = app.cells["agent-release-docs"]
        XCTAssertTrue(live.waitForExistence(timeout: 10))
        search(app, for: "release-docs")

        swipeAction("Stop", on: live, in: app)
        XCTAssertFalse(app.alerts.firstMatch.exists, "Stopping an agent should not require confirmation")

        let ended = app.cells["ended-release-docs"]
        XCTAssertTrue(ended.waitForExistence(timeout: 15))
        XCTAssertFalse(live.exists, "The stop was not reflected in the live list")
        ended.tap()
        let title = app.navigationBars.buttons.matching(NSPredicate(
            format: "label BEGINSWITH 'Document the release process' AND label ENDSWITH 'Actions Menu'")).firstMatch
        XCTAssertTrue(title.waitForExistence(timeout: 15), "Resume did not reopen the selected session")
    }

    func testPendingStopLeavesOtherAgentsAvailable() {
        let app = sample(holdingStop: true)
        let live = app.cells["agent-release-docs"]
        XCTAssertTrue(live.waitForExistence(timeout: 10))
        let label = live.label
        let size = live.frame.size
        let spinner = app.activityIndicators["agent-release-docs-progress"]
        XCTAssertFalse(spinner.exists)
        swipeAction("Stop", on: live, in: app)
        XCTAssertFalse(app.alerts.firstMatch.exists, "Stopping an agent should not require confirmation")
        XCTAssertTrue(spinner.waitForExistence(timeout: 5))
        XCTAssertEqual(live.label, label)
        XCTAssertEqual(live.frame.size, size)
        XCTAssertEqual(live.value as? String, "Stopping agent")
        XCTAssertFalse(app.staticTexts["Stopping agent"].exists)
        let shot = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        shot.name = "45-agent-stopping"
        shot.lifetime = .keepAlways
        add(shot)
        live.tap()
        let other = app.cells["agent-notes-sync"]
        XCTAssertTrue(other.isHittable)
        other.tap()
        XCTAssertTrue(app.buttons["minimizeQuestion"].waitForExistence(timeout: 10))
    }

    private func sample(holdingStop: Bool = false) -> XCUIApplication {
        continueAfterFailure = false
        let app = XCUIApplication()
        if holdingStop { app.launchArguments.append("-MuHoldAgentStop") }
        app.launch()
        app.buttons["sampleWorkspace"].tap()
        return app
    }

    private func search(_ app: XCUIApplication, for id: String) {
        let search = app.searchFields.firstMatch
        XCTAssertTrue(search.waitForExistence(timeout: 5))
        search.tap()
        search.typeText(id)
    }

    private func swipeAction(_ action: String, on row: XCUIElement, in app: XCUIApplication) {
        row.swipeLeft()
        let button = app.buttons[action]
        XCTAssertTrue(button.waitForExistence(timeout: 5))
        button.tap()
    }

    private func confirm(_ action: String, on row: XCUIElement, in app: XCUIApplication) {
        swipeAction(action, on: row, in: app)
        let confirmation = app.alerts.buttons[action]
        XCTAssertTrue(confirmation.waitForExistence(timeout: 5))
        confirmation.tap()
    }
}
