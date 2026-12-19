import UIKit

private extension String {
    var nilIfEmpty: String? { isEmpty ? nil : self }
}

private extension Array {
    subscript(safe index: Int) -> Element? { indices.contains(index) ? self[index] : nil }
}

private extension UIFont {
    func withWeight(_ weight: UIFont.Weight) -> UIFont {
        UIFont(descriptor: fontDescriptor.addingAttributes([.traits: [UIFontDescriptor.TraitKey.weight: weight]]), size: 0)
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
    private var query = ""
    private var message: String?
    private var generation = 0
    private var smokeRun = false
    private let relative = RelativeDateTimeFormatter()
    private var demo: Bool { AppModel.shared.isDemo }
    private var baseTitle: String { demo ? "Sample workspace" : "Agents" }

    /// `scope` keeps remembered directories apart per host and profile, e.g. "host:port:profile".
    init(agents: [Agent], scope: String = "", destination: String = "", initial: Overview? = nil) {
        self.agents = agents
        self.scope = scope
        self.destination = destination
        self.recents = RecentDirectories(scope: Self.recentScope(scope, destination))
        full = initial ?? Overview(agents: agents.map { AgentStatus($0) }, ended: [], warnings: [])
        shown = full
        super.init(style: .insetGrouped)
        title = baseTitle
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
        let add = UIBarButtonItem(systemItem: .add, primaryAction: UIAction { [weak self] _ in self?.newAgent() })
        add.accessibilityIdentifier = "newAgent"
        navigationItem.rightBarButtonItem = add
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
        updateBackground()
    }

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        guard !smokeRun else { return }
        reload()
        if !demo { refreshDestinations() }
    }

    private func refreshDestinations() {
        Lifecycle.destinations { [weak self] result in
            guard let self, case .success(let found) = result else { return }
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
        navigationItem.leftBarButtonItem = item
    }

    private var switching = false {
        didSet {
            tableView.isUserInteractionEnabled = !switching
            navigationItem.leftBarButtonItem?.isEnabled = !switching
            navigationItem.rightBarButtonItem?.isEnabled = !switching
        }
    }

    private func choose(_ d: Destination) {
        guard !switching, tableView.isUserInteractionEnabled, d.name != destination else { return }
        switching = true
        generation += 1
        Lifecycle.select(d.name) { [weak self] result in
            guard let self else { return }
            self.switching = false
            switch result {
            case .success:
                self.destination = d.name
                self.recents = RecentDirectories(scope: Self.recentScope(self.scope, d.name))
                self.full = Overview(agents: [], ended: [], warnings: [])
                self.message = d.note.isEmpty ? nil : d.note
                self.applyFilter()
                self.updateDestinationMenu()
                self.reload()
            case .failure(let error):
                presentError(error, from: self, title: "Cannot switch destination")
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
        generation += 1
        let mine = generation
        let dirs = destination.isEmpty ? recents.all + full.agents.map(\.cwd) + ["~"] : []
        Lifecycle.overview(dirs: dirs) { [weak self] result in
            guard let self, mine == self.generation else { return }
            self.refreshControl?.endRefreshing()
            switch result {
            case .success(let overview):
                self.full = overview
                self.message = overview.warnings.isEmpty ? nil : overview.warnings.joined(separator: "; ")
            case .failure(let error):
                // Keep the last list: an unreachable host is not an empty one.
                self.message = destination.isEmpty ? "Cannot reach the host: \(error)" : "Cannot list \(destination): \(error)"
            }
            self.applyFilter()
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

    /// The last two path components, so a long directory still shows where it is.
    private static func shortPath(_ path: String) -> String {
        let parts = path.split(separator: "/", omittingEmptySubsequences: true)
        guard parts.count > 3 else { return path }
        return "…/" + parts.suffix(2).joined(separator: "/")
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
        let headline: String
        var detail = message
        var offersStart = false
        if !query.isEmpty {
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
        let label = UILabel()
        label.numberOfLines = 0
        label.textAlignment = .center
        label.adjustsFontForContentSizeCategory = true
        let text = NSMutableAttributedString(
            string: headline, attributes: [.font: UIFont.preferredFont(forTextStyle: .headline), .foregroundColor: UIColor.label])
        if let detail {
            text.append(NSAttributedString(
                string: "\n" + detail,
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
        case .ended: return shown.ended.count
        }
    }

    override func tableView(_ tableView: UITableView, titleForHeaderInSection section: Int) -> String? {
        switch blocks[section] {
        case .agents(let group):
            if blocks.count == 1, group == .other { return "Agents" }
            let count = agents(group).count
            return count > 1 ? "\(group.title) · \(count)" : group.title
        case .ended:
            return "Recent sessions"
        }
    }

    override func tableView(_ tableView: UITableView, titleForFooterInSection section: Int) -> String? {
        guard section == footerSection else { return nil }
        let note = demo ? "Simulated replies; nothing here changes real files." : nil
        return [note, message].compactMap { $0 }.joined(separator: "\n").nilIfEmpty
    }

    override func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        let cell = UITableViewCell(style: .subtitle, reuseIdentifier: nil)
        var content = cell.defaultContentConfiguration()
        let badge = UILabel()
        badge.font = .preferredFont(forTextStyle: .caption1)
        badge.adjustsFontForContentSizeCategory = true
        if let a = agent(at: indexPath) {
            content.text = a.displayName
            content.textProperties.font = .preferredFont(forTextStyle: a.state == "waiting" ? .headline : .body)
            var detail = Self.shortPath(a.cwd)
            if !a.controller.isEmpty { detail += " · \(a.controller)" }
            if !a.note.isEmpty { detail += " · unavailable" }
            content.secondaryText = detail
            content.secondaryTextProperties.numberOfLines = 2
            content.image = UIImage(systemName: a.stateSymbol)
            content.imageProperties.tintColor = a.stateColor
            content.imageProperties.maximumSize = CGSize(width: 22, height: 22)
            badge.text = a.badge.text
            if a.state == "waiting" { badge.font = badge.font.withWeight(.semibold) }
            badge.textColor = a.badge.color
            cell.accessibilityIdentifier = "agent-\(a.id)"
        } else {
            let s = shown.ended[indexPath.row]
            content.text = s.title.isEmpty ? s.id : s.title
            let when = relative.localizedString(for: Date(timeIntervalSince1970: TimeInterval(s.modified)), relativeTo: Date())
            content.secondaryText = "\(Self.shortPath(s.cwd)) · \(when)"
            content.image = UIImage(systemName: "clock.arrow.circlepath")
            content.imageProperties.tintColor = .tertiaryLabel
            content.imageProperties.maximumSize = CGSize(width: 22, height: 22)
            badge.text = "Ended"
            badge.textColor = .secondaryLabel
            cell.accessibilityIdentifier = "ended-\(s.id)"
        }
        content.secondaryTextProperties.color = .secondaryLabel
        cell.contentConfiguration = content
        badge.sizeToFit()
        cell.accessoryView = badge
        badge.accessibilityLabel = "Status \(badge.text ?? "")"
        cell.accessoryType = .none
        return cell
    }

    override func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) {
        tableView.deselectRow(at: indexPath, animated: true)
        navigationItem.searchController?.searchBar.resignFirstResponder()
        if let a = agent(at: indexPath) {
            if a.state == "locked", a.note.isEmpty {
                confirmUnlock(a)
                return
            }
            guard a.note.isEmpty else {
                presentError(MobileError.Failed(message: a.note), from: self, title: "Cannot open “\(a.title.isEmpty ? a.id : a.title)”")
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
        guard let a = agent(at: indexPath) else { return nil }
        let swipes = actions(for: a).reversed().map { action in
            // Confirmation is still pending; the table must not animate a deletion.
            let item = UIContextualAction(style: .normal, title: action.rawValue) { [weak self] _, _, done in
                self?.confirm(action, a)
                done(false)
            }
            item.backgroundColor = action == .stop ? .systemRed : action == .restart ? .systemIndigo : .systemOrange
            return item
        }
        let config = UISwipeActionsConfiguration(actions: swipes)
        config.performsFirstActionWithFullSwipe = false
        return config
    }

    override func tableView(_ tableView: UITableView, contextMenuConfigurationForRowAt indexPath: IndexPath, point: CGPoint) -> UIContextMenuConfiguration? {
        if case .ended = blocks[safe: indexPath.section] {
            let s = shown.ended[indexPath.row]
            return UIContextMenuConfiguration(actionProvider: { [weak self] _ in
                UIMenu(children: [
                    UIAction(title: "Resume", image: UIImage(systemName: "play")) { _ in self?.resume(s) },
                    UIAction(title: "Copy Directory", image: UIImage(systemName: "doc.on.doc")) { _ in UIPasteboard.general.string = s.cwd },
                ])
            })
        }
        guard let a = agent(at: indexPath) else { return nil }
        return UIContextMenuConfiguration(actionProvider: { [weak self] _ in
            guard let self else { return nil }
            let all = self.actions(for: a)
            var children: [UIMenuElement] = []
            if a.state != "locked", a.note.isEmpty {
                children.append(UIAction(title: "Open", image: UIImage(systemName: "arrow.up.right.square")) { _ in
                    self.open(a.agent, smoke: false)
                })
            }
            children.append(UIAction(title: "Copy Directory", image: UIImage(systemName: "doc.on.doc")) { _ in
                UIPasteboard.general.string = a.cwd
            })
            for action in all {
                let item = UIAction(title: action.rawValue, attributes: action == .stop ? .destructive : []) { _ in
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

    private func confirm(_ action: Lifecycle.Action, _ a: AgentStatus) {
        let name = a.title.isEmpty ? a.id : a.title
        let alert = UIAlertController(title: "\(action.rawValue) “\(name)”?", message: action.message, preferredStyle: .alert)
        alert.addAction(UIAlertAction(title: "Not Now", style: .cancel))
        alert.addAction(UIAlertAction(title: action.rawValue, style: action == .stop ? .destructive : .default) { [weak self] _ in
            Lifecycle.perform(action, id: a.id) { error in
                guard let self else { return }
                if let error { presentError(error, from: self, title: "\(action.rawValue) failed") }
                self.reload()
            }
        })
        present(alert, animated: true)
    }

    private func confirmUnlock(_ a: AgentStatus) {
        let name = a.title.isEmpty ? a.id : a.title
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
        guard !switching else { return }
        let draft = DraftAgentViewController(recents: recents, destination: destination) { [weak self] agent in
            self?.dismiss(animated: true) { self?.open(agent, smoke: false) }
        }
        let nav = UINavigationController(rootViewController: draft)
        present(nav, animated: true)
    }

    private func resume(_ session: EndedSession) {
        tableView.isUserInteractionEnabled = false
        title = "Resuming…"
        Lifecycle.resume(session) { [weak self] result in
            guard let self else { return }
            self.tableView.isUserInteractionEnabled = true
            self.title = self.baseTitle
            switch result {
            case .success(let agent):
                self.recents.remember(session.cwd)
                self.open(agent, smoke: false)
            case .failure(let error):
                presentError(error, from: self, title: "Could not resume")
            }
        }
    }

    private func open(_ agent: Agent, smoke: Bool) {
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
