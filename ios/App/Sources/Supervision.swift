import UIKit

extension Snapshot {
    /// Tasks that are finished, and all that still count: abandoned ones are neither.
    var todoCounts: (done: Int, total: Int) {
        let tasks = todo.flatMap(\.tasks).filter { $0.status != "abandoned" }
        return (tasks.filter { $0.status == "completed" }.count, tasks.count)
    }

    /// The task being worked on, or the first blocked one when nothing is.
    var currentTask: TodoTask? {
        let tasks = todo.flatMap(\.tasks)
        return tasks.first { $0.status == "in_progress" } ?? tasks.first { $0.status == "blocked" }
    }

    var failedJobs: Int { jobDetails.filter { $0.state == "failed" }.count }
    var runningJobs: Int { jobDetails.filter { $0.state == "running" || $0.state == "queued" }.count }
}

private func taskSymbol(_ status: String) -> (name: String, color: UIColor) {
    switch status {
    case "completed": return ("checkmark.circle.fill", .systemGreen)
    case "in_progress": return ("circle.dotted.circle", .tintColor)
    case "blocked": return ("exclamationmark.octagon.fill", .systemOrange)
    case "abandoned": return ("xmark.circle", .tertiaryLabel)
    default: return ("circle", .secondaryLabel)
    }
}

/// The agent's todo list, read-only, following the session while it is open.
final class TodoViewController: UITableViewController {
    private var phases: [TodoPhase] = []
    private var counts = (done: 0, total: 0)

    init() { super.init(style: .insetGrouped) }
    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        title = "Progress"
        tableView.accessibilityIdentifier = "todoList"
        tableView.allowsSelection = false
        navigationItem.rightBarButtonItem = UIBarButtonItem(systemItem: .done, primaryAction: UIAction { [weak self] _ in
            self?.dismiss(animated: true)
        })
        navigationItem.rightBarButtonItem?.accessibilityIdentifier = "closeProgress"
    }

    func update(_ s: Snapshot) {
        phases = s.todo
        counts = s.todoCounts
        title = counts.total == 0 ? "Progress" : "Progress · \(counts.done) of \(counts.total)"
        if isViewLoaded { tableView.reloadData() }
    }

    override func numberOfSections(in tableView: UITableView) -> Int { phases.count }
    override func tableView(_ tableView: UITableView, titleForHeaderInSection section: Int) -> String? { phases[section].name }
    override func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int { phases[section].tasks.count }

    override func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        let task = phases[indexPath.section].tasks[indexPath.row]
        let cell = UITableViewCell(style: .subtitle, reuseIdentifier: nil)
        var content = cell.defaultContentConfiguration()
        content.text = task.content
        content.textProperties.numberOfLines = 0
        content.textProperties.color = task.status == "pending" || task.status == "in_progress" || task.status == "blocked"
            ? .label : .secondaryLabel
        if task.status == "in_progress" { content.textProperties.font = .preferredFont(forTextStyle: .headline) }
        if !task.blocker.isEmpty { content.secondaryText = "Blocked: " + task.blocker }
        content.secondaryTextProperties.numberOfLines = 0
        let symbol = taskSymbol(task.status)
        content.image = UIImage(systemName: symbol.name)
        content.imageProperties.tintColor = symbol.color
        cell.contentConfiguration = content
        cell.accessibilityIdentifier = "task-\(task.status)"
        cell.accessibilityLabel = "\(task.content), \(task.status.replacingOccurrences(of: "_", with: " "))"
        return cell
    }
}

/// One job's recent output and facts, read-only. A running job can be stopped when this device controls the session.
final class JobOutputViewController: UIViewController {
    private let model: SessionModel
    private let name: String
    private let header = UILabel()
    private let output = UITextView()
    private var stopItem: UIBarButtonItem?
    private var canStop = false

    init(model: SessionModel, name: String) {
        self.model = model
        self.name = name
        super.init(nibName: nil, bundle: nil)
        title = name
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .systemBackground
        header.numberOfLines = 0
        header.font = .preferredFont(forTextStyle: .footnote)
        header.adjustsFontForContentSizeCategory = true
        header.textColor = .secondaryLabel
        header.accessibilityIdentifier = "jobHeader"
        output.isEditable = false
        output.font = .monospacedSystemFont(ofSize: 12, weight: .regular)
        output.adjustsFontForContentSizeCategory = true
        output.alwaysBounceVertical = true
        output.textContainerInset = UIEdgeInsets(top: 8, left: 8, bottom: 8, right: 8)
        output.accessibilityIdentifier = "jobOutput"
        let stack = UIStackView(arrangedSubviews: [header, output])
        stack.axis = .vertical
        stack.spacing = 8
        stack.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(stack)
        let guide = view.safeAreaLayoutGuide
        NSLayoutConstraint.activate([
            stack.topAnchor.constraint(equalTo: guide.topAnchor, constant: 8),
            stack.bottomAnchor.constraint(equalTo: guide.bottomAnchor),
            stack.leadingAnchor.constraint(equalTo: guide.leadingAnchor, constant: 16),
            stack.trailingAnchor.constraint(equalTo: guide.trailingAnchor, constant: -16),
        ])
        let stop = UIBarButtonItem(title: "Stop", primaryAction: UIAction { [weak self] _ in self?.confirmStop() })
        stop.tintColor = .systemRed
        stop.accessibilityIdentifier = "stopJob"
        stopItem = stop
        if let s = model.latest { update(s) }
    }

    func update(_ s: Snapshot) {
        guard let job = s.jobDetails.first(where: { $0.name == name }) else {
            header.text = "This job is no longer listed."
            navigationItem.rightBarButtonItem = nil
            return
        }
        header.text = jobFacts(job)
        let atEnd = output.contentOffset.y + output.bounds.height >= output.contentSize.height - 24
        var text = job.tail.joined(separator: "\n")
        if text.isEmpty {
            text = job.state == "running" ? "No output yet." : (job.result.isEmpty ? "No output was kept." : job.result)
        }
        if output.text != text {
            output.text = text
            if atEnd { output.scrollRangeToVisible(NSRange(location: max(0, output.textStorage.length - 1), length: 1)) }
        }
        canStop = s.control && s.ready && (job.state == "running" || job.state == "queued")
        navigationItem.rightBarButtonItem = canStop ? stopItem : nil
    }

    private func confirmStop() {
        let sheet = UIAlertController(title: "Stop \(name)?", message: "The agent is told it was killed.", preferredStyle: .alert)
        sheet.addAction(UIAlertAction(title: "Cancel", style: .cancel))
        sheet.addAction(UIAlertAction(title: "Stop job", style: .destructive) { [name, weak self] _ in
            guard let self else { return }
            self.model.run({ try $0.stopJob(name: name) }) { error in
                if let error { presentError(error, from: self, title: "Could not stop the job") }
            }
        })
        present(sheet, animated: true)
    }
}

private let startedFormatter = RelativeDateTimeFormatter()

func jobFacts(_ job: JobDetail) -> String {
    var parts = ["\(job.kind) · \(job.state)"]
    if !job.note.isEmpty { parts.append(job.note) }
    if !job.model.isEmpty { parts.append(job.model) }
    if job.tools > 0 { parts.append("\(job.tools) tool call\(job.tools == 1 ? "" : "s")") }
    if !job.ports.isEmpty { parts.append("port " + job.ports.map(String.init).joined(separator: ", ")) }
    if job.started > 0 {
        parts.append("started " + startedFormatter.localizedString(for: Date(timeIntervalSince1970: TimeInterval(job.started)), relativeTo: Date()))
    }
    var text = parts.joined(separator: " · ")
    if !job.task.isEmpty { text += "\n" + job.task }
    if !job.progress.isEmpty { text += "\n" + job.progress }
    return text
}
