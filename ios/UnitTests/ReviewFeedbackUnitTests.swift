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

    func testLinkedPRsWithMatchingNumbersKeepTheirRepositoriesWhenResized() throws {
        let badges = PrBadges()
        let row = PullRequestChip(badges: badges)
        let links = ["acme/api", "acme/web"].map { repo in
            PrLinkRow(repo: repo, number: 42, url: "https://github.com/\(repo)/pull/42")
        }
        row.update(links: links, running: false, client: nil, scope: "sample")
        row.frame = CGRect(origin: .zero, size: row.intrinsicContentSize)
        row.layoutIfNeeded()
        let buttons = row.subviews.compactMap { $0 as? UIButton }.filter { !$0.isHidden }.sorted { $0.frame.minX < $1.frame.minX }
        XCTAssertEqual(buttons.compactMap { $0.configuration?.title }, ["acme/api#42", "acme/web#42"])
        XCTAssertEqual(badges.visibleLinks, Array(links.reversed()))

        row.frame.size.width = 90
        row.layoutIfNeeded()
        let overflow = try XCTUnwrap(findButton(id: "sessionPrOverflow", in: row))
        XCTAssertFalse(overflow.isHidden)
        XCTAssertEqual(overflow.menu?.children.map(\.title), ["acme/web#42", "acme/api#42"])
        XCTAssertTrue(badges.visibleLinks.isEmpty)
    }

    func testPullRequestDescriptionRendersMarkdown() throws {
        let (_, pane) = try openSampleAgent("orders-pagination")
        var chip: UIButton?
        XCTAssertTrue(waitUntil(timeout: 10) {
            if let button = self.findButton(id: "sessionPrChip", in: pane.view), !button.isHidden {
                chip = button
                return true
            }
            return false
        }, "sessionPrChip did not appear for orders-pagination")
        tap(try XCTUnwrap(chip))

        var detailTable: UITableView?
        XCTAssertTrue(waitUntil(timeout: 10) {
            guard let table = self.findView(id: "pullRequestDetail") as? UITableView,
                  self.findView(id: "prBody", in: table) != nil else { return false }
            detailTable = table
            return true
        }, "pullRequestDetail did not load prBody")
        let detail = try XCTUnwrap(detailTable)

        let bodyCell = try XCTUnwrap(findView(id: "prBody", in: detail))
        let bodyView = try XCTUnwrap(allViews(in: bodyCell).compactMap { $0 as? UITextView }.first)
        let bodyText = bodyView.text ?? ""
        XCTAssertTrue(bodyText.contains("Summary"), bodyText)
        XCTAssertTrue(bodyText.contains("Cursor paging"), bodyText)
        XCTAssertTrue(bodyText.contains("let page = orders.list(cursor, limit)?;"), bodyText)
        XCTAssertFalse(bodyText.contains("## Summary"), bodyText)
        XCTAssertFalse(bodyText.contains("**Cursor paging**"), bodyText)
        XCTAssertFalse(bodyText.contains("```rust"), bodyText)

        let sections = detail.numberOfSections
        var commentIndexPath: IndexPath?
        outer: for section in 0..<sections {
            for row in 0..<detail.numberOfRows(inSection: section) {
                let path = IndexPath(row: row, section: section)
                if let cell = detail.dataSource?.tableView(detail, cellForRowAt: path),
                   cell.accessibilityIdentifier == "prComment-IC_1" {
                    commentIndexPath = path
                    break outer
                }
            }
        }
        let targetPath = try XCTUnwrap(commentIndexPath, "prComment-IC_1 row not found in pullRequestDetail")
        detail.scrollToRow(at: targetPath, at: .middle, animated: false)
        detail.layoutIfNeeded()
        pump(0.05)

        let commentCell = try XCTUnwrap(detail.cellForRow(at: targetPath))
        let commentView = try XCTUnwrap(allViews(in: commentCell).compactMap { $0 as? UITextView }.first)
        let commentText = commentView.text ?? ""
        XCTAssertTrue(commentText.contains("(created_at, id)"), commentText)
        XCTAssertFalse(commentText.contains("`(created_at, id)`"), commentText)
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
