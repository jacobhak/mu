import UIKit
import XCTest
@testable import MuSpike

@MainActor
class SampleUnitTestCase: XCTestCase {
    var window: UIWindow!
    var nav: UINavigationController!

    override func setUp() {
        super.setUp()
        continueAfterFailure = false
        AppModel.shared.leaveSample()
        UserDefaults.standard.removeObject(forKey: "MuSampleAgent")
        UserDefaults.standard.removeObject(forKey: "MuSampleSmoke")
        UserDefaults.standard.removeObject(forKey: "mu.device.foldDepth")
        let scene = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first!
        window = UIWindow(windowScene: scene)
        window.frame = CGRect(x: 0, y: 0, width: 393, height: 852)
        ThemeAppearance.install()
        ThemeAppearance.apply(to: window)
    }

    override func tearDown() {
        if let presented = nav?.presentedViewController {
            presented.dismiss(animated: false)
            pump(0.01)
        }
        window?.rootViewController = nil
        window?.isHidden = true
        window = nil
        nav = nil
        AppModel.shared.leaveSample()
        pump(0.01)
        super.tearDown()
    }

    func resizeWindow(width: CGFloat, height: CGFloat) {
        window.frame = CGRect(x: 0, y: 0, width: width, height: height)
        window.setNeedsLayout()
        window.layoutIfNeeded()
        pump(0.01)
    }

    func pump(_ seconds: TimeInterval = 0.01) {
        RunLoop.main.run(until: Date(timeIntervalSinceNow: seconds))
    }

    @discardableResult
    func waitUntil(timeout: TimeInterval = 10, _ condition: () -> Bool) -> Bool {
        let deadline = Date().addingTimeInterval(timeout)
        while Date() < deadline {
            window?.layoutIfNeeded()
            if condition() { return true }
            pump(0.005)
        }
        window?.layoutIfNeeded()
        return condition()
    }

    func openSampleWorkspace(width: CGFloat = 393, height: CGFloat = 852) throws -> AgentsViewController {
        window.frame = CGRect(x: 0, y: 0, width: width, height: height)
        var outcome: Result<Overview, Error>?
        AppModel.shared.startSample { outcome = $0 }
        XCTAssertTrue(waitUntil(timeout: 10) { outcome != nil }, "Sample workspace failed to start")
        let overview = try XCTUnwrap(outcome).get()
        let list = AgentsViewController(agents: overview.agents, scope: "sample")
        nav = UINavigationController(rootViewController: list)
        window.rootViewController = nav
        window.makeKeyAndVisible()
        window.layoutIfNeeded()
        XCTAssertTrue(waitUntil(timeout: 10) { !list.smokeListed.isEmpty }, "Sample agents did not load")
        pump(0.01)
        return list
    }

    func openSampleAgent(_ id: String, width: CGFloat = 393, height: CGFloat = 852) throws -> (AgentsViewController, SessionViewController) {
        let list = try openSampleWorkspace(width: width, height: height)
        list.openSample(id: id)
        var found: SessionViewController?
        XCTAssertTrue(waitUntil(timeout: 15) {
            let workspace = self.nav.viewControllers.compactMap { $0 as? WorkspaceViewController }.last
            if let pane = workspace?.smokePane(id), let snap = pane.smokeSnapshot, snap.ready,
               !snap.rows.isEmpty || !snap.jobDetails.isEmpty {
                found = pane
                return true
            }
            return false
        }, "Sample agent \(id) did not become ready")
        let pane = try XCTUnwrap(found)
        window.layoutIfNeeded()
        pump(0.01)
        return (list, pane)
    }

    var activeRootViews: [UIView] {
        var roots: [UIView] = []
        if let top = topPresentedViewController?.view { roots.append(top) }
        if let root = window { roots.append(root) }
        return roots
    }

    var topPresentedViewController: UIViewController? {
        var current = nav?.presentedViewController
        while let next = current?.presentedViewController { current = next }
        return current
    }

    func allViews(in root: UIView? = nil) -> [UIView] {
        let start = root.map { [$0] } ?? activeRootViews
        var result: [UIView] = []
        var stack = start
        while let view = stack.popLast() {
            if view.isHidden || view.alpha < 0.01 { continue }
            result.append(view)
            stack.append(contentsOf: view.subviews.reversed())
        }
        return result
    }

    func findView(id: String, in root: UIView? = nil) -> UIView? {
        allViews(in: root).first { $0.accessibilityIdentifier == id }
    }

    func findViews(id: String, in root: UIView? = nil) -> [UIView] {
        allViews(in: root).filter { $0.accessibilityIdentifier == id }
    }

    func findButton(id: String, in root: UIView? = nil) -> UIButton? {
        allViews(in: root).compactMap { $0 as? UIButton }.first { $0.accessibilityIdentifier == id }
    }

    func findControl(id: String, in root: UIView? = nil) -> UIControl? {
        allViews(in: root).compactMap { $0 as? UIControl }.first { $0.accessibilityIdentifier == id }
    }

    func findControl(labelContaining text: String, in root: UIView? = nil) -> UIControl? {
        allViews(in: root).compactMap { $0 as? UIControl }.first { control in
            if control.accessibilityLabel?.contains(text) == true { return true }
            if let button = control as? UIButton {
                return (button.currentTitle?.contains(text) == true)
                    || (button.configuration?.title?.contains(text) == true)
            }
            return false
        }
    }

    func findLabel(text: String, in root: UIView? = nil) -> UILabel? {
        allViews(in: root).compactMap { $0 as? UILabel }.first {
            $0.text == text || $0.accessibilityLabel == text
        }
    }

    func findLabel(containing text: String, in root: UIView? = nil) -> UILabel? {
        allViews(in: root).compactMap { $0 as? UILabel }.first {
            ($0.text?.contains(text) == true) || ($0.accessibilityLabel?.contains(text) == true)
        }
    }

    func findTextView(containing text: String, in root: UIView? = nil) -> UITextView? {
        allViews(in: root).compactMap { $0 as? UITextView }.first {
            $0.text.contains(text) || ($0.accessibilityValue?.contains(text) == true)
        }
    }

    func waitForTransitions(timeout: TimeInterval = 5) {
        waitUntil(timeout: timeout) {
            self.allViewControllers().allSatisfy { $0.transitionCoordinator == nil }
        }
    }

    func tap(_ control: UIControl, file: StaticString = #filePath, line: UInt = #line) {
        waitForTransitions()
        XCTAssertTrue(control.isEnabled && !control.isHidden, "Control \(control.accessibilityIdentifier ?? String(describing: type(of: control))) is not enabled/visible", file: file, line: line)
        control.sendActions(for: .touchUpInside)
        pump(0.01)
        waitForTransitions()
    }

    func allAccessibilityElements(in root: UIView? = nil) -> [NSObject] {
        var result: [NSObject] = []
        var visited = Set<ObjectIdentifier>()
        func walk(_ element: Any) {
            guard let obj = element as? NSObject else { return }
            let oid = ObjectIdentifier(obj)
            guard visited.insert(oid).inserted else { return }
            if let view = obj as? UIView {
                if view.isHidden || view.alpha < 0.01 { return }
            }
            result.append(obj)
            if let children = obj.accessibilityElements {
                for child in children { walk(child) }
            } else {
                let count = obj.accessibilityElementCount()
                if count != NSNotFound && count > 0 {
                    for index in 0..<count {
                        if let child = obj.accessibilityElement(at: index) { walk(child) }
                    }
                }
            }
            if let view = obj as? UIView {
                for subview in view.subviews { walk(subview) }
            }
        }
        let start = root.map { [$0] } ?? activeRootViews
        for rootView in start { walk(rootView) }
        return result
    }

    func findAccessibleText(_ text: String, in root: UIView? = nil) -> NSObject? {
        allAccessibilityElements(in: root).first { obj in
            if let label = obj as? UILabel, label.text == text { return true }
            if obj.accessibilityLabel == text { return true }
            return false
        }
    }

    func barButtonView(id: String, in container: UIView? = nil) -> UIView? {
        if let found = findView(id: id, in: container) { return found }
        if let item = findBarButtonItem(id: id), let view = item.value(forKey: "view") as? UIView {
            return view
        }
        return nil
    }

    func allViewControllers() -> [UIViewController] {
        var result: [UIViewController] = []
        var stack: [UIViewController] = []
        if let root = window?.rootViewController { stack.append(root) }
        while let vc = stack.popLast() {
            result.append(vc)
            stack.append(contentsOf: vc.children)
            if let presented = vc.presentedViewController, !result.contains(where: { $0 === presented }) {
                stack.append(presented)
            }
        }
        return result
    }

    func findBarButtonItem(id: String) -> UIBarButtonItem? {
        for vc in allViewControllers().reversed() {
            let items = (vc.toolbarItems ?? [])
                + (vc.navigationItem.leftBarButtonItems ?? [])
                + (vc.navigationItem.rightBarButtonItems ?? [])
            if let match = items.first(where: { $0.accessibilityIdentifier == id }) {
                return match
            }
        }
        return nil
    }

    @discardableResult
    func triggerBarButton(id: String, file: StaticString = #filePath, line: UInt = #line) -> Bool {
        waitForTransitions()
        if let item = findBarButtonItem(id: id) {
            XCTAssertTrue(item.isEnabled, "Bar button \(id) is disabled", file: file, line: line)
            if let action = item.primaryAction {
                let proxy = UIButton(type: .system)
                proxy.addAction(action, for: .touchUpInside)
                proxy.sendActions(for: .touchUpInside)
                pump(0.05)
                waitForTransitions()
                return true
            }
            if let sel = item.action {
                UIApplication.shared.sendAction(sel, to: item.target, from: item, for: nil)
                pump(0.05)
                waitForTransitions()
                return true
            }
        }
        if let control = findControl(id: id) {
            tap(control)
            return true
        }
        XCTFail("Bar button \(id) not found", file: file, line: line)
        return false
    }

    func frameInWindow(_ view: UIView) -> CGRect {
        view.convert(view.bounds, to: window)
    }

    func isVisibleAndEnabled(_ control: UIControl) -> Bool {
        guard control.isEnabled, !control.isHidden, control.alpha >= 0.01, control.window != nil else { return false }
        let frame = frameInWindow(control)
        return !frame.isEmpty && frame.intersects(window.bounds)
    }

    func assertRow(_ views: [UIView], inside container: UIView, file: StaticString = #filePath, line: UInt = #line) {
        let bounds = frameInWindow(container)
        var occupied: [CGRect] = []
        for view in views {
            let frame = frameInWindow(view)
            let description = "\(view.accessibilityIdentifier ?? String(describing: type(of: view))) \(frame) in \(bounds) beside \(occupied)"
            XCTAssertFalse(frame.isEmpty, description, file: file, line: line)
            XCTAssertTrue(bounds.insetBy(dx: -1, dy: -1).contains(frame), description, file: file, line: line)
            for previous in occupied {
                XCTAssertLessThan(abs(previous.midY - frame.midY), min(previous.height, frame.height) / 2, description, file: file, line: line)
                XCTAssertFalse(previous.insetBy(dx: 1, dy: 1).intersects(frame), description, file: file, line: line)
            }
            occupied.append(frame)
        }
    }

    /// Scrolls through a UITableView's rows until `match` finds a materialized view inside the visible viewport.
    func scrollTable<T: UIView>(_ table: UITableView, finding match: () -> T?) -> T? {
        func isVisible(_ view: UIView) -> Bool {
            let visible = table.bounds.inset(by: table.adjustedContentInset)
            return !view.bounds.isEmpty && view.convert(view.bounds, to: table).intersects(visible)
        }
        table.layoutIfNeeded()
        table.delegate?.scrollViewDidScroll?(table)
        if let hit = match(), isVisible(hit) { return hit }
        for section in 0..<table.numberOfSections {
            let rows = table.numberOfRows(inSection: section)
            for row in 0..<rows {
                table.scrollToRow(at: IndexPath(row: row, section: section), at: .middle, animated: false)
                table.layoutIfNeeded()
                table.delegate?.scrollViewDidScroll?(table)
                pump(0.01)
                if let hit = match() {
                    if !isVisible(hit) {
                        let target = hit.convert(hit.bounds, to: table)
                        let visibleHeight = table.bounds.inset(by: table.adjustedContentInset).height
                        let y = max(-table.adjustedContentInset.top, target.midY - visibleHeight / 2)
                        table.setContentOffset(CGPoint(x: 0, y: y), animated: false)
                        table.layoutIfNeeded()
                        table.delegate?.scrollViewDidScroll?(table)
                        pump(0.01)
                    }
                    return hit
                }
            }
        }
        return nil
    }
}
