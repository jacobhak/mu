import UIKit

private extension String {
    var nilIfEmpty: String? { isEmpty ? nil : self }
}

private extension Array {
    subscript(safe index: Int) -> Element? { indices.contains(index) ? self[index] : nil }
}

private final class AgentListCell: UITableViewCell {
    static let reuse = "agentListRow"
    private let title = UILabel.themed()
    private let location = UILabel.themed()
    private let pullRequest = UILabel.themed()
    private let status = UILabel.themed()
    var detail: String? { status.text }
    private let spinner = UIActivityIndicatorView(style: .medium)
    private let metadata = UIStackView()

    override init(style: UITableViewCell.CellStyle, reuseIdentifier: String?) {
        super.init(style: style, reuseIdentifier: reuseIdentifier)
        title.font = MobileStyle.heading
        for label in [location, status] { label.font = MobileStyle.secondary }
        for label in [title, location, status] { label.adjustsFontForContentSizeCategory = true }
        location.textColor = .themeSecondaryLabel
        location.lineBreakMode = .byTruncatingHead
        status.setContentHuggingPriority(.required, for: .horizontal)
        status.setContentCompressionResistancePriority(.required, for: .horizontal)

        let folder = UIImageView(image: UIImage(systemName: "folder", withConfiguration: UIImage.SymbolConfiguration(textStyle: .subheadline)))
        folder.tintColor = .themeTertiaryLabel
        folder.adjustsImageSizeForAccessibilityContentSizeCategory = true
        folder.setContentHuggingPriority(.required, for: .horizontal)
        folder.setContentCompressionResistancePriority(.required, for: .horizontal)
        let project = UIStackView(arrangedSubviews: [folder, location])
        project.alignment = .center
        project.spacing = 4
        pullRequest.setContentHuggingPriority(.required, for: .horizontal)
        pullRequest.setContentCompressionResistancePriority(.required, for: .horizontal)
        metadata.addArrangedSubview(project)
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
                   color: UIColor, muted: Bool, progress: String?, pr: LinkedPrBadge? = nil) {
        title.text = name
        title.textColor = muted ? .themeSecondaryLabel : .themeLabel
        location.text = project
        status.text = detail
        status.textColor = color
        accessibilityIdentifier = id
        pullRequest.attributedText = pr.map {
            prAttributed([[PrPart($0.title, symbol: $0.symbol, color: $0.color)]], font: MobileStyle.secondary)
        }
        // A pending stack-view hide can outlive the row that requested it.
        if pr == nil {
            pullRequest.removeFromSuperview()
        } else if pullRequest.superview == nil {
            metadata.insertArrangedSubview(pullRequest, at: 1)
        }
        if detail.isEmpty {
            status.removeFromSuperview()
        } else if status.superview == nil {
            metadata.addArrangedSubview(status)
        }
        accessibilityLabel = [name, cwd, spokenDetail, pr?.label].compactMap { $0?.nilIfEmpty }.joined(separator: ", ")
        spinner.accessibilityIdentifier = "\(id)-progress"
        updateProgress(progress)
        #if DEBUG && targetEnvironment(simulator)
        if ProcessInfo.processInfo.arguments.contains("-MuInspectAgentRows") {
            isAccessibilityElement = false
            accessibilityLabel = nil
            title.accessibilityIdentifier = "\(id)-title"
            pullRequest.accessibilityIdentifier = "\(id)-pr"
            status.accessibilityIdentifier = "\(id)-status"
        }
        #endif
    }

    func updateProgress(_ progress: String?) {
        let pending = progress != nil
        accessoryView = pending ? spinner : nil
        if pending { spinner.startAnimating() } else { spinner.stopAnimating() }
        selectionStyle = pending ? .none : .default
        accessibilityValue = progress
    }
}

private final class SectionToggleHeader: UITableViewHeaderFooterView {
    static let reuse = "sectionToggleHeader"
    private let button = UIButton(type: .system)
    private let title = UILabel.themed()
    private let chevron = UIImageView()
    private var topSpacerConstraint: NSLayoutConstraint!
    private var onToggle: (() -> Void)?

    override init(reuseIdentifier: String?) {
        super.init(reuseIdentifier: reuseIdentifier)
        title.font = MobileStyle.summary
        title.adjustsFontForContentSizeCategory = true
        title.textColor = .themeSecondaryLabel
        title.numberOfLines = 0
        chevron.preferredSymbolConfiguration = UIImage.SymbolConfiguration(textStyle: .caption1, scale: .small)
        chevron.tintColor = .themeSecondaryLabel
        chevron.contentMode = .center

        let row = UIStackView(arrangedSubviews: [title, chevron])
        row.alignment = .center
        row.spacing = 6
        row.isUserInteractionEnabled = false
        row.accessibilityElementsHidden = true
        row.translatesAutoresizingMaskIntoConstraints = false

        button.addAction(UIAction { [weak self] _ in self?.onToggle?() }, for: .touchUpInside)
        button.translatesAutoresizingMaskIntoConstraints = false
        button.addSubview(row)
        contentView.addSubview(button)
        let minHeight = button.heightAnchor.constraint(greaterThanOrEqualToConstant: 48)
        minHeight.priority = .defaultHigh
        topSpacerConstraint = button.topAnchor.constraint(equalTo: contentView.topAnchor, constant: 0)
        NSLayoutConstraint.activate([
            minHeight,
            topSpacerConstraint,
            button.leadingAnchor.constraint(equalTo: contentView.leadingAnchor),
            button.trailingAnchor.constraint(equalTo: contentView.trailingAnchor),
            button.bottomAnchor.constraint(equalTo: contentView.bottomAnchor),
            row.leadingAnchor.constraint(equalTo: contentView.layoutMarginsGuide.leadingAnchor),
            row.trailingAnchor.constraint(lessThanOrEqualTo: contentView.layoutMarginsGuide.trailingAnchor),
            row.topAnchor.constraint(greaterThanOrEqualTo: button.topAnchor, constant: 14),
            row.bottomAnchor.constraint(equalTo: button.bottomAnchor, constant: -6),
        ])
    }

    required init?(coder: NSCoder) { fatalError() }

    func configure(
        name: String,
        count: String?,
        expanded: Bool,
        identifier: String,
        topSpacer: CGFloat = 0,
        onToggle: @escaping () -> Void
    ) {
        self.onToggle = onToggle
        let label = count.map { "\(name) · \($0)" } ?? name
        title.text = label
        chevron.isHidden = false
        chevron.image = UIImage(systemName: expanded ? "chevron.down" : "chevron.right")
        button.isUserInteractionEnabled = true
        button.accessibilityTraits = [.header, .button]
        button.accessibilityIdentifier = identifier
        button.accessibilityLabel = label
        button.accessibilityValue = expanded ? "expanded" : "collapsed"
        topSpacerConstraint.constant = topSpacer
    }

    func configureStatic(name: String, count: String?, topSpacer: CGFloat = 0) {
        self.onToggle = nil
        let label = count.map { "\(name) · \($0)" } ?? name
        title.text = label
        chevron.isHidden = true
        button.isUserInteractionEnabled = false
        button.accessibilityTraits = .header
        button.accessibilityIdentifier = nil
        button.accessibilityLabel = label
        button.accessibilityValue = nil
        topSpacerConstraint.constant = topSpacer
    }

    func setTopSpacer(_ height: CGFloat) {
        topSpacerConstraint.constant = height
    }
}

private final class HostUpdates: ThemedTableViewController {
    private struct Row {
        let name: String
        let runtime: String?
        var detail: String
        var available: Bool
        var installing = false
    }

    private let host: String
    private let refresh: () -> Void
    private weak var item: UIBarButtonItem?
    private var update: HostUpdate?
    private var rows: [Row] = []
    private var checkError: String?
    private var busy = false
    private let navSpinner = UIActivityIndicatorView(style: .medium)

    private var availableCount: Int { rows.filter(\.available).count }
    private var muAvailable: Bool { rows.contains { $0.runtime == nil && $0.available } }

    init(host: String, refresh: @escaping () -> Void) {
        self.host = host
        self.refresh = refresh
        super.init(style: .insetGrouped)
        title = "Software Updates"
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        tableView.accessibilityIdentifier = "softwareUpdates"
        navigationItem.leftBarButtonItem = UIBarButtonItem(systemItem: .close, primaryAction: UIAction { [weak self] _ in
            self?.dismiss(animated: true)
        })
        let pull = UIRefreshControl()
        pull.addAction(UIAction { [weak self] _ in self?.check() }, for: .valueChanged)
        refreshControl = pull
        syncChrome()
    }

    func check(item: UIBarButtonItem) {
        self.item = item
        check()
    }

    private func check() {
        guard !busy else {
            refreshControl?.endRefreshing()
            return
        }
        busy = true
        checkError = nil
        syncChrome()
        AppModel.shared.call({ try $0.checkHostUpdate() }) { [weak self] result in
            guard let self else { return }
            self.busy = false
            self.refreshControl?.endRefreshing()
            switch result {
            case .success(let update):
                self.update = update
                self.rows = update.items().map {
                    Row(name: $0.name, runtime: $0.runtime, detail: $0.detail, available: $0.available)
                }
                self.checkError = nil
            case .failure(let error):
                self.update = nil
                self.rows = []
                self.checkError = inspectionMessage(error)
            }
            self.syncChrome()
        }
    }

    private func confirmInstall(indices: [Int], all: Bool) {
        guard !busy, let update, !indices.isEmpty else { return }
        let includesMu = indices.contains { rows[$0].runtime == nil }
        let message = includesMu
            ? "Updating mu restarts idle agents on an older build. Busy agents keep running and agents waiting for answers stay paused."
            : "Run the CLI updater on \(host). Running agents are not restarted."
        let alert = UIAlertController(title: "Install software updates?", message: message, preferredStyle: .alert)
        alert.addAction(UIAlertAction(title: "Cancel", style: .cancel))
        alert.addAction(UIAlertAction(title: all ? "Update All" : "Update", style: .default) { [weak self] _ in
            self?.runInstalls(update: update, queue: indices)
        })
        present(alert, animated: true)
    }

    private func runInstalls(update: HostUpdate, queue: [Int]) {
        guard !busy, !queue.isEmpty else { return }
        busy = true
        syncChrome()
        installNext(update: update, remaining: queue)
    }

    private func installNext(update: HostUpdate, remaining: [Int]) {
        guard let index = remaining.first, rows.indices.contains(index) else {
            busy = false
            syncChrome()
            return
        }
        let rest = Array(remaining.dropFirst())
        let runtime = rows[index].runtime
        rows[index].installing = true
        syncChrome()
        AppModel.shared.call({ try $0.installHostSoftware(update: update, runtime: runtime) }) { [weak self] result in
            guard let self, self.rows.indices.contains(index) else { return }
            switch result {
            case .failure(let error):
                self.rows[index].installing = false
                self.rows[index].available = false
                self.rows[index].detail = "Update failed: \(inspectionMessage(error))"
                self.syncChrome()
                self.installNext(update: update, remaining: rest)
            case .success(let summary):
                if runtime != nil {
                    self.rows[index].installing = false
                    self.rows[index].available = false
                    self.rows[index].detail = summary
                    self.syncChrome()
                    self.installNext(update: update, remaining: rest)
                } else {
                    self.rows[index].detail = "Updated · Restarting idle agents"
                    self.syncChrome()
                    AppModel.shared.call({ try $0.restartStaleAgents() }) { [weak self] restartResult in
                        guard let self, self.rows.indices.contains(index) else { return }
                        self.rows[index].installing = false
                        self.rows[index].available = false
                        switch restartResult {
                        case .success(let restartSummary):
                            self.rows[index].detail = "Updated · \(restartSummary)"
                        case .failure(let error):
                            self.rows[index].detail = "Updated · \(inspectionMessage(error))"
                        }
                        self.refresh()
                        self.syncChrome()
                        self.installNext(update: update, remaining: rest)
                    }
                }
            }
        }
    }

    private func syncChrome() {
        let count = availableCount
        if busy {
            item?.badge = nil
            item?.accessibilityValue = rows.isEmpty ? "Checking for updates" : "Updating software"
            navSpinner.startAnimating()
            navigationItem.rightBarButtonItem = UIBarButtonItem(customView: navSpinner)
        } else {
            navSpinner.stopAnimating()
            if count > 0 {
                item?.badge = .indicator()
                item?.accessibilityValue = count == 1 ? "1 update available" : "\(count) updates available"
                let all = UIBarButtonItem(title: "Update All", primaryAction: UIAction { [weak self] _ in
                    guard let self else { return }
                    // Replace mu last: the installer can replace the bundled runtime launcher too.
                    let targets = self.rows.indices.reversed().filter { self.rows[$0].available }
                    self.confirmInstall(indices: targets, all: true)
                })
                all.accessibilityIdentifier = "updateAllSoftware"
                navigationItem.rightBarButtonItem = all
            } else {
                item?.badge = nil
                item?.accessibilityValue = checkError != nil ? "Couldn’t check for updates" : "All software is up to date"
                navigationItem.rightBarButtonItem = nil
            }
        }

        // The automatic check starts before presentation. Setting the overlay can load
        // the view and re-enter syncChrome from viewDidLoad, installing it twice.
        guard isViewLoaded else { return }
        if rows.isEmpty && busy {
            var content = UIContentUnavailableConfiguration.loading()
            content.text = "Checking for updates"
            content.secondaryText = host
            contentUnavailableConfiguration = content
        } else if rows.isEmpty, let checkError {
            var content = UIContentUnavailableConfiguration.empty()
            content.text = "Couldn’t check for updates"
            content.secondaryText = "\(host)\n\(checkError)"
            content.button = .tinted()
            content.button.title = "Check Again"
            content.buttonProperties.primaryAction = UIAction { [weak self] _ in self?.check() }
            contentUnavailableConfiguration = content
        } else {
            contentUnavailableConfiguration = nil
        }
        tableView.reloadData()
    }

    override func numberOfSections(in tableView: UITableView) -> Int {
        rows.isEmpty ? 0 : 2
    }

    override func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int {
        section == 0 ? rows.count : 1
    }

    override func tableView(_ tableView: UITableView, titleForHeaderInSection section: Int) -> String? {
        section == 0 ? host : nil
    }

    override func tableView(_ tableView: UITableView, titleForFooterInSection section: Int) -> String? {
        if section == 0 && muAvailable {
            return "Updating mu restarts idle agents on an older build. Busy agents keep running and agents waiting for answers stay paused."
        }
        return nil
    }

    override func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        if indexPath.section == 1 {
            let cell = UITableViewCell(style: .default, reuseIdentifier: nil)
            var config = cell.defaultContentConfiguration().themed()
            config.text = "Check Again"
            config.textProperties.color = busy ? .themeTertiaryLabel : view.tintColor
            config.textProperties.alignment = .center
            cell.contentConfiguration = config
            cell.selectionStyle = busy ? .none : .default
            cell.accessibilityTraits = .button
            cell.accessibilityIdentifier = "checkUpdatesAgain"
            return cell
        }
        let row = rows[indexPath.row]
        let cell = UITableViewCell(style: .subtitle, reuseIdentifier: nil)
        var config = cell.defaultContentConfiguration().themed()
        config.text = row.name
        config.secondaryText = row.detail
        config.secondaryTextProperties.color = .themeSecondaryLabel
        config.secondaryTextProperties.numberOfLines = 0
        cell.contentConfiguration = config
        cell.selectionStyle = .none
        cell.accessibilityIdentifier = "software-\(row.runtime ?? "mu")"
        if row.installing {
            let spinner = UIActivityIndicatorView(style: .medium)
            spinner.startAnimating()
            cell.accessoryView = spinner
        } else if row.available && !busy {
            var buttonConfig = UIButton.Configuration.tinted()
            buttonConfig.title = "Update"
            buttonConfig.buttonSize = .small
            let button = UIButton(configuration: buttonConfig, primaryAction: UIAction { [weak self] _ in
                self?.confirmInstall(indices: [indexPath.row], all: false)
            })
            button.sizeToFit()
            button.accessibilityIdentifier = "update-\(row.runtime ?? "mu")"
            cell.accessoryView = button
        } else {
            cell.accessoryView = nil
        }
        return cell
    }

    override func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) {
        tableView.deselectRow(at: indexPath, animated: true)
        if indexPath.section == 1 && !busy { check() }
    }
}

final class AgentsViewController: ThemedTableViewController, UISearchResultsUpdating {
    private var firstAppearance = true
    weak var tablet: TabletWorkspace? {
        didSet {
            guard tablet != nil else { return }
            let exit = UIBarButtonItem(image: UIImage(systemName: "chevron.backward"), primaryAction: UIAction { [weak self] _ in
                self?.tablet?.navigationController?.popViewController(animated: true)
            })
            exit.accessibilityLabel = "Back to Connections"
            navigationItem.leftBarButtonItem = exit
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
        cell.applyThemeBackground(active ? view.tintColor.withAlphaComponent(0.18) : nil)
        if active { cell.accessibilityTraits.insert(.selected) } else { cell.accessibilityTraits.remove(.selected) }
    }

    var restoresSelection = true

    /// The selection names a conversation, so it comes back whether or not an agent still runs it.
    func restoreSelection() {
        guard restoresSelection, let id = UserDefaults.standard.string(forKey: selectionKey) else { return }
        if let row = full.agents.first(where: { $0.id == id }) {
            if row.state != "locked" { open(row.agent, smoke: false) }
            return
        }
        HostSessions.row(id: id) { [weak self] result in
            guard let self, self.tablet?.detail == nil, case .success(let found) = result, let row = found.row else { return }
            self.openConversation(row)
        }
    }

    let prBadges = PrBadges()
    private var prRequest = 0
    private var prLinks: [PrLinkRow] = []
    private let prRefresh = PrRefresh()

    private func reconfigurePullRequests() {
        let paths = (tableView.indexPathsForVisibleRows ?? []).filter { agent(at: $0)?.prLinks.isEmpty == false }
        if !paths.isEmpty { tableView.reconfigureRows(at: paths) }
    }

    private func refreshPullRequests(force: Bool) {
        let links = full.agents.compactMap { $0.prLinks.last(where: \.isGitHub) }
        guard !links.isEmpty || !prLinks.isEmpty else { return }
        let changed = links != prLinks
        prLinks = links
        prRefresh.schedule(immediately: force || changed) { [weak self] in self?.loadPullRequests(links) }
    }

    private func loadPullRequests(_ links: [PrLinkRow]) {
        let now = ProcessInfo.processInfo.systemUptime
        prRequest += 1
        let request = prRequest
        guard !links.isEmpty, let client = try? AppModel.shared.makeClient() else {
            prBadges.update([], started: now, replacingList: true)
            return
        }
        let requested = links + prBadges.visibleLinks
        SettingsHost(client: client, scope: scope).load({ try $0.githubPullRequestSummaries(links: requested) }) {
            [weak self] result in
            guard let self, request == prRequest, case .success(let rows) = result else { return }
            prBadges.update(rows, started: now, replacingList: true)
        }
    }

    private var watch: Supervisor?
    private weak var observedWorkspace: WorkspaceViewController?
    private let alertBanner = AgentAlertBanner()
    private var waitingAlerts: [AgentStatus] = []
    private var finishedAlert: AgentStatus?

    private func startWatch() {
        if let watch {
            watch.start()
            return
        }
        let key = SessionKey(scope: scope, id: "supervisor")
        do {
            let watch = Supervisor(model: try AppModel.shared.openSession(key), initialAgents: full.agents)
            watch.onChange = { [weak self, weak watch] agents, transitions in
                guard let self, let watch, self.watch === watch else { return }
                if watch.failure == nil { self.refreshIfChanged(agents) }
                if let workspace = self.observedWorkspace {
                    workspace.agentsChanged(agents, transitions: transitions)
                } else {
                    self.updateAlerts(agents, transitions: transitions)
                }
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

    func workspaceRemoved(_ workspace: WorkspaceViewController) {
        guard observedWorkspace === workspace else { return }
        observedWorkspace = nil
        watch?.setAttachedAgents([])
        watch?.refresh()
    }

    func stopWatch() {
        watch?.stop()
        watch = nil
    }

    @objc private func pauseWatch() {
        watch?.stop()
        waitingAlerts.removeAll()
        finishedAlert = nil
        refreshAlertBanner()
    }

    private func updateAlerts(_ agents: [AgentStatus], transitions: AgentTransitions) {
        let active = isCurrent && viewIfLoaded?.window?.windowScene?.activationState == .foregroundActive
        if AgentNotification.waiting.showsBanner {
            var waiting = Set(waitingAlerts.map(\.id))
            if active { waiting.formUnion(transitions.waiting.map(\.id)) }
            waitingAlerts = agents.filter { waiting.contains($0.id) && $0.state == "waiting" }
        }
        if let finishedAlert, !agents.contains(where: { $0.id == finishedAlert.id && $0.state == "idle" }) { self.finishedAlert = nil }
        if active {
            if !transitions.waiting.isEmpty { AgentNotification.waiting.playHaptic() }
            if let finished = transitions.finished.first {
                if AgentNotification.finished.showsBanner { finishedAlert = finished }
                AgentNotification.finished.playHaptic()
            }
        }
        refreshAlertBanner()
    }

    @objc private func refreshAlertBanner() {
        if !AgentNotification.waiting.showsBanner { waitingAlerts.removeAll() }
        if !AgentNotification.finished.showsBanner { finishedAlert = nil }
        alertBanner.show(waiting: waitingAlerts, finished: finishedAlert?.listTitle)
        layoutAlertBanner()
    }

    private func layoutAlertBanner() {
        if alertBanner.isHidden {
            if tableView.tableHeaderView === alertBanner { tableView.tableHeaderView = nil }
            return
        }
        let width = tableView.bounds.width
        guard width > 0 else { return }
        let size = alertBanner.systemLayoutSizeFitting(CGSize(width: width, height: 0),
                                                       withHorizontalFittingPriority: .required, verticalFittingPriority: .fittingSizeLevel)
        if tableView.tableHeaderView !== alertBanner || alertBanner.frame.size != size {
            alertBanner.frame.size = size
            tableView.tableHeaderView = alertBanner
        }
    }

    private func refreshIfChanged(_ live: [AgentStatus]) {
        // Watch rows omit actions, start times and controllers. Fetch full rows only on change.
        guard !loading, !tableView.isEditing else { return }
        let known = Dictionary(full.agents.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        if known.count != live.count || live.contains(where: { row in
            guard let old = known[row.id] else { return true }
            return old.state != row.state || old.title != row.title || old.cwd != row.cwd
                || (row.state == "idle" && old.modified != row.modified)
        }) {
            reload(refreshPRs: false)
            return
        }
        // Another client can archive or restore a session without changing any live agent.
        if isCurrent, !membershipPending, pendingRows.isEmpty, history != .loading, !loadingMore {
            loadMembership(poll: true)
        }
        let stale = (tableView.indexPathsForVisibleRows ?? []).filter { path in
            guard let agent = agent(at: path), agent.state == "idle", let age = age(since: agent.modified),
                  let cell = tableView.cellForRow(at: path) as? AgentListCell else { return false }
            return cell.detail != age
        }
        if !stale.isEmpty { tableView.reconfigureRows(at: stale) }
    }
    private let scope: String
    private let recents: RecentDirectories
    private var stoppedDirs: [String] = []
    private let drafts = DraftStore()
    private var full: Overview
    private var shown: Overview
    private enum Block: Equatable {
        case agents(AgentGroup)
        case ended
    }
    /// The sections on screen: agents by what they need from the reader, then ended sessions; empty ones are absent.
    private var blocks: [Block] = []
    private var collapsedGroups: Set<AgentGroup> = []
    private var recentExpanded = false
    private var showRecent: Bool { recentExpanded || !query.isEmpty }
    private var bottomPinSpacer: CGFloat = 0
    private var pinnedBlock: Block?
    private var updatingBottomPin = false
    private var query = ""
    private var message: String?
    private var hasOverview: Bool
    private var listFailed = false
    private var actionFailure: String?
    private var generation = 0
    private var loading = false
    private enum HistoryState { case unloaded, loading, loaded, failed }
    private var history = HistoryState.unloaded
    /// The host's lifecycle rows; `nil` on a host without them, or until it has answered. The list is then the
    /// live agents and the recent sessions.
    private var members: Membership?
    var readMembership = HostSessions.membership
    private var membershipPending = false
    private var membershipGeneration = 0
    private var archivedRows: [SessionRow] = []
    private var archivedCursor: String?
    private var archivedPages = 1
    private var loadingMore = false
    /// Agents listed before, for what a session keeps after its process ends.
    private var knownAgents: [String: AgentStatus] = [:]
    private let undoBanner = UndoBanner()
    private var pendingRows: [String: String] = [:]
    private var settlingRows: Set<String> = []
    private var resuming = false
    private var openWhenResumed = false
    private lazy var updates = HostUpdates(host: demo ? "Sample workspace" : scope) { [weak self] in
        self?.reload()
    }
    private lazy var updateItem = UIBarButtonItem(image: UIImage(systemName: "arrow.down.circle"), primaryAction: UIAction { [weak self] _ in
        guard let self, let presenter = self.actionPresenter else { return }
        presentSheet(self.updates, from: presenter, medium: true)
    })
    private let listSpinner = UIActivityIndicatorView(style: .medium)
    private lazy var progressItem = UIBarButtonItem(customView: listSpinner)
    private var smokeRun = false
    private let relative = RelativeDateTimeFormatter()
    private var demo: Bool { AppModel.shared.isDemo }

    /// `scope` keeps remembered directories apart per host and profile, e.g. "host:port:profile".
    init(agents: [AgentStatus]? = nil, scope: String = "") {
        self.scope = scope
        self.recents = RecentDirectories(scope: scope)
        full = Overview(agents: agents ?? [], ended: [], warnings: [])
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

    func openMoved(id: String) {
        guard let agent = full.agents.first(where: { $0.id == id })?.agent else { return }
        open(agent, smoke: false)
    }

    func discovered(_ discovery: Overview) {
        full = discovery
        remember(discovery.agents)
        hasOverview = true
        applyFilter()
    }

    private func remember(_ agents: [AgentStatus]) {
        for agent in agents { knownAgents[agent.id] = agent }
    }

    private func openSettings() {
        guard let client = try? AppModel.shared.makeClient() else { return }
        presentSettings(from: self, context: SettingsContext(
            scope: scope, client: client, session: nil, agent: nil))
    }

    override func viewDidLoad() {
        super.viewDidLoad()
        tableView.accessibilityIdentifier = "agents"
        tableView.register(AgentListCell.self, forCellReuseIdentifier: AgentListCell.reuse)
        tableView.register(UITableViewCell.self, forCellReuseIdentifier: "loadMore")
        undoBanner.translatesAutoresizingMaskIntoConstraints = false
        undoBanner.onVisibilityChange = { [weak self] in self?.view.setNeedsLayout() }
        tableView.addSubview(undoBanner)
        NSLayoutConstraint.activate([
            undoBanner.leadingAnchor.constraint(equalTo: tableView.frameLayoutGuide.leadingAnchor, constant: 16),
            undoBanner.trailingAnchor.constraint(equalTo: tableView.frameLayoutGuide.trailingAnchor, constant: -16),
            undoBanner.bottomAnchor.constraint(equalTo: tableView.safeAreaLayoutGuide.bottomAnchor, constant: -12),
        ])
        tableView.register(SectionToggleHeader.self, forHeaderFooterViewReuseIdentifier: SectionToggleHeader.reuse)
        tableView.rowHeight = UITableView.automaticDimension
        tableView.estimatedRowHeight = 76
        tableView.sectionHeaderHeight = UITableView.automaticDimension
        tableView.estimatedSectionHeaderHeight = 48
        relative.unitsStyle = .abbreviated
        let add = UIBarButtonItem(systemItem: .add, primaryAction: UIAction { [weak self] _ in self?.newAgent() })
        add.accessibilityIdentifier = "newAgent"
        listSpinner.accessibilityIdentifier = "agentsLoading"
        updateItem.accessibilityIdentifier = "hostUpdates"
        updateItem.accessibilityLabel = "Software Update"
        let settings = UIBarButtonItem(image: UIImage(systemName: "gearshape"), primaryAction: UIAction { [weak self] _ in
            self?.openSettings()
        })
        settings.accessibilityLabel = "Settings"
        settings.accessibilityIdentifier = "agentsSettings"
        let usage = UIBarButtonItem(image: UIImage(systemName: "chart.bar"), primaryAction: UIAction { [weak self] _ in
            guard let self else { return }
            showUsage(from: self)
        })
        usage.accessibilityLabel = "Usage"
        usage.accessibilityIdentifier = "hostUsage"
        let archive = UIBarButtonItem(image: UIImage(systemName: "archivebox"), primaryAction: UIAction { [weak self] _ in
            self?.showArchive()
        })
        archive.accessibilityLabel = "Session Archive"
        archive.accessibilityIdentifier = "showSessionArchive"
        navigationItem.rightBarButtonItems = [progressItem]
        toolbarItems = [updateItem, settings, usage, archive, .flexibleSpace(), add]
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
        navigationItem.preferredSearchBarPlacement = .stacked
        navigationItem.hidesSearchBarWhenScrolling = false
        definesPresentationContext = true
        tableView.keyboardDismissMode = .interactive
        prBadges.onChange = { [weak self] in self?.reconfigurePullRequests() }
        refreshControl = UIRefreshControl()
        refreshControl?.addAction(UIAction { [weak self] _ in self?.reload() }, for: .valueChanged)
        alertBanner.onOpen = { [weak self] agent in self?.open(agent, smoke: false) }
        alertBanner.onDismiss = { [weak self] in
            self?.finishedAlert = nil
            self?.refreshAlertBanner()
        }
        NotificationCenter.default.addObserver(self, selector: #selector(returned), name: UIScene.willEnterForegroundNotification, object: nil)
        NotificationCenter.default.addObserver(self, selector: #selector(pauseWatch), name: UIScene.didEnterBackgroundNotification, object: nil)
        NotificationCenter.default.addObserver(self, selector: #selector(refreshAlertBanner), name: DevicePreferences.changed, object: nil)
        NotificationCenter.default.addObserver(self, selector: #selector(sessionRowChanged), name: SessionRow.changed, object: nil)
        applyFilter()
    }

    @objc private func sessionRowChanged(_ note: Notification) {
        if let row = SessionRow(note) { adopt(row) }
    }

    @objc private func returned() {
        if isCurrent, !smokeRun {
            startWatch()
            reload()
        }
    }

    override func viewWillAppear(_ animated: Bool) {
        super.viewWillAppear(animated)
        navigationController?.setToolbarHidden(false, animated: animated)
        guard !smokeRun else { return }
        startWatch()
        if firstAppearance {
            updates.check(item: updateItem)
            refreshPullRequests(force: true)
            loadMembership()
        } else {
            reload()
        }
        firstAppearance = false
    }

    override func viewWillDisappear(_ animated: Bool) {
        super.viewWillDisappear(animated)
        if navigationController?.topViewController !== self {
            navigationController?.setToolbarHidden(true, animated: animated)
        }
        openWhenResumed = false
    }


    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        layoutAlertBanner()
        updateBottomPinSpacer()
    }

    override func didMove(toParent parent: UIViewController?) {
        super.didMove(toParent: parent)
        if parent == nil { stopWatch() }
    }

    private var isCurrent: Bool { navigationController?.topViewController === self }

    private var actionPresenter: UIViewController? {
        guard isCurrent else { return nil }
        guard let presentedViewController else { return self }
        return presentedViewController === navigationItem.searchController && presentedViewController.presentedViewController == nil
            ? presentedViewController : nil
    }

    private func updateListProgress() {
        let readingHistory = showRecent && history == .loading
        let busy = loading || readingHistory
        let shownHistory = members == nil ? "Loading recent sessions" : "Loading archived sessions"
        listSpinner.accessibilityLabel = readingHistory ? shownHistory : "Loading agents"
        progressItem.isHidden = !busy
        if busy { listSpinner.startAnimating() } else { listSpinner.stopAnimating() }
    }

    /// Opens the session a notification named, only if it is live on the connected host. The answer is `nil`
    /// when the conversation opened, otherwise why not.
    func followPush(source: String, session: String, completion: @escaping (String?) -> Void) {
        // The list is on screen only after the current run loop turn.
        DispatchQueue.main.async { [weak self] in
            guard let self else { completion("The agent list closed."); return }
            guard source.isEmpty else {
                completion("This notification is for a session on \(source). This connection only opens sessions on its own host.")
                return
            }
            guard let row = self.full.agents.first(where: { $0.id == session }) else {
                completion("That session is no longer running.")
                return
            }
            guard row.state != "locked" else {
                completion("That session is locked. Unlock it from another client.")
                return
            }
            self.open(row.agent, smoke: false)
            completion(nil)
        }
    }

    override var keyCommands: [UIKeyCommand]? {
        [DeviceShortcut.refreshAgents.command(action: #selector(refreshCommand)),
         DeviceShortcut.newAgent.command(action: #selector(newCommand))].compactMap { $0 }
    }

    @objc private func refreshCommand() { reload() }
    @objc private func newCommand() { newAgent() }

    // MARK: data

    private func reload(refreshPRs: Bool = true) {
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
                self.adopt(overview)
                self.refreshPullRequests(force: refreshPRs)
                self.loadMembership()
                self.hasOverview = true
                self.listFailed = false
                self.message = overview.warnings.isEmpty ? nil : overview.warnings.joined(separator: "; ")
            case .failure(let error):
                // Keep the last list: an unreachable host is not an empty one.
                self.listFailed = true
                self.message = "Cannot refresh the host: \(inspectionMessage(error))"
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

    /// Reads which sessions are Active. A failed read keeps the last rows, and hosts without them answer `nil`.
    private func loadMembership(poll: Bool = false) {
        membershipPending = true
        membershipGeneration += 1
        let mine = membershipGeneration
        readMembership(full.agents.map(\.id)) { [weak self] result in
            guard let self, mine == self.membershipGeneration else { return }
            self.membershipPending = false
            if poll {
                guard case .success(let found) = result, found != self.members,
                      !self.loading, !self.tableView.isEditing, self.pendingRows.isEmpty else {
                    self.loadHistoryIfNeeded()
                    return
                }
                self.history = .unloaded
            }
            switch result {
            case .success(let found):
                self.members = found
                if found == nil {
                    self.archivedRows = []
                    self.archivedCursor = nil
                }
            case .failure(let error):
                if self.members != nil { self.message = "Cannot refresh sessions: \(inspectionMessage(error))" }
            }
            if self.settlingRows.isEmpty { self.loadHistoryIfNeeded() }
            self.updateListProgress()
            self.applyFilter()
        }
    }

    private func loadArchived() {
        history = .loading
        updateListProgress()
        readArchived(after: nil, pages: archivedPages, collected: [], generation: generation)
    }

    /// A refresh reads again as many pages as were on screen.
    private func readArchived(after cursor: String?, pages: Int, collected: [SessionRow], generation mine: Int) {
        HostSessions.archived(cursor: cursor) { [weak self] result in
            guard let self, mine == self.generation else { return }
            switch result {
            case .success(let page?):
                let rows = collected + page.rows
                if pages > 1, let next = page.nextCursor {
                    self.readArchived(after: next, pages: pages - 1, collected: rows, generation: mine)
                    return
                }
                self.history = .loaded
                self.archivedRows = rows
                self.archivedCursor = page.nextCursor
            case .success(nil):
                self.history = .unloaded
                self.members = nil
            case .failure(let error):
                self.history = .failed
                self.message = "Cannot load archived sessions: \(inspectionMessage(error))"
            }
            self.updateListProgress()
            self.applyFilter()
        }
    }

    private func loadMoreArchived() {
        guard let cursor = archivedCursor, !loadingMore else { return }
        loadingMore = true
        let mine = generation
        HostSessions.archived(cursor: cursor) { [weak self] result in
            guard let self else { return }
            self.loadingMore = false
            guard mine == self.generation else { return }
            switch result {
            case .success(let page?):
                self.archivedPages += 1
                self.archivedRows += page.rows
                self.archivedCursor = page.nextCursor
            case .success(nil): break
            case .failure(let error): self.message = "Cannot load more sessions: \(inspectionMessage(error))"
            }
            self.applyFilter()
        }
    }

    /// A live list carries no history: the last one read stays listed until the next arrives.
    private func adopt(_ live: Overview) {
        remember(live.agents)
        guard showRecent, !full.ended.isEmpty else {
            full = live
            return
        }
        let ids = Set(live.agents.map(\.id))
        full = Overview(agents: live.agents,
                        ended: full.ended.filter { !ids.contains($0.id) }, warnings: live.warnings)
    }

    private func loadHistoryIfNeeded() {
        guard showRecent, history == .unloaded, !loading, !membershipPending else { return }
        guard members == nil else {
            loadArchived()
            return
        }
        history = .loading
        updateListProgress()
        let live = Overview(agents: full.agents, ended: [], warnings: full.warnings)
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
                self.adopt(Overview(agents: self.full.agents, ended: [], warnings: []))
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
            guard let row = shown.agents.first, row.actions.isEmpty,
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

    private var listed: Overview {
        guard let members else { return full }
        return listedSessions(overview: full, members: members, archived: archivedRows, known: Array(knownAgents.values))
    }

    private func sessionRow(_ id: String) -> SessionRow? {
        guard let members else { return nil }
        return members.active.first { $0.id == id } ?? members.liveArchived.first { $0.id == id }
            ?? archivedRows.first { $0.id == id }
    }

    /// An Active session with no agent behind it.
    private func isDormant(_ id: String) -> Bool { members != nil && !full.agents.contains { $0.id == id } }

    private var showsMore: Bool { members != nil && archivedCursor != nil && query.isEmpty && history == .loaded }

    private var bottomPinSection: Int? {
        blocks.firstIndex { block in
            switch block {
            case .agents(.running), .ended: return true
            case .agents(.waiting), .agents(.other): return false
            }
        }
    }

    private func isExpanded(_ block: Block) -> Bool {
        if !query.isEmpty { return true }
        switch block {
        case .agents(let group): return !collapsedGroups.contains(group)
        case .ended: return recentExpanded
        }
    }

    private func updateBottomPinSpacer() {
        guard !updatingBottomPin, tableView.window != nil else { return }
        guard let pinSection = bottomPinSection else {
            if bottomPinSpacer != 0 {
                bottomPinSpacer = 0
                applyBottomPinSpacer(section: nil)
            }
            return
        }
        let undoClearance: CGFloat = undoBanner.isHidden ? 0 : (undoBanner.bounds.height + 24)
        let visibleHeight = tableView.bounds.height - tableView.adjustedContentInset.top - tableView.adjustedContentInset.bottom - undoClearance
        guard visibleHeight > 0 else { return }
        let naturalHeight = tableView.contentSize.height - bottomPinSpacer
        let desired = max(0, floor(visibleHeight - naturalHeight))
        guard abs(desired - bottomPinSpacer) >= 1 else { return }
        bottomPinSpacer = desired
        applyBottomPinSpacer(section: pinSection)
    }

    private func applyBottomPinSpacer(section: Int?) {
        updatingBottomPin = true
        defer { updatingBottomPin = false }
        if let section, let header = tableView.headerView(forSection: section) as? SectionToggleHeader {
            header.setTopSpacer(bottomPinSpacer)
        }
        UIView.performWithoutAnimation {
            tableView.beginUpdates()
            tableView.endUpdates()
        }
    }

    private func applyFilter() {
        var found = query.isEmpty ? listed : searchOverview(overview: listed, query: query)
        let ordered = found.agents.sorted(by: AgentStatus.listedBefore)
        found = Overview(agents: ordered, ended: found.ended, warnings: found.warnings)
        shown = found
        blocks = AgentGroup.allCases.filter { group in shown.agents.contains { $0.group == group } }.map(Block.agents)
        if hasOverview, query.isEmpty || !shown.ended.isEmpty { blocks.append(.ended) }
        let nextPinned = bottomPinSection.map { blocks[$0] }
        if nextPinned != pinnedBlock {
            pinnedBlock = nextPinned
            bottomPinSpacer = 0
        }
        updateBackground()
        tableView.reloadData()
        view.setNeedsLayout()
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
            detail = detail ?? "Start one in a directory on the host."
            offersStart = true
        }
        guard headline != nil || detail != nil else {
            tableView.backgroundView = nil
            return
        }
        let label = UILabel.themed()
        label.numberOfLines = 0
        label.textAlignment = .center
        label.adjustsFontForContentSizeCategory = true
        let text = NSMutableAttributedString(
            string: headline ?? "", attributes: [.font: MobileStyle.heading, .foregroundColor: UIColor.themeLabel])
        if let detail {
            text.append(NSAttributedString(
                string: (headline == nil ? "" : "\n") + detail,
                attributes: [.font: MobileStyle.summary, .foregroundColor: UIColor.themeSecondaryLabel]))
        }
        label.attributedText = text
        label.accessibilityIdentifier = "agentsEmpty"
        var content: [UIView] = [label]
        if offersStart {
            var config = UIButton.Configuration.themedFilled()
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
        case .agents(let group): return isExpanded(.agents(group)) ? agents(group).count : 0
        case .ended: return isExpanded(.ended) ? shown.ended.count + (showsMore ? 1 : 0) : 0
        }
    }

    override func tableView(_ tableView: UITableView, heightForFooterInSection section: Int) -> CGFloat {
        self.tableView(tableView, titleForFooterInSection: section) == nil ? .leastNormalMagnitude : UITableView.automaticDimension
    }

    override func tableView(_ tableView: UITableView, viewForHeaderInSection section: Int) -> UIView? {
        let header = tableView.dequeueReusableHeaderFooterView(withIdentifier: SectionToggleHeader.reuse) as! SectionToggleHeader
        let spacer = section == bottomPinSection ? bottomPinSpacer : 0
        switch blocks[section] {
        case .agents(let group):
            let count = "\(agents(group).count)"
            if !query.isEmpty {
                header.configureStatic(name: group.title, count: count, topSpacer: spacer)
            } else {
                header.configure(
                    name: group.title,
                    count: count,
                    expanded: !collapsedGroups.contains(group),
                    identifier: "agentSectionToggle-\(group.accessibilityKey)",
                    topSpacer: spacer
                ) { [weak self] in
                    self?.toggleGroup(group)
                }
            }
            return header
        case .ended:
            let name = members == nil ? "Recent" : "Archived"
            if !query.isEmpty {
                header.configureStatic(name: name, count: "\(shown.ended.count)", topSpacer: spacer)
            } else {
                let known = history == .loaded || (members == nil && !shown.ended.isEmpty)
                let count = known ? "\(shown.ended.count)\(showsMore ? "+" : "")" : nil
                header.configure(
                    name: name,
                    count: count,
                    expanded: recentExpanded,
                    identifier: "recentSectionToggle",
                    topSpacer: spacer
                ) { [weak self] in
                    self?.toggleRecent()
                }
            }
            return header
        }
    }

    private func toggleGroup(_ group: AgentGroup) {
        if collapsedGroups.contains(group) {
            collapsedGroups.remove(group)
        } else {
            collapsedGroups.insert(group)
        }
        guard let section = blocks.firstIndex(of: .agents(group)) else { return }
        tableView.reloadSections(IndexSet(integer: section), with: .automatic)
        view.setNeedsLayout()
    }

    private func toggleRecent() {
        recentExpanded.toggle()
        if history == .failed { history = .unloaded }
        loadHistoryIfNeeded()
        updateListProgress()
        updateBackground()
        guard let section = blocks.firstIndex(of: .ended) else { return }
        tableView.reloadSections(IndexSet(integer: section), with: .automatic)
        view.setNeedsLayout()
    }

    private var listMessage: String? {
        [actionFailure, message].compactMap { $0 }.joined(separator: "\n").nilIfEmpty
    }

    override func tableView(_ tableView: UITableView, titleForFooterInSection section: Int) -> String? {
        if case .ended = blocks[section], recentExpanded, history == .loaded, shown.ended.isEmpty, message == nil {
            return members == nil ? "No recent sessions." : "No archived sessions."
        }
        guard section == footerSection else { return nil }
        let note = demo ? "Simulated replies; nothing here changes real files." : nil
        return [note, listMessage].compactMap { $0 }.joined(separator: "\n").nilIfEmpty
    }

    private func isLoadMore(_ indexPath: IndexPath) -> Bool {
        guard case .ended = blocks[safe: indexPath.section] else { return false }
        return indexPath.row == shown.ended.count
    }

    override func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        if isLoadMore(indexPath) {
            let cell = tableView.dequeueReusableCell(withIdentifier: "loadMore", for: indexPath)
            var content = cell.defaultContentConfiguration().themed()
            content.text = "Load More Sessions"
            content.textProperties.font = MobileStyle.summary
            content.textProperties.color = view.tintColor
            cell.contentConfiguration = content
            cell.accessibilityIdentifier = "loadMoreArchivedSessions"
            return cell
        }
        let cell = tableView.dequeueReusableCell(withIdentifier: AgentListCell.reuse, for: indexPath) as! AgentListCell
        if let a = agent(at: indexPath) {
            let badge = a.badge
            let idle = a.state == "idle"
            let when = age(since: idle ? a.modified : a.started)
            // The group's heading already says the state; VoiceOver still reads it per row.
            let state = badge.text == a.group.title ? "" : badge.text
            let detail = idle ? when ?? state : state
            let timing = when.map { idle ? "Last active \($0)" : "Started \($0)" }
            let spoken = [badge.text, timing, a.controller.nilIfEmpty.map { "Attached: \($0)" }]
                .compactMap { $0 }.joined(separator: ", ")
            let project = a.agent.projectName
            let location = [project.nilIfEmpty, a.controller.nilIfEmpty].compactMap { $0 }.joined(separator: " · ")
            let pr = a.prLinks.last(where: \.isGitHub).map { prBadges.badge(for: $0) }
            cell.configure(id: a.listRowID, name: a.listTitle, cwd: a.cwd, project: location.nilIfEmpty ?? "—",
                           detail: detail, spokenDetail: spoken, color: badge.color,
                           muted: a.listTitle == Agent.firstMessageTitle, progress: pendingRows[a.listRowID], pr: pr)
        } else if indexPath.row < shown.ended.count {
            let session = shown.ended[indexPath.row]
            let when = age(since: session.modified)
            let project = session.cwd.split(separator: "/").last.map(String.init) ?? session.cwd
            let kind = members == nil ? "Ended" : "Archived"
            cell.configure(id: session.listRowID, name: session.listTitle, cwd: session.cwd,
                           project: project.nilIfEmpty ?? "—", detail: when ?? kind,
                           spokenDetail: when.map { "\(kind), updated \($0)" } ?? kind, color: .themeSecondaryLabel,
                           muted: false, progress: pendingRows[session.listRowID])
        }
        if tablet != nil { highlight(cell, at: indexPath) }
        return cell
    }

    override func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) {
        tableView.deselectRow(at: indexPath, animated: true)
        navigationItem.searchController?.searchBar.resignFirstResponder()
        if let a = agent(at: indexPath) {
            guard pendingRows[a.listRowID] == nil else { return }
            if a.state == "locked" {
                confirmUnlock(a)
                return
            }
            if let row = sessionRow(a.id), isDormant(a.id) { openConversation(row) } else { open(a.agent, smoke: false) }
        } else if isLoadMore(indexPath) {
            loadMoreArchived()
        } else if shown.ended.indices.contains(indexPath.row) {
            let session = shown.ended[indexPath.row]
            if let row = sessionRow(session.id) { openConversation(row) } else { resume(session) }
        }
    }

    /// Opens a session without starting anything: a running one is attached, a stored one is read.
    private func openConversation(_ row: SessionRow) {
        if !row.live { drafts.cold[SessionKey(scope: scope, id: row.id)] = row.path }
        recents.remember(row.cwd)
        open(row.agent, smoke: false)
    }

    private func lifecycleRow(at indexPath: IndexPath) -> (row: SessionRow, id: String)? {
        if let a = agent(at: indexPath) {
            guard let row = sessionRow(a.id) else { return nil }
            return (row, a.listRowID)
        }
        guard case .ended = blocks[safe: indexPath.section], let session = shown.ended[safe: indexPath.row],
              let row = sessionRow(session.id) else { return nil }
        return (row, session.listRowID)
    }

    /// The menu item for a row's one lifecycle action, disabled while the session needs an answer.
    private func lifecycleItem(_ row: SessionRow, id: String) -> UIAction? {
        let needsAnswer = row.group == .needsYou || full.agents.contains { $0.id == row.id && $0.state == "waiting" }
        let blocked = pendingRows[id] != nil
        guard let action = row.action, !needsAnswer else {
            guard needsAnswer else { return nil }
            return UIAction(title: "Archive", image: UIImage(systemName: "archivebox"), attributes: .disabled) { _ in }
        }
        return UIAction(title: action.kind.title, image: UIImage(systemName: action.kind.symbol),
                        attributes: blocked ? .disabled : []) { [weak self] _ in
            self?.perform(action, on: row, id: id)
        }
    }

    private func perform(_ action: SessionAction, on row: SessionRow, id: String) {
        guard pendingRows[id] == nil else { return }
        actionFailure = nil
        setProgress(action.kind.progress, row: id)
        HostSessions.act(id: row.id, request: action.request) { [weak self] result in
            guard let self else { return }
            switch result {
            case .failure(let error):
                self.setProgress(nil, row: id)
                self.recordFailure(error, title: "\(action.kind.title) failed")
            case .success(let outcome):
                outcome.row?.announce()
                if let refusal = outcome.refusal {
                    self.setProgress(nil, row: id)
                    self.recordFailure(MobileError.Failed(message: refusal), title: "\(action.kind.title) failed")
                } else if action.kind.files, let row = outcome.row {
                    self.showUndo(row)
                }
                self.settle(id)
            }
        }
    }

    /// Moves a row at once on the host's answer; the refresh that follows confirms it.
    private func adopt(_ row: SessionRow) {
        guard var members else { return }
        members.active.removeAll { $0.id == row.id }
        members.liveArchived.removeAll { $0.id == row.id }
        archivedRows.removeAll { $0.id == row.id }
        if row.group == .archived {
            if row.live { members.liveArchived.append(row) } else { archivedRows.insert(row, at: 0) }
        } else {
            members.active.append(row)
        }
        self.members = members
        applyFilter()
    }

    private func showUndo(_ row: SessionRow) {
        let unarchive = row.action.flatMap { $0.kind == .unarchive ? $0 : nil }
        undoBanner.show("Archived ‘\(row.displayTitle)’", undo: unarchive.map { action in
            // The host refuses this if the session has moved on, and the refresh shows what it is now.
            { [weak self] in self?.perform(action, on: row, id: "ended-\(row.id)") }
        })
    }

    /// A conversation was archived from its own screen, which then closed.
    func archived(_ row: SessionRow) {
        showUndo(row)
    }

    private func actions(for a: AgentStatus) -> [Lifecycle.Action] {
        a.actions.compactMap(Lifecycle.Action.init(core:))
    }

    override func tableView(_ tableView: UITableView, trailingSwipeActionsConfigurationForRowAt indexPath: IndexPath) -> UISwipeActionsConfiguration? {
        var swipes: [UIContextualAction] = []
        var archivesOnFullSwipe = false
        if let (row, id) = lifecycleRow(at: indexPath), let action = row.action, pendingRows[id] == nil,
           agent(at: indexPath)?.state != "waiting" {
            let item = UIContextualAction(style: .normal, title: action.kind.title) { [weak self] _, _, done in
                self?.perform(action, on: row, id: id)
                done(false)
            }
            item.backgroundColor = .themeBlue
            swipes.append(item)
            archivesOnFullSwipe = action.kind.files
        }
        if let a = agent(at: indexPath), pendingRows[a.listRowID] == nil {
            swipes += actions(for: a).reversed().map { action in
                // Actions run asynchronously and show row progress; the table must not animate a deletion.
                let item = UIContextualAction(style: .normal, title: action.rawValue) { [weak self] _, _, done in
                    self?.handle(action, a)
                    done(false)
                }
                item.backgroundColor = action == .stop ? .themeRed : action == .restart ? .themeIndigo : .themeOrange
                return item
            }
        }
        guard !swipes.isEmpty else { return nil }
        let config = UISwipeActionsConfiguration(actions: swipes)
        config.performsFirstActionWithFullSwipe = archivesOnFullSwipe
        return config
    }

    override func tableView(_ tableView: UITableView, contextMenuConfigurationForRowAt indexPath: IndexPath, point: CGPoint) -> UIContextMenuConfiguration? {
        if case .ended = blocks[safe: indexPath.section] {
            guard let s = shown.ended[safe: indexPath.row] else { return nil }
            return UIContextMenuConfiguration(actionProvider: { [weak self] _ in
                guard let self else { return nil }
                let blocked = self.resuming || self.pendingRows[s.listRowID] != nil
                if let row = self.sessionRow(s.id) {
                    var items: [UIMenuElement] = [
                        UIAction(title: "Open", image: UIImage(systemName: "arrow.up.right.square")) { _ in
                            self.openConversation(row)
                        },
                    ]
                    if let item = self.lifecycleItem(row, id: s.listRowID) { items.append(item) }
                    items.append(UIAction(title: "Copy Directory", image: UIImage(systemName: "doc.on.doc")) { _ in
                        UIPasteboard.general.string = s.cwd
                    })
                    return UIMenu(children: items)
                }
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
            let blocked = self.pendingRows[a.listRowID] != nil
            var children: [UIMenuElement] = []
            if a.state != "locked" {
                children.append(UIAction(title: "Open", image: UIImage(systemName: "arrow.up.right.square"), attributes: blocked ? .disabled : []) { _ in
                    if let row = self.sessionRow(a.id), self.isDormant(a.id) { self.openConversation(row) } else { self.open(a.agent, smoke: false) }
                })
                if let detail = self.tablet?.detail, detail.canCompare, self.selection != a.id, !self.isDormant(a.id) {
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
            if let row = self.sessionRow(a.id), let item = self.lifecycleItem(row, id: a.listRowID) { children.append(item) }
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
        guard pendingRows[id] == nil, let actionPresenter else { return }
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
        guard pendingRows[id] == nil else { return }
        actionFailure = nil
        setProgress(action.accessibilityProgress, row: id)
        Lifecycle.perform(action, id: a.id) { [weak self] error in
            guard let self else { return }
            if let error {
                self.setProgress(nil, row: id)
                self.recordFailure(error, title: "\(action.rawValue) failed")
            } else {
                // The last live row in this directory may just have disappeared.
                if action == .stop {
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

    func newAgent(from presenter: UIViewController? = nil) {
        guard let anchor = presenter ?? actionPresenter else { return }
        let fromWorkspace = presenter != nil
        let draft = DraftAgentViewController(recents: recents) { [weak self, weak anchor] agent in
            anchor?.dismiss(animated: true) { self?.openPicked(agent, fromWorkspace: fromWorkspace) }
        }
        if let model = HostOnboarding.firstSessionModels[scope] {
            draft.launch = { [scope] dir, done in
                Lifecycle.start(cwd: dir, model: model) { result in
                    HostOnboarding.firstSessionModels.started(result, model: model, in: scope)
                    done(result)
                }
            }
        }
        let nav = UINavigationController(rootViewController: draft)
        anchor.present(nav, animated: true)
    }

    func showArchive(from presenter: UIViewController? = nil) {
        guard let anchor = presenter ?? actionPresenter else { return }
        let fromWorkspace = presenter != nil
        let live = Overview(agents: full.agents, ended: [], warnings: full.warnings)
        let dirs = stoppedDirs + recents.all + live.agents.map(\.cwd) + ["~"]
        let archive = SessionArchiveViewController(query: fromWorkspace ? "" : query, loadRecent: { done in
            Lifecycle.recent(live, dirs: dirs, done)
        }) { [weak self] agent in
            self?.recents.remember(agent.cwd)
            self?.openPicked(agent, fromWorkspace: fromWorkspace)
        }
        if members != nil {
            archive.read = { [weak self] session in
                guard let self else { return }
                self.drafts.cold[SessionKey(scope: self.scope, id: session.id)] = session.path
                self.recents.remember(session.cwd)
                self.openPicked(Agent(id: session.id, title: session.title, cwd: session.cwd), fromWorkspace: fromWorkspace)
            }
        }
        presentSheet(archive, from: anchor)
    }

    private func openPicked(_ agent: Agent, fromWorkspace: Bool) {
        if fromWorkspace, let workspace = observedWorkspace {
            workspace.open(agent, beside: false)
        } else {
            open(agent, smoke: false)
        }
    }

    private func resume(_ session: EndedSession) {
        let id = session.listRowID
        guard isCurrent, !resuming, pendingRows[id] == nil else { return }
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
        guard isCurrent, pendingRows[agent.listRowID] == nil else { return }
        if let detail = tablet?.detail {
            detail.open(agent, beside: false)
            return
        }
        let workspace = WorkspaceViewController(
            scope: scope, agent: agent, smoke: smoke, drafts: drafts,
            initialAgents: !loading && !listFailed && full.agents.contains(where: { $0.id == agent.id }) ? full.agents : nil)
        workspace.agentsList = self
        observedWorkspace = workspace
        watch?.setAttachedAgents([agent.id])
        waitingAlerts.removeAll()
        finishedAlert = nil
        refreshAlertBanner()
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
            scope: scope, agent: first, smoke: false, drafts: drafts, initialAgents: full.agents)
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
            scope: scope, agent: agent, smoke: false, drafts: drafts, initialAgents: full.agents)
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
