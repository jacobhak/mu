import UIKit

@MainActor
func presentParkedPlans(from host: UIViewController, client: MobileClient, cwd: String, canMutate: Bool, delivery: Bool) {
    guard host.presentedViewController == nil else { return }
    host.view.endEditing(true)
    let controller = ParkedPlansViewController(client: client, cwd: cwd, canMutate: canMutate, delivery: delivery)
    presentSheet(controller, from: host)
}

private func loadPlan<T>(_ work: @escaping () throws -> T, done: @escaping (Result<T, Error>) -> Void) {
    DispatchQueue.global(qos: .userInitiated).async {
        let result = Result { try work() }
        DispatchQueue.main.async { done(result) }
    }
}

private final class ParkedPlansViewController: InspectionTableController {
    private let client: MobileClient
    private let cwd: String
    private let canMutate: Bool
    private let delivery: Bool
    private var rows: [ParkedPlanSummary] = []
    private var warnings = 0

    init(client: MobileClient, cwd: String, canMutate: Bool, delivery: Bool) {
        self.client = client
        self.cwd = cwd
        self.canMutate = canMutate
        self.delivery = delivery
        super.init(style: .insetGrouped)
        title = delivery ? "Deliver plan" : "Parked plans"
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        tableView.accessibilityIdentifier = "parkedPlans"
        tableView.refreshControl = UIRefreshControl()
        tableView.refreshControl?.addAction(UIAction { [weak self] _ in self?.reload() }, for: .valueChanged)
        navigationItem.rightBarButtonItem = UIBarButtonItem(
            title: "Done", primaryAction: UIAction { [weak self] _ in self?.dismiss(animated: true) })
        navigationItem.rightBarButtonItem?.accessibilityIdentifier = "closeParkedPlans"
    }

    override func reload() {
        let keeping = !rows.isEmpty
        guard beginLoad(keepingContent: keeping) else { return }
        loadPlan({ [client, cwd] in try client.parkedPlans(cwd: cwd) }) { [weak self] result in
            guard let self else { return }
            self.endLoad()
            switch result {
            case .success(let plans):
                self.rows = plans.rows
                self.warnings = plans.warnings.count
                self.tableView.reloadData()
                if plans.rows.isEmpty {
                    self.showStatus(plans.warnings.isEmpty ? "No parked plans in this repository" : "The host could not read its parked plans", retry: self.warnings > 0)
                } else {
                    self.showStatus(nil)
                }
            case .failure(let error):
                self.showFailure(inspectionMessage(error), keepingContent: keeping)
            }
        }
    }

    override func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int { rows.count }

    override func tableView(_ tableView: UITableView, titleForFooterInSection section: Int) -> String? {
        guard warnings > 0, !rows.isEmpty else { return nil }
        return "The host could not read every parked plan."
    }

    override func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        let plan = rows[indexPath.row]
        let cell = tableView.dequeueReusableCell(withIdentifier: "parkedPlan") ?? UITableViewCell(style: .default, reuseIdentifier: "parkedPlan")
        var content = UIListContentConfiguration.subtitleCell().themed()
        content.text = plan.title
        content.secondaryText = "\(plan.id) · \(plan.mode) · \(plan.updated.prefix(10))"
        content.image = UIImage(systemName: "doc.text")
        content.textProperties.font = MobileStyle.body
        content.secondaryTextProperties.font = MobileStyle.secondary
        cell.contentConfiguration = content
        cell.accessoryType = .disclosureIndicator
        cell.accessibilityIdentifier = "parkedPlan-\(plan.id)"
        return cell
    }

    override func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) {
        tableView.deselectRow(at: indexPath, animated: true)
        let detail = ParkedPlanViewController(client: client, cwd: cwd, plan: rows[indexPath.row], canMutate: canMutate, delivery: delivery)
        navigationController?.pushViewController(detail, animated: true)
    }
}

private final class ParkedPlanViewController: UIViewController {
    private let client: MobileClient
    private let cwd: String
    private let plan: ParkedPlanSummary
    private let canMutate: Bool
    private let delivery: Bool
    private let activity = UIActivityIndicatorView(style: .medium)
    private let body = UITextView.themed()
    private let actions = UIStackView()
    private var document: ParkedPlanDocument?
    private var busy = false

    init(client: MobileClient, cwd: String, plan: ParkedPlanSummary, canMutate: Bool, delivery: Bool) {
        self.client = client
        self.cwd = cwd
        self.plan = plan
        self.canMutate = canMutate
        self.delivery = delivery
        super.init(nibName: nil, bundle: nil)
        title = plan.title
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .themeBackground
        body.isEditable = false
        body.alwaysBounceVertical = true
        body.font = MobileStyle.body
        body.adjustsFontForContentSizeCategory = true
        body.textContainerInset = UIEdgeInsets(top: 14, left: 0, bottom: 14, right: 0)
        body.accessibilityIdentifier = "parkedPlanDocument"
        actions.axis = .vertical
        actions.spacing = 8
        let content = UIStackView(arrangedSubviews: [body, actions])
        content.axis = .vertical
        content.spacing = 8
        content.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(content)
        NSLayoutConstraint.activate([
            content.leadingAnchor.constraint(equalTo: view.readableContentGuide.leadingAnchor),
            content.trailingAnchor.constraint(equalTo: view.readableContentGuide.trailingAnchor),
            content.topAnchor.constraint(equalTo: view.safeAreaLayoutGuide.topAnchor),
            content.bottomAnchor.constraint(equalTo: view.safeAreaLayoutGuide.bottomAnchor, constant: -12),
        ])
        activity.accessibilityLabel = "Parked plan operation in progress"
        activity.isAccessibilityElement = true
        reload()
    }

    private func reload() {
        setBusy(true)
        loadPlan({ [client, cwd, plan] in try client.parkedPlan(cwd: cwd, id: plan.id) }) { [weak self] result in
            guard let self else { return }
            switch result {
            case .success(let document):
                self.document = document
                self.body.text = "\(document.note)\n\n\(document.content)"
                self.body.setContentOffset(.zero, animated: false)
                self.rebuildActions()
            case .failure(let error):
                self.body.text = inspectionMessage(error)
                self.addButton("Retry", id: "retryParkedPlan") { [weak self] in
                    self?.rebuildActions()
                    self?.reload()
                }
            }
            self.setBusy(false)
        }
    }

    private func addButton(_ title: String, id: String, prominent: Bool = false, handler: @escaping () -> Void) {
        var config: UIButton.Configuration = prominent ? .themedFilled() : .tinted()
        config.title = title
        config.titleTextAttributesTransformer = .init { attrs in
            var attributes = attrs
            attributes.font = MobileStyle.emphasis
            return attributes
        }
        let button = UIButton(configuration: config)
        button.titleLabel?.adjustsFontForContentSizeCategory = true
        button.heightAnchor.constraint(greaterThanOrEqualToConstant: 48).isActive = true
        button.accessibilityIdentifier = id
        button.addAction(UIAction { _ in handler() }, for: .touchUpInside)
        actions.addArrangedSubview(button)
    }

    private func rebuildActions() {
        actions.arrangedSubviews.forEach { $0.removeFromSuperview() }
        guard let document else { return }
        if !canMutate {
            addNote("Read only")
            return
        }
        if delivery {
            if document.stale { addNote("Refine this plan before delivering it.") }
            else if !document.git { addNote("Worktree delivery needs a Git repository.") }
            else {
                addButton("Deliver in a worktree", id: "deliverParkedPlan", prominent: true) { [weak self] in
                    self?.confirm(delivery: true)
                }
            }
        } else {
            if document.stale { addNote("Refine this plan before approving it.") }
            else {
                addButton("Approve plan", id: "approveParkedPlan", prominent: true) { [weak self] in
                    self?.confirm(delivery: false)
                }
            }
            addButton("Refine plan", id: "refineParkedPlan") { [weak self] in self?.refine() }
        }
    }

    private func addNote(_ text: String) {
        let label = UILabel.themed()
        label.text = text
        label.textColor = .themeSecondaryLabel
        label.font = MobileStyle.secondary
        label.adjustsFontForContentSizeCategory = true
        label.numberOfLines = 0
        actions.addArrangedSubview(label)
    }

    private func setBusy(_ busy: Bool) {
        self.busy = busy
        actions.arrangedSubviews.compactMap { $0 as? UIButton }.forEach { $0.isEnabled = !busy }
        if busy {
            activity.startAnimating()
            navigationItem.rightBarButtonItem = UIBarButtonItem(customView: activity)
        } else {
            activity.stopAnimating()
            navigationItem.rightBarButtonItem = nil
        }
    }

    private func confirm(delivery: Bool) {
        guard !busy, canMutate else { return }
        let alert = UIAlertController(
            title: delivery ? "Deliver in a worktree?" : "Approve this plan?",
            message: delivery
                ? "The host will implement, review and commit this plan in a separate worktree. The outcome appears in this conversation."
                : "The agent will implement the plan in this conversation and worktree.",
            preferredStyle: .alert)
        alert.addAction(UIAlertAction(title: "Cancel", style: .cancel))
        alert.addAction(UIAlertAction(title: delivery ? "Deliver" : "Approve", style: .default) { [weak self] _ in
            self?.act(delivery ? .deliver : .approve)
        })
        present(alert, animated: true)
    }

    private func refine() {
        guard !busy, canMutate else { return }
        let alert = UIAlertController(
            title: "Refine this plan?", message: "Continue in plan mode, then review the revision and save it for later or approve it.",
            preferredStyle: .alert)
        alert.addTextField { field in
            field.placeholder = "What should change?"
            field.accessibilityIdentifier = "parkedPlanFeedback"
        }
        alert.addAction(UIAlertAction(title: "Cancel", style: .cancel))
        alert.addAction(UIAlertAction(title: "Refine", style: .default) { [weak self, weak alert] _ in
            let feedback = alert?.textFields?.first?.text ?? ""
            self?.act(.refine(feedback: feedback))
        })
        present(alert, animated: true)
    }

    private func act(_ action: ParkedPlanAction) {
        guard !busy, canMutate, let document else { return }
        let session = client.snapshot()
        guard session.ready, session.control, session.cwd == cwd else {
            showActionError("The session or working directory changed. Open Parked Plans again.")
            return
        }
        setBusy(true)
        navigationItem.hidesBackButton = true
        navigationController?.isModalInPresentation = true
        loadPlan({ [client, cwd] in try client.actOnParkedPlan(cwd: cwd, shown: document, action: action) }) { [weak self] result in
            guard let self else { return }
            self.setBusy(false)
            self.navigationItem.hidesBackButton = false
            self.navigationController?.isModalInPresentation = false
            switch result {
            case .success:
                self.dismiss(animated: true)
            case .failure(let error):
                self.showActionError(inspectionMessage(error))
            }
        }
    }

    private func showActionError(_ message: String) {
        let alert = UIAlertController(title: "Plan action failed", message: message, preferredStyle: .alert)
        alert.addAction(UIAlertAction(title: "OK", style: .default))
        present(alert, animated: true)
    }
}
