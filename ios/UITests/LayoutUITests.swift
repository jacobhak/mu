import XCTest

final class LayoutUITests: XCTestCase {
    private let app = XCUIApplication()

    override func setUp() {
        continueAfterFailure = false
    }

    override func tearDown() {
        shot(name, onFailure: testRun?.hasSucceeded == false)
        super.tearDown()
    }

    private func assertRow(_ elements: [XCUIElement], inside bounds: CGRect, file: StaticString = #filePath, line: UInt = #line) {
        var occupied: [CGRect] = []
        for element in elements {
            let frame = element.frame
            let description = "\(element.identifier) \(frame) in \(bounds) beside \(occupied)"
            XCTAssertFalse(frame.isEmpty, description, file: file, line: line)
            XCTAssertTrue(bounds.insetBy(dx: -1, dy: -1).contains(frame), description, file: file, line: line)
            for previous in occupied {
                XCTAssertLessThan(abs(previous.midY - frame.midY), min(previous.height, frame.height) / 2, description, file: file, line: line)
                XCTAssertFalse(previous.insetBy(dx: 1, dy: 1).intersects(frame), description, file: file, line: line)
            }
            occupied.append(frame)
        }
    }

    func testHostActionsLeaveRoomForTheListTitle() {
        app.launch()
        app.buttons["sampleWorkspace"].tap()
        XCTAssertTrue(app.cells["agent-release-docs"].waitForExistence(timeout: 20))
        let actions = ["hostUpdates", "agentsSettings", "newAgent"].map { app.buttons[$0] }
        let list = app.tables["agents"].frame
        assertRow(actions, inside: app.frame)
        for action in actions {
            XCTAssertTrue(action.isHittable, action.identifier)
            XCTAssertGreaterThan(action.frame.midY, list.midY, "\(action.identifier) competes with the navigation title")
        }
        XCTAssertTrue(app.buttons["hostUsage"].isHittable, "Usage must be reachable without opening a session")
    }

    func testAgentMetadataStaysInsideRowsAcrossSearch() {
        app.launchArguments = ["-MuInspectAgentRows"]
        app.launch()
        app.buttons["sampleWorkspace"].tap()
        func check(_ id: String, _ markers: [String]) {
            let title = app.staticTexts["agent-\(id)-title"]
            XCTAssertTrue(title.waitForExistence(timeout: 10), id)
            let labels = markers.map { app.staticTexts["agent-\(id)-\($0)"] }
            let bounds = CGRect(x: title.frame.minX, y: 0, width: title.frame.width, height: title.frame.minY)
            assertRow(labels, inside: bounds)
            XCTAssertEqual(labels.last!.frame.maxX, bounds.maxX, accuracy: 1, id)
        }
        check("orders-pagination", ["pr"])
        check("history-audit", ["status"])
        check("release-docs", ["pr", "status"])
        shot("list-1")
        let search = app.searchFields.firstMatch
        search.tap()
        let query = "release"
        search.typeText(query)
        XCTAssertTrue(app.staticTexts["agent-orders-pagination-title"].waitForNonExistence(timeout: 5))
        check("release-docs", ["pr", "status"])
        shot("list-2")
        search.typeText(String(repeating: XCUIKeyboardKey.delete.rawValue, count: query.count))
        check("orders-pagination", ["pr"])
        check("history-audit", ["status"])
        shot("list-3")
    }

    func testToolDurationSharesItsHeader() {
        app.launchArguments = ["-MuSampleAgent", "history-audit"]
        app.launch()
        let table = app.tables["transcript"]
        let work = table.buttons["groupHeader"]
        XCTAssertTrue(work.waitForExistence(timeout: 20))
        work.tap()
        let timer = table.staticTexts["toolElapsed"]
        XCTAssertTrue(timer.waitForExistence(timeout: 20))
        assertRow([table.buttons["toolHeader"], timer], inside: table.frame)
    }

    func testPreviewStaysInTheReadingColumn() {
        app.launchArguments = ["-MuSampleAgent", "history-audit"]
        app.launch()
        let table = app.tables["transcript"]
        let preview = table.staticTexts["historyPreview"]
        XCTAssertTrue(preview.waitForExistence(timeout: 20))
        let sidebar = app.cells["agent-release-docs"]
        if sidebar.exists {
            app.buttons["toggleAgents"].tap()
            XCTAssertTrue(sidebar.waitForNonExistence(timeout: 5))
        }
        let column = table.frame
        let maxWidth = min(640, column.width - 32)
        XCTAssertLessThanOrEqual(preview.frame.width, maxWidth + 1)
        XCTAssertEqual(preview.frame.midX, column.midX, accuracy: 1)
    }

    func testWorkingControlsStayTogetherBelowTheDraft() {
        app.launchArguments = ["-MuSampleAgent", "orders-pagination"]
        app.launch()
        let stop = app.buttons["interrupt"]
        XCTAssertTrue(stop.wait(for: \.isHittable, toEqual: true, timeout: 20))
        let controls = [app.buttons["model"], app.buttons["thinking"], app.buttons["contextUsage"], stop]
        for control in controls {
            XCTAssertTrue(control.isHittable, control.identifier)
            XCTAssertGreaterThanOrEqual(control.frame.height, 44, control.identifier)
        }
        assertRow(controls, inside: app.otherElements["sessionDock"].frame)
        XCTAssertGreaterThanOrEqual(stop.frame.minY, app.textViews["input"].frame.maxY - 1)
    }
}
