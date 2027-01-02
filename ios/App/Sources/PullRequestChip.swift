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
    var visibleLinks: [PrLinkRow] { chips.allObjects.flatMap(\.visibleLinks) }

    func badge(for link: PrLinkRow) -> LinkedPrBadge {
        LinkedPrBadge(link: link, state: states[link.badgeKey]?.state)
    }

    // List and detail requests can finish in either order. Compare their start times.
    func update(_ rows: [PullRequestRow], started: TimeInterval, replacingList: Bool = false) {
        if replacingList {
            let visible = Set(visibleLinks.map(\.badgeKey))
            states = states.filter { $0.value.time > started || visible.contains($0.key) }
        }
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

final class PullRequestChip: UIView {
    var open: ((PrLinkRow) -> Void)?
    private let badges: PrBadges
    private var links: [PrLinkRow] = []
    private let refresh = PrRefresh()
    private var buttons: [UIButton] = []
    private let overflow = UIButton()
    private let gap: CGFloat = 6
    private var visibleCount = 0
    fileprivate var visibleLinks: ArraySlice<PrLinkRow> { links.prefix(visibleCount) }
    private var requestedCount = 0
    private lazy var minimumWidth = widthAnchor.constraint(greaterThanOrEqualToConstant: 0)
    private var running = false
    private var request = 0
    private var source: (client: MobileClient, scope: String)?

    init(badges: PrBadges) {
        self.badges = badges
        super.init(frame: .zero)
        badges.chips.add(self)
        isHidden = true
        overflow.accessibilityIdentifier = "sessionPrOverflow"
        overflow.showsMenuAsPrimaryAction = true
        addSubview(overflow)
        setContentCompressionResistancePriority(UILayoutPriority(249), for: .horizontal)
        minimumWidth.priority = UILayoutPriority(998)
        minimumWidth.isActive = true
        registerForTraitChanges([UITraitPreferredContentSizeCategory.self]) { (view: PullRequestChip, _) in
            view.draw()
        }
    }

    required init?(coder: NSCoder) { fatalError() }

    /// The newest link is the current one. `client` is nil while the session cannot reach its host.
    func update(links: [PrLinkRow], running now: Bool, client: MobileClient?, scope: String) {
        source = client.map { ($0, scope) }
        var found = links.filter(\.isGitHub)
        #if DEBUG
        if scope == "sample", UserDefaults.standard.bool(forKey: "MuSampleExtraPRs"), let repo = found.last?.repo {
            found.insert(contentsOf: (280...293).map {
                PrLinkRow(repo: repo, number: UInt64($0), url: "https://github.com/\(repo)/pull/\($0)")
            }, at: found.count - 1)
        }
        #endif
        let turnEnded = running && !now
        running = now
        found.reverse()
        if found != self.links {
            request += 1
            requestedCount = 0
            visibleCount = 0
            self.links = found
            isHidden = found.isEmpty
            buttons.forEach { $0.removeFromSuperview() }
            buttons = found.map { link in
                let button = UIButton()
                button.addAction(UIAction { [weak self] _ in self?.open?(link) }, for: .touchUpInside)
                button.accessibilityIdentifier = link == found.first ? "sessionPrChip" : "sessionPrChip-\(link.number)"
                addSubview(button)
                return button
            }
            overflow.menu = nil
            draw()
        }
        if turnEnded { read(immediately: false) }
        loadVisible()
    }

    func read(immediately: Bool = true) {
        guard !links.isEmpty else { return }
        refresh.schedule(immediately: immediately) { [weak self] in
            guard let self else { return }
            request += 1
            requestedCount = 0
            loadVisible()
        }
    }

    private func loadVisible() {
        guard let source, visibleCount > requestedCount else { return }
        let host = SettingsHost(client: source.client, scope: source.scope)
        let asked = request
        let started = ProcessInfo.processInfo.systemUptime
        let pending = Array(links[requestedCount..<visibleCount])
        let newest = links.first?.badgeKey
        host.load({ channel -> [PullRequestRow] in
            var rows: [PullRequestRow]
            if channel.facts().wire >= 50 {
                rows = try channel.githubPullRequestSummaries(links: pending)
            } else {
                rows = pending.compactMap { try? channel.githubPullRequest(repo: $0.repo, number: $0.number).summary }
            }
            #if DEBUG
            if source.scope == "sample", UserDefaults.standard.bool(forKey: "MuSamplePendingChecks"),
               let index = rows.firstIndex(where: { $0.badgeKey == newest }) {
                rows[index].checks = .pending
            }
            #endif
            return rows
        }) { [weak self] result in
            guard let self, asked == request, case .success(let rows) = result else { return }
            badges.update(rows, started: started)
        }
        requestedCount = visibleCount
    }

    fileprivate func draw() {
        let groups = Dictionary(grouping: links, by: \.number)
        for (button, link) in zip(buttons, links) {
            let badge = badges.badge(for: link)
            let qualify = groups[link.number]?.count != 1
            button.configuration = configuration(qualify ? link.repo + badge.title : badge.title, badge: badge)
            button.accessibilityLabel = qualify ? "\(link.repo), \(badge.label)" : badge.label
        }
        overflow.configuration = configuration("+\(links.count)")
        let first = buttons.first.map { size($0).width } ?? 0
        minimumWidth.constant = links.count > 1 ? first + gap + size(overflow).width : first
        invalidateIntrinsicContentSize()
        setNeedsLayout()
    }

    private func size(_ button: UIButton) -> CGSize {
        let fit = button.intrinsicContentSize
        return CGSize(width: max(48, ceil(fit.width)), height: max(48, ceil(fit.height)))
    }

    override var intrinsicContentSize: CGSize {
        let sizes = buttons.map(size)
        return CGSize(width: sizes.reduce(0) { $0 + $1.width } + CGFloat(max(0, sizes.count - 1)) * gap,
                      height: sizes.map(\.height).max() ?? 0)
    }

    override func point(inside point: CGPoint, with event: UIEvent?) -> Bool {
        subviews.contains { !$0.isHidden && $0.frame.contains(point) }
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        guard !buttons.isEmpty else { return }
        var x = bounds.width
        var count = 0
        let fitsAll = intrinsicContentSize.width <= x
        let reserved = fitsAll ? 0 : minimumWidth.constant - size(buttons[0]).width
        for (index, button) in buttons.enumerated() {
            let width = size(button).width
            button.isHidden = index != count || x < width + reserved
            if button.isHidden { continue }
            button.frame = CGRect(x: x - width, y: 0, width: width, height: bounds.height)
            x -= width + gap
            count += 1
        }
        overflow.isHidden = fitsAll
        if !fitsAll {
            let hidden = links.dropFirst(count)
            overflow.configuration = configuration("+\(hidden.count)")
            overflow.accessibilityLabel = "\(hidden.count) more pull requests"
            if visibleCount != count || overflow.menu == nil {
                overflow.menu = UIMenu(title: "Linked pull requests", children: hidden.map { link in
                    UIAction(title: "\(link.repo)#\(link.number)") { [weak self] _ in self?.open?(link) }
                })
            }
            let width = size(overflow).width
            overflow.frame = CGRect(x: max(0, x - width), y: 0, width: width, height: bounds.height)
        }
        visibleCount = count
        loadVisible()
    }

    private func configuration(_ title: String, badge: LinkedPrBadge? = nil) -> UIButton.Configuration {
        var configuration = UIButton.Configuration.themedGray()
        configuration.title = title
        if let badge {
            configuration.image = UIImage(systemName: badge.symbol)
            configuration.imagePadding = 4
            configuration.preferredSymbolConfigurationForImage = UIImage.SymbolConfiguration(font: MobileStyle.summary)
            configuration.imageColorTransformer = UIConfigurationColorTransformer { _ in badge.color }
        }
        configuration.baseForegroundColor = .themeLabel
        configuration.cornerStyle = .capsule
        configuration.contentInsets = NSDirectionalEdgeInsets(top: 4, leading: 10, bottom: 4, trailing: 10)
        configuration.titleLineBreakMode = .byClipping
        configuration.titleTextAttributesTransformer = UIConfigurationTextAttributesTransformer {
            var attributes = $0
            attributes.font = MobileStyle.summary
            return attributes
        }
        return configuration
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
