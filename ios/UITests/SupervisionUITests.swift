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

    func testBackgroundJobKeepsTheAgentWorkingAfterItsTurnEnds() {
        app.launch()
        let sample = app.buttons["sampleWorkspace"]
        XCTAssertTrue(sample.waitForExistence(timeout: 20))
        sample.tap()
        let search = app.searchFields.firstMatch
        XCTAssertTrue(search.waitForExistence(timeout: 10))
        search.tap()
        search.typeText("Cursor pagination for /orders")
        let agent = app.cells["agent-orders-pagination"]
        XCTAssertTrue(agent.waitForExistence(timeout: 20))
        XCTAssertTrue(agent.label.contains("Needs you"), agent.label)
        shot("45-agent-before-approval")
        agent.tap()

        let details = app.buttons["approvalDetails"]
        XCTAssertTrue(details.waitForExistence(timeout: 15))
        details.tap()
        app.buttons["allowDetail"].tap()
        let done = app.descendants(matching: .any).matching(
            NSPredicate(format: "label CONTAINS %@", "Both tests pass")).firstMatch
        XCTAssertTrue(done.waitForExistence(timeout: 30))
        let send = app.buttons.matching(NSPredicate(format: "identifier == 'send' AND label == 'Send'")).firstMatch
        XCTAssertTrue(send.waitForExistence(timeout: 10), "The composer still thinks there is an active turn")
        XCTAssertFalse(app.activityIndicators["sessionActivity"].exists, "The job makes the session look busy")
        XCTAssertFalse(app.buttons["interrupt"].exists)

        let phone = UIDevice.current.userInterfaceIdiom == .phone
        if phone {
            app.navigationBars["Cursor pagination for /orders"].buttons.firstMatch.tap()
        }
        XCTAssertTrue(agent.waitForExistence(timeout: 15))
        let working = NSPredicate(format: "label CONTAINS %@", ", Working,")
        XCTAssertEqual(XCTWaiter.wait(for: [XCTNSPredicateExpectation(predicate: working, object: agent)], timeout: 15),
                       .completed, "The agents list does not show the background-only session as working: \(agent.label)")
        shot("46-background-job-working-list")

        if phone { agent.tap() }
        openJobs()
        XCTAssertTrue(app.cells["job-dev-server"].waitForExistence(timeout: 15))
        XCTAssertTrue(app.staticTexts["1 running · 1 finished"].exists)
        shot("47-turn-ended-with-running-job")
    }

    func testInspectorShowsLiveAndFinalJobDurations() {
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
        tabs.buttons["Files"].tap()
        XCTAssertTrue(app.tables["inspectionFiles"].waitForExistence(timeout: 5), "The inspector was blocked by the pending request")
        tabs.buttons["Jobs"].tap()

        XCTAssertTrue(job.waitForExistence(timeout: 5))
        job.tap()
        XCTAssertTrue(spinner.waitForExistence(timeout: 5), "Switching tabs forgot the pending request")
        XCTAssertEqual(stop.label, "Stop")
        XCTAssertFalse(stop.isEnabled)
        XCTAssertEqual(output.value as? String, text)
    }

    func testJobsAndUsageAliasesOpenTheRequestedInspectorTab() {
        app.launchArguments = ["-MuSampleAgent", "orders-pagination"]
        app.launch()
        let input = app.textViews["input"]
        let send = app.buttons["send"]
        let tabs = app.segmentedControls["inspectionSegments"]
        XCTAssertTrue(input.waitForExistence(timeout: 20))
        input.tap()
        input.typeText("/jobs")
        let ready = XCTNSPredicateExpectation(predicate: NSPredicate(format: "enabled == true"), object: send)
        XCTAssertEqual(XCTWaiter.wait(for: [ready], timeout: 10), .completed)
        send.tap()
        let jobs = app.tables["inspectionJobs"]
        XCTAssertTrue(jobs.cells["job-dev-server"].waitForExistence(timeout: 15))
        XCTAssertTrue(tabs.buttons["Jobs"].isSelected)
        XCTAssertFalse(app.tables["inspectionReview"].exists)

        if UIDevice.current.userInterfaceIdiom == .pad {
            app.buttons["closeInspection"].tap()
        } else {
            app.navigationBars["Cursor pagination for /orders"].buttons.firstMatch.tap()
        }
        XCTAssertTrue(jobs.waitForNonExistence(timeout: 10))
        XCTAssertTrue(input.waitForExistence(timeout: 10))
        input.tap()
        input.typeText("/usage")
        send.tap()
        let usage = app.tables["inspectionUsage"]
        XCTAssertTrue(usage.staticTexts["Account limits"].waitForExistence(timeout: 15))
        XCTAssertFalse(tabs.exists)
        XCTAssertFalse(app.tables["inspectionReview"].exists)

    }

    func testReadsChildTranscriptWithLiveModelChangeAndLongRetainedJobOutput() {
        app.launchArguments = ["-MuSampleAgent", "work-inspection"]
        app.launch()
        openJobs()
        let child = app.cells["job-scan-cache"]
        XCTAssertTrue(child.waitForExistence(timeout: 15))
        XCTAssertTrue(child.label.contains("scout · demo/primary"), child.label)
        child.tap()
        let transcriptButton = app.buttons["openSubagentTranscript"]
        XCTAssertTrue(transcriptButton.waitForExistence(timeout: 5))
        transcriptButton.tap()

        let transcript = app.tables["subagentTranscript"]
        let actualModel = transcript.cells["subagentModel"]
        XCTAssertTrue(actualModel.waitForExistence(timeout: 10))
        XCTAssertTrue(actualModel.label.contains("Actual model"), actualModel.label)
        XCTAssertTrue(actualModel.label.contains("scout · demo/primary"), actualModel.label)
        let first = transcript.cells.matching(NSPredicate(format: "label CONTAINS %@", "I found the cache invalidation path.")).firstMatch
        XCTAssertTrue(first.waitForExistence(timeout: 10))
        XCTAssertFalse(app.buttons["stopJob"].exists, "The transcript must not offer job controls")
        shot("48-child-primary-model")

        let refresh = app.buttons["refreshSubagentTranscript"]
        refresh.tap()
        let changed = NSPredicate(format: "label CONTAINS %@", "scout · demo/fallback")
        XCTAssertEqual(XCTWaiter.wait(for: [XCTNSPredicateExpectation(predicate: changed, object: actualModel)], timeout: 10),
                       .completed, "the already-open transcript did not follow the child's model: \(actualModel.label)")
        XCTAssertFalse(actualModel.label.contains("demo/primary"))
        let reply = transcript.cells.matching(NSPredicate(format: "label CONTAINS %@", "Cache invalidation verified after failover.")).firstMatch
        XCTAssertTrue(reply.waitForExistence(timeout: 10))
        shot("49-child-fallback-model")

        app.navigationBars["Subagent transcript"].buttons.matching(
            NSPredicate(format: "identifier != %@", "refreshSubagentTranscript")).firstMatch.tap()
        let header = app.staticTexts["jobHeader"]
        XCTAssertTrue(header.waitForExistence(timeout: 10))
        XCTAssertTrue(header.label.contains("scout · demo/fallback"), header.label)
        app.navigationBars["scan-cache"].buttons.firstMatch.tap()
        let build = app.cells["job-compile-checks"]
        XCTAssertTrue(build.waitForExistence(timeout: 10))
        build.tap()
        let output = app.textViews["jobOutput"]
        XCTAssertTrue(output.waitForExistence(timeout: 10))
        let text = output.value as? String ?? ""
        XCTAssertTrue(text.contains("Check 001: passed"), "Inspecting retained output lost lines before the latest 40")
        XCTAssertTrue(text.contains("Check 072: passed") && text.contains("All 72 checks passed."))
        shot("50-long-retained-job-output")
    }

    func testSubagentWrapsWithInlineCostAndComposerIncludesSubagentSpend() {
        app.launchArguments = ["-MuSampleAgent", "work-inspection"]
        app.launch()
        let context = app.buttons["contextUsage"]
        XCTAssertTrue(context.waitForExistence(timeout: 20))
        let total = NSPredicate(format: "label CONTAINS %@", "$1.95")
        XCTAssertEqual(XCTWaiter.wait(for: [XCTNSPredicateExpectation(predicate: total, object: context)], timeout: 15),
                       .completed, "Composer did not include subagent spend: \(context.label)")
        let elapsed = app.staticTexts.matching(NSPredicate(format: "identifier == 'liveJobElapsed' AND value CONTAINS '$0.22'")).firstMatch
        XCTAssertTrue(elapsed.waitForExistence(timeout: 10), "Subagent time and cost were not shown on the same line")
        let value = elapsed.value as? String ?? ""
        XCTAssertTrue(value.contains("minute"), "Expected time and cost on one line: \(value)")
        shot("51-subagent-wrap-and-composer-cost")

        context.tap()
        XCTAssertTrue(app.navigationBars["Session Details"].waitForExistence(timeout: 10))
        let costRow = app.staticTexts.matching(NSPredicate(format: "label CONTAINS %@", "$1.95 (session $1.31 · subagents $0.64)")).firstMatch
        XCTAssertTrue(costRow.waitForExistence(timeout: 5), "Session Details did not show cost breakdown")
        let subagentsRow = app.staticTexts.matching(NSPredicate(format: "label CONTAINS %@", "ClientPhase $0.22")).firstMatch
        XCTAssertTrue(subagentsRow.exists, "Session Details did not list per-subagent cost")
        shot("52-session-cost-breakdown")
    }

    private func openJobs() {
        let changes = app.buttons["review"]
        XCTAssertTrue(changes.waitForExistence(timeout: 15))
        XCTAssertFalse(app.buttons["jobsAttention"].exists)
        changes.tap()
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
