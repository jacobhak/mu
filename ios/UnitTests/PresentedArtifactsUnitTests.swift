import UIKit
import XCTest
@testable import MuSpike

@MainActor
final class PresentedArtifactsUnitTests: SampleUnitTestCase {
    func testMarkdownDocumentArtifactRendersMarkdown() throws {
        let source = "# Caches\n\nStage 9 asks for\nruntime resolution.\n\n- **A cache cannot start itself.** See\n  `schedule.rs`.\n- Next\n"
        let viewer = ArtifactViewController(content: ArtifactContent(
            kind: .document, name: "plan.md", mimeType: "text/markdown", text: source, image: nil))
        viewer.loadViewIfNeeded()
        XCTAssertNotNil(findView(id: "artifactMarkdown", in: viewer.view))
        XCTAssertNil(findView(id: "artifactText", in: viewer.view))
        let shown = allViews(in: viewer.view).compactMap { ($0 as? UITextView)?.text }.joined(separator: "\n")
        XCTAssertTrue(shown.contains("Caches"), shown)
        XCTAssertTrue(shown.contains("Stage 9 asks for runtime resolution."), "soft line breaks join: \(shown)")
        XCTAssertTrue(shown.contains("A cache cannot start itself. See schedule.rs.\n"), "a list item continues on its indented line: \(shown)")
        for marker in ["# Caches", "**", "`schedule.rs`"] { XCTAssertFalse(shown.contains(marker), "\(marker) in \(shown)") }
    }

    func testPlainDocumentArtifactStaysVerbatim() throws {
        let viewer = ArtifactViewController(content: ArtifactContent(
            kind: .document, name: "log.txt", mimeType: "text/plain", text: "# not a heading", image: nil))
        viewer.loadViewIfNeeded()
        XCTAssertEqual((findView(id: "artifactText", in: viewer.view) as? UITextView)?.text, "# not a heading")
    }

    func testPresentedArtifactsAndNativeChartsStayVisibleOnReplay() throws {
        let (_, pane) = try openSampleAgent("release-docs")
        let table = try XCTUnwrap(findView(id: "transcript", in: pane.view) as? UITableView)
        pane.smokeCompose("render latency artifacts")
        let send = try XCTUnwrap(findButton(id: "send", in: pane.view))
        XCTAssertTrue(waitUntil(timeout: 10) { self.isVisibleAndEnabled(send) }, "Send button did not become enabled")
        tap(send)

        var landscapeButton: UIButton?
        var lastSeen: String = "none"
        XCTAssertTrue(waitUntil(timeout: 15) {
            if let hit = self.scrollTable(table, finding: {
                self.findViews(id: "presentedImage", in: table)
                    .compactMap { $0 as? UIButton }
                    .first { $0.accessibilityLabel == "Latency after caching" }
            }) {
                lastSeen = "found value=\(hit.accessibilityValue ?? "nil") bounds=\(hit.bounds)"
                if hit.accessibilityValue == "Thumbnail loaded" {
                    landscapeButton = hit
                    return true
                }
            } else {
                lastSeen = "not found rows=\(pane.smokeSnapshot?.rows.count ?? -1) presented=\(self.findViews(id: "presentedImage", in: table).map { $0.accessibilityLabel ?? "nil" })"
            }
            return false
        }, "Presented landscape thumbnail did not load (\(lastSeen))")

        let landscape = try XCTUnwrap(landscapeButton)
        XCTAssertGreaterThan(frameInWindow(landscape).width, frameInWindow(table).width - 64)
        tap(landscape)
        XCTAssertTrue(waitUntil(timeout: 5) { self.findView(id: "artifactImageView") != nil })
        XCTAssertNotNil(findBarButtonItem(id: "sharePresentedOriginal") ?? findView(id: "sharePresentedOriginal"))
        triggerBarButton(id: "closeArtifact")
        XCTAssertTrue(waitUntil(timeout: 5) { self.findView(id: "artifactImageView") == nil })

        // Scroll the horizontal gallery to page 1 so the portrait thumbnail intersects its viewport and loads.
        if let gallery = sequence(first: landscape as UIView, next: \.superview).compactMap({ $0 as? UIScrollView }).first(where: { $0 !== table }) {
            gallery.setContentOffset(CGPoint(x: gallery.bounds.width, y: 0), animated: false)
            gallery.layoutIfNeeded()
            gallery.delegate?.scrollViewDidScroll?(gallery)
            table.delegate?.scrollViewDidScroll?(table)
            pump(0.05)
        }
        XCTAssertTrue(waitUntil(timeout: 10) {
            guard let portrait = self.scrollTable(table, finding: {
                self.findViews(id: "presentedImage", in: table)
                    .compactMap { $0 as? UIButton }
                    .first { $0.accessibilityLabel == "Status panel" }
            }) else { return false }
            return portrait.accessibilityValue == "Thumbnail loaded"
        }, "Presented portrait thumbnail did not load")

        let toggle = try XCTUnwrap(scrollTable(table) { self.findButton(id: "togglePresentedReport", in: table) })
        tap(toggle)
        XCTAssertTrue(waitUntil(timeout: 5) {
            (self.scrollTable(table) { self.findButton(id: "togglePresentedReport", in: table) })?.accessibilityValue == "expanded"
        })

        var figureButton: UIButton?
        XCTAssertTrue(waitUntil(timeout: 10) {
            if let hit = self.scrollTable(table, finding: {
                self.findViews(id: "presentedImage", in: table)
                    .compactMap { $0 as? UIButton }
                    .first { $0.accessibilityLabel == "Six latency runs" }
            }), hit.accessibilityValue == "Thumbnail loaded" {
                figureButton = hit
                return true
            }
            return false
        }, "Inline report figure did not load")
        let figureFrame = frameInWindow(try XCTUnwrap(figureButton))
        let tableFrame = frameInWindow(table)
        XCTAssertGreaterThan(figureFrame.minX, tableFrame.minX)
        XCTAssertLessThan(figureFrame.maxX, tableFrame.maxX)

        let read = try XCTUnwrap(scrollTable(table) { self.findButton(id: "openPresentedReport", in: table) })
        tap(read)
        XCTAssertTrue(waitUntil(timeout: 5) { self.findView(id: "presentedReportReader") != nil })
        let report = try XCTUnwrap(findView(id: "presentedReportReader"))
        let paragraph = try XCTUnwrap(findTextView(containing: "The warm cache cut p95 latency", in: report))
        let reportFrame = frameInWindow(report)
        let paraFrame = frameInWindow(paragraph)
        XCTAssertGreaterThan(paraFrame.minX, reportFrame.minX)
        XCTAssertLessThan(paraFrame.maxX, reportFrame.maxX)
        XCTAssertTrue(waitUntil(timeout: 10) {
            self.findButton(id: "presentedImage", in: report)?.accessibilityValue == "Thumbnail loaded"
        })
        for tv in allViews(in: report).compactMap({ $0 as? UITextView }) {
            var hasLink = false
            tv.attributedText?.enumerateAttribute(.link, in: NSRange(location: 0, length: tv.attributedText.length)) { value, _, stop in
                if value != nil { hasLink = true; stop.pointee = true }
            }
            XCTAssertFalse(hasLink, "Report links must stay inert")
        }
        triggerBarButton(id: "closePresentedReport")
        XCTAssertTrue(waitUntil(timeout: 5) { self.findView(id: "presentedReportReader") == nil })

        let collapse = try XCTUnwrap(scrollTable(table) { self.findButton(id: "collapsePresentedReport", in: table) })
        tap(collapse)
        XCTAssertTrue(waitUntil(timeout: 5) { self.findButton(id: "openPresentedReport", in: table) == nil })

        for kind in ["spark", "bar", "time", "scatter", "line"] {
            let plot = scrollTable(table) {
                table.visibleCells.compactMap { $0 as? PresentedChartCell }.first { $0.smokeChartKind == kind }
            }
            XCTAssertNotNil(plot, "Missing presentedChart-\(kind)")
            if let plot {
                XCTAssertFalse(frameInWindow(plot).isEmpty, "Empty frame for presentedChart-\(kind)")
            }
        }

        let work = try XCTUnwrap(scrollTable(table) { self.findControl(labelContaining: "2 tool calls", in: table) })
        XCTAssertEqual(work.accessibilityValue, "collapsed")
        XCTAssertNil(findControl(labelContaining: "wc -l bench.log", in: table))

        // Background + foreground replay preserves charts and collapsed state.
        pane.smokeBackground()
        pump(0.1)
        pane.smokeForeground()
        XCTAssertTrue(waitUntil(timeout: 10) {
            guard let attach = self.findButton(id: "attach", in: pane.view) else { return false }
            return attach.isEnabled
        })
        XCTAssertNotNil(scrollTable(table) {
            table.visibleCells.compactMap { $0 as? PresentedChartCell }.first { $0.smokeChartKind == "line" }
        })
        let replayedWork = try XCTUnwrap(scrollTable(table) { self.findControl(labelContaining: "2 tool calls", in: table) })
        XCTAssertEqual(replayedWork.accessibilityValue, "collapsed")
        let replayedToggle = try XCTUnwrap(scrollTable(table) { self.findButton(id: "togglePresentedReport", in: table) })
        XCTAssertEqual(replayedToggle.accessibilityValue, "collapsed")
        if let gallery = sequence(first: replayedToggle as UIView, next: \.superview).compactMap({ $0 as? UIScrollView }).first(where: { $0 !== table }),
           gallery.bounds.width > 0 {
            let maxX = max(0, gallery.contentSize.width - gallery.bounds.width)
            gallery.setContentOffset(CGPoint(x: maxX, y: 0), animated: false)
            gallery.layoutIfNeeded()
            gallery.delegate?.scrollViewDidScroll?(gallery)
            table.delegate?.scrollViewDidScroll?(table)
            pump(0.05)
        }
        XCTAssertTrue(waitUntil(timeout: 10) {
            (self.scrollTable(table) { self.findButton(id: "presentedReportCover", in: table) })?.accessibilityValue == "Thumbnail loaded"
        })
    }
}
