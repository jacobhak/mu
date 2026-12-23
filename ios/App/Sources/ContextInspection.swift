import UIKit

enum ContextInspection {
    case skills(cwd: String)
    case plugins
    case trust(cwd: String, canMutate: Bool)

    var title: String {
        switch self {
        case .skills: "Skills"
        case .plugins: "Plugins"
        case .trust: "Context Trust"
        }
    }
}

@MainActor
func presentContextInspection(_ screen: ContextInspection, from host: UIViewController, client: MobileClient) {
    guard host.presentedViewController == nil else { return }
    host.view.endEditing(true)
    presentSheet(ContextInspectionController(screen: screen, client: client), from: host)
}

private final class ContextInspectionController: InspectionTableController {
    private struct Row {
        var title: String
        var detail: String? = nil
        var symbol: String? = nil
        var grant: Bool? = nil

        var identifier: String? {
            guard let grant else { return nil }
            return "\(grant ? "grant" : "revoke")-\(title)"
        }
    }

    private struct Section {
        var name: String? = nil
        var rows: [Row]
        var footer: String? = nil
    }

    private let client: MobileClient
    private let screen: ContextInspection
    private var sections: [Section] = []
    private var changing = false

    init(screen: ContextInspection, client: MobileClient) {
        self.screen = screen
        self.client = client
        super.init(style: .insetGrouped)
        title = screen.title
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        tableView.accessibilityIdentifier = "contextInspection"
        navigationItem.rightBarButtonItem = UIBarButtonItem(systemItem: .done, primaryAction: UIAction { [weak self] _ in
            self?.dismiss(animated: true)
        })
        navigationItem.rightBarButtonItem?.accessibilityIdentifier = "doneContextInspection"
        let refresh = UIRefreshControl()
        refresh.addAction(UIAction { [weak self] _ in self?.reload() }, for: .valueChanged)
        tableView.refreshControl = refresh
    }

    override func reload() {
        guard !changing, beginLoad(keepingContent: !sections.isEmpty) else { return }
        showStatus(nil)
        let screen = screen
        let client = client
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let result = Result { try Self.load(screen, client: client) }
            DispatchQueue.main.async { [weak self] in
                guard let self else { return }
                switch result {
                case .success(let sections):
                    self.sections = sections
                    self.tableView.reloadData()
                    self.showStatus(sections.isEmpty ? "No \(screen.title.lowercased()) on this host." : nil)
                    self.endLoad()
                case .failure(let error):
                    self.endLoad()
                    self.showFailure(inspectionMessage(error), keepingContent: !self.sections.isEmpty)
                }
            }
        }
    }

    private nonisolated static func load(_ screen: ContextInspection, client: MobileClient) throws -> [Section] {
        switch screen {
        case .skills(let cwd):
            let rows = try client.inspectSkills(cwd: cwd).map { skill in
                Row(title: skill.name, detail: [skill.hidden ? "Hidden from completion" : "", skill.description]
                    .filter { !$0.isEmpty }.joined(separator: "\n"), symbol: "doc.text")
            }
            return rows.isEmpty ? [] : [Section(rows: rows)]
        case .plugins:
            let rows = try client.inspectPlugins().map { plugin in
                Row(title: plugin.name,
                    detail: [plugin.running ? "Running" : "Stopped", plugin.label, plugin.detail]
                        .filter { !$0.isEmpty }.joined(separator: " · "),
                    symbol: plugin.running ? "checkmark.circle" : "pause.circle")
            }
            return rows.isEmpty ? [] : [Section(rows: rows)]
        case .trust(let cwd, _):
            let info = try client.contextTrustInfo(cwd: cwd)
            let trusted = info.trusted.map { Row(title: $0, symbol: "folder.badge.checkmark", grant: false) }
            let directories = info.refused.map(\.directory).reduce(into: [String]()) { dirs, dir in
                if !dirs.contains(dir) { dirs.append(dir) }
            }
            let byDirectory = Dictionary(grouping: info.refused, by: \.directory)
            let refused = directories.map { dir in
                let details = byDirectory[dir, default: []].map { "\($0.file)\nFrom \($0.importer)" }
                return Row(title: dir, detail: details.joined(separator: "\n\n"), symbol: "folder.badge.questionmark", grant: true)
            }
            return [
                Section(name: "Trusted Directories", rows: trusted.isEmpty ? [Row(title: "No trusted directories")] : trusted,
                        footer: "Trust applies to context files across this host profile, not just this session."),
                Section(name: "Blocked Imports", rows: refused.isEmpty ? [Row(title: "No blocked imports")] : refused,
                        footer: refused.isEmpty ? nil : "These imports were skipped because they are outside the allowed directories."),
            ]
        }
    }

    private var mayChange: Bool {
        guard case .trust(_, let canMutate) = screen, canMutate, !changing else { return false }
        return client.canChangeContextTrust()
    }

    override func numberOfSections(in tableView: UITableView) -> Int { sections.count }

    override func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int {
        sections[section].rows.count
    }

    override func tableView(_ tableView: UITableView, titleForHeaderInSection section: Int) -> String? {
        sections[section].name
    }

    override func tableView(_ tableView: UITableView, titleForFooterInSection section: Int) -> String? {
        sections[section].footer
    }

    override func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        let row = sections[indexPath.section].rows[indexPath.row]
        let cell = tableView.dequeueReusableCell(withIdentifier: "inspectionRow")
            ?? UITableViewCell(style: .subtitle, reuseIdentifier: "inspectionRow")
        var content = UIListContentConfiguration.subtitleCell().themed()
        content.text = row.title
        content.textProperties.font = MobileStyle.heading
        content.textProperties.numberOfLines = 0
        content.textProperties.lineBreakMode = .byCharWrapping
        content.secondaryText = row.detail
        content.secondaryTextProperties.font = MobileStyle.summary
        content.secondaryTextProperties.color = .themeSecondaryLabel
        content.secondaryTextProperties.numberOfLines = 0
        content.secondaryTextProperties.lineBreakMode = .byCharWrapping
        content.image = row.symbol.flatMap { UIImage(systemName: $0) }
        cell.contentConfiguration = content
        let actionable = row.grant != nil && mayChange
        cell.accessibilityIdentifier = actionable ? row.identifier : nil
        cell.accessibilityHint = actionable ? (row.grant == true ? "Review granting trust" : "Review removing trust") : nil
        cell.accessoryType = actionable ? .disclosureIndicator : .none
        cell.selectionStyle = actionable ? .default : .none
        return cell
    }

    override func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) {
        tableView.deselectRow(at: indexPath, animated: true)
        let row = sections[indexPath.section].rows[indexPath.row]
        guard mayChange, let grant = row.grant else { return }
        let alert = UIAlertController(
            title: grant ? "Trust This Directory?" : "Remove Directory Trust?",
            message: "\(row.title)\n\n" + (grant
                ? "Context files in this host profile may import any file under this directory after resolving symlinks."
                : "Context files may no longer import from this directory unless another rule allows it."),
            preferredStyle: .alert)
        alert.addAction(UIAlertAction(title: "Cancel", style: .cancel))
        alert.addAction(UIAlertAction(title: grant ? "Trust Directory" : "Remove Trust", style: grant ? .default : .destructive) {
            [weak self] _ in
            self?.change(row.title, grant: grant)
        })
        present(alert, animated: true)
    }

    private func change(_ directory: String, grant: Bool) {
        guard mayChange else {
            tableView.reloadData()
            showFailure("Only a connected controller can change context trust.", keepingContent: true)
            return
        }
        changing = true
        tableView.reloadData()
        let spinner = UIActivityIndicatorView(style: .medium)
        spinner.isAccessibilityElement = true
        spinner.accessibilityLabel = "Saving context trust"
        navigationItem.leftBarButtonItem = UIBarButtonItem(customView: spinner)
        spinner.startAnimating()
        let client = client
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let result = Result { try client.changeContextTrust(directory: directory, grant: grant) }
            DispatchQueue.main.async { [weak self] in
                guard let self else { return }
                self.navigationItem.leftBarButtonItem = nil
                self.changing = false
                if case .failure(let error) = result, self.viewIfLoaded?.window != nil {
                    let alert = UIAlertController(title: "Could Not Change Trust", message: inspectionMessage(error), preferredStyle: .alert)
                    alert.addAction(UIAlertAction(title: "OK", style: .default) { [weak self] _ in self?.reload() })
                    self.present(alert, animated: true)
                } else {
                    self.reload()
                }
            }
        }
    }
}
