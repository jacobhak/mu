import UIKit
import XCTest
@testable import MuSpike

@MainActor
final class LayoutUnitTests: SampleUnitTestCase {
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
}
