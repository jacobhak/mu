import XCTest

/// Real touches on the sample workspace: the agent's todo progress, a job's read-only output, and stopping a job.
final class SupervisionUITests: XCTestCase {
    private var app: XCUIApplication!

    override func setUp() {
        continueAfterFailure = false
        app = XCUIApplication()
    }

    func testProgressJobOutputAndStopOnAPhone() {
        app.launch()
        let sample = app.buttons["sampleWorkspace"]
        XCTAssertTrue(sample.waitForExistence(timeout: 20), "Explore sample workspace is not on the Connect screen")
        sample.tap()
        let row = app.cells["agent-orders-pagination"]
        XCTAssertTrue(row.waitForExistence(timeout: 20), "sample agent row did not appear")
        row.tap()

        let progress = app.buttons["todoProgress"]
        XCTAssertTrue(progress.waitForExistence(timeout: 30), "the agent's todo progress is not shown")
        let counted = NSPredicate(format: "label CONTAINS %@", "2 of 4")
        XCTAssertEqual(XCTWaiter().wait(for: [XCTNSPredicateExpectation(predicate: counted, object: progress)], timeout: 30),
                       .completed, "progress never reached 2 of 4: \(progress.label)")
        shot("40-progress-strip")
        progress.tap()
        let list = app.tables["todoList"]
        XCTAssertTrue(list.waitForExistence(timeout: 10), "the progress list did not open")
        XCTAssertEqual(list.cells.matching(identifier: "task-completed").count, 2)
        XCTAssertTrue(list.cells.matching(identifier: "task-in_progress").firstMatch.waitForExistence(timeout: 5))
        shot("41-progress-list")
        app.buttons["closeProgress"].tap()
        XCTAssertTrue(list.waitForNonExistence(timeout: 10), "the progress list stayed open")

        let jobs = app.buttons["jobsAttention"]
        XCTAssertTrue(jobs.waitForExistence(timeout: 10), "a running job is not signalled")
        jobs.tap()
        let job = app.cells["job-dev-server"]
        XCTAssertTrue(job.waitForExistence(timeout: 15), "the jobs list does not show the dev server")
        job.tap()
        let output = app.textViews["jobOutput"]
        XCTAssertTrue(output.waitForExistence(timeout: 10), "job output did not open")
        let text = output.value as? String ?? ""
        XCTAssertTrue(text.contains("listening on 0.0.0.0:8080"), "output lacks the job's lines: \(text)")
        XCTAssertTrue(text.contains("GET /orders?limit=500"), "output lacks the newest line: \(text)")
        shot("42-job-output")

        app.buttons["stopJob"].tap()
        app.buttons["Stop job"].tap()
        let failed = NSPredicate(format: "label CONTAINS %@", "failed")
        XCTAssertEqual(XCTWaiter().wait(for: [XCTNSPredicateExpectation(predicate: failed, object: app.staticTexts["jobHeader"])], timeout: 20),
                       .completed, "the stopped job did not end")
        XCTAssertTrue(app.buttons["stopJob"].waitForNonExistence(timeout: 10), "Stop stayed after the job ended")
        XCTAssertEqual(output.value as? String, text, "Stopping erased the diagnostic output")
        shot("43-job-stopped")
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
