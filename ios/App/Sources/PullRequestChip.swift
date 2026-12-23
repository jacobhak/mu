import UIKit

extension PrLinkRow {
    var isGitHub: Bool { URL(string: url)?.host?.lowercased() == "github.com" }
    var badgeKey: String { "\(repo.lowercased())#\(number)" }
}

extension PullRequestRow {
    var badgeKey: String { "\(repo.lowercased())#\(number)" }

    var badge: PrPart {
        switch status {
        case .merged, .closed: prStatusPart(status)
        case .open, .draft: prChecksPart(checks)
        }
    }
}

struct LinkedPrBadge {
    let link: PrLinkRow
    let state: PrPart?

    var title: String { "#\(link.number)" }
    var symbol: String { state?.symbol ?? "arrow.triangle.pull" }
    var color: UIColor { state?.color ?? .themeSecondaryLabel }
    var label: String { "Pull request \(link.number), \(state?.text.lowercased() ?? "status unknown")" }
}

/// Coalesce rapid turn completions without losing the last refresh.
@MainActor
final class PrRefresh {
    private var nextRead: DispatchTime = .now()
    private var pending: DispatchWorkItem?

    func schedule(immediately: Bool, _ read: @escaping () -> Void) {
        pending?.cancel()
        let refresh = DispatchWorkItem { [weak self] in
            self?.pending = nil
            self?.nextRead = .now() + 60
            read()
        }
        if immediately || nextRead <= .now() {
            refresh.perform()
        } else {
            pending = refresh
            DispatchQueue.main.asyncAfter(deadline: nextRead, execute: refresh)
        }
    }
}

/// Long press offers the other linked pull requests.
final class PullRequestChip: UIButton {
    var open: ((PrLinkRow) -> Void)?
    var onSummary: ((PullRequestRow) -> Void)?
    private var links: [PrLinkRow] = []
    private var prState: PrPart?
    private let refresh = PrRefresh()
    private var needsRead = true
    private var running = false
    private var request = 0
    private var source: (client: MobileClient, scope: String)?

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
        let found = links.filter(\.isGitHub)
        let turnEnded = running && !now
        running = now
        if found != self.links {
            if found.last != self.links.last {
                prState = nil
                needsRead = true
                request += 1
            }
            self.links = found
            isHidden = found.isEmpty
            menu = found.count > 1 ? UIMenu(title: "Linked pull requests", children: found.dropLast().reversed().map { link in
                UIAction(title: "\(link.repo)#\(link.number)") { [weak self] _ in self?.open?(link) }
            }) : nil
            draw()
        }
        if needsRead || turnEnded { read(immediately: needsRead) }
    }

    func read(immediately: Bool = true) {
        guard !links.isEmpty else { return }
        refresh.schedule(immediately: immediately) { [weak self] in self?.loadSummary() }
    }

    private func loadSummary() {
        needsRead = source == nil
        guard let link = links.last, let source else { return }
        request += 1
        let asked = request
        let (repo, number) = (link.repo, link.number)
        SettingsHost(client: source.client, scope: source.scope).load({
            try $0.githubPullRequest(repo: repo, number: number).summary
        }) { [weak self] result in
            guard let self, asked == request else { return }
            let summary = try? result.get()
            prState = summary?.badge
            if let summary { onSummary?(summary) }
            draw()
        }
    }

    private func draw() {
        guard let link = links.last else { return }
        let badge = LinkedPrBadge(link: link, state: prState)
        var configuration = UIButton.Configuration.themedGray()
        configuration.title = badge.title
        configuration.image = UIImage(systemName: badge.symbol)
        configuration.imagePadding = 4
        configuration.preferredSymbolConfigurationForImage = UIImage.SymbolConfiguration(font: MobileStyle.summary)
        configuration.imageColorTransformer = UIConfigurationColorTransformer { _ in badge.color }
        configuration.baseForegroundColor = .themeLabel
        configuration.cornerStyle = .capsule
        configuration.contentInsets = NSDirectionalEdgeInsets(top: 4, leading: 10, bottom: 4, trailing: 10)
        configuration.titleLineBreakMode = .byClipping
        configuration.titleTextAttributesTransformer = UIConfigurationTextAttributesTransformer {
            var attributes = $0
            attributes.font = MobileStyle.summary
            return attributes
        }
        self.configuration = configuration
        accessibilityLabel = badge.label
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
