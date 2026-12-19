import UIKit

/// An inspector beside the conversation needs room for both; a narrower session (a half-width pane too) pushes it.
private let sideBySideWidth: CGFloat = 700

func showInspection(from: SessionViewController, agent: Agent, model: SessionModel, tab: Int = 0) {
    let host = from
    host.view.endEditing(true)
    let content = InspectionViewController(agent: agent, model: model, tab: tab) { [weak host] text in
        guard let host else { return }
        host.addFeedback(text)
        // On a phone the session sits inside a workspace controller that is the one on the stack.
        var owner: UIViewController = host
        while let up = owner.parent, up !== host.navigationController { owner = up }
        if let nav = host.navigationController, nav.topViewController !== owner, nav.viewControllers.contains(owner) {
            nav.popToViewController(owner, animated: true)
        }
    }
    guard from.traitCollection.horizontalSizeClass == .regular, from.view.bounds.width >= sideBySideWidth else {
        if let nav = from.navigationController {
            nav.pushViewController(content, animated: true)
        } else {
            from.present(UINavigationController(rootViewController: content), animated: true)
        }
        return
    }
    if let existing = host.children.compactMap({ $0 as? InspectionPanel }).first {
        existing.show(content)
    } else {
        InspectionPanel(content: content).install(in: host)
    }
}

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
class InspectionTableController: UITableViewController {
    private let statusLabel = UILabel()
    private let retryButton = UIButton(type: .system)

    /// Reload the content; called on first appearance and by Retry.
    func reload() {}

    override func viewDidLoad() {
        super.viewDidLoad()
        statusLabel.font = .preferredFont(forTextStyle: .body)
        statusLabel.adjustsFontForContentSizeCategory = true
        statusLabel.textColor = .secondaryLabel
        statusLabel.numberOfLines = 0
        statusLabel.textAlignment = .center
        retryButton.setTitle("Retry", for: .normal)
        retryButton.addAction(UIAction { [weak self] _ in self?.reload() }, for: .touchUpInside)
        retryButton.accessibilityIdentifier = "inspectionRetry"
        let stack = UIStackView(arrangedSubviews: [statusLabel, retryButton])
        stack.axis = .vertical
        stack.spacing = 8
        stack.layoutMargins = UIEdgeInsets(top: 0, left: 24, bottom: 0, right: 24)
        stack.isLayoutMarginsRelativeArrangement = true
        let background = UIView()
        stack.translatesAutoresizingMaskIntoConstraints = false
        background.addSubview(stack)
        NSLayoutConstraint.activate([
            stack.centerYAnchor.constraint(equalTo: background.centerYAnchor, constant: -40),
            stack.leadingAnchor.constraint(equalTo: background.leadingAnchor),
            stack.trailingAnchor.constraint(equalTo: background.trailingAnchor),
        ])
        tableView.backgroundView = background
        tableView.cellLayoutMarginsFollowReadableWidth = false
        showStatus(nil)
        reload()
    }

    func showStatus(_ text: String?, retry: Bool = false) {
        statusLabel.text = text
        tableView.backgroundView?.isHidden = text == nil
        retryButton.isHidden = !retry
    }

    func showFailure(_ error: Error) {
        showStatus(inspectionMessage(error), retry: true)
    }
}

/// Segmented container for Review, Files, Jobs and Usage. Every tab reads through the session's own client.
final class InspectionViewController: UIViewController {
    private static let tabs = ["Review", "Files", "Jobs", "Usage"]
    private let agent: Agent
    private let model: SessionModel
    private let initialTab: Int
    private let feedback: (String) -> Void
    private let segments = UISegmentedControl(items: InspectionViewController.tabs)
    private var current: UIViewController?

    init(agent: Agent, model: SessionModel, tab: Int, feedback: @escaping (String) -> Void) {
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
        view.backgroundColor = .systemBackground
        segments.selectedSegmentIndex = initialTab
        segments.accessibilityIdentifier = "inspectionSegments"
        segments.addAction(UIAction { [weak self] _ in self?.select(self?.segments.selectedSegmentIndex ?? 0) }, for: .valueChanged)
        navigationItem.titleView = segments
        select(initialTab)
    }

    override var keyCommands: [UIKeyCommand]? {
        Self.tabs.enumerated().map { index, name in
            UIKeyCommand(title: name, action: #selector(pick(_:)), input: "\(index + 1)", modifierFlags: .command)
        }
    }

    @objc private func pick(_ command: UIKeyCommand) {
        guard let key = command.input, let index = Int(key) else { return }
        segments.selectedSegmentIndex = index - 1
        select(index - 1)
    }

    private func select(_ index: Int) {
        let next: UIViewController
        switch index {
        case 0: next = InspectionReviewController(agent: agent, model: model, feedback: feedback)
        case 1: next = InspectionFilesController(directory: agent.cwd, model: model)
        case 2: next = InspectionJobsController(model: model)
        default: next = InspectionUsageController(model: model)
        }
        if let current {
            current.willMove(toParent: nil)
            current.view.removeFromSuperview()
            current.removeFromParent()
        }
        addChild(next)
        next.view.frame = view.bounds
        next.view.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        view.addSubview(next.view)
        next.didMove(toParent: self)
        current = next
    }
}

final class InspectionPanel: UIViewController {
    private let nav: UINavigationController
    private var widthConstraint: NSLayoutConstraint?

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
        let width = view.widthAnchor.constraint(equalTo: host.view.widthAnchor, multiplier: 0.5)
        widthConstraint = width
        NSLayoutConstraint.activate([
            view.topAnchor.constraint(equalTo: host.view.topAnchor),
            view.bottomAnchor.constraint(equalTo: host.view.bottomAnchor),
            view.trailingAnchor.constraint(equalTo: host.view.trailingAnchor),
            width,
        ])
        didMove(toParent: host)
        view.accessibilityIdentifier = "inspectionPanel"
        host.reserveInspector(width: host.view.bounds.width / 2)
    }

    override func viewDidLoad() {
        super.viewDidLoad()
        addChild(nav)
        nav.view.frame = view.bounds
        nav.view.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        view.addSubview(nav.view)
        nav.didMove(toParent: self)
        let edge = UIView()
        edge.backgroundColor = .separator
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

    /// Half the width when regular, the whole width once the window is narrowed to compact.
    private func fit() {
        guard let host = parent, let old = widthConstraint else { return }
        old.isActive = false
        let compact = traitCollection.horizontalSizeClass == .compact
        let width = view.widthAnchor.constraint(equalTo: host.view.widthAnchor, multiplier: compact ? 1 : 0.5)
        width.isActive = true
        widthConstraint = width
    }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        // The panel inherits the host's safe area, so constrain only the conversation stack.
        let inset = traitCollection.horizontalSizeClass == .compact ? 0 : view.bounds.width
        (parent as? SessionViewController)?.reserveInspector(width: inset)
    }

    private func close() {
        (parent as? SessionViewController)?.reserveInspector(width: 0)
        willMove(toParent: nil)
        view.removeFromSuperview()
        removeFromParent()
    }
}
