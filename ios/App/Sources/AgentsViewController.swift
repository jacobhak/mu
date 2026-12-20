import UIKit

private extension String {
    var nilIfEmpty: String? { isEmpty ? nil : self }
}

private extension Array {
    subscript(safe index: Int) -> Element? { indices.contains(index) ? self[index] : nil }
}

private final class AgentListCell: UITableViewCell {
    static let reuse = "agentListRow"
    private let title = UILabel()
    private let location = UILabel()
    private let status = UILabel()
    private let spinner = UIActivityIndicatorView(style: .medium)
    private let metadata = UIStackView()

    override init(style: UITableViewCell.CellStyle, reuseIdentifier: String?) {
        super.init(style: style, reuseIdentifier: reuseIdentifier)
        title.font = .preferredFont(forTextStyle: .body)
        title.numberOfLines = 2
        for label in [location, status] { label.font = .preferredFont(forTextStyle: .caption1) }
        for label in [title, location, status] { label.adjustsFontForContentSizeCategory = true }
        location.textColor = .secondaryLabel
        location.lineBreakMode = .byTruncatingHead
        status.setContentHuggingPriority(.required, for: .horizontal)
        status.setContentCompressionResistancePriority(.required, for: .horizontal)

        let folder = UIImageView(image: UIImage(systemName: "folder", withConfiguration: UIImage.SymbolConfiguration(textStyle: .caption1)))
        folder.tintColor = .tertiaryLabel
        folder.adjustsImageSizeForAccessibilityContentSizeCategory = true
        folder.setContentHuggingPriority(.required, for: .horizontal)
        folder.setContentCompressionResistancePriority(.required, for: .horizontal)
        let project = UIStackView(arrangedSubviews: [folder, location])
        project.alignment = .center
        project.spacing = 4
        [project, status].forEach(metadata.addArrangedSubview)
        metadata.alignment = .center
        metadata.spacing = 8
        let column = UIStackView(arrangedSubviews: [metadata, title])
        column.axis = .vertical
        column.spacing = 2
        column.translatesAutoresizingMaskIntoConstraints = false
        contentView.addSubview(column)
        let margins = contentView.layoutMarginsGuide
        NSLayoutConstraint.activate([
            column.leadingAnchor.constraint(equalTo: margins.leadingAnchor),
            column.trailingAnchor.constraint(equalTo: margins.trailingAnchor),
            column.topAnchor.constraint(equalTo: contentView.topAnchor, constant: 8),
            column.bottomAnchor.constraint(equalTo: contentView.bottomAnchor, constant: -8),
            contentView.heightAnchor.constraint(greaterThanOrEqualToConstant: 44),
        ])
        isAccessibilityElement = true
        updateLayout()
        registerForTraitChanges([UITraitPreferredContentSizeCategory.self]) { (cell: AgentListCell, _) in
            cell.updateLayout()
        }
    }

    required init?(coder: NSCoder) { fatalError() }

    private func updateLayout() {
        let large = traitCollection.preferredContentSizeCategory.isAccessibilityCategory
        metadata.axis = large ? .vertical : .horizontal
        metadata.alignment = large ? .leading : .center
        metadata.spacing = large ? 2 : 8
        title.numberOfLines = large ? 0 : 2
    }

    func configure(id: String, name: String, cwd: String, project: String, detail: String, spokenDetail: String,
                   color: UIColor, muted: Bool, progress: String?) {
        title.text = name
        title.textColor = muted ? .secondaryLabel : .label
        location.text = project
        status.text = detail
        status.textColor = color
        accessibilityIdentifier = id
        accessibilityLabel = [name, cwd, spokenDetail].filter { !$0.isEmpty }.joined(separator: ", ")
        spinner.accessibilityIdentifier = "\(id)-progress"
        updateProgress(progress)
    }

    func updateProgress(_ progress: String?) {
        let pending = progress != nil
        accessoryView = pending ? spinner : nil
        if pending { spinner.startAnimating() } else { spinner.stopAnimating() }
        selectionStyle = pending ? .none : .default
        accessibilityValue = progress
    }
}

private final class RecentSectionHeader: UITableViewHeaderFooterView {
    static let reuse = "recentHeader"
    private let button = UIButton(type: .system)
    private let title = UILabel()
    private let chevron = UIImageView()
    private var onToggle: (() -> Void)?

    override init(reuseIdentifier: String?) {
        super.init(reuseIdentifier: reuseIdentifier)
        title.font = .preferredFont(forTextStyle: .footnote)
        title.adjustsFontForContentSizeCategory = true
        title.textColor = .secondaryLabel
        chevron.preferredSymbolConfiguration = UIImage.SymbolConfiguration(textStyle: .caption1, scale: .small)
        chevron.tintColor = .secondaryLabel
        chevron.contentMode = .center

        let row = UIStackView(arrangedSubviews: [title, chevron])
        row.alignment = .center
        row.spacing = 6
        row.isUserInteractionEnabled = false
        row.accessibilityElementsHidden = true
        row.translatesAutoresizingMaskIntoConstraints = false

        button.accessibilityIdentifier = "recentSectionToggle"
        button.addAction(UIAction { [weak self] _ in self?.onToggle?() }, for: .touchUpInside)
        button.translatesAutoresizingMaskIntoConstraints = false
        button.addSubview(row)
        contentView.addSubview(button)
        let minHeight = contentView.heightAnchor.constraint(greaterThanOrEqualToConstant: 44)
        minHeight.priority = .defaultHigh
        NSLayoutConstraint.activate([
            minHeight,
            button.leadingAnchor.constraint(equalTo: contentView.leadingAnchor),
            button.trailingAnchor.constraint(equalTo: contentView.trailingAnchor),
            button.topAnchor.constraint(equalTo: contentView.topAnchor),
            button.bottomAnchor.constraint(equalTo: contentView.bottomAnchor),
            row.leadingAnchor.constraint(equalTo: contentView.layoutMarginsGuide.leadingAnchor),
            row.trailingAnchor.constraint(lessThanOrEqualTo: contentView.layoutMarginsGuide.trailingAnchor),
            row.topAnchor.constraint(greaterThanOrEqualTo: contentView.topAnchor, constant: 14),
            row.bottomAnchor.constraint(equalTo: contentView.bottomAnchor, constant: -6),
        ])
    }

    required init?(coder: NSCoder) { fatalError() }

    func configure(count: Int, expanded: Bool, onToggle: @escaping () -> Void) {
        self.onToggle = onToggle
        title.text = "RECENT · \(count)"
        chevron.image = UIImage(systemName: expanded ? "chevron.down" : "chevron.right")
        button.accessibilityLabel = "Recent · \(count)"
        button.accessibilityValue = expanded ? "expanded" : "collapsed"
    }
}

final class AgentsViewController: UITableViewController, UISearchResultsUpdating {
    private let agents: [Agent]
    private let scope: String
    private var recents: RecentDirectories
    /// Empty: the SSH host's own agents. Otherwise a remote its gateway sources reach.
    private var destination: String
    private var destinations: [Destination] = []
    private let drafts = DraftStore()
    private var full: Overview
    private var shown: Overview
    private enum Block: Equatable {
        case agents(AgentGroup)
        case ended
    }
    /// The sections on screen: agents by what they need from the reader, then ended sessions; empty ones are absent.
    private var blocks: [Block] = []
    private var recentExpanded = false
    private var showRecent: Bool { recentExpanded || !query.isEmpty }
    private var query = ""
    private var message: String?
    private var hasOverview: Bool
    private var listFailed = false
    private var actionFailure: String?
    private var generation = 0
    private var loading = false
    private var loadingDestinations = false
    private var pendingRows: [String: String] = [:]
    private var settlingRows: Set<String> = []
    private var resuming = false
    private var openWhenResumed = false
    private var addButton: UIBarButtonItem?
    private let listSpinner = UIActivityIndicatorView(style: .medium)
    private lazy var progressItem = UIBarButtonItem(customView: listSpinner)
    private var smokeRun = false
    private let relative = RelativeDateTimeFormatter()
    private var demo: Bool { AppModel.shared.isDemo }

    /// `scope` keeps remembered directories apart per host and profile, e.g. "host:port:profile".
    init(agents: [Agent], scope: String = "", destination: String = "", initial: Overview? = nil) {
        self.agents = agents
        self.scope = scope
        self.destination = destination
        self.recents = RecentDirectories(scope: Self.recentScope(scope, destination))
        full = initial ?? Overview(agents: agents.map { AgentStatus($0) }, ended: [], warnings: [])
        shown = full
        hasOverview = initial != nil || !agents.isEmpty
        super.init(style: .insetGrouped)
        title = demo ? "Sample workspace" : "Agents"
        #if DEBUG
        let args = ProcessInfo.processInfo.arguments
        // The scripted smoke run opens its agent at once; `-MuSmokeLifecycle` lets it exercise refresh too.
        smokeRun = args.contains("-MuSmoke") && !args.contains("-MuSmokeLifecycle")
        #endif
    }

    required init?(coder: NSCoder) { fatalError() }

    /// Directories are remembered per destination, so a path on one machine never fills in for another.
    private static func recentScope(_ scope: String, _ destination: String) -> String {
        destination.isEmpty ? scope : "\(scope)>\(destination)"
    }

    override func viewDidLoad() {
        super.viewDidLoad()
        tableView.accessibilityIdentifier = "agents"
        tableView.register(AgentListCell.self, forCellReuseIdentifier: AgentListCell.reuse)
        tableView.register(RecentSectionHeader.self, forHeaderFooterViewReuseIdentifier: RecentSectionHeader.reuse)
        tableView.rowHeight = UITableView.automaticDimension
        tableView.estimatedRowHeight = 56
        relative.unitsStyle = .abbreviated
        let add = UIBarButtonItem(systemItem: .add, primaryAction: UIAction { [weak self] _ in self?.newAgent() })
        add.accessibilityIdentifier = "newAgent"
        addButton = add
        listSpinner.accessibilityIdentifier = "agentsLoading"
        navigationItem.rightBarButtonItems = [add, progressItem]
        updateListProgress()
        navigationItem.backButtonDisplayMode = .minimal
        let search = UISearchController(searchResultsController: nil)
        search.searchResultsUpdater = self
        search.obscuresBackgroundDuringPresentation = false
        search.searchBar.autocapitalizationType = .none
        search.searchBar.accessibilityIdentifier = "searchSessions"
        search.searchBar.placeholder = "Search agents and sessions"
        search.searchBar.returnKeyType = .done
        navigationItem.searchController = search
        navigationItem.hidesSearchBarWhenScrolling = false
        definesPresentationContext = true
        tableView.keyboardDismissMode = .interactive
        refreshControl = UIRefreshControl()
        refreshControl?.addAction(UIAction { [weak self] _ in self?.reload() }, for: .valueChanged)
        applyFilter()
    }

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        guard !smokeRun else { return }
        reload()
        if !demo { refreshDestinations() }
    }

    override func viewWillDisappear(_ animated: Bool) {
        super.viewWillDisappear(animated)
        openWhenResumed = false
    }

    private var isCurrent: Bool { navigationController?.topViewController === self }

    private var actionPresenter: UIViewController? {
        guard isCurrent else { return nil }
        guard let presentedViewController else { return self }
        return presentedViewController === navigationItem.searchController && presentedViewController.presentedViewController == nil
            ? presentedViewController : nil
    }

    private func refreshDestinations() {
        guard !loadingDestinations else { return }
        loadingDestinations = true
        Lifecycle.destinations { [weak self] result in
            guard let self else { return }
            self.loadingDestinations = false
            guard case .success(let found) = result else { return }
            self.destinations = found
            self.updateDestinationMenu()
        }
    }

    /// Only a gateway with remotes needs the choice; a plain host looks as before.
    private func updateDestinationMenu() {
        guard !demo, destinations.count > 1 || !destination.isEmpty else {
            navigationItem.leftBarButtonItem = nil
            navigationItem.subtitle = nil
            return
        }
        let current = destinations.first { $0.name == destination }
        navigationItem.subtitle = current?.label ?? destination
        let actions = destinations.map { d in
            UIAction(title: d.label, subtitle: d.canStart ? nil : "Cannot start agents", state: d.name == destination ? .on : .off) { [weak self] _ in
                self?.choose(d)
            }
        }
        let item = UIBarButtonItem(
            title: "Destination", image: UIImage(systemName: "server.rack"), primaryAction: nil,
            menu: UIMenu(title: "Destination", children: actions))
        item.accessibilityLabel = "Destination, \(current?.label ?? destination)"
        item.accessibilityIdentifier = "destination"
        item.isEnabled = !switching && pendingRows.isEmpty
        navigationItem.leftBarButtonItem = item
    }

    private var switching = false

    private func updateListProgress() {
        let busy = loading || switching
        listSpinner.accessibilityLabel = switching ? "Switching destination" : "Loading agents"
        progressItem.isHidden = !busy
        if busy { listSpinner.startAnimating() } else { listSpinner.stopAnimating() }
        addButton?.isEnabled = !switching
        navigationItem.leftBarButtonItem?.isEnabled = !switching && pendingRows.isEmpty
    }

    private func choose(_ d: Destination) {
        guard !switching, pendingRows.isEmpty, d.name != destination else { return }
        switching = true
        generation += 1
        loading = false
        refreshControl?.endRefreshing()
        updateListProgress()
        Lifecycle.select(d.name) { [weak self] result in
            guard let self else { return }
            self.switching = false
            switch result {
            case .success:
                self.destination = d.name
                self.recents = RecentDirectories(scope: Self.recentScope(self.scope, d.name))
                self.recentExpanded = false
                self.full = Overview(agents: [], ended: [], warnings: [])
                self.message = d.note.isEmpty ? nil : d.note
                self.hasOverview = false
                self.listFailed = false
                self.actionFailure = nil
                self.reload()
                self.applyFilter()
                self.updateDestinationMenu()
            case .failure(let error):
                self.updateListProgress()
                self.recordFailure(error, title: "Cannot switch destination")
                self.refreshDestinations()
            }
        }
    }

    override var keyCommands: [UIKeyCommand]? {
        [
            UIKeyCommand(title: "Refresh", action: #selector(refreshCommand), input: "r", modifierFlags: .command),
            UIKeyCommand(title: "New Agent", action: #selector(newCommand), input: "n", modifierFlags: .command),
        ]
    }

    @objc private func refreshCommand() { reload() }
    @objc private func newCommand() { newAgent() }

    // MARK: data

    private func reload() {
        if switching { refreshControl?.endRefreshing(); return }
        guard !loading else { return }
        loading = true
        updateListProgress()
        let mine = generation
        let settling = settlingRows
        let dirs = destination.isEmpty ? recents.all + full.agents.map(\.cwd) + ["~"] : []
        Lifecycle.overview(dirs: dirs) { [weak self] result in
            guard let self, mine == self.generation else { return }
            self.loading = false
            self.refreshControl?.endRefreshing()
            self.settlingRows.subtract(settling)
            for id in settling { self.pendingRows[id] = nil }
            switch result {
            case .success(let overview):
                self.full = overview
                self.hasOverview = true
                self.listFailed = false
                self.message = overview.warnings.isEmpty ? nil : overview.warnings.joined(separator: "; ")
            case .failure(let error):
                // Keep the last list: an unreachable host is not an empty one.
                self.listFailed = true
                let target = self.destination.isEmpty ? "the host" : self.destination
                self.message = "Cannot refresh \(target): \(inspectionMessage(error))"
            }
            self.applyFilter()
            // A list that was already running when an action finished can still contain the old state.
            if !self.settlingRows.isEmpty { self.reload() } else { self.updateListProgress() }
            #if DEBUG
            if ProcessInfo.processInfo.arguments.contains("-MuSmokeLifecycle") {
                self.tableView.layoutIfNeeded()
                guard self.message == nil, let row = self.shown.agents.first, row.actions.isEmpty, row.note.isEmpty,
                      row.state == "waiting", self.tableView.smokeFind("agent-test1") != nil else {
                    SmokeConfig.fail("missing terminal row: \(self.message ?? String(describing: self.shown))")
                    return
                }
                SmokeConfig.ok("terminal session listed")
            }
            #endif
        }
    }

    private func applyFilter() {
        var found = query.isEmpty ? full : searchOverview(overview: full, query: query)
        // Agents that need an answer first, then running, then the rest with locked ones last; the host's order is
        // kept within a group.
        func rank(_ a: AgentStatus) -> Int { a.group.rawValue * 2 + (a.state == "locked" ? 1 : 0) }
        let ordered = found.agents.sorted { rank($0) < rank($1) }
        found = Overview(agents: ordered, ended: found.ended, warnings: found.warnings)
        shown = found
        blocks = AgentGroup.allCases.filter { group in shown.agents.contains { $0.group == group } }.map(Block.agents)
        if !shown.ended.isEmpty { blocks.append(.ended) }
        updateBackground()
        tableView.reloadData()
    }

    private func agents(_ group: AgentGroup) -> [AgentStatus] { shown.agents.filter { $0.group == group } }

    private func agent(at indexPath: IndexPath) -> AgentStatus? {
        guard case .agents(let group) = blocks[safe: indexPath.section] else { return nil }
        return agents(group)[safe: indexPath.row]
    }

    /// The section that carries the footer: the last of the agents, or the first of all.
    private var footerSection: Int? {
        blocks.lastIndex { if case .agents = $0 { return true } else { return false } } ?? (blocks.isEmpty ? nil : 0)
    }

    private func age(since timestamp: Int64) -> String? {
        guard timestamp > 0 else { return nil }
        return relative.localizedString(for: Date(timeIntervalSince1970: TimeInterval(timestamp)), relativeTo: Date())
    }

    func updateSearchResults(for searchController: UISearchController) {
        query = (searchController.searchBar.text ?? "").trimmingCharacters(in: .whitespaces)
        applyFilter()
    }

    private func updateBackground() {
        guard shown.agents.isEmpty && shown.ended.isEmpty else {
            tableView.backgroundView = nil
            return
        }
        let headline: String?
        var detail = listMessage
        var offersStart = false
        if listFailed {
            headline = "Cannot list agents"
        } else if !hasOverview {
            headline = nil
        } else if !query.isEmpty {
            headline = "No matching sessions"
            detail = detail ?? "Nothing matches “\(query)”."
        } else if demo {
            headline = "No sample agents"
            detail = detail ?? "Pull down to refresh."
        } else {
            headline = "No agents running"
            detail = detail ?? "Start one in a directory on \(destination.isEmpty ? "the host" : destination)."
            offersStart = true
        }
        guard headline != nil || detail != nil else {
            tableView.backgroundView = nil
            return
        }
        let label = UILabel()
        label.numberOfLines = 0
        label.textAlignment = .center
        label.adjustsFontForContentSizeCategory = true
        let text = NSMutableAttributedString(
            string: headline ?? "", attributes: [.font: UIFont.preferredFont(forTextStyle: .headline), .foregroundColor: UIColor.label])
        if let detail {
            text.append(NSAttributedString(
                string: (headline == nil ? "" : "\n") + detail,
                attributes: [.font: UIFont.preferredFont(forTextStyle: .subheadline), .foregroundColor: UIColor.secondaryLabel]))
        }
        label.attributedText = text
        label.accessibilityIdentifier = "agentsEmpty"
        var content: [UIView] = [label]
        if offersStart {
            var config = UIButton.Configuration.borderedProminent()
            config.title = "Start an Agent"
            config.image = UIImage(systemName: "plus")
            config.imagePadding = 6
            config.cornerStyle = .capsule
            let start = UIButton(configuration: config, primaryAction: UIAction { [weak self] _ in self?.newAgent() })
            start.accessibilityIdentifier = "emptyNewAgent"
            content.append(start)
        }
        let column = UIStackView(arrangedSubviews: content)
        column.axis = .vertical
        column.alignment = .center
        column.spacing = 16
        let holder = UIView()
        column.translatesAutoresizingMaskIntoConstraints = false
        holder.addSubview(column)
        NSLayoutConstraint.activate([
            column.centerYAnchor.constraint(equalTo: holder.centerYAnchor, constant: -40),
            column.leadingAnchor.constraint(equalTo: holder.layoutMarginsGuide.leadingAnchor, constant: 16),
            column.trailingAnchor.constraint(equalTo: holder.layoutMarginsGuide.trailingAnchor, constant: -16),
        ])
        tableView.backgroundView = holder
    }

    // MARK: table

    override func numberOfSections(in tableView: UITableView) -> Int { blocks.count }

    override func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int {
        switch blocks[section] {
        case .agents(let group): return agents(group).count
        case .ended: return showRecent ? shown.ended.count : 0
        }
    }

    override func tableView(_ tableView: UITableView, heightForHeaderInSection section: Int) -> CGFloat {
        if traitCollection.preferredContentSizeCategory.isAccessibilityCategory { return UITableView.automaticDimension }
        return UIFontMetrics(forTextStyle: .subheadline).scaledValue(for: 36, compatibleWith: traitCollection)
    }

    override func tableView(_ tableView: UITableView, heightForFooterInSection section: Int) -> CGFloat {
        self.tableView(tableView, titleForFooterInSection: section) == nil ? .leastNormalMagnitude : UITableView.automaticDimension
    }

    override func tableView(_ tableView: UITableView, titleForHeaderInSection section: Int) -> String? {
        switch blocks[section] {
        case .agents(let group): return "\(group.title) · \(agents(group).count)"
        case .ended: return query.isEmpty ? nil : "Recent · \(shown.ended.count)"
        }
    }

    override func tableView(_ tableView: UITableView, viewForHeaderInSection section: Int) -> UIView? {
        guard case .ended = blocks[section], query.isEmpty else { return nil }
        let header = tableView.dequeueReusableHeaderFooterView(withIdentifier: RecentSectionHeader.reuse) as! RecentSectionHeader
        header.configure(count: shown.ended.count, expanded: recentExpanded) { [weak self] in
            self?.toggleRecent()
        }
        return header
    }

    private func toggleRecent() {
        recentExpanded.toggle()
        guard let section = blocks.firstIndex(of: .ended) else { return }
        tableView.reloadSections(IndexSet(integer: section), with: .automatic)
    }

    private var listMessage: String? {
        [actionFailure, message].compactMap { $0 }.joined(separator: "\n").nilIfEmpty
    }

    override func tableView(_ tableView: UITableView, titleForFooterInSection section: Int) -> String? {
        guard section == footerSection else { return nil }
        let note = demo ? "Simulated replies; nothing here changes real files." : nil
        return [note, listMessage].compactMap { $0 }.joined(separator: "\n").nilIfEmpty
    }

    override func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        let cell = tableView.dequeueReusableCell(withIdentifier: AgentListCell.reuse, for: indexPath) as! AgentListCell
        if let a = agent(at: indexPath) {
            let badge = a.badge
            let started = age(since: a.started)
            let detail = badge.text == "Idle" ? started ?? badge.text : badge.text
            let spoken = [badge.text, started.map { "Started \($0)" }, a.controller.nilIfEmpty.map { "Attached: \($0)" }]
                .compactMap { $0 }.joined(separator: ", ")
            let project = a.agent.projectName
            let location = [project.nilIfEmpty, a.controller.nilIfEmpty].compactMap { $0 }.joined(separator: " · ")
            cell.configure(id: a.listRowID, name: a.listTitle, cwd: a.cwd, project: location.nilIfEmpty ?? "—",
                           detail: detail, spokenDetail: spoken, color: badge.color,
                           muted: a.listTitle == Agent.firstMessageTitle, progress: pendingRows[a.listRowID])
        } else {
            let session = shown.ended[indexPath.row]
            let when = age(since: session.modified)
            let project = session.cwd.split(separator: "/").last.map(String.init) ?? session.cwd
            cell.configure(id: session.listRowID, name: session.listTitle, cwd: session.cwd,
                           project: project.nilIfEmpty ?? "—", detail: when ?? "Ended",
                           spokenDetail: when.map { "Ended, updated \($0)" } ?? "Ended", color: .secondaryLabel,
                           muted: false, progress: pendingRows[session.listRowID])
        }
        return cell
    }

    override func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) {
        tableView.deselectRow(at: indexPath, animated: true)
        guard !switching else { return }
        navigationItem.searchController?.searchBar.resignFirstResponder()
        if let a = agent(at: indexPath) {
            guard pendingRows[a.listRowID] == nil else { return }
            if a.state == "locked", a.note.isEmpty {
                confirmUnlock(a)
                return
            }
            guard a.note.isEmpty else {
                presentError(MobileError.Failed(message: a.note), from: self, title: "Cannot open “\(a.listTitle)”")
                return
            }
            open(a.agent, smoke: false)
        } else if shown.ended.indices.contains(indexPath.row) {
            resume(shown.ended[indexPath.row])
        }
    }

    private func actions(for a: AgentStatus) -> [Lifecycle.Action] {
        a.actions.compactMap(Lifecycle.Action.init(core:))
    }

    override func tableView(_ tableView: UITableView, trailingSwipeActionsConfigurationForRowAt indexPath: IndexPath) -> UISwipeActionsConfiguration? {
        guard !switching, let a = agent(at: indexPath), pendingRows[a.listRowID] == nil else { return nil }
        let swipes = actions(for: a).reversed().map { action in
            // Confirmation is still pending; the table must not animate a deletion.
            let item = UIContextualAction(style: .normal, title: action.rawValue) { [weak self] _, _, done in
                self?.confirm(action, a)
                done(false)
            }
            item.backgroundColor = action == .stop ? .systemRed : action == .restart ? .systemIndigo : .systemOrange
            return item
        }
        guard !swipes.isEmpty else { return nil }
        let config = UISwipeActionsConfiguration(actions: swipes)
        config.performsFirstActionWithFullSwipe = false
        return config
    }

    override func tableView(_ tableView: UITableView, contextMenuConfigurationForRowAt indexPath: IndexPath, point: CGPoint) -> UIContextMenuConfiguration? {
        if case .ended = blocks[safe: indexPath.section] {
            let s = shown.ended[indexPath.row]
            return UIContextMenuConfiguration(actionProvider: { [weak self] _ in
                guard let self else { return nil }
                let blocked = self.switching || self.resuming || self.pendingRows[s.listRowID] != nil
                return UIMenu(children: [
                    UIAction(title: "Resume", image: UIImage(systemName: "play"), attributes: blocked ? .disabled : []) { _ in
                        self.resume(s)
                    },
                    UIAction(title: "Copy Directory", image: UIImage(systemName: "doc.on.doc")) { _ in UIPasteboard.general.string = s.cwd },
                ])
            })
        }
        guard let a = agent(at: indexPath) else { return nil }
        return UIContextMenuConfiguration(actionProvider: { [weak self] _ in
            guard let self else { return nil }
            let blocked = self.switching || self.pendingRows[a.listRowID] != nil
            var children: [UIMenuElement] = []
            if a.state != "locked", a.note.isEmpty {
                children.append(UIAction(title: "Open", image: UIImage(systemName: "arrow.up.right.square"), attributes: blocked ? .disabled : []) { _ in
                    self.open(a.agent, smoke: false)
                })
            }
            children.append(UIAction(title: "Copy Directory", image: UIImage(systemName: "doc.on.doc")) { _ in
                UIPasteboard.general.string = a.cwd
            })
            for action in self.actions(for: a) {
                var attributes: UIMenuElement.Attributes = action == .stop ? .destructive : []
                if blocked { attributes.insert(.disabled) }
                let item = UIAction(title: action.rawValue, attributes: attributes) { _ in
                    self.confirm(action, a)
                }
                if action == .stop {
                    children.append(UIMenu(options: .displayInline, children: [item]))
                } else {
                    children.append(item)
                }
            }
            return UIMenu(children: children)
        })
    }

    // MARK: actions

    private func setProgress(_ progress: String?, row id: String) {
        pendingRows[id] = progress
        let cell = tableView.visibleCells.first { $0.accessibilityIdentifier == id } as? AgentListCell
        cell?.updateProgress(progress)
        navigationItem.leftBarButtonItem?.isEnabled = !switching && pendingRows.isEmpty
    }

    private func settle(_ id: String) {
        guard navigationController?.viewControllers.contains(where: { $0 === self }) == true else { return }
        settlingRows.insert(id)
        setProgress("Refreshing agents", row: id)
        reload()
    }

    private func recordFailure(_ error: Error, title: String) {
        actionFailure = "\(title): \(inspectionMessage(error))"
        applyFilter()
        if let actionPresenter { presentError(error, from: actionPresenter, title: title) }
    }

    private func confirm(_ action: Lifecycle.Action, _ a: AgentStatus) {
        let id = a.listRowID
        guard !switching, pendingRows[id] == nil, let actionPresenter else { return }
        let name = a.listTitle
        let alert = UIAlertController(title: "\(action.rawValue) “\(name)”?", message: action.message, preferredStyle: .alert)
        alert.addAction(UIAlertAction(title: "Not Now", style: .cancel))
        alert.addAction(UIAlertAction(title: action.rawValue, style: action == .stop ? .destructive : .default) { [weak self] _ in
            guard let self, !self.switching, self.pendingRows[id] == nil else { return }
            self.actionFailure = nil
            self.setProgress(action.accessibilityProgress, row: id)
            Lifecycle.perform(action, id: a.id) { [weak self] error in
                guard let self else { return }
                if let error {
                    self.setProgress(nil, row: id)
                    self.recordFailure(error, title: "\(action.rawValue) failed")
                } else {
                    self.settle(id)
                }
            }
        })
        actionPresenter.present(alert, animated: true)
    }

    private func confirmUnlock(_ a: AgentStatus) {
        let name = a.listTitle
        let alert = UIAlertController(
            title: "Unlock “\(name)”?",
            message: "Its saved credentials are encrypted. This device's SSH key unlocks them if the agent lists it. "
                + "The key is used here and never leaves the device.",
            preferredStyle: .alert)
        alert.addAction(UIAlertAction(title: "Not Now", style: .cancel))
        alert.addAction(UIAlertAction(title: "Open Without Unlocking", style: .default) { [weak self] _ in
            self?.open(a.agent, smoke: false)
        })
        alert.addAction(UIAlertAction(title: "Unlock", style: .default) { [weak self] _ in
            var outcome = ""
            AppModel.shared.run({ outcome = try $0.unlockAgent(id: a.id) }) { error in
                guard let self else { return }
                if let error {
                    presentError(error, from: self, title: "Unlock failed")
                } else {
                    let done = UIAlertController(title: "Unlock", message: outcome, preferredStyle: .alert)
                    done.addAction(UIAlertAction(title: "OK", style: .default))
                    self.present(done, animated: true)
                }
                self.reload()
            }
        })
        present(alert, animated: true)
    }

    private func newAgent() {
        guard !switching, let actionPresenter else { return }
        let draft = DraftAgentViewController(recents: recents, destination: destination) { [weak self, weak actionPresenter] agent in
            actionPresenter?.dismiss(animated: true) { self?.open(agent, smoke: false) }
        }
        let nav = UINavigationController(rootViewController: draft)
        actionPresenter.present(nav, animated: true)
    }

    private func resume(_ session: EndedSession) {
        let id = session.listRowID
        guard isCurrent, !switching, !resuming, pendingRows[id] == nil else { return }
        resuming = true
        openWhenResumed = true
        actionFailure = nil
        setProgress("Resuming session", row: id)
        Lifecycle.resume(session) { [weak self] result in
            guard let self else { return }
            self.resuming = false
            let shouldOpen = self.openWhenResumed
            self.openWhenResumed = false
            switch result {
            case .success(let agent):
                self.recents.remember(session.cwd)
                self.settle(id)
                if shouldOpen, self.actionPresenter != nil { self.open(agent, smoke: false) }
            case .failure(let error):
                self.setProgress(nil, row: id)
                self.recordFailure(error, title: "Could not resume")
            }
        }
    }

    private func open(_ agent: Agent, smoke: Bool) {
        guard isCurrent, !switching, pendingRows[agent.listRowID] == nil else { return }
        let workspace = WorkspaceViewController(
            scope: scope, destination: destination, agent: agent, smoke: smoke, drafts: drafts)
        navigationController?.pushViewController(workspace, animated: !smoke)
    }

    #if DEBUG
    /// The ids in the order listed, and the footer a reader sees.
    var smokeListed: [String] { shown.agents.map(\.id) }
    var smokeFooter: String? { footerSection.flatMap { tableView(tableView, titleForFooterInSection: $0) } }

    func openSample(id: String) {
        guard let agent = agents.first(where: { $0.id == id }) else { return }
        open(agent, smoke: false)
    }

    func smokeSelect(id: String) {
        for (section, block) in blocks.enumerated() {
            guard case .agents(let group) = block, let row = agents(group).firstIndex(where: { $0.id == id }) else { continue }
            tableView(tableView, didSelectRowAt: IndexPath(row: row, section: section))
            return
        }
    }

    /// Opens the first agent in a workspace and hands it to the side-by-side journey.
    func smokeSplit() {
        guard let first = agents.first else { return }
        let workspace = WorkspaceViewController(
            scope: scope, destination: destination, agent: first, smoke: false, drafts: drafts)
        navigationController?.pushViewController(workspace, animated: false)
        SplitSmoke.run(workspace)
    }

    /// Opens the agent the resilience journey names (`-MuSecret` for the secret one, `-MuLegacy` for the one on a
    /// host that admits a single controller) in a workspace and runs it.
    func smokeResume() {
        let arguments = ProcessInfo.processInfo.arguments
        let secret = arguments.contains("-MuSecret")
        let legacy = arguments.contains("-MuLegacy")
        guard let agent = agents.first(where: { $0.id == (legacy ? "keep-3" : secret ? "keep-2" : "keep-1") }) else {
            SmokeConfig.fail("agent not found in \(agents.map { $0.id })")
            return
        }
        let workspace = WorkspaceViewController(
            scope: scope, destination: destination, agent: agent, smoke: false, drafts: drafts)
        navigationController?.pushViewController(workspace, animated: false)
        ResumeSmoke.run(workspace, agent: agent.id, secret: secret, legacy: legacy)
    }

    func smokeOpen(id: String) {
        guard let agent = agents.first(where: { $0.id == id }) else {
            SmokeConfig.fail("agent \(id) not found in \(agents.map { $0.id })")
            return
        }
        open(agent, smoke: true)
    }
    #endif
}
