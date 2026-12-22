import UIKit

func makeRemotesSettings(host: SettingsHost, scope: String) -> UIViewController {
    RemotesSettingsController(host: host)
}

/// The host's `[remote.NAME]` entries. They are data on the host (`mu remote` there uses them); this app never
/// connects through one.
private final class RemotesSettingsController: AccountsFormController {
    private enum Check {
        case running
        case done(ok: Bool, summary: String)
    }

    private var facts: RemotesFacts?
    private var checks: [String: Check] = [:]
    private var checkedHosts: [String: String] = [:]

    init(host: SettingsHost) {
        super.init(host: host, title: "Remotes", identifier: "settingsRemotesList")
    }

    required init?(coder: NSCoder) { fatalError() }

    override func load(done: @escaping (Result<[AccountsFormSection], Error>) -> Void) {
        host.load({ try $0.remotes() }, done: { [weak self] result in
            guard let self else { return }
            done(result.map { found in
                self.facts = found
                self.forgetStaleChecks(found)
                return self.contents(found)
            })
        })
    }

    /// A result belongs to the alias it was run against.
    private func forgetStaleChecks(_ found: RemotesFacts) {
        let current = Dictionary(found.entries.map { ($0.name, $0.host) }, uniquingKeysWith: { first, _ in first })
        for (name, alias) in checkedHosts where current[name] != alias {
            if case .running? = checks[name] { continue }
            checks[name] = nil
            checkedHosts[name] = nil
        }
    }

    private func contents(_ found: RemotesFacts) -> [AccountsFormSection] {
        let layered = found.files.count > 1
        var rows = found.entries.map { entry -> AccountsFormRow in
            var lines = ["Host \(entry.host)"]
            if let key = entry.stateKey { lines.append("Key \(key)") }
            if layered { lines.append(scopeText(entry)) }
            switch checks[entry.name] {
            case .done(let ok, let summary)?: lines.append((ok ? "Reachable: " : "Not reachable: ") + summary)
            default: break
            }
            return AccountsFormRow(title: entry.name, value: lines.joined(separator: "\n"), identifier: "remote-\(entry.name)",
                                   kind: .disclosure) { [weak self] in
                self?.edit(entry)
            }
        }
        if rows.isEmpty { rows = [AccountsFormRow(title: "No remotes", identifier: "remoteEmpty")] }
        var sections = [
            AccountsFormSection(title: "Remotes", rows: rows,
                                footer: "Saved in the host's config.toml for `mu remote` on that host. This does not change how this app connects: it still uses the SSH connection you saved. Listing a host lets mu on the host run agents there as you."),
            AccountsFormSection(title: "", rows: [
                AccountsFormRow(title: "Add remote", identifier: "remoteAdd", kind: .action) { [weak self] in
                    self?.add()
                },
            ]),
            AccountsFormSection(title: "Config files", rows: found.files.map { file in
                AccountsFormRow(title: file.scope == .shared ? "Shared" : "This profile",
                                value: file.path + (file.exists ? "" : "\nNot created yet"),
                                identifier: "remoteFile-\(file.scope == .shared ? "shared" : "profile")", monospaced: true)
            }, footer: layered ? "A profile entry overrides a shared one with the same name." : nil),
        ]
        if !found.warnings.isEmpty {
            sections.append(AccountsFormSection(title: "Configuration", rows: found.warnings.enumerated().map {
                AccountsFormRow(title: $1, identifier: "remoteWarning-\($0)", warning: true)
            }, footer: nil))
        }
        return sections
    }

    private func scopeText(_ entry: RemoteDefinition) -> String {
        switch entry.scope {
        case .shared: return "Shared config"
        case .profile: return entry.shadowsShared ? "This profile, overrides shared" : "This profile"
        }
    }

    private func add() {
        guard let facts else { return }
        navigationController?.pushViewController(RemoteFormController(host: host, facts: facts, existing: nil), animated: true)
    }

    private func edit(_ entry: RemoteDefinition) {
        guard let facts else { return }
        navigationController?.pushViewController(RemoteFormController(host: host, facts: facts, existing: entry), animated: true)
    }

    private func refresh() {
        guard let facts else { return }
        render(contents(facts))
    }

    private func check(_ name: String, alias: String) {
        if case .running? = checks[name] { return }
        checks[name] = .running
        checkedHosts[name] = alias
        refresh()
        host.load({ try $0.checkRemote(name: name) }, done: { [weak self] result in
            guard let self else { return }
            switch result {
            case .success(let found): checks[name] = .done(ok: found.ok, summary: found.summary)
            case .failure(let error): checks[name] = .done(ok: false, summary: accountsMessage(error))
            }
            refresh()
        })
    }

    override func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        let cell = super.tableView(tableView, cellForRowAt: indexPath)
        let id = sections[indexPath.section].rows[indexPath.row].identifier
        guard id.hasPrefix("remote-"), let entry = facts?.entries.first(where: { "remote-\($0.name)" == id }) else { return cell }
        if case .running? = checks[entry.name] {
            let spinner = UIActivityIndicatorView(style: .medium)
            spinner.accessibilityIdentifier = "remoteChecking"
            spinner.accessibilityLabel = "Checking \(entry.name)"
            spinner.startAnimating()
            spinner.sizeToFit()
            cell.accessoryView = spinner
        } else {
            var configuration = UIButton.Configuration.plain()
            configuration.title = "Check"
            let button = UIButton(configuration: configuration, primaryAction: UIAction { [weak self] _ in
                self?.check(entry.name, alias: entry.host)
            })
            button.accessibilityIdentifier = "remoteCheck"
            button.accessibilityLabel = "Check \(entry.name)"
            button.sizeToFit()
            cell.accessoryView = button
        }
        return cell
    }
}

/// Adds a remote or edits one: the name is the entry's key, so an existing one is fixed.
private final class RemoteFormController: AccountsFormController {
    private let facts: RemotesFacts
    private let existing: RemoteDefinition?
    private var name: String
    private var alias: String
    private var stateKey: String

    init(host: SettingsHost, facts: RemotesFacts, existing: RemoteDefinition?) {
        self.facts = facts
        self.existing = existing
        name = existing?.name ?? ""
        alias = existing?.host ?? ""
        stateKey = existing?.stateKey ?? ""
        super.init(host: host, title: existing?.name ?? "Add Remote", identifier: "settingsRemoteEditor")
    }

    required init?(coder: NSCoder) { fatalError() }

    override func load(done: @escaping (Result<[AccountsFormSection], Error>) -> Void) {
        done(.success(rows()))
    }

    private func rows() -> [AccountsFormSection] {
        let nameRow = existing == nil
            ? AccountsFormRow(title: "Name", value: name.isEmpty ? "Required" : name, identifier: "remoteName", kind: .disclosure) { [weak self] in
                self?.enter("Name", hint: "Letters, digits, dots, underscores and hyphens. Not local.", field: "remoteNameInput", key: \.name)
            }
            : AccountsFormRow(title: "Name", value: name, identifier: "remoteName")
        let hostRow = AccountsFormRow(title: "SSH host", value: alias.isEmpty ? "Required" : alias, identifier: "remoteHost", kind: .disclosure) { [weak self] in
            self?.enter("SSH host", hint: "An ssh alias the host resolves with its own ssh configuration.", field: "remoteHostInput", key: \.alias)
        }
        let keyRow = AccountsFormRow(title: "State key", value: stateKey.isEmpty ? "Default (~/.ssh/id_ed25519)" : stateKey,
                                     identifier: "remoteStateKey", kind: .disclosure) { [weak self] in
            self?.enter("State key", hint: "Optional path on the host to the SSH key that unlocks a sealed agent there. Only the path is stored.",
                        field: "remoteStateKeyInput", key: \.stateKey)
        }
        let target = existing.map { entry in facts.files.first { $0.scope == entry.scope } } ?? facts.files.last
        var sections = [
            AccountsFormSection(title: "Remote", rows: [nameRow, hostRow, keyRow],
                                footer: "Saved to the host's config.toml. This app still connects to the host over its own SSH connection."),
            AccountsFormSection(title: "Saved in", rows: [
                AccountsFormRow(title: "Host config", value: target?.path ?? "", identifier: "remoteLocation", monospaced: true),
            ]),
            AccountsFormSection(title: "", rows: [
                AccountsFormRow(title: "Save", identifier: "remoteSave", kind: .action) { [weak self] in self?.save() },
            ]),
        ]
        if let existing {
            sections.append(AccountsFormSection(title: "", rows: [
                AccountsFormRow(title: "Remove remote", identifier: "remoteRemove", kind: .destructive) { [weak self] in
                    self?.remove(existing)
                },
            ]))
        }
        return sections
    }

    private func enter(_ title: String, hint: String, field: String, key: ReferenceWritableKeyPath<RemoteFormController, String>) {
        prompt(title: title, message: hint, placeholder: title, text: self[keyPath: key], identifier: field) { [weak self] value in
            guard let self else { return }
            self[keyPath: key] = value.trimmingCharacters(in: .whitespacesAndNewlines)
            render(rows())
        }
    }

    private func save() {
        let (name, alias, key, scope) = (name, alias, stateKey, existing?.scope)
        if existing == nil, facts.entries.contains(where: { $0.name == name }) {
            presentNotice(title: "Already defined", message: "\(name) is already a remote. Open it from the list to edit it.")
            return
        }
        perform("Could not save remote", work: {
            try $0.setRemote(name: name, host: alias, stateKey: key.isEmpty ? nil : key, scope: scope)
        }) { [weak self] _ in
            self?.navigationController?.popViewController(animated: true)
        }
    }

    private func remove(_ entry: RemoteDefinition) {
        let (name, scope) = (entry.name, entry.scope)
        confirm(title: "Remove \(name)?",
                message: "Removes [remote.\(name)] from the host's config.toml. Agents already running there are not affected, and this app's own connection does not change.",
                action: "Remove") { [weak self] in
            self?.perform("Could not remove remote", work: { try $0.removeRemote(name: name, scope: scope) }) { [weak self] _ in
                self?.navigationController?.popViewController(animated: true)
            }
        }
    }
}
