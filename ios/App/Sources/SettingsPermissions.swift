import UIKit

/// Permissions: the host's defaults, global rules and one project's stored grants over `host`'s channel, and the
/// open session's own mode.
func makePermissionsSettings(host: SettingsHost, context: SettingsContext) -> UIViewController {
    PermissionsSettingsViewController(host: host, context: context)
}

final class PermissionsSettingsViewController: ThemedTableViewController {
    private enum Line {
        case sessionMode
        case defaultMode
        case readonlyBash
        case rule(PermissionRule)
        case addRule
        case addGrant
        case projectDir
        case projectRoot
        case grant(PermissionRule)
        case noGrants
        case warning(Int, String)
    }

    private struct Block {
        var title: String
        var lines: [Line]
        var footer: String?
    }

    private let host: SettingsHost
    private let context: SettingsContext
    private var facts: PermissionsFacts?
    private var projectDir: String
    private var blocks: [Block] = []
    private var loading = false
    private let status = UILabel.themed()
    private let spinner = UIActivityIndicatorView(style: .medium)

    init(host: SettingsHost, context: SettingsContext) {
        self.host = host
        self.context = context
        self.projectDir = context.agent?.cwd ?? ""
        super.init(style: .insetGrouped)
        title = "Permissions"
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        tableView.accessibilityIdentifier = "settingsPermissionsList"
        status.font = MobileStyle.body
        status.adjustsFontForContentSizeCategory = true
        status.textColor = .themeSecondaryLabel
        status.numberOfLines = 0
        status.textAlignment = .center
        status.accessibilityIdentifier = "settingsPermissionsStatus"
        status.translatesAutoresizingMaskIntoConstraints = false
        spinner.translatesAutoresizingMaskIntoConstraints = false
        spinner.hidesWhenStopped = true
        spinner.accessibilityIdentifier = "settingsPermissionsLoading"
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
        tableView.refreshControl = UIRefreshControl()
        tableView.refreshControl?.addAction(UIAction { [weak self] _ in self?.reload() }, for: .valueChanged)
        rebuild()
    }

    override func viewWillAppear(_ animated: Bool) {
        super.viewWillAppear(animated)
        if facts == nil { reload() }
    }

    // MARK: reads and writes

    /// Reads the host again; `dir` is a project directory to switch to, kept only when the host accepts it.
    private func reload(dir: String? = nil) {
        guard !loading else { return }
        loading = true
        if facts == nil { spinner.startAnimating() }
        status.text = nil
        let asked = dir ?? projectDir
        host.load({ channel -> (PermissionsFacts, String) in
            let place = asked.isEmpty ? channel.facts().cwd : asked
            return (try channel.permissionsState(dir: place), place)
        }, done: { [weak self] result in
            guard let self else { return }
            loading = false
            spinner.stopAnimating()
            tableView.refreshControl?.endRefreshing()
            switch result {
            case .success(let (found, place)):
                facts = found
                projectDir = place
                status.text = nil
            case .failure(let error):
                if facts == nil { status.text = "Not available: \(error.localizedDescription)" }
                else { presentError(error, from: self, title: "Could not read permissions") }
            }
            rebuild()
        })
    }

    /// A write goes to the host, then the screen reads the host again: what shows is what the host holds.
    private func write(_ failure: String, _ work: @escaping (HostChannel) throws -> Void) {
        host.load(work, done: { [weak self] result in
            guard let self else { return }
            if case .failure(let error) = result { presentError(error, from: self, title: failure) }
            reload()
        })
    }

    // MARK: layout

    private func rebuild() {
        var out: [Block] = []
        if context.session != nil {
            out.append(Block(
                title: "This session", lines: [.sessionMode],
                footer: "Changes only this running session, like /permissions in the composer. It works while a turn runs."))
        }
        if let facts {
            out.append(Block(
                title: "Default for sessions", lines: [.defaultMode, .readonlyBash],
                footer: "Saved in the host's config.toml. Sessions that start later use it; a running session keeps its own mode until it is changed or the host reloads its configuration."))
            out.append(Block(
                title: "Global rules", lines: facts.rules.map { .rule($0) } + [.addRule],
                footer: "A rule on a tool and pattern decides matching calls in every mode. A deny always wins, then an ask, then an allow."))
            var grants: [Line] = [.projectDir]
            if !facts.projectRoot.isEmpty, facts.projectRoot != projectDir { grants.append(.projectRoot) }
            grants += facts.grants.isEmpty ? [.noGrants] : facts.grants.map { .grant($0) }
            if !facts.projectRoot.isEmpty { grants.append(.addGrant) }
            out.append(Block(
                title: "Project grants", lines: grants,
                footer: "These rules are what “Always allow” choices in an approval prompt create for this project. They are kept per project (its main checkout) on the host, shared by its worktrees."))
            if !facts.warnings.isEmpty {
                out.append(Block(title: "Warnings", lines: facts.warnings.enumerated().map { .warning($0, $1) }, footer: nil))
            }
        }
        blocks = out
        tableView.reloadData()
    }

    override func numberOfSections(in tableView: UITableView) -> Int { blocks.count }

    override func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int { blocks[section].lines.count }

    override func tableView(_ tableView: UITableView, viewForHeaderInSection section: Int) -> UIView? {
        MobileStyle.sectionLabel(blocks[section].title)
    }

    override func tableView(_ tableView: UITableView, viewForFooterInSection section: Int) -> UIView? {
        blocks[section].footer.map { MobileStyle.sectionLabel($0, footer: true) }
    }

    private func ruleTitle(_ rule: PermissionRule) -> String {
        rule.pattern == "*" ? "\(rule.tool) · every call" : "\(rule.tool) · \(rule.pattern)"
    }

    private func modeInfo(_ mode: String) -> PermissionModeInfo? {
        facts?.modes.first { $0.mode == mode }
    }

    private func describe(_ mode: String) -> String {
        guard let info = modeInfo(mode) else { return "" }
        return info.runs.joined(separator: ", ")
    }

    override func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        let cell = UITableViewCell(style: .default, reuseIdentifier: nil)
        var content = UIListContentConfiguration.subtitleCell().themed()
        content.textProperties.font = MobileStyle.body
        content.textProperties.numberOfLines = 0
        content.secondaryTextProperties.font = MobileStyle.summary
        content.secondaryTextProperties.color = .themeSecondaryLabel
        content.secondaryTextProperties.numberOfLines = 0
        var identifier = ""
        var value = ""
        cell.selectionStyle = .default
        switch blocks[indexPath.section].lines[indexPath.row] {
        case .sessionMode:
            let mode = context.session?.latest?.permissions ?? ""
            content.text = "This session: mode"
            value = mode.isEmpty ? "Not reported yet" : mode
            content.secondaryText = value
            if mode == "yolo" { content.secondaryTextProperties.color = .themeOrange }
            identifier = "settingsPermissionsSessionMode"
            cell.accessoryType = .disclosureIndicator
        case .defaultMode:
            let mode = facts?.mode ?? ""
            content.text = "Default mode"
            value = mode
            content.secondaryText = "\(mode.capitalized): \(describe(mode))"
            if modeInfo(mode)?.unrestricted == true {
                content.secondaryTextProperties.color = .themeOrange
                content.image = UIImage(systemName: "exclamationmark.triangle")
                content.imageProperties.tintColor = .themeOrange
            }
            identifier = "settingsPermissionsDefaultMode"
            cell.accessoryType = .disclosureIndicator
        case .readonlyBash:
            let on = facts?.readonlyBash ?? true
            content.text = "Treat read-only commands as reads"
            content.secondaryText = on ? "Commands such as ls, cat and git status can run as reads" : "Read-only commands follow the same rules as other bash commands"
            value = on ? "on" : "off"
            identifier = "settingsPermissionsReadonlyBash"
            let toggle = UISwitch()
            toggle.isOn = on
            toggle.accessibilityIdentifier = "settingsPermissionsReadonlyBashSwitch"
            toggle.accessibilityLabel = content.text
            toggle.addAction(UIAction { [weak self, weak toggle] _ in
                guard let toggle else { return }
                let on = toggle.isOn
                self?.write("Could not change read-only commands") { try $0.setReadonlyBash(on: on) }
            }, for: .valueChanged)
            cell.accessoryView = toggle
            cell.selectionStyle = .none
        case .rule(let rule):
            content.text = ruleTitle(rule)
            content.secondaryText = rule.action.capitalized
            if rule.action == "deny" { content.secondaryTextProperties.color = .themeRed }
            value = rule.action
            identifier = "settingsPermissionsRule-\(rule.tool)-\(rule.pattern)"
        case .addRule:
            content.text = "Add rule…"
            content.textProperties.color = view.tintColor
            identifier = "settingsPermissionsAddRule"
        case .addGrant:
            content.text = "Add project grant…"
            content.textProperties.color = view.tintColor
            identifier = "settingsPermissionsAddGrant"
        case .projectDir:
            content.text = "Directory"
            content.secondaryText = projectDir.isEmpty ? "—" : projectDir
            content.secondaryTextProperties.font = MobileStyle.code
            value = projectDir
            identifier = "settingsPermissionsProjectDir"
            cell.accessoryType = .disclosureIndicator
        case .projectRoot:
            content.text = "Project"
            content.secondaryText = facts?.projectRoot
            content.secondaryTextProperties.font = MobileStyle.code
            value = facts?.projectRoot ?? ""
            identifier = "settingsPermissionsProjectRoot"
            cell.selectionStyle = .none
        case .grant(let rule):
            content.text = ruleTitle(rule)
            content.secondaryText = rule.action.capitalized
            value = rule.action
            identifier = "settingsPermissionsGrant-\(rule.tool)-\(rule.pattern)"
        case .noGrants:
            content.text = "No stored grants"
            content.textProperties.color = .themeSecondaryLabel
            identifier = "settingsPermissionsNoGrants"
            cell.selectionStyle = .none
        case .warning(let index, let text):
            content.text = "Warning"
            content.textProperties.color = .themeOrange
            content.secondaryText = text
            value = text
            identifier = "settingsPermissionsWarning\(index)"
            cell.selectionStyle = .none
        }
        cell.contentConfiguration = content
        cell.accessibilityIdentifier = identifier
        cell.accessibilityValue = value
        return cell
    }

    override func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) {
        tableView.deselectRow(at: indexPath, animated: true)
        switch blocks[indexPath.section].lines[indexPath.row] {
        case .sessionMode: chooseSessionMode()
        case .defaultMode: chooseDefaultMode()
        case .rule(let rule): confirmRemoveRule(rule)
        case .addRule: promptRule()
        case .addGrant: promptRule(forProject: projectDir)
        case .projectDir: promptDirectory()
        case .grant(let rule): confirmRemoveGrant(rule)
        case .readonlyBash, .projectRoot, .noGrants, .warning: break
        }
    }

    // MARK: modes

    private func modeItems(selected: String) -> [PickerItem] {
        let infos = facts?.modes ?? []
        let names = infos.isEmpty ? ["ask", "edits", "yolo"] : infos.map(\.mode)
        return names.map { name in
            let info = infos.first { $0.mode == name }
            var item = PickerItem(id: name, title: name.capitalized, subtitle: info?.runs.joined(separator: ", ") ?? "",
                                  symbol: nil, selected: name == selected)
            if info?.unrestricted == true { item.symbol = "exclamationmark.triangle" }
            return item
        }
    }

    private func chooseDefaultMode() {
        guard let facts else { return }
        let picker = PickerViewController(
            title: "Default mode", noun: "modes", items: modeItems(selected: facts.mode), searchable: false
        ) { [weak self] item in
            self?.write("Could not change the default mode") { try $0.setDefaultPermissionMode(mode: item.id) }
        }
        presentSheet(picker, from: self, medium: true)
    }

    private func chooseSessionMode() {
        guard let session = context.session else { return }
        let picker = PickerViewController(
            title: "This session", noun: "modes", items: modeItems(selected: session.latest?.permissions ?? ""), searchable: false
        ) { [weak self] item in
            session.run({ try $0.setPermissions(mode: item.id) }) { error in
                guard let self else { return }
                if let error { presentError(error, from: self, title: "Could not change this session's mode") }
                else { self.followSession(item.id, tries: 20) }
            }
        }
        presentSheet(picker, from: self, medium: true)
    }

    /// The agent reports its mode back; the row shows that report, so it waits for it.
    private func followSession(_ mode: String, tries: Int) {
        rebuild()
        guard context.session?.latest?.permissions != mode, tries > 0 else { return }
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.3) { [weak self] in self?.followSession(mode, tries: tries - 1) }
    }

    // MARK: rules and grants

    private func promptRule(forProject dir: String? = nil) {
        let alert = UIAlertController(
            title: dir == nil ? "Add a rule" : "Add a project grant",
            message: dir == nil
                ? "The tool, such as bash or edit, the pattern it matches, and what to do."
                : "Allow calls with this pattern in this project, like an approval. A grant can cover related tools and the directory itself.",
            preferredStyle: .alert)
        alert.addTextField { field in
            field.placeholder = "Tool"
            field.accessibilityIdentifier = "settingsPermissionsRuleTool"
            field.autocapitalizationType = .none
            field.autocorrectionType = .no
            field.spellCheckingType = .no
        }
        alert.addTextField { field in
            field.placeholder = "Pattern, or * for every call"
            field.text = "*"
            field.accessibilityIdentifier = "settingsPermissionsRulePattern"
            field.autocapitalizationType = .none
            field.autocorrectionType = .no
            field.spellCheckingType = .no
        }
        alert.addAction(UIAlertAction(title: "Cancel", style: .cancel))
        let actions = dir == nil ? [("Allow", "allow"), ("Ask", "ask"), ("Deny", "deny")] : [("Grant", "allow")]
        for (label, action) in actions {
            alert.addAction(UIAlertAction(title: label, style: action == "deny" ? .destructive : .default) { [weak self, weak alert] _ in
                let tool = alert?.textFields?[0].text ?? ""
                let pattern = alert?.textFields?[1].text ?? ""
                if let dir {
                    self?.write("Could not add the grant") { try $0.addPermissionGrant(dir: dir, tool: tool, pattern: pattern) }
                } else {
                    self?.write("Could not add the rule") { try $0.addPermissionRule(tool: tool, pattern: pattern, action: action) }
                }
            })
        }
        present(alert, animated: true)
    }

    private func confirmRemoveRule(_ rule: PermissionRule) {
        let alert = UIAlertController(
            title: "Remove this rule?", message: "\(ruleTitle(rule)): \(rule.action). It stops applying to calls.", preferredStyle: .alert)
        alert.addAction(UIAlertAction(title: "Cancel", style: .cancel))
        alert.addAction(UIAlertAction(title: "Remove", style: .destructive) { [weak self] _ in
            self?.write("Could not remove the rule") { try $0.removePermissionRule(tool: rule.tool, pattern: rule.pattern) }
        })
        present(alert, animated: true)
    }

    private func confirmRemoveGrant(_ rule: PermissionRule) {
        let dir = projectDir
        let alert = UIAlertController(
            title: "Remove this grant?",
            message: "Remove the stored rule for \(ruleTitle(rule)) in this project? Other matching rules still apply.",
            preferredStyle: .alert)
        alert.addAction(UIAlertAction(title: "Cancel", style: .cancel))
        alert.addAction(UIAlertAction(title: "Remove", style: .destructive) { [weak self] _ in
            self?.write("Could not remove the grant") { try $0.removeProjectGrant(dir: dir, tool: rule.tool, pattern: rule.pattern) }
        })
        present(alert, animated: true)
    }

    private func promptDirectory() {
        let alert = UIAlertController(
            title: "Project directory", message: "An absolute path on the host. Grants belong to its project.", preferredStyle: .alert)
        alert.addTextField { [projectDir] field in
            field.text = projectDir
            field.placeholder = "/path/to/project"
            field.accessibilityIdentifier = "settingsPermissionsDirField"
            field.autocapitalizationType = .none
            field.autocorrectionType = .no
            field.spellCheckingType = .no
            field.keyboardType = .URL
        }
        alert.addAction(UIAlertAction(title: "Cancel", style: .cancel))
        alert.addAction(UIAlertAction(title: "Use", style: .default) { [weak self, weak alert] _ in
            let dir = (alert?.textFields?.first?.text ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            self?.reload(dir: dir)
        })
        present(alert, animated: true)
    }

    override func tableView(_ tableView: UITableView, trailingSwipeActionsConfigurationForRowAt indexPath: IndexPath) -> UISwipeActionsConfiguration? {
        let remove: (() -> Void)?
        switch blocks[indexPath.section].lines[indexPath.row] {
        case .rule(let rule): remove = { [weak self] in self?.confirmRemoveRule(rule) }
        case .grant(let rule): remove = { [weak self] in self?.confirmRemoveGrant(rule) }
        default: remove = nil
        }
        guard let remove else { return nil }
        let action = UIContextualAction(style: .destructive, title: "Remove") { _, _, done in
            remove()
            done(false)
        }
        return UISwipeActionsConfiguration(actions: [action])
    }
}
