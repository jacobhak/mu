import UIKit

/// Models, roles and sets: the host's own semantics over `host`'s channel. Every read and write goes through the
/// Settings visit's one host stream, and every write is followed by a read from the host.
func makeModelsSettings(host: SettingsHost, scope: String, page: ModelsSettingsPage = .all) -> UIViewController {
    switch page {
    case .all:
        return ModelsTableViewController(title: "Models, roles and sets", identifier: "settingsModelsList") { screen, done in
            host.load({ channel in
                ModelsHomeData(table: try channel.modelsRoleTable(), sets: try channel.modelsSets(),
                               offers: try channel.modelsImportOffers())
            }, done: { result in
                done(result.map { ModelsHome.sections($0, host: host, screen: screen) })
            })
        }
    case .roles:
        return ModelsTableViewController(title: "Roles", identifier: "settingsRolesList") { screen, done in
            host.load({ try $0.modelsRoleTable() }) { result in
                done(result.map { [ModelsHome.roles($0, host: host, screen: screen)] })
            }
        }
    case .sets:
        return ModelsTableViewController(title: "Model Sets", identifier: "settingsModelSetsList") { screen, done in
            host.load({ try $0.modelsSets() }) { result in
                done(result.map { [ModelsHome.sets($0, host: host, screen: screen)] })
            }
        }
    }
}

enum ModelsSettingsPage { case all, roles, sets }

struct ModelsHomeData {
    let table: ModelsRoleTable
    let sets: ModelsSets
    let offers: [ModelsImportOffer]
}

struct ModelsRow {
    struct Toggle {
        let isOn: Bool
        let change: (Bool) -> Void
    }

    var title: String
    var detail = ""
    var identifier: String
    var chevron = false
    var destructive = false
    var monospaced = false
    var toggle: Toggle?
    var action: (() -> Void)?
}

struct ModelsSection {
    struct OrderedItems {
        let count: Int
        let move: (Int, Int) -> Void
        let delete: (Int) -> Void
    }

    var title: String
    var rows: [ModelsRow]
    var footer: String?
    var orderedItems: OrderedItems?
}

/// The host's own words for a failure.
func modelsMessage(_ error: Error) -> String { inspectionMessage(error) }

func modelsAlert(_ title: String, _ message: String?, from vc: UIViewController, then: (() -> Void)? = nil) {
    let alert = UIAlertController(title: title, message: message, preferredStyle: .alert)
    alert.addAction(UIAlertAction(title: "OK", style: .default) { _ in then?() })
    vc.present(alert, animated: true)
}

/// Runs `work` on the host's channel; a refusal is shown in the host's own words and `then` does not run.
func modelsRun<T>(_ host: SettingsHost, from vc: UIViewController, title: String,
                  _ work: @escaping (HostChannel) throws -> T, then: @escaping (T) -> Void) {
    host.load(work, done: { [weak vc] result in
        guard let vc else { return }
        switch result {
        case .success(let value): then(value)
        case .failure(let error): modelsAlert(title, modelsMessage(error), from: vc)
        }
    })
}

func modelsConfirm(_ title: String, _ message: String, action: String, from vc: UIViewController,
                   destructive: Bool = true, then: @escaping () -> Void) {
    let alert = UIAlertController(title: title, message: message, preferredStyle: .alert)
    alert.addAction(UIAlertAction(title: "Cancel", style: .cancel))
    alert.addAction(UIAlertAction(title: action, style: destructive ? .destructive : .default) { _ in then() })
    vc.present(alert, animated: true)
}

/// One text field in an alert. The field takes no suggestions and no autofill.
func modelsPrompt(_ title: String, message: String? = nil, text: String = "", placeholder: String, fieldIdentifier: String,
                  action: String, from vc: UIViewController, then: @escaping (String) -> Void) {
    let alert = UIAlertController(title: title, message: message, preferredStyle: .alert)
    alert.addTextField { field in
        field.text = text
        field.placeholder = placeholder
        field.autocorrectionType = .no
        field.autocapitalizationType = .none
        field.spellCheckingType = .no
        field.textContentType = nil
        field.clearButtonMode = .whileEditing
        field.accessibilityIdentifier = fieldIdentifier
    }
    alert.addAction(UIAlertAction(title: "Cancel", style: .cancel))
    alert.addAction(UIAlertAction(title: action, style: .default) { [weak alert] _ in
        then((alert?.textFields?.first?.text ?? "").trimmingCharacters(in: .whitespacesAndNewlines))
    })
    vc.present(alert, animated: true)
}

enum ModelsHome {
    static func roleSummary(_ role: ModelsRoleRow) -> String {
        let state: String
        if let value = role.value { state = value }
        else if let fallback = role.fallbackRole {
            state = "(unset → @\(fallback)" + (role.fallbackValue.map { " · \($0)" } ?? "") + ")"
        }
        else { state = "(unset)" }
        return "\(state) · \(role.purpose)"
    }

    static func sections(_ data: ModelsHomeData, host: SettingsHost, screen: ModelsTableViewController) -> [ModelsSection] {
        [roles(data.table, host: host, screen: screen), sets(data.sets, host: host, screen: screen),
         imports(data.offers, host: host, screen: screen)]
    }

    static func roles(_ table: ModelsRoleTable, host: SettingsHost, screen: ModelsTableViewController) -> ModelsSection {
        let push = { [weak screen] (next: UIViewController) -> Void in
            screen?.navigationController?.pushViewController(next, animated: true)
        }
        var roles = table.roles.map { role in
            ModelsRow(title: "@\(role.name)", detail: roleSummary(role), identifier: "settingsRole-\(role.name)", chevron: true) {
                push(makeRoleEditor(host: host, set: table.set, role: role, roles: table.roles))
            }
        }
        roles.append(ModelsRow(title: "New role…", detail: "A custom role of your own", identifier: "settingsRoleNew") { [weak screen] in
            guard let screen else { return }
            modelsPrompt("New role", message: "A letter, then letters, digits, - or _", placeholder: "name",
                         fieldIdentifier: "settingsRoleNameField", action: "Create", from: screen) { text in
                let name = String(text.drop(while: { $0 == "@" }))
                guard modelsValidName(name: name) else {
                    modelsAlert("Role names are a letter, then letters, digits, - or _", nil, from: screen)
                    return
                }
                let role = table.roles.first { $0.name == name } ?? modelsUnsavedRole(name: name)
                push(makeRoleEditor(host: host, set: table.set, role: role, roles: table.roles))
            }
        })
        roles.append(ModelsRow(title: "Failover wait threshold", detail: table.waitThreshold, identifier: "settingsThreshold") { [weak screen] in
            guard let screen else { return }
            modelsPrompt("Failover wait threshold", message: "How long to wait on a rate limit before trying an alternative, for all roles and sets. For example 30s or 2m.",
                         text: table.waitThreshold, placeholder: "30s", fieldIdentifier: "settingsThresholdField",
                         action: "Save", from: screen) { text in
                modelsRun(host, from: screen, title: "Could not save the threshold", { try $0.modelsSetThreshold(threshold: text) }) { _ in
                    screen.reload()
                }
            }
        })

        return ModelsSection(title: "Roles in set \(table.set)", rows: roles, footer: table.path)
    }

    static func sets(_ data: ModelsSets, host: SettingsHost, screen: ModelsTableViewController) -> ModelsSection {
        var sets = data.sets.map { set in
            ModelsRow(title: set.name, detail: "Default: \(set.default ?? "(none)")" + (set.active ? " · active" : ""),
                      identifier: "settingsSet-\(set.name)", chevron: true) { [weak screen] in
                screen?.navigationController?.pushViewController(makeSetScreen(host: host, name: set.name), animated: true)
            }
        }
        sets.append(ModelsRow(title: "New set…", detail: "Copies the active set and switches to it", identifier: "settingsSetNew") { [weak screen] in
            guard let screen else { return }
            modelsPrompt("New model set", message: "A letter, then letters, digits, - or _", placeholder: "name",
                         fieldIdentifier: "settingsSetNameField", action: "Create", from: screen) { name in
                modelsRun(host, from: screen, title: "Could not create the set", { try $0.modelsNewSet(name: name) }) { from in
                    modelsAlert("Model set \(name) created",
                                "Copied from \(from ?? "nothing") and active. Its roles are edited under Roles.", from: screen) {
                        screen.reload()
                    }
                }
            }
        })

        return ModelsSection(title: "Model sets", rows: sets, footer: "The active set decides what each role resolves to.")
    }

    private static func imports(_ offers: [ModelsImportOffer], host: SettingsHost, screen: ModelsTableViewController) -> ModelsSection {
        var imports = offers.map { offer in
            ModelsRow(title: "Import from \(offer.source)", detail: "\(offer.lines.count) \(offer.lines.count == 1 ? "item" : "items")",
                      identifier: "settingsImportOffer-\(offer.source)", chevron: true) { [weak screen] in
                screen?.navigationController?.pushViewController(makeImportScreen(host: host, source: offer.source), animated: true)
            }
        }
        if imports.isEmpty {
            imports = [ModelsRow(title: "Nothing to import", detail: "No omp or pi setup is found", identifier: "settingsImportNone")]
        }
        imports.append(ModelsRow(title: "Refresh model lists", detail: "Asks the gateway and endpoints again", identifier: "settingsRefresh") { [weak screen] in
            guard let screen else { return }
            modelsRun(host, from: screen, title: "Could not refresh", { channel in
                var failures = try channel.modelsRefresh()
                if let error = try channel.modelsCatalogue().error { failures.append(error) }
                return failures
            }) { failures in
                if failures.isEmpty { modelsAlert("Model lists refreshed", nil, from: screen) }
                else { modelsAlert("Some lists were not refreshed", failures.joined(separator: "\n"), from: screen) }
            }
        })
        return ModelsSection(title: "Import and refresh", rows: imports)
    }
}

/// A table of sections that come from `loader`, which may wait on the host. It reloads whenever it appears, so a
/// screen that pushed an edit shows what the host holds afterwards.
final class ModelsTableViewController: ThemedTableViewController, UITableViewDragDelegate {
    typealias Loader = (ModelsTableViewController, @escaping (Result<[ModelsSection], Error>) -> Void) -> Void

    private let identifier: String
    private let loader: Loader
    private var sections: [ModelsSection] = []
    private let status = UILabel.themed()
    private let spinner = UIActivityIndicatorView(style: .medium)
    private var loading = false

    init(title: String, identifier: String, loader: @escaping Loader) {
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
        reload()
    }

    func reload() {
        guard !loading else { return }
        loading = true
        if sections.isEmpty { spinner.startAnimating() }
        status.text = nil
        loader(self) { [weak self] result in
            guard let self else { return }
            loading = false
            spinner.stopAnimating()
            tableView.refreshControl?.endRefreshing()
            switch result {
            case .success(let found):
                sections = found
                tableView.dragDelegate = found.contains { $0.orderedItems != nil } ? self : nil
                tableView.dragInteractionEnabled = tableView.dragDelegate != nil
                status.text = nil
            case .failure(let error):
                if sections.isEmpty { status.text = "Not available: \(modelsMessage(error))" }
                else { modelsAlert("Could not refresh", modelsMessage(error), from: self) }
            }
            tableView.reloadData()
        }
    }

    override func numberOfSections(in tableView: UITableView) -> Int { sections.count }

    override func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int {
        sections[section].rows.count
    }

    override func tableView(_ tableView: UITableView, viewForHeaderInSection section: Int) -> UIView? {
        sections[section].title.isEmpty ? nil : MobileStyle.sectionLabel(sections[section].title)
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
        content.textProperties.color = row.destructive ? .themeRed : .themeLabel
        content.textProperties.numberOfLines = 0
        content.secondaryText = row.detail.isEmpty ? nil : row.detail
        content.secondaryTextProperties.font = row.monospaced ? MobileStyle.code : MobileStyle.summary
        content.secondaryTextProperties.color = .themeSecondaryLabel
        content.secondaryTextProperties.numberOfLines = 0
        cell.contentConfiguration = content
        cell.accessibilityIdentifier = row.identifier
        cell.accessibilityLabel = row.title
        cell.accessibilityValue = row.detail
        if let items = orderedItems(at: indexPath), items.count > 1 {
            let handle = UIImageView(image: UIImage(systemName: "line.3.horizontal"))
            handle.tintColor = .themeSecondaryLabel
            cell.accessoryView = handle
            cell.selectionStyle = .none
            let index = indexPath.row
            cell.accessibilityCustomActions = [("Move up", index - 1), ("Move down", index + 1)].compactMap { name, target in
                guard (0..<items.count).contains(target) else { return nil }
                return UIAccessibilityCustomAction(name: name) { _ in
                    items.move(index, target)
                    return true
                }
            }
        } else if let state = row.toggle {
            let toggle = UISwitch()
            toggle.isOn = state.isOn
            toggle.accessibilityIdentifier = row.identifier + "Switch"
            toggle.accessibilityLabel = row.title
            toggle.addAction(UIAction { [weak toggle] _ in
                if let toggle { state.change(toggle.isOn) }
            }, for: .valueChanged)
            cell.accessoryView = toggle
            cell.selectionStyle = .none
        } else {
            cell.accessoryType = row.chevron ? .disclosureIndicator : .none
            cell.selectionStyle = row.action == nil ? .none : .default
            if row.action != nil { cell.accessibilityTraits.insert(.button) }
        }
        return cell
    }

    private func orderedItems(at path: IndexPath) -> ModelsSection.OrderedItems? {
        guard let items = sections[path.section].orderedItems, path.row < items.count else { return nil }
        return items
    }

    override func tableView(_ tableView: UITableView, canEditRowAt indexPath: IndexPath) -> Bool {
        orderedItems(at: indexPath) != nil
    }

    override func tableView(_ tableView: UITableView, commit editingStyle: UITableViewCell.EditingStyle, forRowAt path: IndexPath) {
        if editingStyle == .delete { orderedItems(at: path)?.delete(path.row) }
    }

    override func tableView(_ tableView: UITableView, canMoveRowAt indexPath: IndexPath) -> Bool {
        (orderedItems(at: indexPath)?.count ?? 0) > 1
    }

    func tableView(_ tableView: UITableView, itemsForBeginning session: UIDragSession, at indexPath: IndexPath) -> [UIDragItem] {
        guard self.tableView(tableView, canMoveRowAt: indexPath) else { return [] }
        return [UIDragItem(itemProvider: NSItemProvider())]
    }

    func tableView(_ tableView: UITableView, dragSessionIsRestrictedToDraggingApplication session: UIDragSession) -> Bool { true }

    override func tableView(_ tableView: UITableView, targetIndexPathForMoveFromRowAt source: IndexPath,
                            toProposedIndexPath target: IndexPath) -> IndexPath {
        guard let items = orderedItems(at: source) else { return source }
        let first = IndexPath(row: 0, section: source.section)
        let last = IndexPath(row: items.count - 1, section: source.section)
        return min(max(target, first), last)
    }

    override func tableView(_ tableView: UITableView, moveRowAt source: IndexPath, to destination: IndexPath) {
        orderedItems(at: source)?.move(source.row, destination.row)
    }

    override func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) {
        tableView.deselectRow(at: indexPath, animated: true)
        sections[indexPath.section].rows[indexPath.row].action?()
    }
}
