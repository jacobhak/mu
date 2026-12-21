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

        openJobs()
        let job = app.cells["job-dev-server"]
        XCTAssertTrue(job.waitForExistence(timeout: 15), "the jobs list does not show the dev server")
        XCTAssertTrue(app.staticTexts["1 running · 1 finished"].exists)
        job.tap()
        let output = app.textViews["jobOutput"]
        XCTAssertTrue(output.waitForExistence(timeout: 10), "job output did not open")
        let text = output.value as? String ?? ""
        XCTAssertTrue(text.contains("listening on 0.0.0.0:8080"), "output lacks the job's lines: \(text)")
        XCTAssertTrue(text.contains("GET /orders?limit=500"), "output lacks the newest line: \(text)")
        shot("42-job-output")

        app.buttons["stopJob"].tap()
        app.alerts.buttons["Cancel"].tap()
        XCTAssertTrue(app.buttons["stopJob"].isHittable, "Cancel stopped the job")
        XCTAssertEqual(output.value as? String, text)
        app.buttons["stopJob"].tap()
        app.alerts.buttons["Stop job"].tap()
        let failed = NSPredicate(format: "label CONTAINS %@", "failed")
        XCTAssertEqual(XCTWaiter().wait(for: [XCTNSPredicateExpectation(predicate: failed, object: app.staticTexts["jobHeader"])], timeout: 20),
                       .completed, "the stopped job did not end")
        XCTAssertTrue(app.buttons["stopJob"].waitForNonExistence(timeout: 10), "Stop stayed after the job ended")
        XCTAssertEqual(output.value as? String, text, "Stopping erased the diagnostic output")
        shot("43-job-stopped")
    }

    func testReviewShowsLiveAndFinalJobDurations() {
        app.launchArguments = ["-MuSampleAgent", "orders-pagination"]
        app.launch()
        openJobs()
        let running = app.cells["job-dev-server"]
        let finished = app.cells["job-release-build"]
        XCTAssertTrue(running.waitForExistence(timeout: 15))
        XCTAssertTrue(finished.waitForExistence(timeout: 10))
        let initial = running.value as? String ?? ""
        let final = finished.value as? String ?? ""
        XCTAssertFalse(initial.isEmpty, "The running job is missing its elapsed time")
        XCTAssertFalse(final.isEmpty, "The finished job is missing its duration")
        let changes = NSPredicate(format: "value != %@", initial)
        XCTAssertEqual(XCTWaiter.wait(for: [XCTNSPredicateExpectation(predicate: changes, object: running)], timeout: 5), .completed)
        XCTAssertEqual(finished.value as? String, final)
        shot("45-job-timings")

        finished.tap()
        let details = app.staticTexts["jobDetailElapsed"]
        XCTAssertTrue(details.waitForExistence(timeout: 5))
        XCTAssertEqual(details.value as? String, final)
    }

    func testPendingJobStopKeepsItsOutputAndNavigationAvailable() {
        app.launchArguments += ["-MuHoldJobStop"]
        app.launch()
        let sample = app.buttons["sampleWorkspace"]
        XCTAssertTrue(sample.waitForExistence(timeout: 20))
        sample.tap()
        let agent = app.cells["agent-orders-pagination"]
        XCTAssertTrue(agent.waitForExistence(timeout: 20))
        agent.tap()

        openJobs()
        let job = app.cells["job-dev-server"]
        XCTAssertTrue(job.waitForExistence(timeout: 15))
        let rowHeight = job.frame.height
        job.tap()
        let output = app.textViews["jobOutput"]
        XCTAssertTrue(output.waitForExistence(timeout: 10))
        let text = output.value as? String
        let outputFrame = output.frame
        XCTAssertTrue(text?.contains("listening on 0.0.0.0:8080") == true)
        let stop = app.buttons["stopJob"]
        stop.tap()
        app.alerts.buttons["Stop job"].tap()

        let header = app.staticTexts["jobHeader"]
        let spinner = app.descendants(matching: .any)["stoppingJob"]
        XCTAssertTrue(spinner.waitForExistence(timeout: 5))
        XCTAssertEqual(spinner.label, "Stopping job")
        XCTAssertEqual(stop.label, "Stop")
        XCTAssertFalse(stop.isEnabled, "The pending request can be submitted again")
        XCTAssertTrue(header.label.contains("running"))
        XCTAssertFalse(header.label.localizedCaseInsensitiveContains("stopping"))
        XCTAssertEqual(output.value as? String, text)
        XCTAssertEqual(output.frame, outputFrame, "Stopping moved the job output")
        shot("44-job-stopping")
        app.navigationBars["dev-server"].buttons.matching(NSPredicate(format: "identifier != %@", "stopJob")).firstMatch.tap()
        XCTAssertTrue(job.waitForExistence(timeout: 10), "Back was blocked by the pending request")
        XCTAssertTrue((job.value as? String)?.hasSuffix("Stopping job") == true)
        XCTAssertFalse(job.label.localizedCaseInsensitiveContains("stopping"))
        XCTAssertEqual(job.frame.height, rowHeight, "Stopping resized the job row")

        let tabs = app.segmentedControls["inspectionSegments"]
        tabs.buttons["Usage"].tap()
        XCTAssertTrue(app.tables["inspectionUsage"].waitForExistence(timeout: 5), "The inspector was blocked by the pending request")
        tabs.buttons["Jobs"].tap()
        XCTAssertTrue(job.waitForExistence(timeout: 5))
        job.tap()
        XCTAssertTrue(spinner.waitForExistence(timeout: 5), "Switching tabs forgot the pending request")
        XCTAssertEqual(stop.label, "Stop")
        XCTAssertFalse(stop.isEnabled)
        XCTAssertEqual(output.value as? String, text)
    }

    private func openJobs() {
        let review = app.buttons["review"]
        XCTAssertTrue(review.waitForExistence(timeout: 15))
        XCTAssertFalse(app.buttons["jobsAttention"].exists)
        review.tap()
        app.segmentedControls["inspectionSegments"].buttons["Jobs"].tap()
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
