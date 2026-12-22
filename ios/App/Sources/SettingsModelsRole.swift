import UIKit

/// One role's editor: a draft of its model, thinking level, failover chain and, for a custom role, its metadata.
/// Nothing is written until Save; Save sends one host edit, and the list it returns to reads the host again.
func makeRoleEditor(host: SettingsHost, set: String, role: ModelsRoleRow, roles: [ModelsRoleRow]) -> UIViewController {
    let editor = ModelsRoleEditor(host: host, set: set, role: role, roles: roles)
    let screen = ModelsTableViewController(title: "@\(role.name)", identifier: "settingsRoleEditor") { _, done in
        done(.success(editor.sections()))
    }
    editor.screen = screen
    screen.navigationItem.rightBarButtonItem = UIBarButtonItem(title: "Save", primaryAction: UIAction { [weak editor] _ in
        editor?.save()
    })
    screen.navigationItem.rightBarButtonItem?.accessibilityIdentifier = "settingsRoleSave"
    return screen
}

private struct RoleDraft: Equatable {
    var model: String?
    var chain: [String]
    var description: String?
    var fallbacks: [String]
    var delegate: Bool
}

private final class ModelsRoleEditor {
    weak var screen: ModelsTableViewController?
    private let host: SettingsHost
    private let set: String
    private let role: ModelsRoleRow
    private let roles: [ModelsRoleRow]
    private let original: RoleDraft
    private var draft: RoleDraft
    private var saving = false

    init(host: SettingsHost, set: String, role: ModelsRoleRow, roles: [ModelsRoleRow]) {
        self.host = host
        self.set = set
        self.role = role
        self.roles = roles
        original = RoleDraft(model: role.value, chain: role.failover, description: role.description,
                             fallbacks: role.fallbacks, delegate: role.delegate)
        draft = original
    }

    private func changed() { screen?.reload() }

    func sections() -> [ModelsSection] {
        var about = role.usedBy
        if !role.agents.isEmpty { about += "\nAgents: " + role.agents.joined(separator: ", ") }
        if !role.otherSets.isEmpty { about += "\nAlso assigned in: " + role.otherSets.joined(separator: ", ") }
        var out = [ModelsSection(title: "", rows: [
            ModelsRow(title: role.purpose.isEmpty ? "@\(role.name)" : role.purpose, detail: about, identifier: "settingsRoleAbout"),
        ])]
        out.append(modelSection())
        out.append(failoverSection())
        if role.custom { out.append(customSection()) }
        if role.custom && roles.contains(where: { $0.name == role.name }) {
            out.append(ModelsSection(title: "", rows: [
                ModelsRow(title: "Delete role…", detail: "From set \(set)", identifier: "settingsRoleDelete", destructive: true) { [weak self] in
                    self?.confirmDelete()
                },
            ]))
        }
        return out
    }

    /// What the role uses while it has no model of its own, as the host resolved it.
    private func fallbackText() -> String {
        guard let name = role.fallbackRole else { return role.unset }
        return "@\(name)" + (role.fallbackValue.map { " (\($0))" } ?? "")
    }

    private func modelSection() -> ModelsSection {
        let parts = draft.model.map { modelsSplitRoleModel(value: $0) }
        let unassigned = "Not assigned · " + (role.fallbackRole == nil ? role.unset : "fallback " + fallbackText())
        var rows = [
            ModelsRow(title: "Model", detail: parts?.model ?? unassigned,
                      identifier: "settingsRoleModel", chevron: true) { [weak self] in
                self?.pickModel(current: parts?.model) { [weak self] model in
                    guard let self else { return }
                    draft.model = modelsJoinRoleModel(model: model, level: parts?.level)
                    changed()
                }
            },
        ]
        if let parts {
            rows.append(ModelsRow(title: "Thinking", detail: parts.level ?? "No override", identifier: "settingsRoleThinking", chevron: true) { [weak self] in
                self?.pickLevel(parts)
            })
            rows.append(ModelsRow(title: "Clear assignment", detail: "Save restores \(fallbackText())", identifier: "settingsRoleClear",
                                  destructive: true) { [weak self] in
                self?.draft.model = nil
                self?.changed()
            })
        }
        return ModelsSection(title: "Model in set \(set)", rows: rows)
    }

    private func failoverSection() -> ModelsSection {
        var rows = draft.chain.enumerated().map { index, model in
            ModelsRow(title: "\(index + 1). \(model)", detail: "Move or remove", identifier: "settingsRoleChain-\(index)", monospaced: true) { [weak self] in
                self?.chainActions(index)
            }
        }
        rows.append(ModelsRow(title: "Add model…", identifier: "settingsRoleChainAdd", chevron: true) { [weak self] in
            guard let self else { return }
            pickModel(excluding: draft.chain) { [weak self] model in
                guard let self else { return }
                draft.chain.append(model)
                changed()
            }
        })
        let note = draft.model != nil ? "Tried in order on a rate limit. Save the role to apply changes."
            : "Until assigned, this role uses its fallback's failover settings."
        return ModelsSection(title: "Rate-limit failover", rows: rows, footer: note)
    }

    private func customSection() -> ModelsSection {
        let chain = draft.fallbacks.isEmpty ? "None · nothing is tried before @task's chain"
            : draft.fallbacks.map { "@\($0)" }.joined(separator: " then ")
        let rows = [
            ModelsRow(title: "Fallbacks", detail: chain, identifier: "settingsRoleFallbacks", chevron: true) { [weak self] in
                self?.pickFallbacks()
            },
            ModelsRow(title: "Description", detail: draft.description?.split(separator: "\n").first.map(String.init) ?? "None",
                      identifier: "settingsRoleDescription", chevron: true) { [weak self] in
                self?.editDescription()
            },
            ModelsRow(title: "Delegate", detail: "The model may pick this role for a subagent", identifier: "settingsRoleDelegate",
                      toggle: ModelsRow.Toggle(isOn: draft.delegate) { [weak self] on in
                self?.draft.delegate = on
            }),
        ]
        return ModelsSection(title: "Custom role", rows: rows)
    }

    private func pickModel(current: String? = nil, excluding: [String] = [], _ chosen: @escaping (String) -> Void) {
        guard let screen else { return }
        let picker = ModelsPickerViewController(host: host, current: current, excluding: excluding, onPick: chosen)
        screen.navigationController?.pushViewController(picker, animated: true)
    }

    private func pickLevel(_ parts: ModelsRoleModel) {
        guard let screen else { return }
        let alert = UIAlertController(title: "Thinking for @\(role.name)", message: nil, preferredStyle: .alert)
        let pick = { [weak self] (level: String?) in
            guard let self else { return }
            draft.model = modelsJoinRoleModel(model: parts.model, level: level)
            changed()
        }
        alert.addAction(UIAlertAction(title: "No override", style: .default) { _ in pick(nil) })
        for level in modelsThinkingLevels() { alert.addAction(UIAlertAction(title: level, style: .default) { _ in pick(level) }) }
        alert.addAction(UIAlertAction(title: "Cancel", style: .cancel))
        screen.present(alert, animated: true)
    }

    private func chainActions(_ index: Int) {
        guard let screen else { return }
        let alert = UIAlertController(title: draft.chain[index], message: "Rate-limit failover", preferredStyle: .alert)
        let move = { [weak self] (to: Int) in
            guard let self else { return }
            let item = draft.chain.remove(at: index)
            draft.chain.insert(item, at: to)
            changed()
        }
        if index > 0 { alert.addAction(UIAlertAction(title: "Move up", style: .default) { _ in move(index - 1) }) }
        if index + 1 < draft.chain.count { alert.addAction(UIAlertAction(title: "Move down", style: .default) { _ in move(index + 1) }) }
        alert.addAction(UIAlertAction(title: "Remove", style: .destructive) { [weak self] _ in
            self?.draft.chain.remove(at: index)
            self?.changed()
        })
        alert.addAction(UIAlertAction(title: "Cancel", style: .cancel))
        screen.present(alert, animated: true)
    }

    private func pickFallbacks() {
        guard let screen else { return }
        let others = roles.map(\.name).filter { $0 != role.name }
        let list = ModelsTableViewController(title: "Fallbacks", identifier: "settingsRoleFallbackList") { [weak self] list, done in
            guard let self else { return }
            let rows = others.map { name -> ModelsRow in
                let place = self.draft.fallbacks.firstIndex(of: name)
                return ModelsRow(title: "@\(name)", detail: place.map { "Fallback \($0 + 1) · tap removes it" } ?? "Tap adds it at the end",
                                 identifier: "settingsRoleFallback-\(name)") { [weak self, weak list] in
                    guard let self else { return }
                    if let at = draft.fallbacks.firstIndex(of: name) { draft.fallbacks.remove(at: at) }
                    else { draft.fallbacks.append(name) }
                    list?.reload()
                    self.changed()
                }
            }
            let order = draft.fallbacks.isEmpty ? "No fallbacks of its own"
                : "Tried in order: " + draft.fallbacks.map { "@\($0)" }.joined(separator: " then ")
            done(.success([ModelsSection(title: "", rows: rows,
                                         footer: "\(order). Then @task's chain: agents naming @\(role.name) use it when nothing here is set.")]))
        }
        screen.navigationController?.pushViewController(list, animated: true)
    }

    private func editDescription() {
        guard let screen else { return }
        modelsPrompt("Describe @\(role.name)", message: "What the role is for. The model sees it when picking a role for a subagent.",
                     text: draft.description ?? "", placeholder: "Description", fieldIdentifier: "settingsRoleDescriptionField",
                     action: "Done", from: screen) { [weak self] text in
            self?.draft.description = text.isEmpty ? nil : text
            self?.changed()
        }
    }

    func save() {
        guard let screen, !saving else { return }
        guard draft != original else {
            screen.navigationController?.popViewController(animated: true)
            return
        }
        saving = true
        screen.navigationItem.rightBarButtonItem?.isEnabled = false
        let request = ModelsRoleSave(role: role.name, model: draft.model, custom: role.custom, description: draft.description,
                                     fallbacks: draft.fallbacks, delegate: draft.delegate, chain: draft.chain)
        let set = set
        host.load({ try $0.modelsSaveRole(set: set, save: request) }, done: { [weak self] result in
            guard let self, let screen = self.screen else { return }
            saving = false
            screen.navigationItem.rightBarButtonItem?.isEnabled = true
            switch result {
            case .success: screen.navigationController?.popViewController(animated: true)
            case .failure(let error): modelsAlert("Could not save @\(role.name)", modelsMessage(error), from: screen)
            }
        })
    }

    private func confirmDelete() {
        guard let screen else { return }
        modelsConfirm("Delete @\(role.name)?", "Removes the assignment and alternatives from set \(set), and removes the role's settings from the profile. Assignments in other sets are kept.",
                      action: "Delete", from: screen) { [weak self] in
            guard let self, let screen = self.screen else { return }
            let (set, name) = (self.set, self.role.name)
            modelsRun(host, from: screen, title: "Could not delete @\(name)", { channel in
                try channel.modelsDeleteRole(set: set, role: name)
            }) { _ in
                screen.navigationController?.popViewController(animated: true)
            }
        }
    }
}

/// The host's model list, searchable, for assigning a role or adding a failover alternative.
final class ModelsPickerViewController: UITableViewController, UISearchResultsUpdating {
    private let host: SettingsHost
    private let current: String?
    private let excluding: [String]
    private let onPick: (String) -> Void
    private var all: [ModelsEntry] = []
    private var shown: [ModelsEntry] = []
    private var error: String?
    private var loaded = false
    private let search = UISearchController(searchResultsController: nil)
    private let spinner = UIActivityIndicatorView(style: .medium)

    init(host: SettingsHost, current: String?, excluding: [String], onPick: @escaping (String) -> Void) {
        self.host = host
        self.current = current
        self.excluding = excluding
        self.onPick = onPick
        super.init(style: .plain)
        title = "Choose a model"
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        tableView.accessibilityIdentifier = "settingsModelPicker"
        tableView.keyboardDismissMode = .onDrag
        tableView.rowHeight = UITableView.automaticDimension
        tableView.estimatedRowHeight = 52
        search.searchResultsUpdater = self
        search.obscuresBackgroundDuringPresentation = false
        search.searchBar.placeholder = "Search models"
        search.searchBar.autocapitalizationType = .none
        search.searchBar.autocorrectionType = .no
        search.searchBar.searchTextField.font = MobileStyle.body
        search.searchBar.searchTextField.adjustsFontForContentSizeCategory = true
        search.searchBar.searchTextField.accessibilityIdentifier = "settingsModelSearch"
        navigationItem.searchController = search
        navigationItem.hidesSearchBarWhenScrolling = false
        definesPresentationContext = true
        spinner.hidesWhenStopped = true
        spinner.accessibilityIdentifier = "settingsLoading"
        tableView.backgroundView = spinner
    }

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        guard !loaded else { return }
        loaded = true
        spinner.startAnimating()
        host.load({ try $0.modelsCatalogue() }, done: { [weak self] result in
            guard let self else { return }
            spinner.stopAnimating()
            switch result {
            case .success(let found):
                all = found.entries.filter { !self.excluding.contains($0.id) }
                if let current, !all.contains(where: { $0.id == current }) {
                    all.append(ModelsEntry(id: current, detail: "Current configured model"))
                }
                error = found.error
                filter()
            case .failure(let failure):
                loaded = false
                modelsAlert("Could not list models", modelsMessage(failure), from: self)
            }
        })
    }

    private func filter() {
        let words = (search.searchBar.text ?? "").lowercased().split(whereSeparator: \.isWhitespace).map(String.init)
        shown = words.isEmpty ? all : all.filter { entry in
            let hay = (entry.id + " " + entry.detail).lowercased()
            return words.allSatisfy { hay.contains($0) }
        }
        tableView.reloadData()
    }

    func updateSearchResults(for searchController: UISearchController) { filter() }

    override func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int { shown.count }

    override func tableView(_ tableView: UITableView, titleForFooterInSection section: Int) -> String? {
        if let error { return error }
        guard !all.isEmpty else { return nil }
        return shown.count == all.count ? "\(all.count) models" : "\(shown.count) of \(all.count) models"
    }

    override func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        let entry = shown[indexPath.row]
        let cell = UITableViewCell(style: .default, reuseIdentifier: nil)
        var content = UIListContentConfiguration.subtitleCell()
        content.text = entry.id
        content.textProperties.font = MobileStyle.body
        content.textProperties.numberOfLines = 0
        content.secondaryText = entry.detail.isEmpty ? nil : entry.detail
        content.secondaryTextProperties.font = MobileStyle.secondary
        content.secondaryTextProperties.color = .secondaryLabel
        cell.contentConfiguration = content
        if entry.id == current {
            cell.accessoryType = .checkmark
            cell.accessibilityTraits.insert(.selected)
        }
        cell.accessibilityIdentifier = "settingsModelOption-\(entry.id)"
        cell.accessibilityLabel = entry.id
        cell.accessibilityValue = entry.detail
        return cell
    }

    override func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) {
        tableView.deselectRow(at: indexPath, animated: true)
        let id = shown[indexPath.row].id
        search.isActive = false
        navigationController?.popViewController(animated: true)
        onPick(id)
    }
}
