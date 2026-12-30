import UIKit
import XCTest
@testable import MuSpike

@MainActor
final class LayoutUnitTests: SampleUnitTestCase {
    func testArchiveOnAnotherClientWhileLiveAgentsStayUnchanged() throws {
        let list = try openSampleWorkspace()
        let stored = SessionRow(id: "stored", path: "/s/stored.jsonl", title: "Diagnose cooling controller",
                                cwd: "/brewery", modified: 1, group: .idle, live: false, action: nil, offer: nil)
        let liveID = try XCTUnwrap(list.smokeListed.first)
        let archived = SessionRow(id: liveID, path: "/s/live.jsonl", title: "Investigate production stall",
                                  cwd: "/brewery", modified: 2, group: .archived, live: true, action: nil, offer: nil)
        var members = Membership(active: [stored], liveArchived: [])
        list.readMembership = { _, done in done(.success(members)) }
        list.refreshControl?.sendActions(for: .valueChanged)
        XCTAssertTrue(waitUntil { list.smokeListed.contains(stored.id) })
        let watch = try XCTUnwrap(list.connectWatch())
        let before = list.smokeListed
        members = Membership(active: [], liveArchived: [archived])
        watch.refresh()
        XCTAssertTrue(waitUntil { list.smokeListed == before.filter { $0 != stored.id && $0 != liveID } },
                      "Archived sessions stayed in the active list")
        members = Membership(active: [stored], liveArchived: [])
        watch.refresh()
        XCTAssertTrue(waitUntil { list.smokeListed == before }, "Unarchived sessions did not return")
    }
    func testHostActionsLeaveRoomForTheListTitle() throws {
        let list = try openSampleWorkspace()
        checkHostActionsLayout(list: list)
        resizeWindow(width: 834, height: 1194)
        checkHostActionsLayout(list: list)
    }

    private func checkHostActionsLayout(list: AgentsViewController) {
        let toolbar = list.navigationController?.toolbar
        XCTAssertNotNil(toolbar)
        XCTAssertFalse(list.navigationController?.isToolbarHidden ?? true)
        let ids = ["hostUpdates", "agentsSettings", "newAgent"]
        let views = ids.compactMap { barButtonView(id: $0, in: toolbar) }
        XCTAssertEqual(views.count, ids.count, "Expected all host action items in toolbar")
        let listFrame = frameInWindow(list.tableView)
        assertRow(views, inside: window)
        for (id, view) in zip(ids, views) {
            XCTAssertGreaterThan(frameInWindow(view).midY, listFrame.midY, "\(id) competes with the navigation title")
        }
        let usage = barButtonView(id: "hostUsage", in: toolbar)
        XCTAssertNotNil(usage, "Usage must be reachable without opening a session")
        XCTAssertTrue(findBarButtonItem(id: "hostUsage")?.isEnabled ?? false)
    }

    func testPickerWithEveryModelHiddenStillOffersToRestoreThem() {
        let items = [
            PickerItem(id: "@default", title: "@default"),
            PickerItem(id: "a/one", title: "a/one", hidden: true),
            PickerItem(id: "a/two", title: "a/two", hidden: true),
        ]
        let picker = PickerViewController(title: "Model", noun: "models", items: items) { _ in }
        picker.loadViewIfNeeded()
        picker.onSetHidden = { _, _ in }
        picker.setItems(items)
        XCTAssertEqual(picker.tableView.numberOfRows(inSection: 0), 1)
        XCTAssertNotNil(picker.navigationItem.rightBarButtonItem)
        picker.toggleVisibilityEditor()
        XCTAssertEqual(picker.tableView.numberOfRows(inSection: 0), 2, "both hidden models, no roles")
    }

    func testToolDurationSharesItsHeader() throws {
        let (_, pane) = try openSampleAgent("history-audit")
        let table = try XCTUnwrap(findView(id: "transcript", in: pane.view) as? UITableView)
        let work = try XCTUnwrap(scrollTable(table) { self.findControl(id: "groupHeader", in: table) })
        tap(work)
        XCTAssertTrue(waitUntil(timeout: 10) {
            self.scrollTable(table) { self.findView(id: "toolElapsed", in: table) } != nil
        })
        let header = try XCTUnwrap(findControl(id: "toolHeader", in: table))
        let timer = try XCTUnwrap(findView(id: "toolElapsed", in: table))
        assertRow([header, timer], inside: table)
    }

    func testPreviewStaysInTheReadingColumn() throws {
        let (_, pane) = try openSampleAgent("history-audit")
        let table = try XCTUnwrap(findView(id: "transcript", in: pane.view) as? UITableView)
        checkPreviewColumn(table: table)
        resizeWindow(width: 834, height: 1194)
        checkPreviewColumn(table: table)
    }

    private func checkPreviewColumn(table: UITableView) {
        let preview = scrollTable(table) { self.findView(id: "historyPreview", in: table) }
        XCTAssertNotNil(preview, "historyPreview did not appear")
        guard let preview else { return }
        let column = frameInWindow(table)
        let previewFrame = frameInWindow(preview)
        let maxWidth = min(640, column.width - 32)
        XCTAssertLessThanOrEqual(previewFrame.width, maxWidth + 1)
        XCTAssertEqual(previewFrame.midX, column.midX, accuracy: 1)
    }

    func testWorkingControlsStayTogetherBelowTheDraft() throws {
        let (_, pane) = try openSampleAgent("orders-pagination")
        XCTAssertTrue(waitUntil(timeout: 10) {
            guard let stop = self.findButton(id: "interrupt", in: pane.view) else { return false }
            return self.isVisibleAndEnabled(stop)
        })
        let ids = ["model", "thinking", "contextUsage", "interrupt"]
        let controls = try ids.map { try XCTUnwrap(findButton(id: $0, in: pane.view), "Missing \($0)") }
        for control in controls {
            XCTAssertTrue(isVisibleAndEnabled(control), control.accessibilityIdentifier ?? "")
            XCTAssertGreaterThanOrEqual(frameInWindow(control).height, 44, control.accessibilityIdentifier ?? "")
        }
        let dock = try XCTUnwrap(findView(id: "sessionDock", in: pane.view))
        assertRow(controls, inside: dock)
        let stop = try XCTUnwrap(controls.last)
        let input = try XCTUnwrap(findView(id: "input", in: pane.view))
        XCTAssertGreaterThanOrEqual(frameInWindow(stop).minY, frameInWindow(input).maxY - 1)
    }

    func testAccessibleTextExpandsRows() throws {
        let list = try openSampleWorkspace(width: 834, height: 1194)
        func rowHeight(for category: UIContentSizeCategory) throws -> CGFloat {
            window.traitOverrides.preferredContentSizeCategory = category
            list.tableView.reloadData()
            window.setNeedsLayout()
            window.layoutIfNeeded()
            pump(0.05)
            let cell = try XCTUnwrap(findView(id: "agent-notes-sync", in: list.tableView))
            return frameInWindow(cell).height
        }
        let defaultHeight = try rowHeight(for: .large)
        let largeHeight = try rowHeight(for: .accessibilityLarge)
        XCTAssertGreaterThan(largeHeight, defaultHeight)
    }

    func testMarkdownTableWidthsFitContent() throws {
        func layoutCell(markdown: String, width: CGFloat, cell existing: TranscriptCell? = nil) -> (TranscriptCell, [MarkdownGrid], UITextView?) {
            let cell = existing ?? TranscriptCell(style: .default, reuseIdentifier: TranscriptCell.reuse)
            let row = Row(role: "assistant", text: markdown, tool: nil, images: [], startedMs: nil, durationMs: nil)
            cell.configure(row, clock: ElapsedClock())
            let fitted = cell.contentView.systemLayoutSizeFitting(
                CGSize(width: width, height: UIView.layoutFittingCompressedSize.height),
                withHorizontalFittingPriority: .required,
                verticalFittingPriority: .fittingSizeLevel
            )
            let height = ceil(fitted.height)
            cell.frame = CGRect(x: 0, y: 0, width: width, height: height)
            cell.contentView.frame = cell.bounds
            cell.setNeedsLayout()
            cell.layoutIfNeeded()
            func descendants(of view: UIView) -> [UIView] {
                view.subviews + view.subviews.flatMap(descendants)
            }
            let all = descendants(of: cell.contentView)
            let grids = all.compactMap { $0 as? MarkdownGrid }
            let prose = all.compactMap { $0 as? UITextView }.first { !($0.superview?.superview?.superview is MarkdownGrid) && !$0.isHidden }
            return (cell, grids, prose)
        }

        let narrowMarkdown = """
        The selective execution's timeline was:

        | Phase | Duration |
        |---|---:|
        | Parallel selective preload | 1.12 s |
        | Mount filesystem | 1.79 s |
        | Source synchronization | 0.07 s |
        | Launch to first Cargo activity | 1.85 s |
        | **Total** | **4.83 s** |

        There's still room for improvement.
        """
        let (narrowCell, narrowGrids, narrowProse) = layoutCell(markdown: narrowMarkdown, width: 1194)
        let narrow = try XCTUnwrap(narrowGrids.first)
        let narrowFrame = narrow.convert(narrow.bounds, to: narrowCell.contentView)
        let narrowProseView = try XCTUnwrap(narrowProse)
        let narrowProseFrame = narrowProseView.convert(narrowProseView.bounds, to: narrowCell.contentView)
        XCTAssertGreaterThan(narrowFrame.height, 120)
        XCTAssertLessThan(narrowFrame.width, TranscriptLayout.maxWidth - 100, "narrow table should not stretch to reading column or pane width")
        XCTAssertEqual(narrowFrame.width, narrow.preferredWidth, accuracy: 1)
        XCTAssertEqual(narrowFrame.minX, narrowProseFrame.minX, accuracy: 1, "narrow table should left-align with prose")
        XCTAssertLessThanOrEqual(narrow.contentSize.width, narrow.bounds.width + 1)

        let wideMarkdown = """
        Comparison across backends:

        | Backend | Cold Start | Warm Cache | Throughput | Memory Overhead |
        |---|---|---|---|---|
        | Local disk cache | 0.42 s | 0.08 s | 1.8 GB/s | 120 MB |
        | S3 lazy mount | 1.85 s | 0.31 s | 640 MB/s | 85 MB |
        | Selective preload | 1.12 s | 0.14 s | 1.2 GB/s | 96 MB |

        End of comparison.
        """
        let (wideCell, wideGrids, wideProse) = layoutCell(markdown: wideMarkdown, width: 1194)
        let wide = try XCTUnwrap(wideGrids.first)
        let wideFrame = wide.convert(wide.bounds, to: wideCell.contentView)
        let wideProseView = try XCTUnwrap(wideProse)
        let wideProseFrame = wideProseView.convert(wideProseView.bounds, to: wideCell.contentView)
        XCTAssertGreaterThan(wideFrame.height, 100)
        XCTAssertGreaterThan(wideFrame.width, TranscriptLayout.maxWidth, "wide table should expand beyond reading column for legibility")
        XCTAssertLessThan(wideFrame.width, wideCell.contentView.bounds.width - 2 * TranscriptLayout.margin - 40, "wide table should not stretch beyond its needed width")
        XCTAssertEqual(wideFrame.midX, wideCell.contentView.bounds.midX, accuracy: 1, "wide table should be centered")
        XCTAssertLessThanOrEqual(wideProseFrame.width, TranscriptLayout.maxWidth + 1)

        // On iPhone width, the wide table clamps to the viewport and scrolls horizontally.
        let (phoneCell, phoneGrids, _) = layoutCell(markdown: wideMarkdown, width: 393)
        let phoneWide = try XCTUnwrap(phoneGrids.first)
        let phoneFrame = phoneWide.convert(phoneWide.bounds, to: phoneCell.contentView)
        XCTAssertLessThanOrEqual(phoneFrame.width, 393 - 2 * TranscriptLayout.margin + 1)
        XCTAssertGreaterThan(phoneWide.contentSize.width, phoneWide.bounds.width + 1)

        // A single reply containing both a narrow table and a wide table keeps the narrow one left-aligned with prose.
        let mixedMarkdown = narrowMarkdown + "\n\n" + wideMarkdown
        let (mixedCell, mixedGrids, mixedProse) = layoutCell(markdown: mixedMarkdown, width: 1194)
        XCTAssertEqual(mixedGrids.count, 2)
        let mixedNarrowFrame = mixedGrids[0].convert(mixedGrids[0].bounds, to: mixedCell.contentView)
        let mixedWideFrame = mixedGrids[1].convert(mixedGrids[1].bounds, to: mixedCell.contentView)
        let mixedProseView = try XCTUnwrap(mixedProse)
        let mixedProseFrame = mixedProseView.convert(mixedProseView.bounds, to: mixedCell.contentView)
        XCTAssertEqual(mixedNarrowFrame.minX, mixedProseFrame.minX, accuracy: 1)
        XCTAssertLessThan(mixedNarrowFrame.width, TranscriptLayout.maxWidth - 100)
        XCTAssertGreaterThan(mixedWideFrame.width, TranscriptLayout.maxWidth)
        XCTAssertEqual(mixedWideFrame.midX, mixedCell.contentView.bounds.midX, accuracy: 1)

        // A 2-column table with a long description uses the 640 pt reading column without breaking out past it.
        let longDescMarkdown = """
        Flags:

        | Flag | Description |
        |---|---|
        | `--preload` | Prefetches the predicted startup byte ranges in parallel before mounting the remote filesystem so cold builds start immediately without waiting on serial fetches. |
        """
        let (descCell, descGrids, descProse) = layoutCell(markdown: longDescMarkdown, width: 1194)
        let desc = try XCTUnwrap(descGrids.first)
        let descFrame = desc.convert(desc.bounds, to: descCell.contentView)
        let descProseView = try XCTUnwrap(descProse)
        let descProseFrame = descProseView.convert(descProseView.bounds, to: descCell.contentView)
        XCTAssertGreaterThan(descFrame.height, 60)
        XCTAssertEqual(descFrame.width, TranscriptLayout.maxWidth, accuracy: 1)
        XCTAssertEqual(descFrame.minX, descProseFrame.minX, accuracy: 1)

        // Reusing a cell from a wide-column table for a tiny table must not retain old minimum-width constraints.
        let tinyMarkdown = """
        | K | V |
        |---|---|
        | a | 1 |
        """
        let (_, tinyGrids, _) = layoutCell(markdown: tinyMarkdown, width: 1194, cell: descCell)
        let tiny = try XCTUnwrap(tinyGrids.first)
        XCTAssertLessThan(tiny.preferredWidth, 160)
        XCTAssertLessThanOrEqual(tiny.contentSize.width, tiny.bounds.width + 1)
    }

    func testAgentSectionsAreCollapsibleAndPinWorkingAndArchivedToBottom() throws {
        // Sample workspace has waiting (Needs you), idle (Idle), running (Working), and Archived.
        // Use a tall iPad viewport so all sections fit with spare vertical space.
        let list = try openSampleWorkspace(width: 400, height: 1100)
        list.view.layoutIfNeeded()
        list.tableView.layoutIfNeeded()
        XCTAssertTrue(waitUntil(timeout: 2) {
            list.view.layoutIfNeeded()
            list.tableView.layoutIfNeeded()
            guard let recent = self.findButton(id: "recentSectionToggle", in: list.tableView) else { return false }
            let recentFrame = self.frameInWindow(recent)
            let tableFrame = self.frameInWindow(list.tableView)
            let visibleBottom = tableFrame.maxY - list.tableView.adjustedContentInset.bottom
            return recentFrame.maxY <= visibleBottom + 1 && visibleBottom - recentFrame.maxY < 80
        }, "Archived header did not pin inside the visible bottom")

        let needsYou = try XCTUnwrap(findButton(id: "agentSectionToggle-needsYou", in: list.tableView))
        let idle = try XCTUnwrap(findButton(id: "agentSectionToggle-idle", in: list.tableView))
        let working = try XCTUnwrap(findButton(id: "agentSectionToggle-working", in: list.tableView))
        let recent = try XCTUnwrap(findButton(id: "recentSectionToggle", in: list.tableView))

        let tableFrame = frameInWindow(list.tableView)
        let visibleTop = tableFrame.minY + list.tableView.adjustedContentInset.top
        let visibleBottom = tableFrame.maxY - list.tableView.adjustedContentInset.bottom

        // Top group flows from the top; bottom group (Working + Archived) is pinned to the bottom.
        XCTAssertLessThan(frameInWindow(needsYou).minY - visibleTop, 60, "Needs you should sit near the top")
        XCTAssertGreaterThan(frameInWindow(idle).minY, frameInWindow(needsYou).maxY)
        XCTAssertGreaterThan(frameInWindow(working).minY - frameInWindow(idle).maxY, 80, "Spare space should separate Idle from bottom-pinned Working")
        XCTAssertGreaterThan(frameInWindow(recent).minY, frameInWindow(working).maxY)
        XCTAssertLessThanOrEqual(frameInWindow(recent).maxY, visibleBottom + 1, "Archived must stay above the bottom toolbar")
        XCTAssertLessThan(visibleBottom - frameInWindow(recent).maxY, 80, "Archived should be pinned near the bottom")

        // Collapsing Working hides its rows; tapping again expands them.
        let workingSection = (0..<list.tableView.numberOfSections).first { section in
            list.tableView.headerView(forSection: section).flatMap { findButton(id: "agentSectionToggle-working", in: $0) } != nil
        }
        let sec = try XCTUnwrap(workingSection)
        let rowsBefore = list.tableView.numberOfRows(inSection: sec)
        XCTAssertGreaterThan(rowsBefore, 0)
        tap(working)
        XCTAssertEqual(list.tableView.numberOfRows(inSection: sec), 0, "Collapsing Working should hide its rows")
        tap(try XCTUnwrap(findButton(id: "agentSectionToggle-working", in: list.tableView)))
        XCTAssertEqual(list.tableView.numberOfRows(inSection: sec), rowsBefore, "Expanding Working should restore its rows")

        // Collapsing Needs you and Idle also works.
        tap(needsYou)
        XCTAssertEqual(list.tableView.numberOfRows(inSection: 0), 0, "Collapsing Needs you should hide its rows")
        tap(idle)
        XCTAssertEqual(list.tableView.numberOfRows(inSection: 1), 0, "Collapsing Idle should hide its rows")

        // When the Undo banner appears, bottom-pinned Archived stays clear above it so it remains tappable.
        let archivedRow = SessionRow(id: "done", path: "/s/done.jsonl", title: "Done session",
                                     cwd: "/brewery", modified: 1, group: .archived, live: false, action: nil, offer: nil)
        list.archived(archivedRow)
        let banner = try XCTUnwrap(findView(id: "undoBanner", in: list.tableView))
        XCTAssertTrue(waitUntil(timeout: 2) {
            list.view.layoutIfNeeded()
            list.tableView.layoutIfNeeded()
            guard !banner.isHidden, let recentBtn = self.findButton(id: "recentSectionToggle", in: list.tableView) else {
                return false
            }
            return self.frameInWindow(recentBtn).maxY <= self.frameInWindow(banner).minY + 1
        }, "Archived toggle must clear the visible Undo banner")
    }
}
