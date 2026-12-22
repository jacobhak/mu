import UIKit

/// Moves an idle session to another saved direct SSH connection. This device carries the bytes; the hosts never
/// connect to each other.
private let sampleStagingID = "sample-staging"

private struct MoveDestination {
    let name: String
    let saved: SavedConnection?

    var scope: String {
        guard let saved else { return sampleStagingID }
        return "\(saved.user)@\(saved.host):\(saved.port)/\(saved.profile)"
    }
}

private struct MoveFailure: LocalizedError {
    let message: String
    var errorDescription: String? { message }
}

func presentMoveSession(from host: SessionViewController, model: SessionModel) {
    guard host.presentedViewController == nil else { return }
    host.view.endEditing(true)
    model.load({ $0.moveBlocker() }) { [weak host] result in
        guard let host else { return }
        if case .success(let reason?) = result {
            let alert = UIAlertController(title: "Cannot Move Yet", message: reason, preferredStyle: .alert)
            alert.addAction(UIAlertAction(title: "OK", style: .default))
            host.present(alert, animated: true)
            return
        }
        chooseDestination(from: host, model: model)
    }
}

private func chooseDestination(from host: SessionViewController, model: SessionModel) {
    var destinations = ConnectionStore.all()
        .map { MoveDestination(name: $0.name, saved: $0) }
        .filter { $0.scope != model.key.scope }
    #if DEBUG
    if AppModel.shared.isDemo { destinations.append(MoveDestination(name: "Sample staging host", saved: nil)) }
    #endif
    let items = destinations.map {
        PickerItem(id: $0.scope, title: $0.name, subtitle: $0.saved.map { "\($0.user)@\($0.host)" } ?? "In-memory sample")
    }
    let picker = PickerViewController(
        title: "Move Session", noun: "connections", items: items, searchable: false,
        emptyText: "Save another direct SSH connection first. The session moves from this host to the one you choose, through this device."
    ) { [weak host] item in
        guard let host, let destination = destinations.first(where: { $0.scope == item.id }) else { return }
        confirmMove(to: destination, from: host, model: model)
    }
    presentSheet(picker, from: host, medium: true)
}

private func confirmMove(to destination: MoveDestination, from host: SessionViewController, model: SessionModel) {
    let alert = UIAlertController(
        title: "Move to \(destination.name)?",
        message: "This device carries the session between your two SSH connections; the hosts never connect to each other. "
            + "The session stops here, its history and Git workspace (uncommitted and untracked files included, up to 64 MiB) "
            + "are copied, and it resumes there. The copy here is archived only after it runs there. "
            + "If anything fails, it resumes here. Both hosts need the same mu version.",
        preferredStyle: .alert)
    alert.addAction(UIAlertAction(title: "Cancel", style: .cancel))
    alert.addAction(UIAlertAction(title: "Move Session", style: .destructive) { [weak host] _ in
        guard let host else { return }
        run(destination, from: host, model: model)
    })
    host.present(alert, animated: true)
}

private final class MoveProgressViewController: UIViewController {
    private let text: String

    init(text: String) {
        self.text = text
        super.init(nibName: nil, bundle: nil)
        isModalInPresentation = true
        modalPresentationStyle = .overFullScreen
        modalTransitionStyle = .crossDissolve
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = UIColor.black.withAlphaComponent(0.35)
        let spinner = UIActivityIndicatorView(style: .large)
        spinner.startAnimating()
        let label = UILabel()
        label.text = text
        label.font = MobileStyle.emphasis
        label.adjustsFontForContentSizeCategory = true
        label.numberOfLines = 0
        label.textAlignment = .center
        label.accessibilityIdentifier = "moveProgressLabel"
        let stack = UIStackView(arrangedSubviews: [spinner, label])
        stack.axis = .vertical
        stack.spacing = 12
        stack.alignment = .center
        stack.layoutMargins = UIEdgeInsets(top: 20, left: 24, bottom: 20, right: 24)
        stack.isLayoutMarginsRelativeArrangement = true
        stack.backgroundColor = .secondarySystemBackground
        stack.layer.cornerRadius = 16
        stack.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(stack)
        NSLayoutConstraint.activate([
            stack.centerXAnchor.constraint(equalTo: view.centerXAnchor),
            stack.centerYAnchor.constraint(equalTo: view.centerYAnchor),
            stack.widthAnchor.constraint(lessThanOrEqualTo: view.layoutMarginsGuide.widthAnchor),
            stack.widthAnchor.constraint(greaterThanOrEqualToConstant: 220),
        ])
        view.accessibilityIdentifier = "moveProgress"
    }
}

private func run(_ destination: MoveDestination, from host: SessionViewController, model: SessionModel) {
    // The conversation may leave the screen once its agent stops, so results appear on the app's own stack.
    guard let nav = host.view.window?.rootViewController as? UINavigationController else { return }
    let progress = MoveProgressViewController(text: "Moving the session to \(destination.name)")
    host.present(progress, animated: true)
    let source = model.client
    DispatchQueue.global(qos: .userInitiated).async {
        let result = Result { () throws -> (MobileClient, Overview?, MovedSession) in
            let client = try AppModel.shared.destinationClient(for: destination.saved)
            let moved = try source.moveSession(destination: client)
            return (client, try? client.agentOverview(), moved)
        }
        DispatchQueue.main.async {
            progress.dismiss(animated: true) {
                switch result {
                case .success(let (client, overview, moved)):
                    presentMoved(moved, on: destination, client: client, overview: overview, in: nav)
                case .failure(let error):
                    let alert = UIAlertController(
                        title: "Move Failed", message: inspectionMessage(error), preferredStyle: .alert)
                    alert.addAction(UIAlertAction(title: "OK", style: .default))
                    topmost(nav).present(alert, animated: true)
                }
            }
        }
    }
}

private func topmost(_ root: UIViewController) -> UIViewController {
    var top = root
    while let next = top.presentedViewController, !next.isBeingDismissed { top = next }
    return top
}

private func presentMoved(
    _ moved: MovedSession, on destination: MoveDestination, client: MobileClient, overview: Overview?,
    in nav: UINavigationController
) {
    guard let overview else {
        let alert = UIAlertController(
            title: "Moved to \(destination.name)",
            message: "\(moved.notice) Reconnect to \(destination.name) to load its agent list.", preferredStyle: .alert)
        alert.addAction(UIAlertAction(title: "OK", style: .default))
        topmost(nav).present(alert, animated: true)
        return
    }
    let alert = UIAlertController(
        title: "Moved to \(destination.name)", message: moved.notice, preferredStyle: .alert)
    alert.addAction(UIAlertAction(title: "Open on \(destination.name)", style: .default) { _ in
        guard let first = nav.viewControllers.first else { return }
        AppModel.shared.adopt(client, sample: destination.saved == nil)
        let list = AgentsViewController(agents: overview.agents, scope: destination.scope)
        list.discovered(overview)
        let root: UIViewController = UIDevice.current.userInterfaceIdiom == .pad ? TabletWorkspace(list) : list
        nav.setViewControllers([first, root], animated: true)
        DispatchQueue.main.async { list.openMoved(id: moved.id) }
    })
    topmost(nav).present(alert, animated: true)
}
