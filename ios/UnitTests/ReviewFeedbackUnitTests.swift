import UIKit
import XCTest
@testable import MuSpike

@MainActor
final class ReviewFeedbackUnitTests: SampleUnitTestCase {
    func testUsageAndFilePreview() throws {
        let list = try openSampleWorkspace()
        triggerBarButton(id: "hostUsage")
        var usageController: InspectionUsageController?
        XCTAssertTrue(waitUntil(timeout: 10) {
            guard let vc = self.allViewControllers().compactMap({ $0 as? InspectionUsageController }).first,
                  vc.smokeRowLabels.contains("Account limits") else { return false }
            usageController = vc
            return true
        }, "Usage sheet did not load Account limits")

        let controller = try XCTUnwrap(usageController)
        let usage = try XCTUnwrap(findView(id: "inspectionUsage") as? UITableView)
        XCTAssertNil(findView(id: "inspectionLoading", in: usage))
        XCTAssertTrue(controller.smokeRowLabels.contains { $0.contains("Anthropic") && $0.contains("Max 20x") },
                      "Expected Anthropic · Max 20x in \(controller.smokeRowLabels)")
        let summary = try XCTUnwrap(controller.smokeSummary)
        let resetCount = summary.accounts.flatMap(\.limits).filter { $0.resetsAt != nil }.count
        XCTAssertGreaterThanOrEqual(resetCount, 3)
        let cellFrames = usage.visibleCells.map { frameInWindow($0) }.sorted { $0.minY < $1.minY }
        XCTAssertGreaterThanOrEqual(cellFrames.count, 2)
        for (above, below) in zip(cellFrames, cellFrames.dropFirst()) {
            XCTAssertLessThanOrEqual(above.maxY, below.minY + 1, "Usage rows should not overlap")
        }

        let usageTabs = try XCTUnwrap(findView(id: "usageTabs") as? UISegmentedControl)
        XCTAssertNil(findView(id: "usageRange"), "range picker should be hidden on Limits tab")

        selectSegment("Cost", in: usageTabs)
        XCTAssertTrue(waitUntil(timeout: 10) {
            controller.smokeRowLabels.contains("Estimated cost")
                && controller.smokeRowLabels.contains("Daily cost (USD) · UTC")
                && controller.smokeRowLabels.contains("By model")
                && self.findView(id: "usageRange") != nil
        })

        let usageRange = try XCTUnwrap(findView(id: "usageRange") as? UISegmentedControl)
        selectSegment("24h", in: usageRange)
        XCTAssertTrue(waitUntil(timeout: 10) {
            controller.smokeRowLabels.contains("Hourly cost (USD) · UTC")
        })

        selectSegment("Tokens", in: usageTabs)
        XCTAssertTrue(waitUntil(timeout: 10) {
            controller.smokeRowLabels.contains("Total tokens")
                && controller.smokeRowLabels.contains("Hourly tokens (millions) · UTC")
                && (controller.smokeSummary?.totalInput ?? 0) > 0
        })

        triggerBarButton(id: "closeUsage")
        XCTAssertTrue(waitUntil(timeout: 5) { self.findView(id: "inspectionUsage") == nil })

        list.openSample(id: "release-docs")
        var foundPane: SessionViewController?
        XCTAssertTrue(waitUntil(timeout: 15) {
            let workspace = self.nav.viewControllers.compactMap { $0 as? WorkspaceViewController }.last
            if let pane = workspace?.smokePane("release-docs"), let snap = pane.smokeSnapshot, snap.ready, !snap.rows.isEmpty {
                foundPane = pane
                return true
            }
            return false
        })
        let pane = try XCTUnwrap(foundPane)
        let review = try XCTUnwrap(pane.navigationItem.rightBarButtonItem?.customView?.findButton("review"))
        tap(review)

        XCTAssertTrue(waitUntil(timeout: 10) { self.findView(id: "inspectionSegments") is UISegmentedControl })
        let segments = try XCTUnwrap(findView(id: "inspectionSegments") as? UISegmentedControl)
        let segmentTitles = (0..<segments.numberOfSegments).compactMap { segments.titleForSegment(at: $0) }
        XCTAssertFalse(segmentTitles.contains("Usage"))
        selectSegment("Files", in: segments)

        XCTAssertTrue(waitUntil(timeout: 10) {
            guard let files = self.findView(id: "inspectionFiles") as? UITableView else { return false }
            return self.findLabel(text: "README.md", in: files) != nil
        })
        let files = try XCTUnwrap(findView(id: "inspectionFiles") as? UITableView)
        XCTAssertNil(findView(id: "inspectionLoading", in: files))
        let readmeLabel = try XCTUnwrap(findLabel(text: "README.md", in: files))
        var cellView: UIView? = readmeLabel
        while let current = cellView, !(current is UITableViewCell) { cellView = current.superview }
        let cell = try XCTUnwrap(cellView as? UITableViewCell)
        let indexPath = try XCTUnwrap(files.indexPath(for: cell))
        files.delegate?.tableView?(files, didSelectRowAt: indexPath)
        pump(0.05)

        XCTAssertTrue(waitUntil(timeout: 10) {
            guard let preview = self.findView(id: "inspectionFileText") as? UITextView else { return false }
            return preview.text.contains("RELEASING.md")
        })
        XCTAssertNil(findView(id: "inspectionFileLoading"))
    }

    private func selectSegment(_ title: String, in control: UISegmentedControl, file: StaticString = #filePath, line: UInt = #line) {
        for index in 0..<control.numberOfSegments where control.titleForSegment(at: index) == title {
            control.selectedSegmentIndex = index
            control.sendActions(for: .valueChanged)
            pump(0.05)
            return
        }
        XCTFail("Segment \(title) not found", file: file, line: line)
    }
}
