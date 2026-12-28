import UIKit

enum SessionNativeAlias: String, CaseIterable {
    case new, agents, copy, jobs, usage, image, resume, roles, modelset, web, login, logout, memory, dependencies, mcp, settings
    case plans, deliver, schedule, message, skills, plugins, context, upload, open, move, archive, unarchive

    /// Matches native controls without intercepting `/context limit`, which goes to the agent.
    init?(line: String) {
        guard let name = slashName(line: line), let alias = Self(rawValue: name) else { return nil }
        let words = line.split(whereSeparator: \.isWhitespace)
        if alias == .context, words.count > 1, words[1] == "limit" { return nil }
        self = alias
    }
}

enum InspectionTab: Int {
    case changes, files, jobs
}


private let sideBySideWidth: CGFloat = 700

private func canShowInspectionBeside(_ host: SessionViewController) -> Bool {
    host.traitCollection.horizontalSizeClass == .regular && host.view.bounds.width >= sideBySideWidth
}

func showInspection(from: SessionViewController, agent: Agent, model: SessionModel, tab: Int = 0) {
    showNativeInspection(InspectionTab(rawValue: tab) ?? .changes, from: from, agent: agent, model: model)
}

func showNativeInspection(_ tab: InspectionTab, from: UIViewController, agent: Agent, model: SessionModel) {
    from.view.endEditing(true)
    guard let host = from as? SessionViewController else {
        let content = InspectionViewController(agent: agent, model: model, tab: tab, feedback: nil)
        presentInspection(content, from: from)
        return
    }
    let content = InspectionViewController(agent: agent, model: model, tab: tab) { [weak host] text in
        guard let host else { return }
        host.addFeedback(text)
        if let panel = host.children.compactMap({ $0 as? InspectionPanel }).first, panel.isOverlay {
            panel.close()
        }
        // On a phone the session sits inside a workspace controller that is the one on the stack.
        var owner: UIViewController = host
        while let up = owner.parent, up !== host.navigationController { owner = up }
        if let nav = host.navigationController, nav.topViewController !== owner, nav.viewControllers.contains(owner) {
            nav.popToViewController(owner, animated: true)
        }
    }
    if let existing = host.children.compactMap({ $0 as? InspectionPanel }).first {
        existing.show(content)
    } else if host.traitCollection.userInterfaceIdiom == .pad {
        InspectionPanel(content: content).install(in: host)
    } else {
        presentInspection(content, from: host)
    }
}

func showUsage(from presenter: UIViewController, model: SessionModel? = nil) {
    let usage = InspectionUsageController(model: model)
    usage.navigationItem.leftBarButtonItem = UIBarButtonItem(systemItem: .close, primaryAction: UIAction { [weak usage] _ in
        usage?.dismiss(animated: true)
    })
    usage.navigationItem.leftBarButtonItem?.accessibilityIdentifier = "closeUsage"
    presentSheet(usage, from: presenter)
    if presenter.view.window?.traitCollection.horizontalSizeClass == .regular {
        usage.navigationController?.preferredContentSize = CGSize(width: 760, height: 780)
    }
}

private func presentInspection(_ content: InspectionViewController, from presenter: UIViewController) {

    if let nav = presenter.navigationController {
        nav.pushViewController(content, animated: true)
    } else {
        content.navigationItem.rightBarButtonItem = UIBarButtonItem(title: "Close", primaryAction: UIAction { [weak content] _ in
            content?.dismiss(animated: true)
        })
        content.navigationItem.rightBarButtonItem?.accessibilityIdentifier = "closeInspection"
        presenter.present(UINavigationController(rootViewController: content), animated: true)
    }
}

func inspectionCodeFont() -> UIFont { MobileStyle.code }

func inspectionMessage(_ error: Error) -> String {
    if case MobileError.Failed(let message) = error { return message }
    return error.localizedDescription
}

func inspectionLoad<T>(_ work: @escaping (MobileClient) throws -> T, done: @escaping (Result<T, Error>) -> Void) {
    let model = AppModel.shared
    guard let client = model.client else {
        done(.failure(MobileError.Failed(message: "Not connected")))
        return
    }
    DispatchQueue.global(qos: .userInitiated).async {
        let result = Result { try work(client) }
        DispatchQueue.main.async { done(result) }
    }
}

/// A table that shows a loading, empty or failed state in place of rows and retries on request.
class InspectionTableController: ThemedTableViewController {
    private let statusLabel = UILabel.themed()
    private let spinner = UIActivityIndicatorView(style: .medium)
    private let retryButton = UIButton(type: .system)
    private var loading = false

    /// Reload the content; called on first appearance and by Retry.
    func reload() {}

    override func viewDidLoad() {
        super.viewDidLoad()
        statusLabel.font = MobileStyle.body
        statusLabel.adjustsFontForContentSizeCategory = true
        statusLabel.textColor = .themeSecondaryLabel
        statusLabel.numberOfLines = 0
        statusLabel.textAlignment = .center
        retryButton.setTitle("Retry", for: .normal)
        retryButton.titleLabel?.font = MobileStyle.emphasis
        retryButton.titleLabel?.adjustsFontForContentSizeCategory = true
        retryButton.addAction(UIAction { [weak self] _ in self?.reload() }, for: .touchUpInside)
        retryButton.accessibilityIdentifier = "inspectionRetry"
        let retryHeight = retryButton.heightAnchor.constraint(greaterThanOrEqualToConstant: 48)
        retryHeight.priority = .defaultHigh
        retryHeight.isActive = true
        spinner.hidesWhenStopped = true
        spinner.isAccessibilityElement = true
        spinner.accessibilityLabel = "Loading inspection"
        spinner.accessibilityIdentifier = "inspectionLoading"
        let stack = UIStackView(arrangedSubviews: [statusLabel, retryButton])
        stack.axis = .vertical
        stack.spacing = 12
        stack.directionalLayoutMargins = .init(top: 0, leading: 20, bottom: 0, trailing: 20)
        stack.isLayoutMarginsRelativeArrangement = true
        let background = UIView()
        stack.translatesAutoresizingMaskIntoConstraints = false
        spinner.translatesAutoresizingMaskIntoConstraints = false
        background.addSubview(stack)
        background.addSubview(spinner)
        NSLayoutConstraint.activate([
            stack.centerYAnchor.constraint(equalTo: background.centerYAnchor, constant: -40),
            stack.leadingAnchor.constraint(equalTo: background.leadingAnchor),
            stack.trailingAnchor.constraint(equalTo: background.trailingAnchor),
            spinner.centerXAnchor.constraint(equalTo: background.centerXAnchor),
            spinner.bottomAnchor.constraint(equalTo: stack.topAnchor, constant: -8),
        ])
        tableView.backgroundView = background
        tableView.cellLayoutMarginsFollowReadableWidth = false
        tableView.rowHeight = UITableView.automaticDimension
        tableView.estimatedRowHeight = 56
        registerForTraitChanges([UITraitPreferredContentSizeCategory.self]) { (controller: InspectionTableController, _) in
            controller.tableView.reloadData()
        }
        showStatus(nil)
        reload()
    }

    func beginLoad(keepingContent: Bool = false) -> Bool {
        guard !loading else { return false }
        loading = true
        retryButton.isEnabled = false
        if let refresh = tableView.refreshControl, refresh.isRefreshing {
            refresh.accessibilityLabel = "Refreshing inspection"
            refresh.isAccessibilityElement = true
        } else if !keepingContent {
            spinner.startAnimating()
            updateBackground()
        }
        return true
    }

    func endLoad() {
        loading = false
        spinner.stopAnimating()
        tableView.refreshControl?.endRefreshing()
        tableView.refreshControl?.isAccessibilityElement = false
        retryButton.isEnabled = true
        updateBackground()
    }

    func showStatus(_ text: String?, retry: Bool = false) {
        statusLabel.text = text
        statusLabel.isHidden = text == nil
        retryButton.isHidden = !retry
        updateBackground()
    }

    private func updateBackground() {
        tableView.backgroundView?.isHidden = !spinner.isAnimating && statusLabel.isHidden
    }

    func showFailure(_ message: String, keepingContent: Bool = false) {
        if !keepingContent {
            showStatus(message, retry: true)
        } else if view.window != nil {
            let alert = UIAlertController(title: "Could not refresh", message: message, preferredStyle: .alert)
            alert.addAction(UIAlertAction(title: "OK", style: .default))
            present(alert, animated: true)
        }
    }
}

/// Every inspector tab reads through the session's own client.
final class InspectionViewController: UIViewController {
    private static var tabs: [String] { DeviceShortcut.inspectorTabs.map(\.title) }
    private let agent: Agent
    private let model: SessionModel
    private let initialTab: InspectionTab
    private let feedback: ((String) -> Void)?
    private let segments = UISegmentedControl(items: InspectionViewController.tabs)
    private lazy var segmentsHeight = segments.heightAnchor.constraint(greaterThanOrEqualToConstant: 48)
    private let contentView = UIView()
    private var current: UIViewController?
    private var selectedTab: InspectionTab?

    init(agent: Agent, model: SessionModel, tab: InspectionTab, feedback: ((String) -> Void)?) {
        self.agent = agent
        self.model = model
        self.initialTab = tab
        self.feedback = feedback
        super.init(nibName: nil, bundle: nil)
        title = agent.title.isEmpty ? agent.id : agent.title
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .themeBackground
        segments.selectedSegmentIndex = initialTab.rawValue
        segments.accessibilityIdentifier = "inspectionSegments"
        segments.addAction(UIAction { [weak self] _ in
            guard let self, let tab = InspectionTab(rawValue: segments.selectedSegmentIndex) else { return }
            select(tab)
        }, for: .valueChanged)
        navigationItem.largeTitleDisplayMode = .never
        let tabs = UIScrollView()
        tabs.showsHorizontalScrollIndicator = false
        let divider = UIView()
        divider.backgroundColor = .themeSeparator
        for child in [tabs, divider, contentView] {
            child.translatesAutoresizingMaskIntoConstraints = false
            view.addSubview(child)
        }
        segments.translatesAutoresizingMaskIntoConstraints = false
        tabs.addSubview(segments)
        let guide = view.safeAreaLayoutGuide
        NSLayoutConstraint.activate([
            tabs.topAnchor.constraint(equalTo: guide.topAnchor),
            tabs.leadingAnchor.constraint(equalTo: guide.leadingAnchor),
            tabs.trailingAnchor.constraint(equalTo: guide.trailingAnchor),
            segments.topAnchor.constraint(equalTo: tabs.contentLayoutGuide.topAnchor, constant: 8),
            segments.bottomAnchor.constraint(equalTo: tabs.contentLayoutGuide.bottomAnchor, constant: -10),
            segments.leadingAnchor.constraint(equalTo: tabs.contentLayoutGuide.leadingAnchor, constant: 16),
            segments.trailingAnchor.constraint(equalTo: tabs.contentLayoutGuide.trailingAnchor, constant: -16),
            segments.widthAnchor.constraint(greaterThanOrEqualTo: tabs.frameLayoutGuide.widthAnchor, constant: -32),
            tabs.heightAnchor.constraint(equalTo: segments.heightAnchor, constant: 18),
            segmentsHeight,
            divider.topAnchor.constraint(equalTo: tabs.bottomAnchor),
            divider.leadingAnchor.constraint(equalTo: tabs.leadingAnchor),
            divider.trailingAnchor.constraint(equalTo: tabs.trailingAnchor),
            divider.heightAnchor.constraint(equalToConstant: 1 / traitCollection.displayScale),
            contentView.topAnchor.constraint(equalTo: divider.bottomAnchor),
            contentView.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            contentView.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            contentView.bottomAnchor.constraint(equalTo: view.bottomAnchor),
        ])
        updateTabSize()
        registerForTraitChanges([UITraitPreferredContentSizeCategory.self]) { (controller: InspectionViewController, _) in
            controller.updateTabSize()
        }
        select(initialTab)
    }

    private func updateTabSize() {
        let font = MobileStyle.summary
        segments.setTitleTextAttributes([.font: font], for: .normal)
        segmentsHeight.constant = max(48, ceil(font.lineHeight) + 16)
        segments.invalidateIntrinsicContentSize()
    }

    override var keyCommands: [UIKeyCommand]? {
        DeviceShortcut.inspectorTabs.compactMap { $0.command(action: #selector(pick(_:))) }
    }

    @objc private func pick(_ command: UIKeyCommand) {
        guard let index = DeviceShortcut.optionIndex(for: command), let tab = InspectionTab(rawValue: index) else { return }
        segments.selectedSegmentIndex = index
        select(tab)
    }

    private func select(_ tab: InspectionTab) {
        guard tab != selectedTab else { return }
        selectedTab = tab
        let next: UIViewController
        switch tab {
        case .changes: next = InspectionReviewController(agent: agent, model: model, feedback: feedback)
        case .files: next = InspectionFilesController(directory: agent.cwd, model: model)
        case .jobs: next = InspectionJobsController(model: model)

        }
        if let current {
            current.willMove(toParent: nil)
            current.view.removeFromSuperview()
            current.removeFromParent()
        }
        addChild(next)
        next.view.frame = contentView.bounds
        next.view.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        contentView.addSubview(next.view)
        next.didMove(toParent: self)
        current = next
    }
}

final class InspectionPanel: UIViewController {
    private let nav: UINavigationController
    private var widthConstraint: NSLayoutConstraint?
    private var reservedWidth: CGFloat?
    fileprivate var isOverlay: Bool { widthConstraint?.multiplier == 1 }

    init(content: InspectionViewController) {
        nav = UINavigationController(rootViewController: content)
        super.init(nibName: nil, bundle: nil)
        decorate(content)
    }

    required init?(coder: NSCoder) { fatalError() }

    func show(_ content: InspectionViewController) {
        decorate(content)
        nav.setViewControllers([content], animated: false)
    }

    private func decorate(_ content: InspectionViewController) {
        let close = UIBarButtonItem(title: "Close", primaryAction: UIAction { [weak self] _ in self?.close() })
        close.accessibilityIdentifier = "closeInspection"
        content.navigationItem.rightBarButtonItem = close
    }

    func install(in host: SessionViewController) {
        host.addChild(self)
        view.translatesAutoresizingMaskIntoConstraints = false
        host.view.addSubview(view)
        NSLayoutConstraint.activate([
            view.topAnchor.constraint(equalTo: host.view.topAnchor),
            view.bottomAnchor.constraint(equalTo: host.view.bottomAnchor),
            view.trailingAnchor.constraint(equalTo: host.view.trailingAnchor),
        ])
        fit()
        didMove(toParent: host)
        view.accessibilityIdentifier = "inspectionPanel"
    }

    override func viewDidLoad() {
        super.viewDidLoad()
        addChild(nav)
        nav.view.frame = view.bounds
        nav.view.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        view.addSubview(nav.view)
        nav.didMove(toParent: self)
        let edge = UIView()
        edge.backgroundColor = .themeSeparator
        edge.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(edge)
        NSLayoutConstraint.activate([
            edge.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            edge.topAnchor.constraint(equalTo: view.topAnchor),
            edge.bottomAnchor.constraint(equalTo: view.bottomAnchor),
            edge.widthAnchor.constraint(equalToConstant: 1 / traitCollection.displayScale),
        ])
        registerForTraitChanges([UITraitHorizontalSizeClass.self]) { (self: Self, _) in self.fit() }
    }

    private func fit() {
        guard let host = parent as? SessionViewController else { return }
        let beside = canShowInspectionBeside(host)
        let multiplier: CGFloat = beside ? 0.5 : 1
        if widthConstraint?.multiplier != multiplier {
            widthConstraint?.isActive = false
            let width = view.widthAnchor.constraint(equalTo: host.view.widthAnchor, multiplier: multiplier)
            width.isActive = true
            widthConstraint = width
            view.accessibilityViewIsModal = !beside
        }
        let inset = beside ? host.view.bounds.width / 2 : 0
        if reservedWidth != inset {
            reservedWidth = inset
            host.reserveInspector(width: inset)
        }
    }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        fit()
    }

    func close() {
        (parent as? SessionViewController)?.reserveInspector(width: 0)
        willMove(toParent: nil)
        view.removeFromSuperview()
        removeFromParent()
    }
}
