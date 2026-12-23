import UIKit

/// The session's linked pull request on the status row, with its check state. Long press offers the other linked
/// ones. The state is read when the link changes, after a turn and after the pull request sheet closes, so
/// nothing polls GitHub.
final class PullRequestChip: UIButton {
    var open: ((PrLinkRow) -> Void)?
    private var links: [PrLinkRow] = []
    private var checks: PrChecks?
    private var readAt: TimeInterval?
    private var running = false
    private var request = 0
    private var source: (client: MobileClient, scope: String)?
    /// A turn can end many times a minute.
    private static let fresh: TimeInterval = 60

    init() {
        super.init(frame: .zero)
        accessibilityIdentifier = "sessionPrChip"
        isHidden = true
        addAction(UIAction { [weak self] _ in
            guard let self, let link = links.last else { return }
            open?(link)
        }, for: .touchUpInside)
        setContentCompressionResistancePriority(.required, for: .horizontal)
        for anchor in [widthAnchor, heightAnchor] {
            let minimum = anchor.constraint(greaterThanOrEqualToConstant: 48)
            minimum.priority = UILayoutPriority(999)
            minimum.isActive = true
        }
    }

    required init?(coder: NSCoder) { fatalError() }

    /// The newest link is the current one. `client` is nil while the session cannot reach its host.
    func update(links: [PrLinkRow], running now: Bool, client: MobileClient?, scope: String) {
        source = client.map { ($0, scope) }
        let found = links.filter { URL(string: $0.url)?.host?.lowercased() == "github.com" }
        let turnEnded = running && !now
        running = now
        if found != self.links {
            if found.last != self.links.last {
                checks = nil
                readAt = nil
                request += 1
            }
            self.links = found
            isHidden = found.isEmpty
            menu = found.count > 1 ? UIMenu(title: "Linked pull requests", children: found.dropLast().reversed().map { link in
                UIAction(title: "\(link.repo)#\(link.number)") { [weak self] _ in self?.open?(link) }
            }) : nil
            draw()
        }
        if readAt.map({ turnEnded && ProcessInfo.processInfo.systemUptime - $0 > Self.fresh }) ?? true { read() }
    }

    func read() {
        guard let link = links.last, let source else { return }
        readAt = ProcessInfo.processInfo.systemUptime
        request += 1
        let asked = request
        let (repo, number) = (link.repo, link.number)
        SettingsHost(client: source.client, scope: source.scope).load({
            try $0.githubPullRequest(repo: repo, number: number).summary.checks
        }) { [weak self] result in
            guard let self, asked == request else { return }
            checks = try? result.get()
            draw()
        }
    }

    private func draw() {
        guard let link = links.last else { return }
        let state = checks.map(prChecksPart)
        var configuration = UIButton.Configuration.gray()
        configuration.title = "#\(link.number)"
        configuration.image = UIImage(systemName: state?.symbol ?? "arrow.triangle.pull")
        configuration.imagePadding = 4
        configuration.preferredSymbolConfigurationForImage = UIImage.SymbolConfiguration(font: MobileStyle.summary)
        configuration.imageColorTransformer = UIConfigurationColorTransformer { _ in state?.color ?? .secondaryLabel }
        configuration.baseForegroundColor = .label
        configuration.cornerStyle = .capsule
        configuration.contentInsets = NSDirectionalEdgeInsets(top: 4, leading: 10, bottom: 4, trailing: 10)
        configuration.titleLineBreakMode = .byClipping
        configuration.titleTextAttributesTransformer = UIConfigurationTextAttributesTransformer {
            var attributes = $0
            attributes.font = MobileStyle.summary
            return attributes
        }
        self.configuration = configuration
        accessibilityLabel = "Pull request \(link.number), \(state?.text.lowercased() ?? "check state unknown")"
        accessibilityHint = links.count > 1 ? "Opens it. Touch and hold for the other linked pull requests." : "Opens it"
    }
}

/// A pull request over the conversation.
final class PullRequestSheet: UINavigationController {
    var closed: (() -> Void)?

    override func viewDidDisappear(_ animated: Bool) {
        super.viewDidDisappear(animated)
        if isBeingDismissed { closed?() }
    }
}
