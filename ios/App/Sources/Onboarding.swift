import UIKit

/// What a person does on their own machine before the app can reach it.
enum HostGuide {
    static let install = "curl -fsSL https://raw.githubusercontent.com/jacobhak/mu/main/scripts/install.sh | bash"
    static let checkPath = "ssh you@host 'command -v mu'"
    /// For that account's shell start-up file: `~/.zshenv`, or the top of `~/.bashrc` before any interactive guard.
    static let addPath = #"export PATH="$HOME/.local/bin:$PATH""#
    static let fingerprint = "ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub"

    static func authorize(_ publicKey: String) -> String {
        "mkdir -p ~/.ssh && chmod 700 ~/.ssh && echo '\(publicKey.trimmingCharacters(in: .whitespacesAndNewlines))' >> ~/.ssh/authorized_keys"
    }

    /// What to try after a failed connection, or nothing when the error itself is all there is to say.
    static func recovery(for error: String) -> String? {
        if error.contains("host key mismatch") {
            return "Nothing was sent. Do not replace the fingerprint until the server's owner confirms the change over a trusted channel."
        }
        if error.contains("status 127") || error.contains("command not found") {
            return "SSH logged in, but commands run over SSH cannot find mu. Install it on the host, or put it on the PATH that non-interactive commands use. See the setup guide."
        }
        if error.contains("refused the key") {
            return "Add this device's public key to ~/.ssh/authorized_keys for that account, then connect again."
        }
        if error.contains("connect to ") || error.contains("timed out") {
            return "Check the host name, port and network, and that the SSH server is running."
        }
        return nil
    }

    @MainActor
    static func controller() -> UIViewController {
        SettingsListViewController(title: "Set up a host", identifier: "hostGuide") { done in
            AppModel.shared.publicKey { result in
                done(.success(sections(publicKey: try? result.get())))
            }
        }
    }

    static func sections(publicKey: String?) -> [SettingsSection] {
        func command(_ title: String, _ text: String, _ id: String) -> SettingsRow {
            SettingsRow(title: title, value: text, identifier: id, copy: text, monospaced: true)
        }
        let key = publicKey.map { command("Run on the host", authorize($0), "guideAuthorize") }
            ?? SettingsRow(title: "Key unavailable", value: "Open SSH key on the Connect screen.", identifier: "guideAuthorize", warning: true)
        return [
            SettingsSection(title: "1. Install mu on the Mac or Linux host", rows: [command("Run on the host", install, "guideInstall")],
                            footer: "The host also needs an SSH server (on a Mac: System Settings, General, Sharing, Remote Login). Tap a command to copy it."),
            SettingsSection(title: "2. Check that SSH commands find mu", rows: [
                command("Run from another computer", checkPath, "guideCheckPath"),
                command("If it prints nothing, add to that account's shell file", addPath, "guideAddPath"),
            ], footer: "Non-interactive SSH commands often skip ~/.local/bin. Add the line to ~/.zshenv for zsh, or to the top of ~/.bashrc, before any check for an interactive shell, for bash. Then check again."),
            SettingsSection(title: "3. Authorize this device", rows: [key],
                            footer: "This is the public half. The private key stays on this device."),
            SettingsSection(title: "4. Verify the server", rows: [command("Run on the host", fingerprint, "guideFingerprint")],
                            footer: "Enter the SHA256:… value as Host key, then tap Connect."),
        ]
    }
}

/// Readiness checks before a first task. Hosts older than the check answer nothing and are left as they were.
@MainActor
enum HostOnboarding {
    /// Consumed only when a new agent starts successfully, never by opening an existing session.
    static var firstSessionModels = FirstSessionModels()

    /// After connecting: a new profile that cannot take a task yet is walked through setup.
    static func offerFirstRun(from presenter: UIViewController, client: MobileClient, scope: String) {
        let host = SettingsHost(client: client, scope: scope)
        host.load({ try $0.onboardingReadiness(selector: nil) }) { [weak presenter] result in
            // A failure here is not reported: sending checks again and says why.
            guard let presenter, case .success(let state?) = result, state.newProfile, !state.canSend,
                  presenter.presentedViewController == nil else { return }
            present(HostSetupViewController(host: host, scope: scope), from: presenter)
        }
    }

    static func present(_ setup: HostSetupViewController, from presenter: UIViewController) {
        let nav = UINavigationController(rootViewController: setup)
        nav.modalPresentationStyle = .formSheet
        presenter.present(nav, animated: true)
    }
}

/// The host's permission choice, sign-in and first model, in the order a first task needs them.
final class HostSetupViewController: ThemedTableViewController {
    private struct Row {
        let title: String
        var value = ""
        let id: String
        var warning = false
        var action: (() -> Void)?
    }

    private let host: SettingsHost
    private let scope: String
    private var selector: String?
    private var state: OnboardingState?
    private var offers: [ModelsImportOffer] = []
    private var failure: String?
    private var sections: [(title: String, rows: [Row])] = []
    /// Apply a choice to the open session; absent when setup was opened without one.
    var useModel: ((String) -> Void)?
    var usePermissions: ((String) -> Void)?
    var permissionsFlag: String?

    init(host: SettingsHost, scope: String, selector: String? = nil) {
        self.host = host
        self.scope = scope
        self.selector = selector ?? HostOnboarding.firstSessionModels[scope]
        super.init(style: .insetGrouped)
        title = "Set Up Host"
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        tableView.accessibilityIdentifier = "hostSetup"
        navigationItem.rightBarButtonItem = UIBarButtonItem(systemItem: .done, primaryAction: UIAction { [weak self] _ in
            self?.dismiss(animated: true)
        })
        navigationItem.rightBarButtonItem?.accessibilityIdentifier = "setupDone"
    }

    override func viewWillAppear(_ animated: Bool) {
        super.viewWillAppear(animated)
        reload()
    }

    func show(_ state: OnboardingState?, offers: [ModelsImportOffer]) {
        (self.state, self.offers) = (state, offers)
        failure = nil
        rebuild()
    }

    private func reload() {
        let selector = selector
        host.load({ channel -> (OnboardingState?, [ModelsImportOffer]) in
            let state = try channel.onboardingReadiness(selector: selector)
            return (state, state?.newProfile == true ? try channel.onboardingImportOffers() : [])
        }) { [weak self] result in
            guard let self else { return }
            switch result {
            case .success(let found):
                show(found.0, offers: found.1)
            case .failure(let error):
                failure = String(describing: error)
                rebuild()
            }
        }
    }

    private func rebuild() {
        defer { tableView.reloadData() }
        let again = Row(title: "Check Again", id: "setupCheck") { [weak self] in self?.reload() }
        if let failure {
            sections = [("Could not check this host", [Row(title: failure, id: "setupStatus", warning: true), again])]
            return
        }
        guard let state else {
            sections = [("Status", [Row(title: "Update mu on this host to set it up here", id: "setupStatus"), again])]
            return
        }
        let new = state.newProfile
        title = new ? "Set Up Host" : "Model"
        let status = Row(title: state.canSend ? (new ? "Ready for your first task" : "Ready to send")
                            : (new ? "Finish these steps before your first task" : "Choose a working model to send"),
                         value: state.canSend ? "Tap Done. Anything you had typed is still there." : "", id: "setupStatus")
        let saved = state.savedPermission.map(Self.modeText) ?? "Not chosen"
        let override = permissionsFlag.map { "\n--permissions \($0) applies now. Your choice is for future runs." } ?? ""
        let permission = Row(title: "Tool permissions", value: saved + override,
                             id: "setupPermissions", warning: state.permissionRequired) { [weak self] in self?.choosePermission() }
        let accounts = Row(title: "Sign in on the host", value: "Accounts, API keys and endpoints", id: "setupAccounts") { [weak self] in
            guard let self else { return }
            navigationController?.pushViewController(makeAccountsSettings(host: host, scope: scope), animated: true)
        }
        let imports = offers.map { offer in
            // pi and omp can carry API keys; the preview lists them. The runtimes give model and effort only.
            Row(title: "Import from \(offer.source)",
                value: ["claude-code", "codex"].contains(offer.source)
                    ? "Model and effort only. Its login is not copied." : "Preview what would be copied first.",
                id: "setupImport-\(offer.source)") { [weak self] in self?.preview(offer) }
        }
        let model = Row(title: "Model", value: state.problem ?? state.readyModel ?? "No model chosen", id: "setupModel",
                        warning: state.readyModel == nil) { [weak self] in self?.chooseModel() }
        let mcp = Row(title: "MCP servers", value: "Optional. Add or import tools.", id: "setupMcp") { [weak self] in
            guard let self else { return }
            navigationController?.pushViewController(makeMcpSettings(host: host, scope: scope), animated: true)
        }
        sections = new ? [("Status", [status]), ("1. Permissions", [permission]), ("2. Account", imports + [accounts]),
                          ("3. Model", [model]), ("Optional", [mcp, again])]
            : [("Status", [status]), ("Recover", [model, accounts, again])]
    }

    private static func modeText(_ mode: String) -> String {
        switch mode {
        case "ask": "Ask: approve file changes and commands"
        case "edits": "Edits: change project files, approve commands"
        case "yolo": "Unrestricted: allow tools without asking"
        default: mode
        }
    }

    private func choosePermission() {
        let alert = UIAlertController(title: "Tool permissions", message: "Saved for this profile on the host.", preferredStyle: .alert)
        for mode in ["ask", "edits", "yolo"] {
            alert.addAction(UIAlertAction(title: Self.modeText(mode), style: mode == "yolo" ? .destructive : .default) { [weak self] _ in
                self?.save({ try $0.setDefaultPermissionMode(mode: mode) }) {
                    // An agent started with `--permissions` keeps that mode for this run.
                    if self?.permissionsFlag == nil { self?.usePermissions?(mode) }
                }
            })
        }
        alert.addAction(UIAlertAction(title: "Cancel", style: .cancel))
        present(alert, animated: true)
    }

    private func preview(_ offer: ModelsImportOffer) {
        let alert = UIAlertController(title: "Import from \(offer.source)?", message: offer.lines.joined(separator: "\n"),
                                      preferredStyle: .alert)
        alert.addAction(UIAlertAction(title: "Cancel", style: .cancel))
        alert.addAction(UIAlertAction(title: "Import", style: .default) { [weak self] _ in
            self?.save({ channel in
                let done = try channel.modelsImport(source: offer.source, preview: offer.preview)
                if !done.failed.isEmpty { throw MobileError.Failed(message: done.failed.joined(separator: "\n")) }
            })
        })
        present(alert, animated: true)
    }

    private func chooseModel() {
        let title = state?.newProfile == false ? "Model" : "First Model"
        let picker = HostModelPicker(host: host, title: title) { [weak self] id in self?.offer(model: id) }
        navigationController?.pushViewController(picker, animated: true)
    }

    private func offer(model: String) {
        navigationController?.popToViewController(self, animated: false)
        let alert = UIAlertController(title: "Use \(model)", message: nil, preferredStyle: .alert)
        // The host saves only a concrete model as the default, so a role is for this session.
        if !model.hasPrefix("@") {
            alert.addAction(UIAlertAction(title: "Save as Default", style: .default) { [weak self] _ in
                self?.save({ try $0.onboardingSetDefault(selector: model) }) {
                    guard let self else { return }
                    HostOnboarding.firstSessionModels.savedDefault(in: self.scope)
                    self.selector = model
                    self.useModel?(model)
                }
            })
        }
        alert.addAction(UIAlertAction(title: "This Session Only", style: .default) { [weak self] _ in
            guard let self else { return }
            selector = model
            HostOnboarding.firstSessionModels.choose(model, in: scope, openSession: useModel)
            reload()
        })
        alert.addAction(UIAlertAction(title: "Cancel", style: .cancel))
        present(alert, animated: true)
    }

    private func save(_ work: @escaping (HostChannel) throws -> Void, then: @escaping () -> Void = {}) {
        host.load(work) { [weak self] result in
            guard let self else { return }
            switch result {
            case .success:
                then()
            case .failure(let error):
                presentError(error, from: self, title: "Could not save")
            }
            reload()
        }
    }

    override func numberOfSections(in tableView: UITableView) -> Int { sections.count }

    override func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int { sections[section].rows.count }

    override func tableView(_ tableView: UITableView, viewForHeaderInSection section: Int) -> UIView? {
        MobileStyle.sectionLabel(sections[section].title)
    }

    override func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        let row = sections[indexPath.section].rows[indexPath.row]
        let cell = UITableViewCell(style: .default, reuseIdentifier: nil)
        var content = UIListContentConfiguration.subtitleCell().themed()
        content.text = row.title
        content.textProperties.font = MobileStyle.emphasis
        content.textProperties.numberOfLines = 0
        content.secondaryText = row.value.isEmpty ? nil : row.value
        content.secondaryTextProperties.font = MobileStyle.secondary
        content.secondaryTextProperties.color = row.warning ? .themeOrange : .themeSecondaryLabel
        content.secondaryTextProperties.numberOfLines = 0
        cell.contentConfiguration = content
        cell.accessoryType = row.action == nil ? .none : .disclosureIndicator
        cell.selectionStyle = row.action == nil ? .none : .default
        cell.accessibilityIdentifier = row.id
        return cell
    }

    override func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) {
        tableView.deselectRow(at: indexPath, animated: true)
        sections[indexPath.section].rows[indexPath.row].action?()
    }
}

/// The session switcher's roles and models, searchable.
final class HostModelPicker: ThemedTableViewController, UISearchResultsUpdating {
    private let host: SettingsHost
    private let picked: (String) -> Void
    private let search = UISearchController(searchResultsController: nil)
    private var entries: [ModelChoice] = []
    private var shown: [ModelChoice] = []

    /// Models the user hid from the switcher are not offered here either.
    static func offered(_ choices: [ModelChoice]) -> [ModelChoice] {
        choices.filter { $0.hidden != true }
    }

    init(host: SettingsHost, title: String, picked: @escaping (String) -> Void) {
        self.host = host
        self.picked = picked
        super.init(style: .insetGrouped)
        self.title = title
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        search.searchResultsUpdater = self
        search.searchBar.searchTextField.accessibilityIdentifier = "pickerSearch"
        search.obscuresBackgroundDuringPresentation = false
        navigationItem.searchController = search
        navigationItem.hidesSearchBarWhenScrolling = false
        // A sign-in just made may not be in the host's cached list yet.
        host.load({ channel -> ([ModelChoice], String?) in
            func concrete(_ choices: [ModelChoice]) -> Bool { choices.contains { !$0.id.hasPrefix("@") } }
            let cached = try channel.modelChoices(refresh: false)
            if concrete(cached) { return (cached, nil) }
            let fresh = try channel.modelChoices(refresh: true)
            // Why the list is still empty, in the host's words.
            return (fresh, concrete(fresh) ? nil : try channel.modelsCatalogue().error)
        }) { [weak self] result in
            guard let self else { return }
            switch result {
            case .success(let (choices, error)):
                entries = Self.offered(choices)
                shown = entries
                if entries.isEmpty {
                    var empty = UIContentUnavailableConfiguration.empty()
                    empty.text = "No models yet"
                    empty.secondaryText = error ?? "Sign in on the host first."
                    contentUnavailableConfiguration = empty
                }
                tableView.reloadData()
            case .failure(let error):
                presentError(error, from: self, title: "Could not list models")
            }
        }
    }

    func updateSearchResults(for searchController: UISearchController) {
        let text = searchController.searchBar.text ?? ""
        shown = text.isEmpty ? entries : entries.filter { $0.id.localizedStandardContains(text) }
        tableView.reloadData()
    }

    override func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int { shown.count }

    override func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        let cell = UITableViewCell(style: .default, reuseIdentifier: nil)
        var content = UIListContentConfiguration.subtitleCell().themed()
        content.text = shown[indexPath.row].id
        content.textProperties.font = MobileStyle.body
        content.secondaryText = shown[indexPath.row].detail
        content.secondaryTextProperties.color = .themeSecondaryLabel
        cell.contentConfiguration = content
        return cell
    }

    override func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) {
        let id = shown[indexPath.row].id
        search.isActive = false
        picked(id)
    }
}
