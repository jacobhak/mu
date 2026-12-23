import UIKit

/// A failure of a host call shown with the host's own words.
func accountsMessage(_ error: Error) -> String {
    if let failure = error as? MobileError, case .Failed(let message) = failure { return message }
    return error.localizedDescription
}

struct AccountsMessage: LocalizedError {
    let text: String
    var errorDescription: String? { text }
}

struct AccountsFormRow {
    enum Kind {
        case info
        case disclosure
        case action
        case destructive
        case toggle(Bool, (Bool) -> Void)
    }

    var title: String
    var value = ""
    var identifier: String
    var kind: Kind = .info
    var warning = false
    var monospaced = false
    var select: (() -> Void)?
}

struct AccountsFormSection {
    var title: String
    var rows: [AccountsFormRow]
    var footer: String?
}

/// A settings form over the host: `load` reads, `perform` writes, and every write reads again afterwards.
class AccountsFormController: ThemedTableViewController {
    let host: SettingsHost
    private let identifier: String
    private(set) var sections: [AccountsFormSection] = []
    private let status = UILabel.themed()
    private let spinner = UIActivityIndicatorView(style: .medium)
    private var loading = false
    private var busy = false

    init(host: SettingsHost, title: String, identifier: String) {
        self.host = host
        self.identifier = identifier
        super.init(style: .insetGrouped)
        self.title = title
    }

    required init?(coder: NSCoder) { fatalError() }

    /// Reads the host and returns the sections to show. Subclasses override.
    func load(done: @escaping (Result<[AccountsFormSection], Error>) -> Void) {
        done(.success([]))
    }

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
        status.accessibilityIdentifier = "settingsAccountsStatus"
        status.translatesAutoresizingMaskIntoConstraints = false
        spinner.translatesAutoresizingMaskIntoConstraints = false
        spinner.hidesWhenStopped = true
        spinner.accessibilityIdentifier = "settingsAccountsLoading"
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
        load { [weak self] result in
            guard let self else { return }
            loading = false
            spinner.stopAnimating()
            tableView.refreshControl?.endRefreshing()
            switch result {
            case .success(let found):
                sections = found
                status.text = nil
            case .failure(let error):
                if sections.isEmpty { status.text = "Not available: \(accountsMessage(error))" }
                else { presentFailure(error, title: "Could not refresh") }
            }
            tableView.reloadData()
        }
    }

    /// Redraws from state already read, with no host call.
    func render(_ found: [AccountsFormSection]) {
        sections = found
        tableView.reloadData()
    }

    func presentFailure(_ error: Error, title: String) {
        presentNotice(title: title, message: accountsMessage(error))
    }

    func presentNotice(title: String, message: String, then: (() -> Void)? = nil) {
        let alert = UIAlertController(title: title, message: message, preferredStyle: .alert)
        alert.addAction(UIAlertAction(title: "OK", style: .default) { _ in then?() })
        present(alert, animated: true)
    }

    /// A write to the host: the screen waits for it, shows the host's refusal as it is, and reads again either way.
    func perform<T>(_ failure: String, work: @escaping (HostChannel) throws -> T, then: @escaping (T) -> Void) {
        guard !busy else { return }
        setBusy(true)
        host.load(work) { [weak self] result in
            guard let self else { return }
            setBusy(false)
            switch result {
            case .success(let value): then(value)
            case .failure(let error): presentFailure(error, title: failure)
            }
            reload()
        }
    }

    func setBusy(_ on: Bool) {
        busy = on
        tableView.isUserInteractionEnabled = !on
        if on { spinner.startAnimating() } else { spinner.stopAnimating() }
    }

    func confirm(title: String, message: String, action: String, destructive: Bool = true, _ go: @escaping () -> Void) {
        let alert = UIAlertController(title: title, message: message, preferredStyle: .alert)
        alert.addAction(UIAlertAction(title: "Cancel", style: .cancel))
        alert.addAction(UIAlertAction(title: action, style: destructive ? .destructive : .default) { _ in go() })
        present(alert, animated: true)
    }

    /// A one-line text prompt; a secret is entered masked, with no suggestions, and the field is emptied on the way out.
    func prompt(title: String, message: String? = nil, placeholder: String, text: String = "", secret: Bool = false,
                identifier: String, action: String = "Save", _ go: @escaping (String) -> Void) {
        let alert = UIAlertController(title: title, message: message, preferredStyle: .alert)
        alert.addTextField { field in
            field.placeholder = placeholder
            field.text = text
            field.accessibilityIdentifier = identifier
            field.autocorrectionType = .no
            field.autocapitalizationType = .none
            field.spellCheckingType = .no
            field.smartQuotesType = .no
            field.smartDashesType = .no
            if secret {
                field.isSecureTextEntry = true
                field.textContentType = UITextContentType(rawValue: "")
            }
        }
        alert.addAction(UIAlertAction(title: "Cancel", style: .cancel) { [weak alert] _ in alert?.textFields?.first?.text = nil })
        alert.addAction(UIAlertAction(title: action, style: .default) { [weak alert] _ in
            let entered = alert?.textFields?.first?.text ?? ""
            alert?.textFields?.first?.text = nil
            go(entered)
        })
        present(alert, animated: true)
    }

    override func numberOfSections(in tableView: UITableView) -> Int { sections.count }

    override func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int {
        sections[section].rows.count
    }

    override func tableView(_ tableView: UITableView, viewForHeaderInSection section: Int) -> UIView? {
        sections[section].title.isEmpty ? nil : MobileStyle.sectionLabel(sections[section].title)
    }

    override func tableView(_ tableView: UITableView, heightForHeaderInSection section: Int) -> CGFloat {
        sections[section].title.isEmpty ? 8 : UITableView.automaticDimension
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
        content.textProperties.numberOfLines = 0
        switch row.kind {
        case .action: content.textProperties.color = tableView.tintColor
        case .destructive: content.textProperties.color = .themeRed
        default: content.textProperties.color = row.warning ? .themeOrange : .themeLabel
        }
        content.secondaryText = row.value.isEmpty ? nil : row.value
        content.secondaryTextProperties.font = row.monospaced ? MobileStyle.code : MobileStyle.summary
        content.secondaryTextProperties.color = .themeSecondaryLabel
        content.secondaryTextProperties.numberOfLines = 0
        cell.contentConfiguration = content
        cell.accessibilityIdentifier = row.identifier
        cell.accessibilityLabel = row.title
        cell.accessibilityValue = row.value
        switch row.kind {
        case .disclosure:
            cell.accessoryType = .disclosureIndicator
        case .toggle(let on, let change):
            let toggle = UISwitch()
            toggle.isOn = on
            toggle.accessibilityIdentifier = row.identifier + "Toggle"
            toggle.accessibilityLabel = row.title
            toggle.addAction(UIAction { [weak toggle] _ in change(toggle?.isOn ?? false) }, for: .valueChanged)
            cell.accessoryView = toggle
            cell.selectionStyle = .none
        case .info:
            cell.selectionStyle = row.select == nil ? .none : .default
        default:
            break
        }
        if case .action = row.kind { cell.accessibilityTraits.insert(.button) }
        if case .destructive = row.kind { cell.accessibilityTraits.insert(.button) }
        return cell
    }

    override func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) {
        tableView.deselectRow(at: indexPath, animated: true)
        sections[indexPath.section].rows[indexPath.row].select?()
    }
}
