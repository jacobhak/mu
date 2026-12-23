import UIKit

func makeConfigSettings(host: SettingsHost, scope: String) -> UIViewController {
    ConfigSettingsController(host: host)
}

/// The host's effective configuration, read only. A hidden value never arrives, only that it is hidden.
private final class ConfigSettingsController: AccountsFormController, UISearchResultsUpdating {
    private let search = UISearchController(searchResultsController: nil)
    private var facts: ConfigFacts?
    private var hiddenRows: Set<String> = []

    init(host: SettingsHost) {
        super.init(host: host, title: "Configuration", identifier: "settingsConfigList")
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        search.searchResultsUpdater = self
        search.obscuresBackgroundDuringPresentation = false
        search.searchBar.placeholder = "Find a key or group"
        search.searchBar.searchTextField.accessibilityIdentifier = "settingsConfigSearch"
        search.searchBar.autocorrectionType = .no
        search.searchBar.autocapitalizationType = .none
        navigationItem.searchController = search
        navigationItem.hidesSearchBarWhenScrolling = false
        definesPresentationContext = true
        tableView.keyboardDismissMode = .onDrag
    }

    override func load(done: @escaping (Result<[AccountsFormSection], Error>) -> Void) {
        host.load({ try $0.configInspect() }, done: { [weak self] result in
            guard let self else { return }
            done(result.map { found in
                self.facts = found
                return self.contents(found)
            })
        })
    }

    func updateSearchResults(for searchController: UISearchController) {
        guard let facts else { return }
        render(contents(facts))
    }

    private func contents(_ found: ConfigFacts) -> [AccountsFormSection] {
        let words = (search.searchBar.text ?? "").split(whereSeparator: \.isWhitespace).map(String.init)
        hiddenRows = []
        var sections: [AccountsFormSection] = []
        for group in found.groups {
            let rows = group.values.filter { value in
                words.allSatisfy { value.key.localizedStandardContains($0) || group.name.localizedStandardContains($0) }
            }.map { row(group.name, $0) }
            if !rows.isEmpty { sections.append(AccountsFormSection(title: group.name, rows: rows, footer: nil)) }
        }
        if sections.isEmpty {
            let none = found.groups.isEmpty ? "No configuration values" : "No matches"
            sections.append(AccountsFormSection(title: "", rows: [AccountsFormRow(title: none, identifier: "configNone")], footer: nil))
        }
        if !found.warnings.isEmpty {
            sections.append(AccountsFormSection(title: "Warnings", rows: found.warnings.enumerated().map {
                AccountsFormRow(title: $1, identifier: "configWarning-\($0)", warning: true)
            }, footer: nil))
        }
        sections[sections.count - 1].footer = "Read only. Change a setting in its own Settings screen. Secrets stay on the host."
        return sections
    }

    private func row(_ group: String, _ value: ConfigValue) -> AccountsFormRow {
        let id = "config-\(group).\(value.key)"
        let source = value.shared ? "Shared config" : "This profile"
        if value.hidden {
            hiddenRows.insert(id)
            return AccountsFormRow(title: value.key, value: "Hidden on the host\n\(source)", identifier: id)
        }
        let line = "\(value.key) = \(value.value)"
        return AccountsFormRow(title: value.key, value: "\(value.value)\n\(source)", identifier: id, monospaced: true) { [weak self] in
            guard let self else { return }
            copyToPasteboard(line, from: self, what: line)
        }
    }

    override func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        let cell = super.tableView(tableView, cellForRowAt: indexPath)
        if hiddenRows.contains(cell.accessibilityIdentifier ?? "") { addRowSymbol(cell, name: "lock.fill", color: .themeSecondaryLabel) }
        return cell
    }
}
