import UIKit

extension AgentsViewController {
    func show(in navigation: UINavigationController?, animated: Bool) {
        let root: UIViewController = UIDevice.current.userInterfaceIdiom == .pad ? TabletWorkspace(self) : self
        navigation?.pushViewController(root, animated: animated)
    }
}

/// UIKit can retain a popped controller's view until the end of the transition. Only the shell goes on the stack.
private final class CompactConversation: UIViewController {
    override func viewWillAppear(_ animated: Bool) {
        super.viewWillAppear(animated)
        navigationController?.setNavigationBarHidden(true, animated: animated)
    }

    override func viewWillDisappear(_ animated: Bool) {
        super.viewWillDisappear(animated)
        if isMovingFromParent { navigationController?.setNavigationBarHidden(false, animated: animated) }
    }

    override func didMove(toParent parent: UIViewController?) {
        super.didMove(toParent: parent)
        if parent == nil, let detail = children.first as? WorkspaceViewController {
            detail.tablet?.clearDetail()
        }
    }
}

final class TabletWorkspace: UIViewController {
    let agents: AgentsViewController
    private let sidebar: UINavigationController
    private let divider = UIView()
    private let placeholder = UILabel.themed()
    private(set) var detail: WorkspaceViewController?
    private var collapsed = false
    private var restorePending = true
    private var appeared = false
    private(set) var relocating = false

    init(_ agents: AgentsViewController) {
        self.agents = agents
        sidebar = UINavigationController(rootViewController: agents)
        super.init(nibName: nil, bundle: nil)
        agents.tablet = self
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .themeBackground
        addChild(sidebar)
        view.addSubview(sidebar.view)
        sidebar.didMove(toParent: self)
        divider.backgroundColor = .themeSeparator
        divider.accessibilityIdentifier = "sidebarDivider"
        view.addSubview(divider)
        placeholder.backgroundColor = .themeBackground
        placeholder.text = "Select an agent"
        placeholder.font = MobileStyle.heading
        placeholder.adjustsFontForContentSizeCategory = true
        placeholder.numberOfLines = 0
        placeholder.textAlignment = .center
        placeholder.textColor = .themeSecondaryLabel
        view.addSubview(placeholder)
    }

    override func viewWillAppear(_ animated: Bool) {
        super.viewWillAppear(animated)
        navigationController?.setNavigationBarHidden(true, animated: animated)
    }

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        appeared = true
        restoreIfWide()
    }

    override func viewWillDisappear(_ animated: Bool) {
        super.viewWillDisappear(animated)
        if isMovingFromParent { navigationController?.setNavigationBarHidden(false, animated: animated) }
    }

    override func didMove(toParent parent: UIViewController?) {
        super.didMove(toParent: parent)
        if parent == nil {
            appeared = false
            clearDetail()
            agents.stopWatch()
        }
    }

    var wide: Bool { traitCollection.horizontalSizeClass == .regular && view.bounds.width >= 760 }
    private var sidebarWidth: CGFloat { min(390, max(320, floor(view.bounds.width * 0.32))) }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        if appeared, restorePending, wide { restoreIfWide() }
        if let detail, !relocating, (detail.parent is CompactConversation) == wide {
            relocating = true
            detach(detail)
            if wide { sidebar.popViewController(animated: false) }
            install(detail, animated: false)
            relocating = false
        }
        let width = wide ? (collapsed && detail != nil ? 0 : sidebarWidth) : view.bounds.width
        sidebar.view.isHidden = width == 0
        if width > 0 { sidebar.view.frame = CGRect(x: 0, y: 0, width: width, height: view.bounds.height) }
        divider.isHidden = !wide || width == 0
        if !divider.isHidden { divider.frame = CGRect(x: width, y: 0, width: 1, height: view.bounds.height) }
        placeholder.isHidden = !wide || detail != nil
        let leading = min(view.bounds.width, width > 0 ? width + 1 : 0)
        let content = view.bounds.inset(by: UIEdgeInsets(top: 0, left: leading, bottom: 0, right: 0))
        if !placeholder.isHidden { placeholder.frame = content }
        if detail?.parent === self { detail?.view.frame = content }
    }

    func restoreIfWide() {
        restorePending = !wide
        if wide, detail == nil { agents.restoreSelection() }
    }

    func showDetail(_ workspace: WorkspaceViewController) {
        loadViewIfNeeded()
        restorePending = false
        detail = workspace
        workspace.tablet = self
        install(workspace, animated: true)
    }

    private func install(_ workspace: WorkspaceViewController, animated: Bool) {
        let host: UIViewController = wide ? self : CompactConversation()
        host.addChild(workspace)
        workspace.view.frame = host.view.bounds
        workspace.view.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        host.view.addSubview(workspace.view)
        workspace.didMove(toParent: host)
        if host !== self { sidebar.pushViewController(host, animated: animated) }
        view.setNeedsLayout()
    }

    private func detach(_ workspace: WorkspaceViewController) {
        workspace.willMove(toParent: nil)
        workspace.view.removeFromSuperview()
        workspace.removeFromParent()
    }

    func clearDetail() {
        guard let detail else { return }
        let pop = sidebar.topViewController === detail.parent
        detach(detail)
        if pop { sidebar.popViewController(animated: false) }
    }

    func detailRemoved() {
        detail = nil
        collapsed = false
        agents.select(nil)
        view.setNeedsLayout()
    }

    func showSidebar() {
        collapsed = false
        view.setNeedsLayout()
    }
    func toggleSidebar() {
        if wide {
            collapsed.toggle()
            view.setNeedsLayout()
        } else {
            sidebar.popViewController(animated: true)
        }
    }

    func prepareComparison() {
        if view.bounds.width - sidebarWidth - 1 < WorkspaceViewController.comparisonWidth {
            collapsed = true
            view.setNeedsLayout()
        }
    }
}
