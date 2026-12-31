import UIKit
import XCTest
@testable import MuSpike

@MainActor
final class ConversationFlowArtifactsUnitTests: SampleUnitTestCase {
    func testRecordedTurnAndToolDurationsAreFrozenInHistory() throws {
        let (_, pane) = try openSampleAgent("history-audit")
        let table = try XCTUnwrap(findView(id: "transcript", in: pane.view) as? UITableView)

        let turn = try XCTUnwrap(scrollTable(table) {
            self.findViews(id: "historyTiming", in: table).first { $0.accessibilityLabel == "Turn" }
        })
        let work = try XCTUnwrap(scrollTable(table) {
            self.findControl(labelContaining: "1 tool call", in: table)
        })
        XCTAssertNil(findViews(id: "historyTiming", in: table).first { $0.accessibilityLabel == "Background job ExportCheck" })
        XCTAssertNil(findViews(id: "historyTiming", in: table).first { $0.accessibilityLabel == "Background job bg_237" })
        XCTAssertNil(findView(id: "toolElapsed", in: table))

        let failure = try XCTUnwrap(scrollTable(table) {
            self.findTextView(containing: "You've hit your 5-hour limit · resets 3pm", in: table)
        })
        let turnReloaded = try XCTUnwrap(findViews(id: "historyTiming", in: table).first { $0.accessibilityLabel == "Turn" } ?? turn)
        XCTAssertLessThan(frameInWindow(failure).maxY, frameInWindow(turnReloaded).minY)

        tap(work)
        XCTAssertTrue(waitUntil(timeout: 5) {
            self.scrollTable(table) { self.findView(id: "toolElapsed", in: table) } != nil
        })
        let tool = try XCTUnwrap(findView(id: "toolElapsed", in: table))
        let expandedTurn = try XCTUnwrap(scrollTable(table) {
            self.findViews(id: "historyTiming", in: table).first { $0.accessibilityLabel == "Turn" }
        })
        let subagent = try XCTUnwrap(scrollTable(table) {
            self.findViews(id: "historyTiming", in: table).first { $0.accessibilityLabel == "Background job ExportCheck" }
        })
        let job = try XCTUnwrap(scrollTable(table) {
            self.findViews(id: "historyTiming", in: table).first { $0.accessibilityLabel == "Background job bg_237" }
        })
        XCTAssertEqual(expandedTurn.accessibilityValue, "1 minute, 5.2 seconds")
        XCTAssertEqual(tool.accessibilityValue, "3.2 seconds")
        XCTAssertEqual(subagent.accessibilityValue, "42.5 seconds")
        XCTAssertEqual(job.accessibilityValue, "1 minute, 37.8 seconds")
        XCTAssertNil(findView(id: "turnElapsed", in: pane.view), "Replay must not start a live clock")

        pump(1.2)
        XCTAssertEqual(expandedTurn.accessibilityValue, "1 minute, 5.2 seconds")
        XCTAssertEqual(tool.accessibilityValue, "3.2 seconds")
    }

    func testLiveJobClockTicksWithoutAConnection() throws {
        let (_, pane) = try openSampleAgent("orders-pagination")
        let table = try XCTUnwrap(findView(id: "transcript", in: pane.view) as? UITableView)
        XCTAssertTrue(waitUntil(timeout: 10) {
            self.scrollTable(table) { self.findButton(id: "liveJobToggle", in: table) } != nil
        })
        XCTAssertNil(findButton(id: "backgroundJobsToggle", in: table))
        let job = try XCTUnwrap(scrollTable(table) {
            self.findViews(id: "liveJobElapsed", in: table).first { $0.accessibilityLabel?.contains("dev-server") == true }
        })
        XCTAssertFalse((job.accessibilityValue ?? "").contains("Estimated"))
        let stop = try XCTUnwrap(findButton(id: "interrupt", in: pane.view))
        XCTAssertTrue(isVisibleAndEnabled(stop))

        pane.smokeDetach()
        XCTAssertTrue(waitUntil(timeout: 5) { self.findButton(id: "reconnect", in: pane.view) != nil })
        let before = try XCTUnwrap(job.accessibilityValue)
        XCTAssertTrue(before.hasPrefix("Estimated: "), "Expected estimated clock after detach, got \(before)")
        XCTAssertTrue(waitUntil(timeout: 5) {
            guard let now = job.accessibilityValue else { return false }
            return now != before && now.hasPrefix("Estimated: ")
        }, "Estimated clock did not tick")

        let reconnect = try XCTUnwrap(findButton(id: "reconnect", in: pane.view))
        tap(reconnect)
        XCTAssertTrue(waitUntil(timeout: 10) {
            guard let value = job.accessibilityValue else { return false }
            return !value.hasPrefix("Estimated: ")
        }, "Clock stayed estimated after reconnect")
    }

    func testPromptImageOpensFromTranscript() throws {
        try checkPromptImage(wide: false, large: true, expectedAspect: 800.0 / 1200.0, width: 393, height: 852)
    }

    func testWideScreenshotThumbnailUsesActualAspect() throws {
        try checkPromptImage(wide: true, large: false, expectedAspect: 600.0 / 1400.0, width: 393, height: 852)
        // Re-verify the wide-column geometry at iPad width as well.
        tearDown()
        setUp()
        try checkPromptImage(wide: true, large: false, expectedAspect: 600.0 / 1400.0, width: 834, height: 1194)
    }

    private func checkPromptImage(wide: Bool, large: Bool, expectedAspect: CGFloat, width: CGFloat, height: CGFloat) throws {
        let (_, pane) = try openSampleAgent("release-docs", width: width, height: height)
        pane.seedAttachment(wide: wide, large: large)
        window.layoutIfNeeded()
        pump(0.05)

        let table = try XCTUnwrap(findView(id: "transcript", in: pane.view) as? UITableView)
        let send = try XCTUnwrap(findButton(id: "send", in: pane.view))
        XCTAssertTrue(waitUntil(timeout: 5) { self.isVisibleAndEnabled(send) })
        tap(send)

        var imageButton: UIButton?
        XCTAssertTrue(waitUntil(timeout: 10) {
            if let hit = self.scrollTable(table, finding: { self.findButton(id: "transcriptImage", in: table) }),
               hit.accessibilityLabel == "View attached image" {
                imageButton = hit
                return true
            }
            return false
        }, "transcriptImage did not finish loading")

        let image = try XCTUnwrap(imageButton)
        let imageFrame = frameInWindow(image)
        let tableFrame = frameInWindow(table)
        XCTAssertEqual(imageFrame.height / imageFrame.width, expectedAspect, accuracy: 0.03,
                       "Thumbnail container must follow the image aspect, not a fixed ratio")
        if tableFrame.width > 760 {
            XCTAssertEqual(imageFrame.width, tableFrame.width - 64, accuracy: 2)
            XCTAssertEqual(imageFrame.midX, tableFrame.midX, accuracy: 2)
            let dock = try XCTUnwrap(findView(id: "sessionDock", in: pane.view))
            let dockFrame = frameInWindow(dock)
            XCTAssertEqual(dockFrame.midX, tableFrame.midX, accuracy: 1)
            XCTAssertLessThan(dockFrame.width, imageFrame.width)
        }

        tap(image)
        XCTAssertTrue(waitUntil(timeout: 5) { self.findView(id: "artifactImageView") != nil })
        XCTAssertNil(findButton(id: "removeFromPreview"))
        triggerBarButton(id: "closeArtifact")
        XCTAssertTrue(waitUntil(timeout: 5) { self.findView(id: "artifactImageView") == nil })
    }

    func testNotesConversationDisclosureFindAndSelection() throws {
        let (_, pane) = try openSampleAgent("notes-sync")
        XCTAssertTrue(waitUntil(timeout: 10) { self.findBarButtonItem(id: "minimizeQuestion") != nil })
        triggerBarButton(id: "minimizeQuestion")
        let table = try XCTUnwrap(findView(id: "transcript", in: pane.view) as? UITableView)

        func group(_ text: String) -> UIControl? {
            self.scrollTable(table) {
                self.findViews(id: "groupHeader", in: table).compactMap { $0 as? UIControl }
                    .first { $0.accessibilityLabel?.contains(text) == true }
            }
        }
        func header(_ text: String) -> UIControl? {
            self.scrollTable(table) {
                self.findViews(id: "toolHeader", in: table).compactMap { $0 as? UIControl }
                    .first { $0.accessibilityLabel?.contains(text) == true }
            }
        }
        func setFind(_ query: String) throws {
            let field = try XCTUnwrap(findView(id: "findField", in: pane.view) as? UITextField)
            field.text = query
            field.sendActions(for: .editingChanged)
            window.layoutIfNeeded()
            pump(0.05)
        }

        // Failed tool details inside a folded group.
        let work = try XCTUnwrap(group("1 of 4 failed"))
        XCTAssertEqual(work.accessibilityValue, "collapsed")
        XCTAssertNil(header("swift test"), "a folded group does not list its calls")
        tap(work)
        XCTAssertEqual(try XCTUnwrap(group("1 of 4 failed")).accessibilityValue, "expanded")
        let failed = try XCTUnwrap(header("swift test"))
        XCTAssertEqual(failed.accessibilityValue, "collapsed")
        XCTAssertNil(findView(id: "toolOutput", in: table), "folded cards do not show their output")
        XCTAssertNil(findView(id: "toolPreview", in: table), "folded card shows no raw output preview")
        tap(failed)
        let output = try XCTUnwrap(scrollTable(table) { self.findView(id: "toolOutput", in: table) as? UITextView })
        let log = output.text ?? ""
        XCTAssertTrue(log.contains("testConflictKeepsBoth"), log)
        XCTAssertTrue(log.contains("the second device's edit was lost"), "error line missing")
        XCTAssertEqual(try XCTUnwrap(header("swift test")).accessibilityValue, "expanded")
        tap(try XCTUnwrap(header("swift test")))
        XCTAssertTrue(waitUntil(timeout: 5) { self.findView(id: "toolOutput", in: table) == nil })

        // Thinking folds into adjacent work, and Show Thinking lays it out as plain text.
        pane.smokeScrollTop()
        window.layoutIfNeeded()
        pump(0.05)
        let thought = try XCTUnwrap(scrollTable(table) { self.findControl(id: "thoughtToggle", in: table) })
        XCTAssertEqual(thought.accessibilityValue, "collapsed")
        XCTAssertNil(findTextView(containing: "Weighing a resolver hook", in: table))
        tap(thought)
        XCTAssertEqual(try XCTUnwrap(scrollTable(table) { self.findControl(id: "thoughtToggle", in: table) }).accessibilityValue, "expanded")
        XCTAssertNotNil(scrollTable(table) { self.findTextView(containing: "Weighing a resolver hook", in: table) })
        pane.smokeToggleShowThinking()
        window.layoutIfNeeded()
        pump(0.05)
        XCTAssertNil(scrollTable(table) { self.findControl(id: "thoughtToggle", in: table) })
        XCTAssertNotNil(scrollTable(table) { self.findTextView(containing: "Weighing a resolver hook", in: table) })
        pane.smokeToggleShowThinking()
        window.layoutIfNeeded()
        pump(0.05)
        XCTAssertNotNil(scrollTable(table) { self.findControl(id: "thoughtToggle", in: table) })

        // Selection survives folding depth changes.
        tap(try XCTUnwrap(group("1 of 4 failed")))
        let workForSelect = try XCTUnwrap(group("1 of 4 failed"))
        var ancestor: UIView? = workForSelect
        while let current = ancestor, !(current is UITableViewCell) { ancestor = current.superview }
        let workCell = try XCTUnwrap(ancestor as? UITableViewCell)
        let workPath = try XCTUnwrap(table.indexPath(for: workCell))
        pane.smokeBeginSelecting()
        window.layoutIfNeeded()
        pump(0.05)
        pane.tableView(table, didSelectRowAt: workPath)
        window.layoutIfNeeded()
        pump(0.05)
        XCTAssertEqual(findLabel(text: "1 selected", in: pane.view)?.text, "1 selected")
        for _ in 0..<3 {
            pane.smokeCycleDepth()
            window.layoutIfNeeded()
            pump(0.03)
        }
        XCTAssertEqual(findLabel(text: "1 selected", in: pane.view)?.text, "1 selected", "folding dropped the selection")
        XCTAssertNotNil(group("1 of 4 failed"))
        tap(try XCTUnwrap(findControl(id: "selectCopy", in: pane.view)))
        XCTAssertTrue(waitUntil(timeout: 5) { self.findView(id: "toast", in: pane.view) != nil })

        // Find walks matches, opens folded groups on match, and reports no matches.
        pane.smokeOpenFind()
        window.layoutIfNeeded()
        pump(0.05)
        try setFind("resolver")
        let count = try XCTUnwrap(findView(id: "findCount", in: pane.view) as? UILabel)
        let firstCount = count.text ?? ""
        XCTAssertTrue(firstCount.hasPrefix("1 of "), firstCount)
        let total = Int(firstCount.components(separatedBy: " of ").last ?? "") ?? 0
        XCTAssertGreaterThan(total, 1)
        tap(try XCTUnwrap(findControl(id: "findNext", in: pane.view)))
        XCTAssertEqual(count.text, "2 of \(total)")
        tap(try XCTUnwrap(findControl(id: "findPrev", in: pane.view)))
        tap(try XCTUnwrap(findControl(id: "findPrev", in: pane.view)))
        XCTAssertEqual(count.text, "\(total) of \(total)")
        XCTAssertNil(header("swift test"))
        try setFind("the second device")
        XCTAssertEqual(count.text, "1 of 1")
        XCTAssertNotNil(scrollTable(table) { self.findView(id: "toolOutput", in: table) })
        XCTAssertEqual(try XCTUnwrap(group("1 of 4 failed")).accessibilityValue, "expanded")
        try setFind("zzz-not-here")
        XCTAssertEqual(count.text, "No matches")
        tap(try XCTUnwrap(findControl(id: "findClose", in: pane.view)))
        window.layoutIfNeeded()
        pump(0.05)

        // Fold depths: compact -> outline -> expanded -> compact.
        pane.smokeScrollTop()
        window.layoutIfNeeded()
        pump(0.05)
        XCTAssertNil(findView(id: "turnToggle", in: pane.view))
        if group("1 of 4 failed")?.accessibilityValue == "expanded" {
            tap(try XCTUnwrap(group("1 of 4 failed")))
        }
        XCTAssertEqual(try XCTUnwrap(group("1 of 4 failed")).accessibilityValue, "collapsed")
        XCTAssertNil(header("swift test"))

        pane.smokeCycleDepth() // outline
        window.layoutIfNeeded()
        pump(0.05)
        XCTAssertEqual(try XCTUnwrap(group("1 of 4 failed")).accessibilityValue, "expanded")
        XCTAssertEqual(try XCTUnwrap(group("Read 1 file and ran 1 search")).accessibilityValue, "expanded")
        XCTAssertEqual(try XCTUnwrap(header("swift test")).accessibilityValue, "collapsed")
        XCTAssertNil(findView(id: "toolOutput", in: table))

        pane.smokeCycleDepth() // expanded
        window.layoutIfNeeded()
        pump(0.05)
        XCTAssertEqual(try XCTUnwrap(header("swift test")).accessibilityValue, "expanded")
        XCTAssertNotNil(scrollTable(table) {
            self.findViews(id: "toolOutput", in: table).compactMap { $0 as? UITextView }
                .first { $0.text.contains("Building for debugging") }
        })

        pane.smokeCycleDepth() // compact
        window.layoutIfNeeded()
        pump(0.05)
        XCTAssertEqual(try XCTUnwrap(group("1 of 4 failed")).accessibilityValue, "collapsed")
        XCTAssertNil(header("swift test"))

        // Compact JSON and rendered markdown prose.
        pane.smokeCycleDepth() // outline so curl is visible
        window.layoutIfNeeded()
        pump(0.05)
        let curl = try XCTUnwrap(header("curl"))
        tap(curl)
        let jsonView = try XCTUnwrap(scrollTable(table) { self.findView(id: "toolOutput", in: table) as? UITextView })
        let compact = jsonView.text ?? ""
        XCTAssertTrue(compact.contains("title: Groceries"), compact)
        XCTAssertTrue(compact.contains("author: {id: u-19, name: Ada, devices: [2 items]}"), compact)
        XCTAssertFalse(compact.contains("\"updatedAt\""), "raw JSON reached the screen")
        tap(try XCTUnwrap(header("curl")))

        pane.smokeOpenFind()
        window.layoutIfNeeded()
        pump(0.05)
        try setFind("what goes wrong")
        XCTAssertEqual((findView(id: "findCount", in: pane.view) as? UILabel)?.text, "1 of 1")
        let prose = try XCTUnwrap(scrollTable(table) { self.findTextView(containing: "What goes wrong", in: table) })
        let said = prose.text ?? ""
        XCTAssertTrue(said.contains("versionMismatch") && said.contains("ignores the newer remote copy"), said)
        XCTAssertFalse(said.contains("##") || said.contains("`"), "markdown marks are still showing: \(said)")
        tap(try XCTUnwrap(findControl(id: "findClose", in: pane.view)))

        // Same job group.
        pane.smokeScrollBottom()
        window.layoutIfNeeded()
        pump(0.05)
        let job = try XCTUnwrap(group("Job bg_3"))
        XCTAssertEqual(job.accessibilityValue, "expanded")
        let launch = try XCTUnwrap(header("swift build"))
        XCTAssertTrue(launch.accessibilityLabel?.contains("Started") == true)
        tap(launch)
        XCTAssertNil(findTextView(containing: "your next turn", in: table))
        tap(try XCTUnwrap(header("swift build")))
        tap(try XCTUnwrap(group("Job bg_3")))
        XCTAssertEqual(try XCTUnwrap(group("Job bg_3")).accessibilityValue, "collapsed")
        XCTAssertNil(header("swift build"))

        // Select, quote and copy preserve composer draft.
        pane.smokeCompose("keep")
        window.layoutIfNeeded()
        pump(0.05)
        pane.smokeBeginSelecting()
        window.layoutIfNeeded()
        pump(0.05)
        let visiblePaths = table.indexPathsForVisibleRows ?? []
        XCTAssertGreaterThanOrEqual(visiblePaths.count, 2)
        pane.tableView(table, didSelectRowAt: visiblePaths[0])
        pane.tableView(table, didSelectRowAt: visiblePaths[1])
        window.layoutIfNeeded()
        pump(0.05)
        XCTAssertEqual(findLabel(text: "2 selected", in: pane.view)?.text, "2 selected")
        tap(try XCTUnwrap(findControl(id: "selectQuote", in: pane.view)))
        window.layoutIfNeeded()
        pump(0.05)
        let draft = pane.smokeInput
        XCTAssertTrue(draft.hasPrefix("keep\n> "), draft)
        XCTAssertTrue(draft.contains("\n>\n> "), "blocks are quoted one after the other: \(draft)")
        XCTAssertNil(findControl(id: "selectQuote", in: pane.view))

        pane.smokeBeginSelecting()
        window.layoutIfNeeded()
        pump(0.05)
        tap(try XCTUnwrap(findControl(id: "selectAll", in: pane.view)))
        tap(try XCTUnwrap(findControl(id: "selectCopy", in: pane.view)))
        XCTAssertTrue(waitUntil(timeout: 5) { self.findView(id: "toast", in: pane.view) != nil })
        XCTAssertEqual(pane.smokeInput, draft, "copying must not touch the draft")
    }

    func testHistoryPreloadsEarlierPageBeforeReachingTop() throws {
        let (_, pane) = try openSampleAgent("history-audit")
        let table = try XCTUnwrap(findView(id: "transcript", in: pane.view) as? UITableView)
        XCTAssertNotNil(scrollTable(table) { self.findView(id: "historyPreview", in: table) })
        XCTAssertNil(findTextView(containing: "Archived audit answer", in: table))

        // Pull past top to load the first archived page.
        pane.smokeSimulateScrollTowardsTop(to: -table.adjustedContentInset.top - 40)
        XCTAssertTrue(waitUntil(timeout: 10) {
            pane.smokeRows.contains { $0.text.contains("Archived audit answer 14:") }
        }, "first history page did not load")

        // Scroll near the top of page 1 (around answer 5) and verify page 2 preloads ahead of the reader.
        let targetIndex = try XCTUnwrap(pane.smokeRows.firstIndex { $0.text.contains("Archived audit answer 5:") })
        let clamped = min(targetIndex, max(0, table.numberOfRows(inSection: 0) - 1))
        table.scrollToRow(at: IndexPath(row: clamped, section: 0), at: .top, animated: false)
        table.layoutIfNeeded()
        pane.smokeSimulateScrollTowardsTop(to: table.contentOffset.y - 40)
        XCTAssertTrue(waitUntil(timeout: 10) {
            pane.smokeRows.contains { $0.text.contains("Earlier ledger answer 1:") }
        }, "older history page was not preloaded ahead of the reader")
    }

    func testFourBackgroundJobsStayCompact() throws {
        let (_, pane) = try openSampleAgent("background-checks")
        let table = try XCTUnwrap(findView(id: "transcript", in: pane.view) as? UITableView)
        let summary = try XCTUnwrap(scrollTable(table) { self.findButton(id: "backgroundJobsToggle", in: table) })
        let reply = try XCTUnwrap(findTextView(containing: "You can review the release notes", in: table))
        XCTAssertEqual(summary.accessibilityLabel, "Background jobs · 4 running")
        XCTAssertEqual(summary.accessibilityValue, "collapsed")
        XCTAssertLessThanOrEqual(frameInWindow(summary).height, 52)
        let replyFrame = frameInWindow(reply)
        XCTAssertFalse(replyFrame.isEmpty, "The jobs obscured the last reply")
        XCTAssertTrue(window.bounds.intersects(replyFrame), "The jobs obscured the last reply")
        XCTAssertGreaterThan(replyFrame.width, 160, "The reply needs enough room to render its text")
        XCTAssertTrue(findViews(id: "liveJobToggle", in: table).isEmpty)
        XCTAssertNil(findView(id: "transcriptJobOutput", in: table))

        tap(summary)
        XCTAssertTrue(waitUntil(timeout: 5) {
            self.findViews(id: "liveJobToggle", in: table).count == 4
                && self.findButton(id: "backgroundJobsToggle", in: table)?.accessibilityValue == "expanded"
        })
        let summaryExpanded = try XCTUnwrap(findButton(id: "backgroundJobsToggle", in: table))
        XCTAssertEqual(summaryExpanded.accessibilityValue, "expanded")
        let jobs = findViews(id: "liveJobToggle", in: table)
            .compactMap { $0 as? UIButton }
            .sorted { frameInWindow($0).minY < frameInWindow($1).minY }
        XCTAssertEqual(jobs.count, 4)
        for (i, job) in jobs.enumerated() {
            XCTAssertEqual(job.accessibilityLabel, "bg_\(41 + i) · Running")
            XCTAssertEqual(job.accessibilityValue, "collapsed")
            XCTAssertLessThanOrEqual(frameInWindow(job).height, 52)
            if i > 0 {
                XCTAssertLessThanOrEqual(frameInWindow(job).minY - frameInWindow(jobs[i - 1]).minY, 54)
            }
        }
        XCTAssertNil(findView(id: "transcriptJobOutput", in: table))

        let first = try XCTUnwrap(jobs.first { $0.accessibilityLabel?.hasPrefix("bg_41") == true })
        tap(first)
        XCTAssertTrue(waitUntil(timeout: 5) { self.findView(id: "transcriptJobOutput", in: table) != nil })
        let jobsAfterExpand = findViews(id: "liveJobToggle", in: table).compactMap { $0 as? UIButton }
        XCTAssertEqual(jobsAfterExpand.first { $0.accessibilityLabel?.hasPrefix("bg_41") == true }?.accessibilityValue, "expanded")
        XCTAssertEqual(jobsAfterExpand.first { $0.accessibilityLabel?.hasPrefix("bg_42") == true }?.accessibilityValue, "collapsed")
        let output = try XCTUnwrap(findView(id: "transcriptJobOutput", in: table) as? UITextView)
        let retained = output.text ?? ""
        XCTAssertTrue(retained.contains("$ cargo test --workspace --locked --all-features"))
        XCTAssertTrue(retained.contains("Resolving test targets"))
        XCTAssertTrue(retained.contains("Processing targets"))

        let summaryBeforeCollapse = try XCTUnwrap(findButton(id: "backgroundJobsToggle", in: table))
        XCTAssertTrue(isVisibleAndEnabled(summaryBeforeCollapse))
        tap(summaryBeforeCollapse)
        XCTAssertTrue(findViews(id: "liveJobToggle", in: table).isEmpty)
        XCTAssertNil(findView(id: "transcriptJobOutput", in: table))

        tap(try XCTUnwrap(findButton(id: "backgroundJobsToggle", in: table)))
        let firstAgain = try XCTUnwrap(findViews(id: "liveJobToggle", in: table)
            .compactMap { $0 as? UIButton }
            .first { $0.accessibilityLabel?.hasPrefix("bg_41") == true })
        let secondAgain = try XCTUnwrap(findViews(id: "liveJobToggle", in: table)
            .compactMap { $0 as? UIButton }
            .first { $0.accessibilityLabel?.hasPrefix("bg_42") == true })
        XCTAssertEqual(firstAgain.accessibilityValue, "expanded", "Folding the group reset the individual job")
        XCTAssertEqual(secondAgain.accessibilityValue, "collapsed")

        tap(firstAgain)
        XCTAssertNil(findView(id: "transcriptJobOutput", in: table))
        tap(try XCTUnwrap(findButton(id: "backgroundJobsToggle", in: table)))

        pane.smokeCompose("Full send")
        tap(try XCTUnwrap(findButton(id: "send", in: pane.view)))
        XCTAssertTrue(waitUntil(timeout: 10) {
            self.scrollTable(table) { self.findTextView(containing: "Noted:", in: table) } != nil
        })
        let answer = try XCTUnwrap(scrollTable(table) { self.findTextView(containing: "Noted:", in: table) })
        let sent = try XCTUnwrap(scrollTable(table) {
            self.findViews(id: "sentPrompt", in: table)
                .compactMap { $0 as? UITextView }
                .first { $0.text == "Full send" }
        })
        XCTAssertGreaterThan(frameInWindow(sent).width, 40)
        XCTAssertGreaterThan(frameInWindow(answer).height, 40)
    }

    func testSubagentsCollapseIntoGroup() throws {
        let (_, pane) = try openSampleAgent("work-inspection")
        let table = try XCTUnwrap(findView(id: "transcript", in: pane.view) as? UITableView)
        let summary = try XCTUnwrap(scrollTable(table) { self.findButton(id: "subagentsToggle", in: table) })
        XCTAssertEqual(summary.accessibilityLabel, "Subagents · 2 running")
        XCTAssertEqual(summary.accessibilityValue, "collapsed")
        XCTAssertLessThanOrEqual(frameInWindow(summary).height, 52)
        XCTAssertTrue(findViews(id: "liveJobToggle", in: table).isEmpty)
        XCTAssertNil(findView(id: "transcriptJobOutput", in: table))

        tap(summary)
        XCTAssertTrue(waitUntil(timeout: 5) {
            self.findViews(id: "liveJobToggle", in: table).count == 2
                && self.findButton(id: "subagentsToggle", in: table)?.accessibilityValue == "expanded"
        })
        let jobs = findViews(id: "liveJobToggle", in: table).compactMap { $0 as? UIButton }
        XCTAssertEqual(jobs.count, 2)
        for job in jobs {
            XCTAssertEqual(job.accessibilityValue, "collapsed")
            XCTAssertLessThanOrEqual(frameInWindow(job).height, 52)
        }
        XCTAssertNil(findView(id: "transcriptJobOutput", in: table))

        let second = try XCTUnwrap(jobs.first { $0.accessibilityLabel?.hasPrefix("ClientPhase") == true })
        tap(second)
        XCTAssertTrue(waitUntil(timeout: 5) { self.findView(id: "transcriptJobOutput", in: table) != nil })
        let secondExpanded = try XCTUnwrap(findViews(id: "liveJobToggle", in: table)
            .compactMap { $0 as? UIButton }
            .first { $0.accessibilityLabel?.hasPrefix("ClientPhase") == true })
        XCTAssertEqual(secondExpanded.accessibilityValue, "expanded")
        let output = try XCTUnwrap(findView(id: "transcriptJobOutput", in: table) as? UITextView)
        XCTAssertTrue((output.text ?? "").contains("bash offload run --help"))
        XCTAssertEqual(findViews(id: "liveJobTranscript", in: table).count, 1, "Only the open subagent offers its transcript")

        tap(try XCTUnwrap(findButton(id: "liveJobTranscript", in: table)))
        XCTAssertTrue(waitUntil(timeout: 10) {
            self.topPresentedViewController.map { self.findViews(id: "subagentTranscriptLine", in: $0.view).count >= 3 } ?? false
        }, "The live subagent row did not open its transcript")
        let transcript = try XCTUnwrap(topPresentedViewController)
        XCTAssertNotNil(findView(id: "subagentTranscript", in: transcript.view))
        XCTAssertTrue(triggerBarButton(id: "closeSubagentTranscript"))
        XCTAssertTrue(waitUntil(timeout: 5) { self.topPresentedViewController == nil })

        let call = try XCTUnwrap(scrollTable(table) {
            self.findViews(id: "toolHeader", in: table).compactMap { $0 as? UIControl }
                .first { $0.accessibilityLabel?.contains("scan-cache") == true }
        }, "The task call is missing")
        XCTAssertEqual(call.accessibilityHint, "Opens the subagent transcript")
        tap(call)
        XCTAssertTrue(waitUntil(timeout: 10) {
            self.topPresentedViewController.map { self.findViews(id: "subagentTranscriptLine", in: $0.view).count >= 3 } ?? false
        }, "The task call did not open its subagent's transcript")
        XCTAssertTrue(triggerBarButton(id: "closeSubagentTranscript"))
        XCTAssertTrue(waitUntil(timeout: 5) { self.topPresentedViewController == nil })

        tap(try XCTUnwrap(scrollTable(table) { self.findButton(id: "subagentsToggle", in: table) }))
        XCTAssertTrue(waitUntil(timeout: 5) {
            self.findViews(id: "liveJobToggle", in: table).isEmpty
                && self.findButton(id: "subagentsToggle", in: table)?.accessibilityValue == "collapsed"
        })
        XCTAssertNil(findView(id: "transcriptJobOutput", in: table))
    }
}
