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

@MainActor
final class PrBadges {
    private var states: [String: (time: TimeInterval, state: PrPart)] = [:]
    fileprivate let chips = NSHashTable<PullRequestChip>.weakObjects()
    var onChange: (() -> Void)?

    func badge(for link: PrLinkRow) -> LinkedPrBadge {
        LinkedPrBadge(link: link, state: states[link.badgeKey]?.state)
    }

    // List and detail requests can finish in either order. Compare their start times.
    func update(_ rows: [PullRequestRow], started: TimeInterval, replacingList: Bool = false) {
        if replacingList { states = states.filter { $0.value.time > started } }
        for row in rows where (states[row.badgeKey]?.time ?? 0) <= started {
            states[row.badgeKey] = (started, row.badge)
        }
        for chip in chips.allObjects { chip.draw() }
        onChange?()
    }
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
    private let badges: PrBadges
    private var links: [PrLinkRow] = []
    private let refresh = PrRefresh()
    private var needsRead = true
    private var running = false
    private var request = 0
    private var source: (client: MobileClient, scope: String)?

    init(badges: PrBadges) {
        self.badges = badges
        super.init(frame: .zero)
        badges.chips.add(self)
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
        let started = ProcessInfo.processInfo.systemUptime
        let (repo, number) = (link.repo, link.number)
        SettingsHost(client: source.client, scope: source.scope).load({
            var summary = try $0.githubPullRequest(repo: repo, number: number).summary
            #if DEBUG
            if source.scope == "sample", UserDefaults.standard.bool(forKey: "MuSamplePendingChecks") {
                summary.checks = .pending
            }
            #endif
            return summary
        }) { [weak self] result in
            guard let self, asked == request, case .success(let summary) = result else { return }
            badges.update([summary], started: started)
        }
    }

    fileprivate func draw() {
        guard let link = links.last else { return }
        let badge = badges.badge(for: link)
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
