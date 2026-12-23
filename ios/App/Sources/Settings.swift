import UIKit

/// What Settings was opened for. A host scope is the SSH host and profile of `scope`, never a conversation.
struct SettingsContext {
    let scope: String
    let client: MobileClient
    let session: SessionModel?
    let agent: Agent?
    /// Sends a message to the open session's agent.
    var ask: PrAsk? = nil
}

enum SettingsDestination {
    case home, roles, modelset, web, login, logout, memory, dependencies, mcp
}

struct SettingsRow {
    var title: String
    var value: String
    var identifier: String
    /// Text copied when the row is tapped.
    var copy: String?
    var warning = false
    var monospaced = false
}

struct SettingsSection {
    var title: String
    var rows: [SettingsRow]
    var footer: String?
}

/// One host stream for a Settings visit: every screen reads the host through it, and it closes with the visit. It
/// opens for the scope the visit started with and refuses a client that has moved to another host or profile.
final class SettingsHost {
    private let client: MobileClient
    private let scope: String
    private let queue = DispatchQueue(label: "mu.settings.host", qos: .userInitiated)
    private var channel: HostChannel?

    init(client: MobileClient, scope: String) {
        self.client = client
        self.scope = scope
    }

    deinit {
        let channel = channel
        queue.async { channel?.close() }
    }

    // Gateway login pushes are untagged; a late push must not reach another sign-in.
    func forGatewaySignIn() -> SettingsHost {
        SettingsHost(client: client, scope: scope)
    }

    func load<T>(_ work: @escaping (HostChannel) throws -> T, done: @escaping (Result<T, Error>) -> Void) {
        let (client, scope) = (client, scope)
        queue.async {
            let result = Result { () throws -> T in
                try client.verifySettingsScope(expectedScope: scope)
                let open = try self.channel ?? client.openHostChannel(expectedScope: scope)
                self.channel = open
                do { return try work(open) } catch {
                    if !open.isOpen() { self.channel = nil }
                    throw error
                }
            }
            DispatchQueue.main.async { done(result) }
        }
    }
}

enum SettingsSections {
    static func device(_ facts: DeviceFacts) -> [SettingsSection] {
        [
            SettingsSection(title: "SSH identity", rows: [
                SettingsRow(title: "Fingerprint", value: facts.fingerprint, identifier: "settingsFingerprint",
                            copy: facts.fingerprint, monospaced: true),
                SettingsRow(title: "Public key", value: facts.publicKey, identifier: "settingsPublicKey",
                            copy: facts.publicKey, monospaced: true),
            ], footer: facts.sample
                ? "The sample workspace uses a throwaway key that is never saved."
                : "Authorize the public key on each host. The private key stays in this device's Keychain."),
            SettingsSection(title: "App", rows: [
                SettingsRow(title: "Version", value: facts.appVersion, identifier: "settingsAppVersion"),
                SettingsRow(title: "Protocol", value: facts.minWire == facts.wire ? "\(facts.wire)" : "\(facts.minWire)–\(facts.wire)",
                            identifier: "settingsWire"),
            ]),
        ]
    }

    static func host(_ facts: HostFacts, _ startup: StartupFacts) -> [SettingsSection] {
        let profile = facts.reportedProfile.isEmpty ? "Default" : facts.reportedProfile
        let host = [
            SettingsRow(title: "SSH host", value: facts.scope == "sample" ? "Sample workspace" : "\(facts.user)@\(facts.host):\(facts.port)",
                        identifier: "settingsSSHHost"),
            SettingsRow(title: "Profile", value: profile, identifier: "settingsProfile"),
            SettingsRow(title: "mu version", value: facts.version, identifier: "settingsHostVersion"),
            SettingsRow(title: "Protocol", value: "\(facts.wire)", identifier: "settingsHostWire"),
        ]
        let place = { (title: String, value: String, id: String) in
            SettingsRow(title: title, value: value.isEmpty ? "—" : value, identifier: id, copy: value.isEmpty ? nil : value, monospaced: true)
        }
        var notes: [SettingsRow] = startup.warnings.enumerated().map {
            SettingsRow(title: "Warning", value: $1, identifier: "settingsWarning\($0)", warning: true)
        }
        for source in startup.importSources {
            notes.append(SettingsRow(title: "Model setup can be imported", value: "From \(source)", identifier: "settingsImport-\(source)"))
        }
        if startup.untrustedMcpFiles > 0 {
            notes.append(SettingsRow(title: "Untrusted MCP files", value: "\(startup.untrustedMcpFiles) off until trusted",
                                     identifier: "settingsUntrustedMcp", warning: true))
        }
        if startup.refusedImports > 0 {
            notes.append(SettingsRow(title: "Refused context imports", value: "\(startup.refusedImports) until their directory is trusted",
                                     identifier: "settingsRefusedImports", warning: true))
        }
        if notes.isEmpty { notes = [SettingsRow(title: "Nothing needs attention", value: "", identifier: "settingsStartupClear")] }
        return [
            SettingsSection(title: "Host and profile", rows: host, footer: nil),
            SettingsSection(title: "Locations", rows: [
                place("Home", facts.home, "settingsHome"),
                place("Profile directory", facts.profileHome, "settingsProfileHome"),
                place("Login directory", facts.cwd, "settingsLoginDir"),
            ]),
            SettingsSection(title: "Start-up", rows: notes),
        ]
    }

    static func session(_ agent: Agent, scope: String, latest s: Snapshot?) -> [SettingsSection] {
        var identity = [
            SettingsRow(title: "Title", value: agent.title.isEmpty ? "Untitled" : agent.title, identifier: "settingsSessionTitle"),
            SettingsRow(title: "Directory", value: agent.cwd.isEmpty ? "—" : agent.cwd, identifier: "settingsSessionDir",
                        copy: agent.cwd.isEmpty ? nil : agent.cwd, monospaced: true),
            SettingsRow(title: "Agent", value: agent.id, identifier: "settingsSessionId", copy: agent.id, monospaced: true),
        ]
        if let path = s?.sessionPath, !path.isEmpty {
            identity.append(SettingsRow(title: "Session file", value: path, identifier: "settingsSessionFile", copy: path, monospaced: true))
        }
        guard let s else {
            return [SettingsSection(title: "Session", rows: identity),
                    SettingsSection(title: "State", rows: [SettingsRow(title: "Session not connected yet", value: "", identifier: "settingsSessionConnecting")])]
        }
        let state = PaneState(s)
        var live = [
            SettingsRow(title: "Status", value: state.text.isEmpty ? "Not connected yet" : state.text, identifier: "settingsSessionStatus"),
            SettingsRow(title: "Model", value: s.model.isEmpty ? "Not reported yet" : s.model, identifier: "settingsSessionModel",
                        copy: s.modelId.isEmpty ? nil : s.modelId),
        ]
        if s.reasoning {
            live.append(SettingsRow(title: "Thinking", value: s.thinking.isEmpty ? "Default" : s.thinking, identifier: "settingsSessionThinking"))
        }
        live.append(SettingsRow(title: "Mode", value: s.mode.isEmpty ? "None" : s.mode, identifier: "settingsSessionMode"))
        live.append(SettingsRow(title: "This device", value: s.control ? "Can send messages" : "Read-only",
                                identifier: "settingsSessionControl"))
        live.append(SettingsRow(title: "Queued messages", value: "\(s.queue.count)", identifier: "settingsSessionQueue"))
        live.append(SettingsRow(title: "Running jobs", value: "\(s.jobs.count)", identifier: "settingsSessionJobs"))
        return [SettingsSection(title: "Session", rows: identity), SettingsSection(title: "State", rows: live)]
    }
}

/// A settings screen: its sections come from `reload`, which may wait on the host.
final class SettingsListViewController: ThemedTableViewController {
    private let identifier: String
    private let loader: (@escaping (Result<[SettingsSection], Error>) -> Void) -> Void
    private var sections: [SettingsSection] = []
    private let status = UILabel.themed()
    private let spinner = UIActivityIndicatorView(style: .medium)
    private var loading = false

    init(title: String, identifier: String,
         loader: @escaping (@escaping (Result<[SettingsSection], Error>) -> Void) -> Void) {
        self.identifier = identifier
        self.loader = loader
        super.init(style: .insetGrouped)
        self.title = title
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        tableView.accessibilityIdentifier = identifier
        tableView.refreshControl = UIRefreshControl()
        tableView.refreshControl?.addAction(UIAction { [weak self] _ in self?.reload() }, for: .valueChanged)
        status.font = MobileStyle.body
        status.adjustsFontForContentSizeCategory = true
        status.textColor = .themeSecondaryLabel
        status.numberOfLines = 0
        status.textAlignment = .center
        status.accessibilityIdentifier = "settingsStatus"
        status.translatesAutoresizingMaskIntoConstraints = false
        spinner.translatesAutoresizingMaskIntoConstraints = false
        spinner.hidesWhenStopped = true
        spinner.accessibilityIdentifier = "settingsLoading"
        let background = UIView()
        background.addSubview(status)
        background.addSubview(spinner)
        NSLayoutConstraint.activate([
            status.leadingAnchor.constraint(equalTo: background.leadingAnchor, constant: 24),
            status.trailingAnchor.constraint(equalTo: background.trailingAnchor, constant: -24),
            status.centerYAnchor.constraint(equalTo: background.centerYAnchor, constant: -40),
            spinner.centerXAnchor.constraint(equalTo: background.centerXAnchor),
            spinner.centerYAnchor.constraint(equalTo: background.centerYAnchor, constant: -40),
        ])
        tableView.backgroundView = background
    }

    override func viewWillAppear(_ animated: Bool) {
        super.viewWillAppear(animated)
        if sections.isEmpty { reload() }
    }

    func reload() {
        guard !loading else { return }
        loading = true
        if sections.isEmpty { spinner.startAnimating() }
        status.text = nil
        loader { [weak self] result in
            guard let self else { return }
            loading = false
            spinner.stopAnimating()
            tableView.refreshControl?.endRefreshing()
            switch result {
            case .success(let found):
                sections = found
                status.text = nil
            case .failure(let error):
                if sections.isEmpty { status.text = "Not available: \(error.localizedDescription)" }
                else { presentError(error, from: self, title: "Could not refresh") }
            }
            tableView.reloadData()
        }
    }

    override func numberOfSections(in tableView: UITableView) -> Int { sections.count }

    override func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int {
        sections[section].rows.count
    }

    override func tableView(_ tableView: UITableView, viewForHeaderInSection section: Int) -> UIView? {
        MobileStyle.sectionLabel(sections[section].title)
    }

    override func tableView(_ tableView: UITableView, viewForFooterInSection section: Int) -> UIView? {
        sections[section].footer.map { MobileStyle.sectionLabel($0, footer: true) }
    }

    override func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        let row = sections[indexPath.section].rows[indexPath.row]
        let cell = UITableViewCell(style: .default, reuseIdentifier: nil)
        var content = UIListContentConfiguration.subtitleCell().themed()
        content.text = row.title
        content.textProperties.font = MobileStyle.body
        content.textProperties.color = row.warning ? .themeOrange : .themeLabel
        content.secondaryText = row.value.isEmpty ? nil : row.value
        content.secondaryTextProperties.font = row.monospaced ? MobileStyle.code : MobileStyle.summary
        content.secondaryTextProperties.color = .themeSecondaryLabel
        content.secondaryTextProperties.numberOfLines = 0
        content.textProperties.numberOfLines = 0
        cell.contentConfiguration = content
        cell.selectionStyle = row.copy == nil ? .none : .default
        cell.accessibilityIdentifier = row.identifier
        cell.accessibilityLabel = row.title
        cell.accessibilityValue = row.value
        if row.copy != nil { cell.accessibilityHint = "Copies the value" }
        return cell
    }

    override func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) {
        tableView.deselectRow(at: indexPath, animated: true)
        guard let text = sections[indexPath.section].rows[indexPath.row].copy else { return }
        UIPasteboard.general.string = text
        UINotificationFeedbackGenerator().notificationOccurred(.success)
        navigationItem.prompt = "Copied"
        DispatchQueue.main.asyncAfter(deadline: .now() + 1.5) { [weak self] in self?.navigationItem.prompt = nil }
    }
}

/// The entry screen: the scopes Settings has, each independent of whether a conversation is open.
final class SettingsHomeViewController: ThemedTableViewController, UISearchResultsUpdating {
    private struct Entry {
        let title: String
        let detail: String
        let symbol: String
        let identifier: String
        let make: @MainActor () -> UIViewController
    }

    private let context: SettingsContext
    private let host: SettingsHost
    private let search = UISearchController(searchResultsController: nil)
    private var entries: [Entry] = []
    private var shown: [Entry] = []

    init(context: SettingsContext, host: SettingsHost) {
        self.context = context
        self.host = host
        super.init(style: .insetGrouped)
        title = "Settings"
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        tableView.accessibilityIdentifier = "settings"
        entries = [device(), hostEntry(), modelsEntry(), accountsEntry(), permissionsEntry()] + (session().map { [$0] } ?? []) + [
            Entry(title: "Appearance", detail: "Device theme, custom palette and text size", symbol: "paintpalette",
                  identifier: "settingsAppearance", make: makeAppearanceSettings),
            Entry(title: "Notifications", detail: "Device alerts and haptics", symbol: "bell",
                  identifier: "settingsNotifications", make: makeNotificationSettings),
            Entry(title: "Transcript & Status", detail: "Device folding, thinking and visible fields", symbol: "text.alignleft",
                  identifier: "settingsTranscript", make: makeTranscriptSettings),
            Entry(title: "Hardware Shortcuts", detail: "Device keyboard bindings", symbol: "keyboard",
                  identifier: "settingsShortcuts", make: makeShortcutSettings),
            Entry(title: "Agent Defaults", detail: "Idle stop, approval timeout and compaction", symbol: "timer", identifier: "settingsAgent") { [host] in
                makeAgentSettings(host: host)
            },
            profileEntry("Web Search", "Provider and credentials", "globe", "settingsWeb", makeWebSettings),
            profileEntry("MCP Servers", "Tools, connections and sign-in", "point.3.connected.trianglepath.dotted", "settingsMcp", makeMcpSettings),
            profileEntry("Memory", "Files, configuration and history", "book", "settingsMemory", makeMemorySettings),
            profileEntry("Remotes", "SSH hosts for mu remote, kept on the host", "network", "settingsRemotes", makeRemotesSettings),
            profileEntry("Pull Requests", "Review GitHub pull requests through the host", "arrow.triangle.pull", "settingsPullRequests") { [cwd = context.agent?.cwd, ask = context.ask] host, scope in
                makePullRequestsSettings(host: host, scope: scope, cwd: cwd, ask: ask)
            },
            profileEntry("Diagnostics", "Host version, findings and GitHub reach", "stethoscope", "settingsDiagnostics") { [cwd = context.agent?.cwd] host, scope in
                makeDiagnosticsSettings(host: host, scope: scope, cwd: cwd)
            },
            profileEntry("Configuration", "Read the host's effective config, secrets hidden", "doc.text.magnifyingglass", "settingsConfiguration", makeConfigSettings),
            profileEntry("Dependencies", "Check, install and activate host tools", "shippingbox", "settingsDependencies", makeDependenciesSettings),
        ]
        shown = entries
        search.searchResultsUpdater = self
        search.obscuresBackgroundDuringPresentation = false
        search.searchBar.placeholder = "Find a setting"
        search.searchBar.searchTextField.accessibilityIdentifier = "settingsSearch"
        search.searchBar.autocorrectionType = .no
        navigationItem.searchController = search
        navigationItem.preferredSearchBarPlacement = .stacked
        navigationItem.searchBarPlacementAllowsToolbarIntegration = false
        navigationItem.hidesSearchBarWhenScrolling = false
        tableView.keyboardDismissMode = .onDrag
        definesPresentationContext = true
        navigationItem.rightBarButtonItem = UIBarButtonItem(systemItem: .done, primaryAction: UIAction { [weak self] _ in
            self?.dismiss(animated: true)
        })
        navigationItem.rightBarButtonItem?.accessibilityIdentifier = "settingsDone"
    }

    private func device() -> Entry {
        let client = context.client
        return Entry(title: "This device", detail: "SSH key and app", symbol: "iphone", identifier: "settingsDevice") {
            SettingsListViewController(title: "This device", identifier: "settingsDeviceList") { done in
                DispatchQueue.global(qos: .userInitiated).async {
                    let result = Result { SettingsSections.device(try client.deviceFacts()) }
                    DispatchQueue.main.async { done(result) }
                }
            }
        }
    }

    private func hostEntry() -> Entry {
        let host = host
        let sample = context.scope == "sample"
        let detail = sample ? "Sample workspace" : context.scope
        return Entry(title: "Host and profile", detail: detail, symbol: "server.rack", identifier: "settingsHost") {
            SettingsListViewController(title: "Host and profile", identifier: "settingsHostList") { done in
                host.load({ channel in SettingsSections.host(channel.facts(), try channel.startup()) }, done: done)
            }
        }
    }

    private func modelsEntry() -> Entry {
        let (host, scope) = (host, context.scope)
        return Entry(title: "Models", detail: "Roles, fallbacks and sets", symbol: "cpu", identifier: "settingsModels") {
            makeModelsSettings(host: host, scope: scope)
        }
    }

    private func accountsEntry() -> Entry {
        let (host, scope) = (host, context.scope)
        return Entry(title: "Accounts", detail: "Sign-in, keys and endpoints", symbol: "key", identifier: "settingsAccounts") {
            makeAccountsSettings(host: host, scope: scope)
        }
    }

    private func permissionsEntry() -> Entry {
        let (host, context) = (host, context)
        return Entry(title: "Permissions", detail: "Mode, defaults and rules", symbol: "lock.shield",
                     identifier: "settingsPermissions") {
            makePermissionsSettings(host: host, context: context)
        }
    }

    private func profileEntry(_ title: String, _ detail: String, _ symbol: String, _ id: String,
                              _ make: @escaping (SettingsHost, String) -> UIViewController) -> Entry {
        let (host, scope) = (host, context.scope)
        return Entry(title: title, detail: detail, symbol: symbol, identifier: id) { make(host, scope) }
    }

    func updateSearchResults(for searchController: UISearchController) {
        let words = (searchController.searchBar.text ?? "").split(whereSeparator: \.isWhitespace)
        shown = entries.filter { entry in
            words.allSatisfy { (entry.title + " " + entry.detail).localizedStandardContains(String($0)) }
        }
        var empty = UIContentUnavailableConfiguration.search()
        empty.text = "No settings found"
        contentUnavailableConfiguration = shown.isEmpty ? empty : nil
        tableView.reloadData()
    }

    private func session() -> Entry? {
        guard let model = context.session, let agent = context.agent else { return nil }
        let scope = context.scope
        return Entry(title: "This session", detail: agent.title.isEmpty ? agent.id : agent.title, symbol: "text.bubble",
                     identifier: "settingsSession") {
            SettingsListViewController(title: "This session", identifier: "settingsSessionList") { done in
                done(.success(SettingsSections.session(agent, scope: scope, latest: model.latest)))
            }
        }
    }

    override func numberOfSections(in tableView: UITableView) -> Int { 1 }

    override func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int { shown.count }

    override func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        let entry = shown[indexPath.row]
        let cell = UITableViewCell(style: .default, reuseIdentifier: nil)
        var content = UIListContentConfiguration.subtitleCell().themed()
        content.text = entry.title
        content.textProperties.font = MobileStyle.emphasis
        content.secondaryText = entry.detail
        content.secondaryTextProperties.font = MobileStyle.secondary
        content.secondaryTextProperties.color = .themeSecondaryLabel
        content.image = UIImage(systemName: entry.symbol)
        cell.contentConfiguration = content
        cell.accessoryType = .disclosureIndicator
        cell.accessibilityIdentifier = entry.identifier
        return cell
    }

    override func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) {
        tableView.deselectRow(at: indexPath, animated: true)
        let destination = shown[indexPath.row].make()
        search.isActive = false
        navigationController?.pushViewController(destination, animated: true)
    }
}

/// Settings over whatever is on screen: the device and the host's profile with no conversation, plus the session
/// when one is open.
func presentSettings(from presenter: UIViewController, context: SettingsContext, destination: SettingsDestination = .home) {
    let scope = context.scope
    let host = SettingsHost(client: context.client, scope: scope)
    let root: UIViewController
    switch destination {
    case .home: root = SettingsHomeViewController(context: context, host: host)
    case .roles: root = makeModelsSettings(host: host, scope: scope, page: .roles)
    case .modelset: root = makeModelsSettings(host: host, scope: scope, page: .sets)
    case .web: root = makeWebSettings(host: host, scope: scope)
    case .login: root = makeAccountsSettings(host: host, scope: scope)
    case .logout: root = LogoutListController(host: host)
    case .memory: root = makeMemorySettings(host: host, scope: scope)
    case .dependencies: root = makeDependenciesSettings(host: host, scope: scope)
    case .mcp: root = makeMcpSettings(host: host, scope: scope)
    }
    if destination != .home {
        root.navigationItem.leftBarButtonItem = UIBarButtonItem(systemItem: .done, primaryAction: UIAction { [weak root] _ in
            root?.dismiss(animated: true)
        })
        root.navigationItem.leftBarButtonItem?.accessibilityIdentifier = "settingsDone"
    }
    let nav = UINavigationController(rootViewController: root)
    nav.modalPresentationStyle = .formSheet
    presenter.present(nav, animated: true)
}
