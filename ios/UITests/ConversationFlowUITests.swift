import XCTest

class ConversationFlowTestCase: XCTestCase {
    fileprivate lazy var app = XCUIApplication()

    override func setUp() {
        continueAfterFailure = false
    }
}

/// History loading, durations, prompt images and presented artifacts/charts; kept in a separate
/// XCTestCase so xcodebuild can run it in parallel with ConversationFlowUITests.
final class ConversationFlowArtifactsUITests: ConversationFlowTestCase {
    private func readingArea(in table: XCUIElement) -> CGRect {
        var frame = table.frame
        let dock = app.otherElements["sessionDock"]
        if dock.exists { frame.size.height = min(frame.maxY, dock.frame.minY) - frame.minY }
        return frame
    }

    private func waitForArchivedReply(_ reply: XCUIElement, in table: XCUIElement) {
        // A newly inserted row can exist before UIKit has given its text a hit target.
        let visible = NSPredicate { [self] _, _ in
            guard reply.exists, let frame = try? reply.snapshot().frame, !frame.isEmpty else { return false }
            return readingArea(in: table).contains(CGPoint(x: frame.midX, y: frame.midY))
        }
        let ready = XCTNSPredicateExpectation(predicate: visible, object: nil)
        XCTAssertEqual(XCTWaiter.wait(for: [ready], timeout: 10), .completed, "loading history skipped the nearest reply")
    }

    func testScrollingUpLoadsEarlierHistoryWithoutTapping() {
        app.launchArguments = ["-MuSampleAgent", "history-audit"]
        app.launch()
        let table = app.tables["transcript"]
        let preview = table.staticTexts["historyPreview"]
        XCTAssertTrue(preview.appears(timeout: 20))
        XCTAssertEqual(preview.label, "You: Check whether the latest export contains every archived note.")
        let older = table.textViews.matching(NSPredicate(format: "value CONTAINS 'Archived audit answer'"))
        XCTAssertEqual(older.count, 0, "older history was loaded before scrolling")
        shot("history-1-initial-preview")

        // A fling can carry on past the nearest reply once the earlier rows arrive.
        let start = table.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.35))
        start.press(forDuration: 0.1, thenDragTo: start.withOffset(CGVector(dx: 0, dy: 160)),
                    withVelocity: .slow, thenHoldForDuration: 0.1)
        let newest = table.textViews.matching(NSPredicate(format: "value CONTAINS 'Archived audit answer 14'")).firstMatch
        waitForArchivedReply(newest, in: table)
        shot("history-2-loaded-by-scrolling")
        XCTAssertTrue(newest.isHittable, "loading earlier history skipped past the nearest reply")
        XCTAssertFalse(preview.exists)
        let command = header(containing: "git status")
        reveal(command, in: table)
        let output = table.textViews.matching(NSPredicate(
            format: "identifier == 'toolOutput' AND value CONTAINS 'Archived command output'")).firstMatch
        XCTAssertFalse(output.exists)
        let commandY = command.frame.minY
        command.tap()
        let appeared = output.appears(timeout: 10)
        shot("history-2-output")
        XCTAssertTrue(appeared, "Output missing after opening the archived command: \(command.debugDescription)")
        XCTAssertEqual(command.frame.minY, commandY, accuracy: 2, "opening the result moved the command")
        XCTAssertGreaterThanOrEqual(output.frame.minY, table.frame.minY)
        XCTAssertTrue(output.isHittable)
        command.tap()
        XCTAssertTrue(output.waitForNonExistence(timeout: 5))
        app.buttons["more"].tap()
        let top = app.buttons["Top of Transcript"]
        if top.waitForExistence(timeout: 5) { top.tap() } else { app.menuItems["Top of Transcript"].tap() }
        let first = table.textViews.matching(NSPredicate(format: "value CONTAINS 'Archived audit answer 1:'")).firstMatch
        XCTAssertTrue(first.appears(timeout: 5))
        XCTAssertTrue(first.isHittable)
        shot("history-3-reading")

        func switchTo(_ id: String) {
            let menu = app.navigationBars.buttons.matching(NSPredicate(format: "label ENDSWITH 'Actions Menu'")).firstMatch
            XCTAssertTrue(menu.waitForExistence(timeout: 5))
            menu.tap()
            let item = app.descendants(matching: .any).matching(identifier: "switch-\(id)").firstMatch
            XCTAssertTrue(item.waitForExistence(timeout: 5))
            item.tap()
        }
        switchTo("release-docs")
        XCTAssertTrue(app.otherElements["pane-release-docs"].waitForExistence(timeout: 5))
        XCTAssertFalse(first.exists)
        shot("history-4-other-session")
        switchTo("history-audit")
        XCTAssertTrue(first.appears(timeout: 10))
        XCTAssertTrue(first.isHittable)
        let refreshed = table.textViews.matching(NSPredicate(
            format: "value CONTAINS 'Archived audit answer 1:' AND value CONTAINS 'The totals still match.'")).firstMatch
        XCTAssertTrue(refreshed.appears(timeout: 10))
        XCTAssertTrue(refreshed.isHittable)
        XCTAssertFalse(preview.exists)
        shot("history-5-return")
        let fourth = table.textViews.matching(NSPredicate(format: "value CONTAINS 'Archived audit answer 4:'")).firstMatch
        let middle = table.coordinate(withNormalizedOffset: CGVector(dx: 0.9, dy: 0.55))
        middle.press(forDuration: 0.05, thenDragTo: middle.withOffset(CGVector(dx: 0, dy: -220)),
                     withVelocity: .slow, thenHoldForDuration: 0.3)
        XCTAssertTrue(fourth.isHittable)
        XCTAssertGreaterThanOrEqual(fourth.frame.minY, table.frame.minY)
        XCTAssertLessThan(fourth.frame.maxY, app.buttons["latest"].frame.minY)
        XCTAssertTrue(app.buttons["retry"].isHittable)
        app.buttons["latest"].tap()
        let turn = table.staticTexts.matching(identifier: "historyTiming").matching(NSPredicate(format: "label == 'Turn'")).firstMatch
        XCTAssertTrue(turn.appears(timeout: 5))
        XCTAssertLessThan(turn.frame.maxY, app.textViews["input"].frame.minY)
        shot("history-6-latest")

        let bottom = turn.frame.maxY
        XCUIDevice.shared.press(.home)
        app.activate()
        XCTAssertTrue(app.buttons["attach"].wait(for: \.isEnabled, toEqual: true, timeout: 15))
        XCTAssertTrue(newest.isHittable, "reconnecting dropped the page above the latest turn")
        XCTAssertFalse(preview.exists)
        XCTAssertFalse(app.buttons["latest"].exists)
        XCTAssertEqual(turn.frame.maxY, bottom, accuracy: 2)
        shot("history-7-resumed")
    }

    func testScrollingAcrossHistoryBoundary() throws {
        app.launchArguments = ["-MuSampleAgent", "history-audit"]
        let table = app.tables["transcript"]
        let distance: CGFloat = 150

        func text(_ value: String) -> XCUIElement {
            table.textViews.matching(NSPredicate(format: "value CONTAINS %@", value)).firstMatch
        }
        func viewport() -> CGRect { readingArea(in: table) }
        func shown(_ element: XCUIElement) -> Bool {
            element.exists && viewport().contains(CGPoint(x: element.frame.midX, y: element.frame.midY))
        }
        /// A slow drag towards older messages, held at the end so there is no momentum.
        func drag() {
            let frame = viewport()
            let start = app.coordinate(withNormalizedOffset: .zero)
                .withOffset(CGVector(dx: frame.maxX - 12, dy: frame.minY + frame.height * 0.3))
            start.press(forDuration: 0.05, thenDragTo: start.withOffset(CGVector(dx: 0, dy: distance)),
                        withVelocity: .slow, thenHoldForDuration: 0.3)
        }
        /// Pick an answer that stays on screen through one drag.
        func anchor() throws -> (XCUIElement, CGFloat) {
            let frame = viewport()
            func answer(in node: XCUIElementSnapshot) -> (XCUIElement, CGFloat)? {
                if node.elementType == .textView, let value = node.value as? String, value.contains(" answer "),
                   node.frame.midY > frame.minY, node.frame.midY < frame.maxY - distance - 20 {
                    return (text(value), node.frame.minY)
                }
                for child in node.children {
                    if let found = answer(in: child) { return found }
                }
                return nil
            }
            return try XCTUnwrap(answer(in: table.snapshot()), "no answer to keep the place by")
        }
        /// Drags until `target` is on screen; every drag must move the text by the finger's travel and no more.
        func read(to target: XCUIElement) throws {
            for _ in 0..<20 {
                if shown(target) { return }
                let (held, before) = try anchor()
                drag()
                XCTAssertTrue(held.exists, "the reading position was lost")
                // UIKit keeps the first few points of a drag to recognise it.
                let moved = held.frame.minY - before
                if moved <= distance - 30 || moved >= distance + 5 { shot("history-boundary-displacement") }
                XCTAssertGreaterThan(moved, distance - 30, "the drag stopped short or the text jumped back")
                XCTAssertLessThan(moved, distance + 5, "the text jumped ahead")
            }
            XCTFail("did not reach \(target)")
        }
        func readNearTop() throws {
            app.launch()
            XCTAssertTrue(table.staticTexts["historyPreview"].appears(timeout: 20))
            drag()
            let newest = text("Archived audit answer 14:")
            waitForArchivedReply(newest, in: table)
            shot("history-boundary-0-first")
            XCTAssertTrue(newest.isHittable)
            try read(to: text("Archived audit answer 5:"))
            XCTAssertFalse(shown(text("Archived audit answer 1:")), "the loaded page's top was already reached")
        }

        // Top of Transcript only scrolls, so what it finds was loaded before the reader got there.
        try readNearTop()
        let banner = app.buttons["waitingBanner"]
        if banner.exists { XCTAssertLessThanOrEqual(banner.frame.maxY, table.frame.minY) }
        shot("history-boundary-1-near-top")
        menu("Top of Transcript")
        let oldest = text("Earlier ledger answer 1:")
        XCTAssertTrue(oldest.appears(timeout: 5), "the older page was not loaded ahead of the reader")
        XCTAssertTrue(oldest.isHittable)
        shot("history-boundary-2-preloaded")

        app.terminate()
        try readNearTop()
        shot("history-boundary-3-before-crossing")
        let older = text("Earlier ledger answer 8:")
        try read(to: older)
        XCTAssertTrue(older.isHittable)
        shot("history-boundary-4-crossed")
    }

    func testRecordedTurnAndToolDurationsAreFrozenInHistory() {
        app.launchArguments = ["-MuSampleAgent", "history-audit"]
        app.launch()
        let transcript = app.tables["transcript"]
        let history = transcript.staticTexts.matching(identifier: "historyTiming")
        let turn = history.matching(NSPredicate(format: "label == 'Turn'")).firstMatch
        let subagent = history.matching(NSPredicate(format: "label == 'Background job ExportCheck'")).firstMatch
        let job = history.matching(NSPredicate(format: "label == 'Background job bg_237'")).firstMatch
        let tool = transcript.staticTexts["toolElapsed"]
        XCTAssertTrue(turn.waitForExistence(timeout: 20))
        let work = group(containing: "1 tool call")
        XCTAssertTrue(work.exists)
        XCTAssertFalse(subagent.exists)
        XCTAssertFalse(job.exists)
        XCTAssertFalse(tool.exists)
        let failure = transcript.textViews.matching(NSPredicate(
            format: "value CONTAINS %@", "You've hit your 5-hour limit · resets 3pm"
        )).firstMatch
        XCTAssertTrue(failure.exists)
        XCTAssertLessThan(failure.frame.maxY, turn.frame.minY)
        shot("history-compact")
        work.tap()
        XCTAssertTrue(tool.waitForExistence(timeout: 5))
        XCTAssertEqual(turn.label, "Turn")
        XCTAssertEqual(turn.value as? String, "1 minute, 5.2 seconds")
        XCTAssertEqual(tool.value as? String, "3.2 seconds")
        XCTAssertEqual(subagent.value as? String, "42.5 seconds")
        XCTAssertEqual(job.value as? String, "1 minute, 37.8 seconds")
        XCTAssertFalse(app.staticTexts["turnElapsed"].exists, "Replay must not start a live clock")
        shot("timing-history")

        let changes = XCTNSPredicateExpectation(predicate: NSPredicate { _, _ in
            turn.value as? String != "1 minute, 5.2 seconds" || tool.value as? String != "3.2 seconds"
        }, object: nil)
        changes.isInverted = true
        XCTAssertEqual(XCTWaiter.wait(for: [changes], timeout: 2), .completed, "Recorded durations changed with wall time")
    }

    func testLiveJobClockTicksWithoutAConnection() {
        app.launchArguments = ["-MuSampleAgent", "orders-pagination"]
        app.launch()
        let transcript = app.tables["transcript"]
        let summary = transcript.buttons["backgroundJobsToggle"]
        let job = transcript.staticTexts.matching(NSPredicate(
            format: "identifier == 'liveJobElapsed' AND label CONTAINS 'dev-server'"
        )).firstMatch
        XCTAssertTrue(summary.appears(timeout: 20))
        reveal(summary, in: transcript, olderFirst: false)
        summary.tap()
        XCTAssertTrue(job.waitForExistence(timeout: 10))
        XCTAssertFalse((job.value as? String ?? "").contains("Estimated"))
        XCTAssertTrue(app.buttons["interrupt"].isHittable)
        shot("timing-live")

        menu("Detach")
        let reconnect = app.buttons["reconnect"]
        XCTAssertTrue(reconnect.waitForExistence(timeout: 5))
        assertClockAdvances(job, estimated: true)
        shot("timing-estimated")

        reconnect.tap()
        let authoritative = NSPredicate(format: "exists == true AND NOT (value BEGINSWITH 'Estimated: ')")
        let expectation = XCTNSPredicateExpectation(predicate: authoritative, object: job)
        XCTAssertEqual(XCTWaiter.wait(for: [expectation], timeout: 15), .completed, "Clock stayed estimated after reconnect")
        shot("timing-reconnected")
    }


    private func assertClockAdvances(_ element: XCUIElement, estimated: Bool, file: StaticString = #filePath, line: UInt = #line) {
        guard let before = element.value as? String else {
            XCTFail("No accessible duration for \(element)", file: file, line: line)
            return
        }
        XCTAssertEqual(before.hasPrefix("Estimated: "), estimated, file: file, line: line)
        let changes = NSPredicate(format: "exists == true AND value != %@", before)
        let expectation = XCTNSPredicateExpectation(predicate: changes, object: element)
        XCTAssertEqual(XCTWaiter.wait(for: [expectation], timeout: 5), .completed, "Clock did not tick", file: file, line: line)
        XCTAssertEqual((element.value as? String)?.hasPrefix("Estimated: "), estimated, file: file, line: line)
    }

    private func hideSidebarIfVisible() {
        let docs = app.cells["agent-release-docs"]
        if docs.exists {
            app.buttons["toggleAgents"].tap()
            XCTAssertTrue(docs.waitForNonExistence(timeout: 5))
        }
    }

    func testPromptImageOpensFromTranscript() {
        checkPromptImage(wide: false, expectedAspect: 800.0 / 1200.0, shotName: "prompt-image")
    }

    func testWideScreenshotThumbnailUsesActualAspect() {
        checkPromptImage(wide: true, expectedAspect: 600.0 / 1400.0, shotName: "prompt-image-wide")
    }

    private func checkPromptImage(wide: Bool, expectedAspect: CGFloat, shotName: String) {
        // The demo host cannot re-serve uploaded images when the transcript keeps only a blob name.
        app.launchArguments = ["-MuSampleAgent", "release-docs", "-MuSeedAttachment",
                               wide ? "-MuSeedWideScreenshot" : "-MuLargeAttachment"]
        app.launch()
        let table = app.tables["transcript"]
        let send = app.buttons["send"]
        XCTAssertTrue(send.wait(for: \.isEnabled, toEqual: true, timeout: 15))
        hideSidebarIfVisible()
        send.tap()
        let image = table.buttons["transcriptImage"].firstMatch
        XCTAssertTrue(image.waitForExistence(timeout: 10))
        reveal(image, in: table)
        XCTAssertTrue(image.wait(for: \.label, toEqual: "View attached image", timeout: 10))
        XCTAssertEqual(image.frame.height / image.frame.width, expectedAspect, accuracy: 0.03,
                       "Thumbnail container must follow the image aspect, not a fixed ratio")
        if table.frame.width > 760 {
            XCTAssertEqual(image.frame.width, table.frame.width - 64, accuracy: 2)
            XCTAssertEqual(image.frame.midX, table.frame.midX, accuracy: 2)
            let dock = app.otherElements["sessionDock"]
            XCTAssertEqual(dock.frame.midX, table.frame.midX, accuracy: 1)
            XCTAssertLessThan(dock.frame.width, image.frame.width)
        }
        shot(shotName)
        image.tap()
        XCTAssertTrue(app.images["artifactImageView"].waitForExistence(timeout: 5))
        XCTAssertFalse(app.buttons["removeFromPreview"].exists)
    }

    func testPresentedArtifactsAndNativeChartsStayVisibleOnReplay() {
        app.launchArguments = ["-MuSampleAgent", "release-docs"]
        app.launch()
        let table = app.tables["transcript"]
        let input = app.textViews["input"]
        XCTAssertTrue(input.appears(timeout: 20))
        hideSidebarIfVisible()
        input.tap()
        input.typeText("render latency artifacts")
        app.buttons["send"].tap()
        table.coordinate(withNormalizedOffset: CGVector(dx: 0.97, dy: 0.08)).tap()

        let landscape = table.buttons.matching(NSPredicate(format: "identifier == 'presentedImage' AND label == 'Latency after caching'")).firstMatch
        XCTAssertTrue(landscape.appears(timeout: 15))
        reveal(landscape, in: table)
        XCTAssertTrue(landscape.hasValue("Thumbnail loaded", timeout: 10))
        XCTAssertGreaterThan(landscape.frame.width, table.frame.width - 64)
        shot("present-1-inline-gallery")
        landscape.tap()
        let original = app.images["artifactImageView"]
        XCTAssertTrue(original.appears(timeout: 10))
        XCTAssertTrue(app.buttons["sharePresentedOriginal"].exists)
        original.doubleTap()
        XCTAssertTrue(original.hasValue("Zoom 300%", timeout: 5))
        shot("present-2-original-zoomed")
        app.buttons["closeArtifact"].tap()

        landscape.swipeLeft()
        let portrait = table.buttons.matching(NSPredicate(format: "identifier == 'presentedImage' AND label == 'Status panel'")).firstMatch
        XCTAssertTrue(portrait.hasValue("Thumbnail loaded", timeout: 10))
        XCTAssertTrue(portrait.isHittable)
        shot("present-3-portrait-page")
        portrait.swipeLeft()
        let toggle = table.buttons["togglePresentedReport"]
        reveal(toggle, in: table, olderFirst: false)
        toggle.tap()
        XCTAssertTrue(toggle.hasValue("expanded", timeout: 10))
        let figure = table.buttons.matching(NSPredicate(format: "identifier == 'presentedImage' AND label == 'Six latency runs'")).firstMatch
        let read = table.buttons["openPresentedReport"]
        reveal(figure, in: table, olderFirst: false)
        XCTAssertTrue(figure.hasValue("Thumbnail loaded", timeout: 10))
        XCTAssertGreaterThan(figure.frame.minX, table.frame.minX)
        XCTAssertLessThan(figure.frame.maxX, table.frame.maxX)
        shot("present-4-inline-report")
        reveal(read, in: table, olderFirst: false)
        read.tap()
        let report = app.scrollViews["presentedReportReader"]
        XCTAssertTrue(report.appears(timeout: 10))
        let paragraph = report.textViews.matching(NSPredicate(format: "value CONTAINS 'The warm cache cut p95 latency'")).firstMatch
        XCTAssertTrue(paragraph.exists)
        XCTAssertGreaterThan(paragraph.frame.minX, report.frame.minX)
        XCTAssertLessThan(paragraph.frame.maxX, report.frame.maxX)
        XCTAssertTrue(report.buttons["presentedImage"].hasValue("Thumbnail loaded", timeout: 10))
        XCTAssertFalse(report.links.firstMatch.exists, "Report links must stay inert")
        shot("present-5-full-report")
        app.buttons["closePresentedReport"].tap()
        let collapse = table.buttons["collapsePresentedReport"]
        reveal(collapse, in: table, olderFirst: false)
        collapse.tap()
        XCTAssertTrue(read.disappears(timeout: 5))

        for kind in ["spark", "bar", "time", "scatter", "line"] {
            let plot = table.staticTexts["presentedChart-\(kind)"]
            reveal(plot, in: table)
            XCTAssertTrue(plot.isHittable)
            shot("present-chart-\(kind)")
        }
        let work = group(containing: "2 tool calls")
        reveal(work, in: table)
        XCTAssertEqual(work.value as? String, "collapsed")
        XCTAssertFalse(header(containing: "wc -l bench.log").exists)

        XCUIDevice.shared.press(.home)
        app.activate()
        XCTAssertTrue(app.buttons["attach"].wait(for: \.isEnabled, toEqual: true, timeout: 15))
        let line = table.staticTexts["presentedChart-line"]
        reveal(line, in: table, olderFirst: false)
        XCTAssertTrue(line.isHittable)
        reveal(work, in: table)
        XCTAssertEqual(work.value as? String, "collapsed")
        menu("Latest")
        reveal(toggle, in: table, olderFirst: false)
        XCTAssertEqual(toggle.value as? String, "collapsed")
        XCTAssertTrue(table.buttons["presentedReportCover"].hasValue("Thumbnail loaded", timeout: 10))
        shot("present-6-replayed")
    }
}

/// The conversation on the sample workspace with real touches: work groups fold and unfold through three
/// depths, calls open to their details, JSON is compressed, markdown reads as rich text and grids, find walks matches into
/// folded groups, and blocks are selected and quoted together.
final class ConversationFlowUITests: ConversationFlowTestCase {
    func testNotesConversation() throws {
        app.launch()
        let sample = app.buttons["sampleWorkspace"]
        XCTAssertTrue(sample.appears(timeout: 20), "Explore sample workspace is not on the Connect screen")
        sample.tap()
        let row = app.cells["agent-notes-sync"]
        XCTAssertTrue(row.appears(timeout: 20))
        row.tap()
        XCTContext.runActivity(named: "Reconnect at the latest reply") { _ in reconnectAtLatest() }
        let minimize = app.buttons["minimizeQuestion"]
        XCTAssertTrue(minimize.appears(timeout: 20))
        minimize.tap()
        XCTAssertTrue(app.buttons["showPending"].appears(timeout: 5))
        XCTAssertTrue(app.tables["transcript"].appears(timeout: 20))
        shot("19-opened")

        try XCTContext.runActivity(named: "Markdown table") { _ in try markdownTable() }
        XCTContext.runActivity(named: "Failed tool details") { _ in failedToolDetails() }
        menu("Top of Transcript")
        XCTContext.runActivity(named: "Thinking") { _ in thinking() }
        group(containing: "1 of 4 failed").tap()
        XCTContext.runActivity(named: "Selection survives folding") { _ in selectionSurvivesFolding() }
        XCTContext.runActivity(named: "Find in folded groups") { _ in findInConversation() }
        XCTContext.runActivity(named: "Fold depths and groups") { _ in foldDepthsAndGroups() }
        cycleDetail(keyboard: true)
        app.typeKey(.upArrow, modifierFlags: [.command, .control])
        XCTContext.runActivity(named: "Reconnect while reading") { _ in reconnectWhileReading() }
        XCTContext.runActivity(named: "Compact JSON and markdown") { _ in compactJSONAndMarkdown() }
        XCTContext.runActivity(named: "Same job group") { _ in sameJobGroup() }
        XCTContext.runActivity(named: "Select, quote and copy") { _ in selectQuoteAndCopy() }
    }

    private func failedToolDetails() {
        let table = app.tables["transcript"]

        // The run of calls is one folded group; its heading says that one of them failed.
        let work = group(containing: "1 of 4 failed")
        reveal(work, in: table)
        XCTAssertEqual(work.value as? String, "collapsed")
        XCTAssertFalse(header(containing: "swift test").exists, "a folded group does not list its calls")
        work.tap()
        XCTAssertEqual(work.value as? String, "expanded")

        let failed = header(containing: "swift test")
        reveal(failed, in: table)
        XCTAssertEqual(failed.value as? String, "collapsed")
        XCTAssertFalse(app.textViews["toolOutput"].exists, "folded cards do not show their output")
        XCTAssertFalse(app.staticTexts["toolPreview"].exists, "a folded card shows no raw output preview")
        shot("20-folded")

        // Unfolding shows the real command output.
        failed.tap()
        let output = app.textViews["toolOutput"]
        XCTAssertTrue(output.appears(timeout: 5), "tapping a card did not show its output")
        let log = output.value as? String ?? ""
        XCTAssertTrue(log.contains("testConflictKeepsBoth"), log)
        XCTAssertTrue(log.contains("the second device's edit was lost"), "error line missing")
        XCTAssertEqual(failed.value as? String, "expanded")
        shot("21-unfolded-failure")
        failed.tap()
        XCTAssertTrue(output.disappears(timeout: 5), "tapping again did not fold the card")
    }

    /// Ctrl+O walks compact, outline, expanded and back.
    private func foldDepthsAndGroups() {
        let table = app.tables["transcript"]
        menu("Top of Transcript")

        let prompt = table.textViews.matching(NSPredicate(format: "value CONTAINS 'Edits I make offline'")).firstMatch
        XCTAssertTrue(prompt.appears(timeout: 10))
        XCTAssertFalse(app.buttons["turnToggle"].exists)
        let work = group(containing: "1 of 4 failed")
        reveal(work, in: table)
        XCTAssertEqual(work.value as? String, "collapsed")
        XCTAssertFalse(header(containing: "swift test").exists)
        shot("29-compact")

        // Outline: groups open, with an exploration nested in the work and calls still folded.
        cycleDetail(keyboard: false)
        reveal(work, in: table)
        XCTAssertEqual(work.value as? String, "expanded")
        let explore = group(containing: "Read 1 file and ran 1 search")
        reveal(explore, in: table)
        XCTAssertEqual(explore.value as? String, "expanded")
        let swiftTest = header(containing: "swift test")
        reveal(swiftTest, in: table, olderFirst: false)
        XCTAssertEqual(swiftTest.value as? String, "collapsed")
        XCTAssertFalse(app.textViews["toolOutput"].exists, "outline folds the details of calls")
        shot("30-outline")

        // Expanded: calls open to their commands and output, from the keyboard.
        cycleDetail(keyboard: true)
        XCTAssertTrue(app.staticTexts.matching(NSPredicate(format: "identifier == 'toast' AND label CONTAINS 'Expanded'"))
            .firstMatch.appears(timeout: 5), "Ctrl+O did not reach the focused conversation")
        reveal(swiftTest, in: table, olderFirst: false)
        XCTAssertEqual(swiftTest.value as? String, "expanded")
        let log = table.textViews.matching(NSPredicate(format: "identifier == 'toolOutput' AND value CONTAINS 'Building for debugging'"))
        XCTAssertTrue(log.firstMatch.appears(timeout: 5), "expanded depth opens call details")
        shot("31-expanded")

        // Back to compact: groups fold again, and so do the calls opened by the depth.
        cycleDetail(keyboard: false)
        reveal(work, in: table)
        XCTAssertEqual(work.value as? String, "collapsed")
        XCTAssertFalse(header(containing: "swift test").exists)

        // One group opens by itself.
        work.tap()
        XCTAssertEqual(work.value as? String, "expanded")
        XCTAssertTrue(header(containing: "swift test").appears(timeout: 5))
        menu("Top of Transcript")
        let reply = table.textViews.matching(NSPredicate(format: "value CONTAINS 'Let me look at how queued edits'")).firstMatch
        XCTAssertTrue(reply.appears(timeout: 5))
    }

    /// Thinking folds into the work around it, and Show Thinking lays it out as plain text instead.
    private func thinking() {
        let table = app.tables["transcript"]
        let thought = app.buttons["thoughtToggle"]
        reveal(thought, in: table)
        XCTAssertEqual(thought.value as? String, "collapsed")
        let text = table.textViews.matching(NSPredicate(format: "value CONTAINS 'Weighing a resolver hook'")).firstMatch
        XCTAssertFalse(text.exists, "folded thinking shows no text")
        thought.tap()
        XCTAssertEqual(thought.value as? String, "expanded")
        XCTAssertTrue(text.appears(timeout: 5))
        shot("32-thought-open")

        menu("Show Thinking")
        XCTAssertFalse(app.buttons["thoughtToggle"].exists, "shown thinking has no fold")
        XCTAssertTrue(text.appears(timeout: 5), "shown thinking is plain text")
        menu("Show Thinking")
        XCTAssertTrue(app.buttons["thoughtToggle"].appears(timeout: 5), "hidden thinking folds into the work again")
    }

    private func reconnectAtLatest() {
        let table = app.tables["transcript"]
        let reply = table.textViews.matching(NSPredicate(format: "value CONTAINS 'Which strategy'")).firstMatch
        func checkReply() {
            // The question can appear before the transcript has laid out its cells.
            let visible = NSPredicate { _, _ in
                guard let frame = try? reply.snapshot().frame else { return false }
                return !frame.isEmpty && table.frame.intersects(frame) && frame.maxY <= table.frame.maxY + 1
            }
            let ready = XCTNSPredicateExpectation(predicate: visible, object: nil)
            XCTAssertEqual(XCTWaiter.wait(for: [ready], timeout: 10), .completed, "the decision dock obscures the latest reply")
            XCTAssertTrue(reply.isHittable)
        }
        XCTAssertTrue(app.buttons["minimizeQuestion"].waitForExistence(timeout: 20))
        checkReply()
        shot("35-initial")
        XCUIDevice.shared.press(.home)
        app.activate()
        XCTAssertTrue(app.buttons["minimizeQuestion"].wait(for: \.isHittable, toEqual: true, timeout: 15))
        checkReply()
        XCTAssertFalse(app.buttons["latest"].exists)
        shot("35-reconnected")
    }

    private func reconnectWhileReading() {
        let table = app.tables["transcript"]
        let prompt = table.textViews.matching(NSPredicate(format: "value CONTAINS 'Edits I make offline'")).firstMatch
        XCTAssertTrue(prompt.waitForExistence(timeout: 5))
        XCTAssertTrue(app.buttons["latest"].waitForExistence(timeout: 5), "the reader is not above the latest reply")
        let top = prompt.frame.minY
        XCUIDevice.shared.press(.home)
        app.activate()
        let connecting = app.activityIndicators.matching(NSPredicate(format: "label CONTAINS[c] 'connecting'")).firstMatch
        XCTAssertTrue(connecting.waitForNonExistence(timeout: 15), "did not reconnect")
        XCTAssertTrue(app.buttons["showPending"].waitForExistence(timeout: 15), "reconnecting reopened the question")
        XCTAssertTrue(prompt.isHittable, "reconnecting moved the reader away")
        XCTAssertEqual(prompt.frame.minY, top, accuracy: 2)
        XCTAssertTrue(app.buttons["latest"].exists)
        shot("36-reconnected-reading")
    }

    func testLiveJobTail() {
        app.launchArguments = ["-MuSampleAgent", "orders-pagination"]
        app.launch()
        let table = app.tables["transcript"]
        let summary = table.buttons["backgroundJobsToggle"]
        let card = table.buttons["liveJobToggle"]
        let output = table.textViews["transcriptJobOutput"]
        XCTAssertTrue(summary.appears(timeout: 20))
        reveal(summary, in: table, olderFirst: false)
        summary.tap()
        reveal(card, in: table, olderFirst: false)
        XCTAssertTrue(card.label.contains("dev-server"))
        XCTAssertFalse(output.exists)
        card.tap()
        XCTAssertEqual(card.value as? String, "expanded")
        XCTAssertTrue(output.appears(timeout: 5))
        let retained = output.value as? String ?? ""
        XCTAssertTrue(retained.contains("$ cargo run"))
        XCTAssertTrue(retained.contains("listening on"))
        XCTAssertTrue(retained.contains("limit=500"))
        shot("34-live-job")
        cycleDetail(keyboard: true)
        app.typeKey(.downArrow, modifierFlags: [.command, .control])
        XCTAssertEqual(summary.value as? String, "expanded")
        XCTAssertEqual(card.value as? String, "collapsed")
        XCTAssertFalse(output.exists)
        cycleDetail(keyboard: true)
        app.typeKey(.downArrow, modifierFlags: [.command, .control])
        XCTAssertEqual(card.value as? String, "expanded")
        XCTAssertTrue(output.exists)
        cycleDetail(keyboard: true)
        app.typeKey(.downArrow, modifierFlags: [.command, .control])
        XCTAssertEqual(summary.value as? String, "collapsed")
        XCTAssertFalse(card.exists)
    }

    func testFourBackgroundJobsStayCompact() {
        app.launchArguments = ["-MuSampleAgent", "background-checks"]
        app.launch()
        let table = app.tables["transcript"]
        let summary = table.buttons["backgroundJobsToggle"]
        let jobs = table.buttons.matching(identifier: "liveJobToggle")
        let output = table.textViews["transcriptJobOutput"]
        let reply = table.textViews.matching(NSPredicate(format: "value CONTAINS 'You can review the release notes'")).firstMatch
        XCTAssertTrue(summary.appears(timeout: 20))
        XCTAssertEqual(summary.label, "Background jobs · 4 running")
        XCTAssertEqual(summary.value as? String, "collapsed")
        XCTAssertLessThanOrEqual(summary.frame.height, 52)
        XCTAssertTrue(reply.isHittable, "The jobs obscured the last reply")
        XCTAssertGreaterThan(reply.frame.width, 160, "The reply needs enough room to render its text")
        XCTAssertEqual(jobs.count, 0)
        XCTAssertFalse(output.exists)
        shot("background-jobs-1-collapsed")

        summary.tap()
        XCTAssertEqual(summary.value as? String, "expanded")
        XCTAssertEqual(jobs.count, 4)
        for (i, job) in jobs.allElementsBoundByIndex.enumerated() {
            XCTAssertEqual(job.label, "bg_\(41 + i) · Running")
            XCTAssertEqual(job.value as? String, "collapsed")
            XCTAssertLessThanOrEqual(job.frame.height, 52)
            if i > 0 { XCTAssertLessThanOrEqual(job.frame.minY - jobs.element(boundBy: i - 1).frame.minY, 54) }
        }
        XCTAssertFalse(output.exists)
        shot("background-jobs-2-list")

        let first = jobs.matching(NSPredicate(format: "label BEGINSWITH 'bg_41'")).firstMatch
        let second = jobs.matching(NSPredicate(format: "label BEGINSWITH 'bg_42'")).firstMatch
        first.tap()
        XCTAssertTrue(output.appears(timeout: 5))
        XCTAssertEqual(first.value as? String, "expanded")
        XCTAssertEqual(second.value as? String, "collapsed")
        let retained = output.value as? String ?? ""
        XCTAssertTrue(retained.contains("$ cargo test --workspace --locked --all-features"))
        XCTAssertTrue(retained.contains("Resolving test targets"))
        XCTAssertTrue(retained.contains("Processing targets"))
        shot("background-jobs-3-output")

        XCTAssertTrue(summary.isHittable)
        summary.tap()
        XCTAssertEqual(jobs.count, 0)
        XCTAssertFalse(output.exists)
        summary.tap()
        XCTAssertEqual(first.value as? String, "expanded", "Folding the group reset the individual job")
        XCTAssertEqual(second.value as? String, "collapsed")
        first.tap()
        XCTAssertFalse(output.exists)
        summary.tap()
        let input = app.textViews["input"]
        input.tap()
        input.typeText("Full send")
        shot("04-draft")
        app.buttons["send"].tap()
        let sent = table.textViews.matching(NSPredicate(format: "identifier == 'sentPrompt' AND value == 'Full send'")).firstMatch
        let answer = table.textViews.matching(NSPredicate(format: "value CONTAINS 'Noted:'")).firstMatch
        XCTAssertTrue(answer.waitForExistence(timeout: 10))
        shot("05-result")
        XCTAssertGreaterThan(sent.frame.width, 40)
        XCTAssertGreaterThan(answer.frame.height, 40)
    }

    private func sameJobGroup() {
        let table = app.tables["transcript"]
        menu("Latest")
        let job = group(containing: "Job bg_3")
        reveal(job, in: table)
        XCTAssertEqual(job.value as? String, "expanded")
        let launch = header(containing: "swift build")
        reveal(launch, in: table, olderFirst: false)
        XCTAssertTrue(launch.label.contains("Started"), launch.label)
        launch.tap()
        XCTAssertFalse(app.textViews.matching(NSPredicate(format: "value CONTAINS 'your next turn'")).firstMatch.exists)
        launch.tap()
        reveal(job, in: table)
        job.tap()
        XCTAssertEqual(job.value as? String, "collapsed")
        XCTAssertFalse(header(containing: "swift build").exists)
        shot("33-job-group")
    }

    private func compactJSONAndMarkdown() {
        let table = app.tables["transcript"]
        let curl = header(containing: "curl")
        reveal(curl, in: table, olderFirst: false)
        curl.tap()
        let json = app.textViews["toolOutput"]
        XCTAssertTrue(json.appears(timeout: 5))
        let compact = json.value as? String ?? ""
        XCTAssertTrue(compact.contains("title: Groceries"), compact)
        XCTAssertTrue(compact.contains("author: {id: u-19, name: Ada, devices: [2 items]}"), compact)
        XCTAssertFalse(compact.contains("\"updatedAt\""), "raw JSON reached the screen")
        shot("22-json-compact")
        curl.tap()

        menu("Find in Conversation")
        let field = app.textFields["findField"]
        XCTAssertTrue(field.appears(timeout: 5))
        field.typeText("what goes wrong")
        XCTAssertEqual(app.staticTexts["findCount"].label, "1 of 1")
        let prose = table.textViews.matching(NSPredicate(format: "value CONTAINS 'What goes wrong'")).firstMatch
        XCTAssertTrue(prose.appears(timeout: 5))
        let said = prose.value as? String ?? ""
        XCTAssertTrue(said.contains("versionMismatch") && said.contains("ignores the newer remote copy"), said)
        XCTAssertFalse(said.contains("##") || said.contains("`"), "markdown marks are still showing: \(said)")
        shot("23-markdown")
        app.buttons["findClose"].tap()
    }

    private func markdownTable() throws {
        menu("Find in Conversation")
        let field = app.textFields["findField"]
        XCTAssertTrue(field.appears(timeout: 5))
        field.typeText("remotebody")
        XCTAssertEqual(app.staticTexts["findCount"].label, "1 of 1")
        let table = app.tables["transcript"]
        func visibleCell(_ value: String) throws -> CGRect {
            let snapshot = try table.snapshot()
            func frame(in node: XCUIElementSnapshot) -> CGRect? {
                if node.elementType == .textView, (node.value as? String) == value { return node.frame }
                for child in node.children {
                    if let rect = frame(in: child) { return rect }
                }
                return nil
            }
            let rect = try XCTUnwrap(frame(in: snapshot), value)
            XCTAssertFalse(rect.isEmpty)
            XCTAssertTrue(snapshot.frame.contains(rect), "\(value): \(rect) outside \(snapshot.frame)")
            return rect
        }
        let match = try visibleCell("Overwrites remoteBody")
        shot("23-markdown-scrolled")
        let heading = table.textViews.matching(NSPredicate(format: "value == 'What the server holds at push time'")).firstMatch
        XCTAssertTrue(heading.frame.intersects(table.frame))
        app.buttons["findClose"].tap()
        let kept = try visibleCell("Overwrites remoteBody")
        XCTAssertEqual(kept.minX, match.minX, accuracy: 1, "closing Find lost the horizontal position")
        let origin = app.coordinate(withNormalizedOffset: .zero)
        let start = origin.withOffset(CGVector(dx: table.frame.minX + 30, dy: kept.midY))
        let end = origin.withOffset(CGVector(dx: table.frame.maxX - 30, dy: kept.midY))
        start.press(forDuration: 0.05, thenDragTo: end)
        let first = try visibleCell("Tunnel commute on the phone")
        let second = table.textViews.matching(NSPredicate(format: "value BEGINSWITH 'A newer copy saved'")).firstMatch
        XCTAssertEqual(first.minY, second.frame.minY, accuracy: 1)
        XCTAssertEqual(heading.frame.minX, second.frame.minX, accuracy: 1)
        let after = table.textViews.matching(NSPredicate(format: "value BEGINSWITH 'Only the first row'")).firstMatch
        XCTAssertLessThanOrEqual(after.frame.maxX, table.frame.maxX, "the table pushed surrounding prose offscreen")
        shot("23-markdown-table")
    }

    private func findInConversation() {
        menu("Find in Conversation")
        let field = app.textFields["findField"]
        XCTAssertTrue(field.appears(timeout: 5))
        field.typeText("resolver")
        let count = app.staticTexts["findCount"]
        XCTAssertTrue(count.appears(timeout: 5))
        let first = count.label
        XCTAssertTrue(first.hasPrefix("1 of "), first)
        let total = Int(first.components(separatedBy: " of ").last ?? "") ?? 0
        XCTAssertGreaterThan(total, 1, "the word is in several blocks")
        shot("24-find")
        app.buttons["findNext"].tap()
        XCTAssertEqual(count.label, "2 of \(total)")
        app.buttons["findPrev"].tap()
        app.buttons["findPrev"].tap()
        XCTAssertEqual(count.label, "\(total) of \(total)", "previous wraps to the last match")

        // The failed run's output is inside a folded group: the match opens the group and the call.
        XCTAssertFalse(header(containing: "swift test").exists, "the group is still folded before the match")
        field.clearAndType("the second device")
        XCTAssertEqual(count.label, "1 of 1")
        let output = app.textViews["toolOutput"]
        XCTAssertTrue(output.appears(timeout: 5), "a match in a folded group did not open it")
        XCTAssertTrue(output.frame.intersects(app.tables["transcript"].frame))
        XCTAssertEqual(group(containing: "1 of 4 failed").value as? String, "expanded")
        shot("28-long-match")
        field.clearAndType("zzz-not-here")
        XCTAssertEqual(count.label, "No matches")
        app.buttons["findClose"].tap()
        XCTAssertTrue(app.otherElements["findBar"].disappears(timeout: 5) || !app.textFields["findField"].isHittable)
    }

    private func selectQuoteAndCopy() {
        let input = app.textViews["input"]
        input.tap()
        input.typeText("keep")
        app.tables["transcript"].tap()
        menu("Select Messages")
        let rows = app.tables["transcript"].cells
        XCTAssertTrue(rows.firstMatch.appears(timeout: 5))
        XCTAssertFalse(input.exists && input.isHittable, "the composer gives way to the selection bar")
        let viewport = app.tables["transcript"].frame
        let visible = rows.allElementsBoundByIndex.filter {
            let frame = $0.frame
            return viewport.contains(CGPoint(x: frame.midX, y: frame.midY)) && $0.isHittable
        }
        XCTAssertGreaterThanOrEqual(visible.count, 2)
        visible[0].tap()
        visible[1].tap()
        XCTAssertEqual(app.staticTexts["selectionCount"].label, "2 selected")
        shot("25-selecting")
        app.buttons["selectQuote"].tap()
        XCTAssertTrue(input.appears(timeout: 5))
        let draft = input.value as? String ?? ""
        XCTAssertTrue(draft.hasPrefix("keep\n> "), draft)
        XCTAssertTrue(draft.contains("\n>\n> "), "blocks are quoted one after the other: \(draft)")
        XCTAssertFalse(app.buttons["selectQuote"].exists, "selection ended after quoting")
        shot("26-quoted")

        // Copy leaves a confirmation and ends selection.
        app.tables["transcript"].tap()
        menu("Select Messages")
        app.buttons["selectAll"].tap()
        app.buttons["selectCopy"].tap()
        XCTAssertTrue(app.staticTexts["toast"].appears(timeout: 5), "copying gave no confirmation")
        XCTAssertEqual(input.value as? String, draft, "copying must not touch the draft")
        shot("27-copied")
    }

    /// A selected group stays selected, and open, when the depth changes under it.
    private func selectionSurvivesFolding() {
        let table = app.tables["transcript"]
        let work = group(containing: "1 of 4 failed")
        reveal(work, in: table)
        menu("Select Messages")
        work.tap()
        XCTAssertEqual(app.staticTexts["selectionCount"].label, "1 selected")
        cycleDetail(keyboard: true)
        cycleDetail(keyboard: true)
        cycleDetail(keyboard: true)
        XCTAssertEqual(app.staticTexts["selectionCount"].label, "1 selected", "folding dropped the selection")
        XCTAssertTrue(work.exists, "the selected group is still on screen")
        app.buttons["selectCopy"].tap()
        XCTAssertTrue(app.staticTexts["toast"].appears(timeout: 5), "copying gave no confirmation")
    }
}

private extension ConversationFlowTestCase {
    func header(containing text: String) -> XCUIElement {
        app.buttons.matching(NSPredicate(format: "identifier == 'toolHeader' AND label CONTAINS %@", text)).firstMatch
    }

    func group(containing text: String) -> XCUIElement {
        app.buttons.matching(NSPredicate(format: "identifier == 'groupHeader' AND label CONTAINS %@", text)).firstMatch
    }

    /// One step of compact, outline, expanded: Ctrl+O, or the same from the menu.
    func cycleDetail(keyboard: Bool) {
        if keyboard { app.typeKey("o", modifierFlags: .control) } else { menu("Cycle Transcript Detail") }
    }

    func reveal(_ element: XCUIElement, in table: XCUIElement, olderFirst: Bool = true,
                file: StaticString = #filePath, line: UInt = #line) {
        // The dock can cover most of the table while an approval is pending.
        var visible = table.frame
        let dock = app.otherElements["sessionDock"]
        let bottom = dock.exists && !dock.frame.isEmpty ? min(dock.frame.minY, visible.maxY) : visible.maxY
        let height = max(0, bottom - visible.minY) / visible.height
        visible.size.height *= height
        func shown() -> Bool {
            guard let frame = try? element.snapshot().frame else { return false }
            return !frame.isEmpty && visible.contains(CGPoint(x: frame.midX, y: frame.midY)) && element.isHittable
        }
        func step(older: Bool) {
            let from = table.coordinate(withNormalizedOffset: CGVector(dx: 0.97, dy: height * (older ? 0.15 : 0.85)))
            let to = table.coordinate(withNormalizedOffset: CGVector(dx: 0.97, dy: height * (older ? 0.85 : 0.15)))
            from.press(forDuration: 0.01, thenDragTo: to, withVelocity: .slow, thenHoldForDuration: 0.3)
        }
        for older in [olderFirst, !olderFirst] {
            for _ in 0..<5 {
                if shown() { return }
                step(older: older)
            }
        }
        if shown() { return }
        shot("99-not-found")
        XCTFail("could not scroll to \(element)", file: file, line: line)
    }

    func menu(_ title: String) {
        app.buttons["more"].tap()
        let item = app.buttons[title]
        if item.appears(timeout: 5) { item.tap() } else { app.menuItems[title].tap() }
    }

    func shot(_ name: String) {
        if ProcessInfo.processInfo.environment["MU_SKIP_SHOTS"] == "1", name != "99-not-found" { return }
        let attachment = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
    }
}

private extension XCUIElement {
    /// XCTest's waits first poll about a second in, so look before waiting.
    func appears(timeout: TimeInterval) -> Bool { exists || waitForExistence(timeout: timeout) }

    func disappears(timeout: TimeInterval) -> Bool { !exists || waitForNonExistence(timeout: timeout) }

    func hasValue(_ value: String, timeout: TimeInterval) -> Bool {
        let match = NSPredicate { _, _ in self.exists && self.value as? String == value }
        return XCTWaiter.wait(for: [XCTNSPredicateExpectation(predicate: match, object: nil)], timeout: timeout) == .completed
    }

    func clearAndType(_ text: String) {
        typeKey("a", modifierFlags: .command)
        typeText(text)
    }
}
