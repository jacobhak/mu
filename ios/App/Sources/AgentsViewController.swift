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
        title.font = MobileStyle.heading
        for label in [location, status] { label.font = MobileStyle.secondary }
        for label in [title, location, status] { label.adjustsFontForContentSizeCategory = true }
        location.textColor = .secondaryLabel
        location.lineBreakMode = .byTruncatingHead
        status.setContentHuggingPriority(.required, for: .horizontal)
        status.setContentCompressionResistancePriority(.required, for: .horizontal)

        let folder = UIImageView(image: UIImage(systemName: "folder", withConfiguration: UIImage.SymbolConfiguration(textStyle: .subheadline)))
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
        column.spacing = 5
        column.translatesAutoresizingMaskIntoConstraints = false
        contentView.addSubview(column)
        let margins = contentView.layoutMarginsGuide
        NSLayoutConstraint.activate([
            column.leadingAnchor.constraint(equalTo: margins.leadingAnchor),
            column.trailingAnchor.constraint(equalTo: margins.trailingAnchor),
            column.topAnchor.constraint(equalTo: contentView.topAnchor, constant: 12),
            column.bottomAnchor.constraint(equalTo: contentView.bottomAnchor, constant: -12),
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
        title.font = MobileStyle.summary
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
        let minHeight = contentView.heightAnchor.constraint(greaterThanOrEqualToConstant: 48)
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

    func configure(count: Int?, expanded: Bool, onToggle: @escaping () -> Void) {
        self.onToggle = onToggle
        let label = count.map { "Recent · \($0)" } ?? "Recent"
        title.text = label
        chevron.image = UIImage(systemName: expanded ? "chevron.down" : "chevron.right")
        button.accessibilityLabel = label
        button.accessibilityValue = expanded ? "expanded" : "collapsed"
    }
}

final class AgentsViewController: UITableViewController, UISearchResultsUpdating {
    private var firstAppearance = true
    weak var tablet: TabletWorkspace? {
        didSet {
            guard tablet != nil else { return }
            let exit = UIBarButtonItem(image: UIImage(systemName: "chevron.backward"), primaryAction: UIAction { [weak self] _ in
                self?.tablet?.navigationController?.popViewController(animated: true)
            })
            exit.accessibilityLabel = "Back to Connections"
            navigationItem.leftBarButtonItems = [exit, destinationItem].compactMap { $0 }
        }
    }
    private var selection: String?
    private var selectionKey: String { "mu.selectedAgent.\(recents.scope)" }

    func select(_ id: String?) {
        guard selection != id else { return }
        selection = id
        if let id { UserDefaults.standard.set(id, forKey: selectionKey) }
        for path in tableView.indexPathsForVisibleRows ?? [] {
            if let cell = tableView.cellForRow(at: path) { highlight(cell, at: path) }
        }
    }

    private func highlight(_ cell: UITableViewCell, at path: IndexPath) {
        let active = selection != nil && agent(at: path)?.id == selection
        cell.backgroundColor = active ? view.tintColor.withAlphaComponent(0.18) : .secondarySystemGroupedBackground
        if active { cell.accessibilityTraits.insert(.selected) } else { cell.accessibilityTraits.remove(.selected) }
    }

    func restoreSelection() {
        guard let id = UserDefaults.standard.string(forKey: selectionKey),
              let row = full.agents.first(where: { $0.id == id }), row.state != "locked", row.note.isEmpty else { return }
        open(row.agent, smoke: false)
    }

    private var watch: Supervisor?

    private func startWatch() {
        guard let tablet, watch == nil else { return }
        let key = SessionKey(scope: scope, destination: destination, id: "supervisor")
        do {
            let watch = Supervisor(model: try AppModel.shared.openSession(key), initialAgents: full.agents)
            watch.onChange = { [weak self, weak tablet, weak watch] agents, began in
                guard let self, let watch, self.watch === watch else { return }
                if watch.failure == nil { self.refreshIfChanged(agents) }
                tablet?.detail?.agentsChanged(agents, began: began)
            }
            self.watch = watch
            watch.start()
        } catch {
            recordFailure(error, title: "Cannot follow agents")
        }
    }

    func connectWatch() -> Supervisor? {
        startWatch()
        return watch
    }

    @objc func stopWatch() {
        watch?.stop()
        watch = nil
    }

    private func refreshIfChanged(_ live: [AgentStatus]) {
        // Watch rows omit actions, start times and controllers. Fetch full rows only on change.
        guard !loading, !switching, !tableView.isEditing else { return }
        let known = Dictionary(full.agents.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        if known.count != live.count || live.contains(where: { row in
            guard let old = known[row.id] else { return true }
            return old.state != row.state || old.title != row.title || old.note != row.note || old.cwd != row.cwd
        }) { reload() }
    }
    private let scope: String
    private var recents: RecentDirectories
    private var stoppedDirs: [String] = []
    /// Empty: the SSH host's own agents. Otherwise a remote its gateway sources reach.
    private var destination: String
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
    private enum HistoryState { case unloaded, loading, loaded, failed }
    private var history = HistoryState.unloaded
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
    init(agents: [AgentStatus]? = nil, scope: String = "", destination: String = "") {
        self.scope = scope
        self.destination = destination
        self.recents = RecentDirectories(scope: Self.recentScope(scope, destination))
        full = Overview(agents: agents ?? [], sources: false, ended: [], warnings: [])
        shown = full
        hasOverview = agents != nil
        super.init(style: .insetGrouped)
        title = demo ? "Sample workspace" : "Agents"
        #if DEBUG
        let args = ProcessInfo.processInfo.arguments
        // The scripted smoke run opens its agent at once; `-MuSmokeLifecycle` exercises the list.
        smokeRun = args.contains("-MuSmoke") && !args.contains("-MuSmokeLifecycle")
        #endif
    }

    required init?(coder: NSCoder) { fatalError() }

    func discovered(_ discovery: Overview) {
        full = discovery
        hasOverview = true
        updateDestinationMenu()
        applyFilter()
    }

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
        tableView.estimatedRowHeight = 76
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
        search.searchBar.searchTextField.font = MobileStyle.body
        search.searchBar.searchTextField.adjustsFontForContentSizeCategory = true
        search.searchBar.returnKeyType = .done
        navigationItem.searchController = search
        navigationItem.hidesSearchBarWhenScrolling = false
        definesPresentationContext = true
        tableView.keyboardDismissMode = .interactive
        refreshControl = UIRefreshControl()
        refreshControl?.addAction(UIAction { [weak self] _ in self?.reload() }, for: .valueChanged)
        NotificationCenter.default.addObserver(self, selector: #selector(returned), name: UIScene.willEnterForegroundNotification, object: nil)
        NotificationCenter.default.addObserver(self, selector: #selector(stopWatch), name: UIScene.didEnterBackgroundNotification, object: nil)
        applyFilter()
    }

    @objc private func returned() {
        if isCurrent, !smokeRun {
            startWatch()
            reload()
        }
    }

    override func viewWillAppear(_ animated: Bool) {
        super.viewWillAppear(animated)
        guard !smokeRun else { return }
        startWatch()
        if !firstAppearance { reload() }
        firstAppearance = false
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

    private func updateDestinationMenu() {
        guard full.sources else {
            navigationItem.subtitle = nil
            setDestinationItem(nil)
            return
        }
        let current = destination.isEmpty ? "This host" : destination
        navigationItem.subtitle = current
        let choices = UIDeferredMenuElement.uncached { [weak self] complete in
            Lifecycle.destinations { [weak self] result in
                guard let self else { complete([]); return }
                switch result {
                case .success(let found):
                    complete(found.map { d in
                        UIAction(title: d.label, subtitle: d.canStart ? nil : "Cannot start agents",
                                 state: d.name == self.destination ? .on : .off) { [weak self] _ in self?.choose(d) }
                    })
                case .failure(let error):
                    complete([UIAction(title: "Cannot list destinations", subtitle: inspectionMessage(error),
                                       attributes: .disabled) { _ in }])
                }
            }
        }
        let item = UIBarButtonItem(
            title: "Destination", image: UIImage(systemName: "server.rack"), primaryAction: nil,
            menu: UIMenu(title: "Destination", children: [choices]))
        item.accessibilityLabel = "Destination, \(current)"
        item.accessibilityIdentifier = "destination"
        item.isEnabled = !switching && pendingRows.isEmpty
        setDestinationItem(item)
    }

    private var destinationItem: UIBarButtonItem?

    private func setDestinationItem(_ item: UIBarButtonItem?) {
        destinationItem = item
        if tablet != nil {
            navigationItem.leftBarButtonItems = [navigationItem.leftBarButtonItems?.first, item].compactMap { $0 }
        } else {
            navigationItem.leftBarButtonItem = item
        }
    }

    private var switching = false

    private func updateListProgress() {
        let readingHistory = showRecent && history == .loading
        let busy = loading || switching || readingHistory
        listSpinner.accessibilityLabel = switching ? "Switching destination" : readingHistory ? "Loading recent sessions" : "Loading agents"
        progressItem.isHidden = !busy
        if busy { listSpinner.startAnimating() } else { listSpinner.stopAnimating() }
        addButton?.isEnabled = !switching
        destinationItem?.isEnabled = !switching && pendingRows.isEmpty
    }

    private func choose(_ d: Destination) {
        guard !switching, pendingRows.isEmpty, d.name != destination else { return }
        switching = true
        tablet?.detail?.view.isUserInteractionEnabled = false
        generation += 1
        history = .unloaded
        loading = false
        refreshControl?.endRefreshing()
        updateListProgress()
        Lifecycle.select(d.name) { [weak self] result in
            guard let self else { return }
            self.switching = false
            self.tablet?.detail?.view.isUserInteractionEnabled = true
            switch result {
            case .success(let overview):
                self.tablet?.clearDetail()
                self.stopWatch()
                self.destination = d.name
                self.recents = RecentDirectories(scope: Self.recentScope(self.scope, d.name))
                self.recentExpanded = false
                self.stoppedDirs = []
                self.full = overview
                self.message = d.note.isEmpty ? overview.warnings.first : d.note
                self.listFailed = false
                self.actionFailure = nil
                self.updateDestinationMenu()
                self.loadHistoryIfNeeded()
                self.applyFilter()
                self.startWatch()
                self.tablet?.restoreIfWide()
            case .failure(let error):
                self.recordFailure(error, title: "Cannot switch destination")
            }
            self.updateListProgress()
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
        history = .unloaded
        updateListProgress()
        generation += 1
        let mine = generation
        let settling = settlingRows
        Lifecycle.overview { [weak self] result in
            guard let self, mine == self.generation else { return }
            self.loading = false
            self.refreshControl?.endRefreshing()
            self.settlingRows.subtract(settling)
            for id in settling { self.pendingRows[id] = nil }
            switch result {
            case .success(let overview):
                let sourcesChanged = self.full.sources != overview.sources
                self.adopt(overview)
                if sourcesChanged { self.updateDestinationMenu() }
                if self.settlingRows.isEmpty { self.loadHistoryIfNeeded() }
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
            #if DEBUG
            if ProcessInfo.processInfo.arguments.contains("-MuSmokeLifecycle") {
                self.tableView.layoutIfNeeded()
                if self.listFailed { SmokeConfig.fail(self.message ?? "refresh failed") }
                SmokeConfig.elapsed("Agents refresh")
                guard self.history == .unloaded else { SmokeConfig.fail("prefetched history on refresh"); return }
                self.toggleRecent()
            }
            #endif
            // A list that was already running when an action finished can still contain the old state.
            if !self.settlingRows.isEmpty { self.reload() } else { self.updateListProgress() }
        }
    }

    /// A live list carries no history: the last one read stays listed until the next arrives.
    private func adopt(_ live: Overview) {
        guard showRecent, !full.ended.isEmpty else {
            full = live
            return
        }
        let ids = Set(live.agents.map(\.id))
        full = Overview(agents: live.agents, sources: live.sources,
                        ended: full.ended.filter { !ids.contains($0.id) }, warnings: live.warnings)
    }

    private func loadHistoryIfNeeded() {
        guard destination.isEmpty, showRecent, history == .unloaded, !loading, !switching else { return }
        history = .loading
        updateListProgress()
        let live = Overview(agents: full.agents, sources: full.sources, ended: [], warnings: full.warnings)
        let mine = generation
        let dirs = stoppedDirs + recents.all + live.agents.map(\.cwd) + ["~"]
        Lifecycle.recent(live, dirs: dirs) { [weak self] result in
            guard let self, mine == self.generation else { return }
            switch result {
            case .success(let overview):
                self.history = .loaded
                self.full = overview
                self.message = overview.warnings.isEmpty ? nil : overview.warnings.joined(separator: "; ")
            case .failure(let error):
                self.history = .failed
                self.message = "Cannot load recent sessions: \(inspectionMessage(error))"
            }
            self.updateListProgress()
            self.applyFilter()
            #if DEBUG
            if mine > 0, ProcessInfo.processInfo.arguments.contains("-MuSmokeLifecycle") {
                self.tableView.layoutIfNeeded()
                guard self.tableView.smokeFind("ended-old") != nil else {
                    SmokeConfig.fail(self.message ?? "missing requested history")
                    return
                }
                self.adopt(Overview(agents: self.full.agents, sources: self.full.sources, ended: [], warnings: []))
                self.applyFilter()
                self.tableView.layoutIfNeeded()
                guard self.tableView.smokeFind("ended-old") != nil else {
                    SmokeConfig.fail("a live refresh dropped the history")
                    return
                }
                SmokeConfig.ok("terminal listed; history loaded only on expansion")
            }
            #endif
        }
    }

    #if DEBUG
    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        if ProcessInfo.processInfo.arguments.contains("-MuSmokeLifecycle") {
            tableView.layoutIfNeeded()
            guard let row = shown.agents.first, row.actions.isEmpty, row.note.isEmpty,
                  row.state == "waiting", tableView.smokeFind("agent-test1") != nil else {
                SmokeConfig.fail("missing terminal row: \(shown)")
                return
            }
            guard history == .unloaded else { SmokeConfig.fail("prefetched history on connect"); return }
            SmokeConfig.elapsed("Agents including terminal")
            SmokeConfig.beginTiming()
            reload()
        }
    }
    #endif

    private func applyFilter() {
        var found = query.isEmpty ? full : searchOverview(overview: full, query: query)
        // Agents that need an answer first, then running, then the rest with locked ones last; the host's order is
        // kept within a group.
        func rank(_ a: AgentStatus) -> Int { a.group.rawValue * 2 + (a.state == "locked" ? 1 : 0) }
        let ordered = found.agents.sorted { rank($0) < rank($1) }
        found = Overview(agents: ordered, sources: found.sources, ended: found.ended, warnings: found.warnings)
        shown = found
        blocks = AgentGroup.allCases.filter { group in shown.agents.contains { $0.group == group } }.map(Block.agents)
        if destination.isEmpty, hasOverview, query.isEmpty || !shown.ended.isEmpty { blocks.append(.ended) }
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
        loadHistoryIfNeeded()
        updateListProgress()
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
        } else if !hasOverview || (showRecent && history == .loading) {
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
            string: headline ?? "", attributes: [.font: MobileStyle.heading, .foregroundColor: UIColor.label])
        if let detail {
            text.append(NSAttributedString(
                string: (headline == nil ? "" : "\n") + detail,
                attributes: [.font: MobileStyle.summary, .foregroundColor: UIColor.secondaryLabel]))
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

    override func tableView(_ tableView: UITableView, heightForFooterInSection section: Int) -> CGFloat {
        self.tableView(tableView, titleForFooterInSection: section) == nil ? .leastNormalMagnitude : UITableView.automaticDimension
    }

    override func tableView(_ tableView: UITableView, viewForHeaderInSection section: Int) -> UIView? {
        if case .agents(let group) = blocks[section] {
            return MobileStyle.sectionLabel("\(group.title) · \(agents(group).count)")
        }
        if !query.isEmpty { return MobileStyle.sectionLabel("Recent · \(shown.ended.count)") }
        let header = tableView.dequeueReusableHeaderFooterView(withIdentifier: RecentSectionHeader.reuse) as! RecentSectionHeader
        let count = history == .loaded || !shown.ended.isEmpty ? shown.ended.count : nil
        header.configure(count: count, expanded: recentExpanded) { [weak self] in
            self?.toggleRecent()
        }
        return header
    }

    private func toggleRecent() {
        recentExpanded.toggle()
        if history == .failed { history = .unloaded }
        loadHistoryIfNeeded()
        updateListProgress()
        updateBackground()
        guard let section = blocks.firstIndex(of: .ended) else { return }
        tableView.reloadSections(IndexSet(integer: section), with: .automatic)
    }

    private var listMessage: String? {
        [actionFailure, message].compactMap { $0 }.joined(separator: "\n").nilIfEmpty
    }

    override func tableView(_ tableView: UITableView, titleForFooterInSection section: Int) -> String? {
        if case .ended = blocks[section], recentExpanded, history == .loaded, shown.ended.isEmpty, message == nil {
            return "No recent sessions."
        }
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
        if tablet != nil { highlight(cell, at: indexPath) }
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
            // Actions run asynchronously and show row progress; the table must not animate a deletion.
            let item = UIContextualAction(style: .normal, title: action.rawValue) { [weak self] _, _, done in
                self?.handle(action, a)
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
                if let detail = self.tablet?.detail, detail.canCompare, self.selection != a.id {
                    let beside = UIAction(title: "Open Beside", image: UIImage(systemName: "rectangle.split.2x1"), attributes: blocked ? .disabled : []) { [weak detail] _ in
                        detail?.open(a.agent, beside: true)
                    }
                    beside.accessibilityIdentifier = "beside-\(a.id)"
                    children.append(beside)
                }
            }
            children.append(UIAction(title: "Copy Directory", image: UIImage(systemName: "doc.on.doc")) { _ in
                UIPasteboard.general.string = a.cwd
            })
            for action in self.actions(for: a) {
                var attributes: UIMenuElement.Attributes = action == .stop ? .destructive : []
                if blocked { attributes.insert(.disabled) }
                let item = UIAction(title: action.rawValue, attributes: attributes) { _ in
                    self.handle(action, a)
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
        destinationItem?.isEnabled = !switching && pendingRows.isEmpty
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

    private func handle(_ action: Lifecycle.Action, _ a: AgentStatus) {
        guard let message = action.confirmationMessage else {
            perform(action, a)
            return
        }
        let id = a.listRowID
        guard !switching, pendingRows[id] == nil, let actionPresenter else { return }
        let name = a.listTitle
        let alert = UIAlertController(title: "\(action.rawValue) “\(name)”?", message: message, preferredStyle: .alert)
        alert.addAction(UIAlertAction(title: "Not Now", style: .cancel))
        alert.addAction(UIAlertAction(title: action.rawValue, style: .default) { [weak self] _ in
            self?.perform(action, a)
        })
        actionPresenter.present(alert, animated: true)
    }

    private func perform(_ action: Lifecycle.Action, _ a: AgentStatus) {
        let id = a.listRowID
        guard !switching, pendingRows[id] == nil else { return }
        actionFailure = nil
        setProgress(action.accessibilityProgress, row: id)
        Lifecycle.perform(action, id: a.id) { [weak self] error in
            guard let self else { return }
            if let error {
                self.setProgress(nil, row: id)
                self.recordFailure(error, title: "\(action.rawValue) failed")
            } else {
                // The last live row in this directory may just have disappeared.
                if action == .stop, self.destination.isEmpty {
                    self.stoppedDirs = [a.cwd] + self.stoppedDirs.filter { $0 != a.cwd }.prefix(4)
                }
                self.settle(id)
            }
        }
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
                self.setProgress(nil, row: id)
                if shouldOpen, self.actionPresenter != nil {
                    self.open(Agent(id: agent.id, title: session.title, cwd: agent.cwd), smoke: false)
                } else if self.isCurrent {
                    self.reload()
                }
            case .failure(let error):
                self.setProgress(nil, row: id)
                self.recordFailure(error, title: "Could not resume")
            }
        }
    }

    private func open(_ agent: Agent, smoke: Bool) {
        guard isCurrent, !switching, pendingRows[agent.listRowID] == nil else { return }
        if let detail = tablet?.detail {
            detail.open(agent, beside: false)
            return
        }
        let workspace = WorkspaceViewController(
            scope: scope, destination: destination, agent: agent, smoke: smoke, drafts: drafts,
            initialAgents: !loading && !listFailed && full.agents.contains(where: { $0.id == agent.id }) ? full.agents : nil)
        if let tablet {
            tablet.showDetail(workspace)
        } else {
            navigationController?.pushViewController(workspace, animated: !smoke)
        }
    }

    #if DEBUG
    private var agents: [Agent] { full.agents.map(\.agent) }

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
            scope: scope, destination: destination, agent: first, smoke: false, drafts: drafts, initialAgents: full.agents)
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
            scope: scope, destination: destination, agent: agent, smoke: false, drafts: drafts, initialAgents: full.agents)
        SmokeConfig.beginTiming()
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
