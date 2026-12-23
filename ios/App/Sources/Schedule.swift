import UIKit

func presentSchedule(from presenter: UIViewController, client: MobileClient, canMutate: @escaping () -> Bool) {
    guard presenter.presentedViewController == nil else { return }
    let controller = ScheduleViewController(client: client, canMutate: canMutate)
    let navigation = UINavigationController(rootViewController: controller)
    navigation.modalPresentationStyle = .formSheet
    presenter.present(navigation, animated: true)
}

private typealias ScheduleWork = (MobileClient) throws -> [ScheduledPrompt]

private func runSchedule(_ client: MobileClient, _ work: @escaping ScheduleWork,
                         completion: @escaping (Result<[ScheduledPrompt], Error>) -> Void) {
    DispatchQueue.global(qos: .userInitiated).async {
        let result = Result { try work(client) }
        DispatchQueue.main.async { completion(result) }
    }
}

private extension ScheduledPrompt {
    var scheduleLabel: String {
        switch status {
        case .scheduled: return "Scheduled · in \(remaining)"
        case .waiting: return "Waiting for the turn to end"
        case .paused: return "Paused · \(remaining) left"
        }
    }
}

private final class ScheduleViewController: ThemedTableViewController {
    private let client: MobileClient
    private let canMutate: () -> Bool
    private var rows: [ScheduledPrompt] = []
    private var loading = false
    private var loaded = false
    private var addButton: UIBarButtonItem?
    private let spinner = UIActivityIndicatorView(style: .medium)

    init(client: MobileClient, canMutate: @escaping () -> Bool) {
        self.client = client
        self.canMutate = canMutate
        super.init(style: .insetGrouped)
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        title = "Scheduled Prompts"
        tableView.accessibilityIdentifier = "scheduleList"
        navigationItem.leftBarButtonItem = UIBarButtonItem(systemItem: .done, primaryAction: UIAction { [weak self] _ in
            self?.dismiss(animated: true)
        })
        navigationItem.leftBarButtonItem?.accessibilityIdentifier = "scheduleDone"
        let add = UIBarButtonItem(systemItem: .add, primaryAction: UIAction { [weak self] _ in
            self?.edit(nil)
        })
        add.accessibilityLabel = "New Scheduled Prompt"
        add.accessibilityIdentifier = "scheduleAdd"
        addButton = add
        let refresh = UIRefreshControl()
        refresh.addTarget(self, action: #selector(reload), for: .valueChanged)
        refreshControl = refresh
        reload()
    }

    override func viewWillAppear(_ animated: Bool) {
        super.viewWillAppear(animated)
        updateControls()
    }

    private func updateControls() {
        navigationItem.rightBarButtonItem = canMutate() ? addButton : nil
        addButton?.isEnabled = !loading
    }

    @objc private func reload() {
        guard !loading else { return }
        loading = true
        updateControls()
        if !loaded && refreshControl?.isRefreshing != true {
            tableView.backgroundView = spinner
            spinner.startAnimating()
        }
        runSchedule(client, { try $0.scheduledPrompts() }) { [weak self] result in
            guard let self else { return }
            self.loading = false
            self.updateControls()
            self.spinner.stopAnimating()
            self.tableView.backgroundView = nil
            self.refreshControl?.endRefreshing()
            switch result {
            case let .success(rows): self.show(rows)
            case let .failure(error):
                presentError(error, from: self, title: "Could not load scheduled prompts")
            }
        }
    }

    private func show(_ rows: [ScheduledPrompt]) {
        loaded = true
        self.rows = rows
        tableView.reloadData()
    }

    private func edit(_ row: ScheduledPrompt?) {
        let editor = ScheduleEditorController(client: client, row: row, canMutate: canMutate) { [weak self] rows in
            self?.show(rows)
        }
        navigationController?.pushViewController(editor, animated: true)
    }

    override func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int {
        max(rows.count, loaded ? 1 : 0)
    }

    override func tableView(_ tableView: UITableView, titleForFooterInSection section: Int) -> String? {
        "Prompts wait for the current turn to finish. They stay on this agent until sent, removed, or the agent stops."
    }

    override func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        let cell = UITableViewCell(style: .subtitle, reuseIdentifier: nil)
        var content = UIListContentConfiguration.subtitleCell().themed()
        if rows.indices.contains(indexPath.row) {
            let row = rows[indexPath.row]
            content.text = row.prompt
            content.textProperties.numberOfLines = 2
            content.secondaryText = row.scheduleLabel
            cell.accessibilityIdentifier = "scheduleRow-\(indexPath.row)"
            cell.accessibilityValue = row.scheduleLabel
            cell.accessoryType = .disclosureIndicator
        } else {
            content.text = "No scheduled prompts"
            cell.selectionStyle = .none
        }
        cell.contentConfiguration = content
        return cell
    }

    override func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) {
        tableView.deselectRow(at: indexPath, animated: true)
        guard rows.indices.contains(indexPath.row) else { return }
        edit(rows[indexPath.row])
    }
}

private final class ScheduleEditorController: ThemedTableViewController, UITextFieldDelegate {
    private let client: MobileClient
    private let row: ScheduledPrompt?
    private let canMutate: () -> Bool
    private let saved: ([ScheduledPrompt]) -> Void
    private let delay = UITextField()
    private let prompt = UITextView.themed()
    private var saving = false
    private let editable: Bool

    init(client: MobileClient, row: ScheduledPrompt?, canMutate: @escaping () -> Bool,
         saved: @escaping ([ScheduledPrompt]) -> Void) {
        self.client = client
        self.row = row
        self.canMutate = canMutate
        self.saved = saved
        editable = canMutate()
        super.init(style: .insetGrouped)
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        title = row == nil ? "New Scheduled Prompt" : "Scheduled Prompt"
        tableView.accessibilityIdentifier = "scheduleEditor"
        tableView.keyboardDismissMode = .onDrag
        tableView.rowHeight = UITableView.automaticDimension
        tableView.estimatedRowHeight = 48
        delay.text = row?.delay
        delay.placeholder = "e.g. 30m or 1h30m"
        delay.font = .preferredFont(forTextStyle: .body)
        delay.adjustsFontForContentSizeCategory = true
        delay.autocapitalizationType = .none
        delay.autocorrectionType = .no
        delay.returnKeyType = .next
        delay.delegate = self
        delay.accessibilityLabel = "Delay"
        delay.accessibilityIdentifier = "scheduleDelay"
        delay.isEnabled = editable
        prompt.text = row?.prompt ?? ""
        prompt.font = .preferredFont(forTextStyle: .body)
        prompt.adjustsFontForContentSizeCategory = true
        prompt.backgroundColor = .clear
        prompt.textContainer.lineFragmentPadding = 0
        prompt.accessibilityLabel = "Prompt"
        prompt.accessibilityIdentifier = "schedulePrompt"
        prompt.isEditable = editable
        if editable {
            navigationItem.rightBarButtonItem = UIBarButtonItem(title: "Save", primaryAction: UIAction { [weak self] _ in
                self?.save()
            })
            navigationItem.rightBarButtonItem?.accessibilityIdentifier = "scheduleSave"
        }
    }

    override func numberOfSections(in tableView: UITableView) -> Int { editable && row != nil ? 3 : 2 }

    override func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int { section == 2 ? 2 : 1 }

    override func tableView(_ tableView: UITableView, titleForHeaderInSection section: Int) -> String? {
        switch section {
        case 0: return "Delay"
        case 1: return "Prompt"
        default: return row?.scheduleLabel
        }
    }

    override func tableView(_ tableView: UITableView, titleForFooterInSection section: Int) -> String? {
        guard editable else { return section == 1 ? row?.scheduleLabel : nil }
        return section == 0 ? "Changing the delay starts a new countdown." : nil
    }

    override func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        let cell = UITableViewCell()
        if indexPath.section != 2 {
            let field: UIView = indexPath.section == 0 ? delay : prompt
            cell.selectionStyle = .none
            cell.contentView.addSubview(field)
            field.translatesAutoresizingMaskIntoConstraints = false
            let guide = cell.contentView.layoutMarginsGuide
            NSLayoutConstraint.activate([
                field.leadingAnchor.constraint(equalTo: guide.leadingAnchor),
                field.trailingAnchor.constraint(equalTo: guide.trailingAnchor),
                field.topAnchor.constraint(equalTo: guide.topAnchor),
                field.bottomAnchor.constraint(equalTo: guide.bottomAnchor),
                field.heightAnchor.constraint(greaterThanOrEqualToConstant: indexPath.section == 0 ? 28 : 104),
            ])
        } else {
            let pause = indexPath.row == 0
            var content = cell.defaultContentConfiguration().themed()
            content.text = pause ? (row?.status == .paused ? "Resume" : "Pause") : "Remove Scheduled Prompt"
            content.textProperties.color = pause ? view.tintColor : .themeRed
            cell.contentConfiguration = content
            cell.accessibilityIdentifier = pause ? "schedulePause" : "scheduleRemove"
            cell.accessibilityTraits.insert(.button)
        }
        return cell
    }

    override func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) {
        tableView.deselectRow(at: indexPath, animated: true)
        guard indexPath.section == 2, let row, !saving else { return }
        if indexPath.row == 0 {
            perform { try $0.setScheduledPromptPaused(id: row.id, paused: row.status != .paused) }
        } else {
            let alert = UIAlertController(title: "Remove this scheduled prompt?", message: "It will not be sent.", preferredStyle: .alert)
            alert.addAction(UIAlertAction(title: "Cancel", style: .cancel))
            alert.addAction(UIAlertAction(title: "Remove", style: .destructive) { [weak self] _ in
                self?.perform { try $0.removeScheduledPrompt(id: row.id) }
            })
            present(alert, animated: true)
        }
    }

    func textFieldShouldReturn(_ textField: UITextField) -> Bool {
        prompt.becomeFirstResponder()
        return false
    }

    private func save() {
        let delay = delay.text ?? ""
        let prompt = prompt.text ?? ""
        if let row {
            perform { try $0.editScheduledPrompt(id: row.id, delay: delay, prompt: prompt) }
        } else {
            perform { try $0.createScheduledPrompt(delay: delay, prompt: prompt) }
        }
    }

    private func perform(_ work: @escaping ScheduleWork) {
        guard !saving else { return }
        guard canMutate() else {
            let alert = UIAlertController(title: "Scheduled prompts are read-only",
                                          message: "This connection can't change scheduled prompts now.", preferredStyle: .alert)
            alert.addAction(UIAlertAction(title: "OK", style: .default))
            present(alert, animated: true)
            return
        }
        saving = true
        isModalInPresentation = true
        view.endEditing(true)
        let save = navigationItem.rightBarButtonItem
        let spinner = UIActivityIndicatorView(style: .medium)
        spinner.startAnimating()
        navigationItem.rightBarButtonItem = UIBarButtonItem(customView: spinner)
        navigationItem.hidesBackButton = true
        runSchedule(client, work) { [weak self] result in
            guard let self else { return }
            self.saving = false
            self.isModalInPresentation = false
            self.navigationItem.rightBarButtonItem = save
            self.navigationItem.hidesBackButton = false
            switch result {
            case let .success(rows):
                self.saved(rows)
                self.navigationController?.popViewController(animated: true)
            case let .failure(error):
                presentError(error, from: self, title: "Could not change scheduled prompt")
            }
        }
    }
}
