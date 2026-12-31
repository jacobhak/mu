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
}

private func taskSymbol(_ status: String) -> (name: String, color: UIColor) {
    switch status {
    case "completed": return ("checkmark.circle.fill", .themeGreen)
    case "in_progress": return ("circle.dotted.circle", .tintColor)
    case "blocked": return ("exclamationmark.circle", .themeRed)
    case "abandoned": return ("slash.circle", .themeTertiaryLabel)
    default: return ("circle.dashed", .themeTertiaryLabel)
    }
}

/// The agent's todo list, read-only, following the session while it is open.
final class TodoViewController: ThemedTableViewController {
    private var phases: [TodoPhase] = []
    private var counts = (done: 0, total: 0)

    init() { super.init(style: .insetGrouped) }
    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        updateTitle()
        tableView.accessibilityIdentifier = "todoList"
        tableView.allowsSelection = false
        navigationItem.rightBarButtonItem = UIBarButtonItem(systemItem: .done, primaryAction: UIAction { [weak self] _ in
            self?.dismiss(animated: true)
        })
        navigationItem.rightBarButtonItem?.accessibilityIdentifier = "closeProgress"
    }

    func update(_ s: Snapshot) {
        guard phases != s.todo else { return }
        phases = s.todo
        counts = s.todoCounts
        updateTitle()
        if isViewLoaded { tableView.reloadData() }
    }

    private func updateTitle() {
        title = counts.total == 0 ? "Progress" : "Progress · \(counts.done) of \(counts.total)"
    }

    override func numberOfSections(in tableView: UITableView) -> Int { phases.count }
    override func tableView(_ tableView: UITableView, titleForHeaderInSection section: Int) -> String? {
        phases.count > 1 ? phases[section].name : nil
    }
    override func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int { phases[section].tasks.count }

    override func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        let task = phases[indexPath.section].tasks[indexPath.row]
        let cell = tableView.dequeueReusableCell(withIdentifier: "todoTask")
            ?? UITableViewCell(style: .subtitle, reuseIdentifier: "todoTask")
        var content = cell.defaultContentConfiguration().themed()
        content.text = task.content
        content.textProperties.numberOfLines = 0
        content.textProperties.color = task.status == "in_progress" ? .themeLabel : .themeSecondaryLabel
        content.textProperties.font = task.status == "in_progress" ? MobileStyle.emphasis : MobileStyle.body
        if !task.blocker.isEmpty { content.secondaryText = "Blocked: " + task.blocker }
        content.secondaryTextProperties.font = MobileStyle.summary
        content.secondaryTextProperties.numberOfLines = 0
        content.textToSecondaryTextVerticalPadding = 4
        content.directionalLayoutMargins = .init(top: 12, leading: 16, bottom: 12, trailing: 16)
        let symbol = taskSymbol(task.status)
        content.image = UIImage(systemName: symbol.name)
        content.imageProperties.tintColor = symbol.color
        content.imageProperties.reservedLayoutSize = CGSize(width: 20, height: 20)
        cell.contentConfiguration = content
        cell.accessibilityIdentifier = "task-\(task.status)"
        var label = "\(task.content), \(task.status.replacingOccurrences(of: "_", with: " "))"
        if !task.blocker.isEmpty { label += ": \(task.blocker)" }
        cell.accessibilityLabel = label
        return cell
    }
}

/// One job's recent output and facts, read-only. A running job can be stopped when this device controls the session.
final class JobOutputViewController: UIViewController {
    private let model: SessionModel
    private let stops: JobStops
    private let name: String
    private let started: Int64?
    private var lastJob: JobDetail?
    private weak var transcript: SubagentTranscriptViewController?
    private let openTranscript = UIButton(type: .system)
    private let header = UILabel.themed()
    private let stateIcon = UIImageView()
    private let output = UITextView.themed()
    private let elapsed = ElapsedLabel()
    private let stopSpinner = UIActivityIndicatorView(style: .medium)
    private var stopItems: [UIBarButtonItem] = []

    init(model: SessionModel, stops: JobStops, job: JobDetail) {
        self.model = model
        self.stops = stops
        name = job.name
        started = job.startedMs
        lastJob = job
        super.init(nibName: nil, bundle: nil)
        title = name
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .themeBackground
        header.numberOfLines = 0
        header.font = MobileStyle.summary
        header.adjustsFontForContentSizeCategory = true
        header.textColor = .themeSecondaryLabel
        header.accessibilityIdentifier = "jobHeader"
        stateIcon.contentMode = .center
        stateIcon.preferredSymbolConfiguration = UIImage.SymbolConfiguration(textStyle: .body)
        stateIcon.widthAnchor.constraint(equalToConstant: 24).isActive = true
        elapsed.accessibilityIdentifier = "jobDetailElapsed"
        let facts = UIStackView(arrangedSubviews: [header, elapsed])
        facts.axis = .vertical
        facts.spacing = 4
        let summary = UIStackView(arrangedSubviews: [stateIcon, facts])
        summary.alignment = .top
        summary.spacing = 10
        let outputLabel = UILabel.themed()
        outputLabel.text = lastJob?.isSubagent == true ? "Result" : "Output"
        outputLabel.font = MobileStyle.heading
        outputLabel.adjustsFontForContentSizeCategory = true
        outputLabel.accessibilityTraits.insert(.header)
        output.isEditable = false
        output.font = MobileStyle.code
        output.adjustsFontForContentSizeCategory = true
        output.alwaysBounceVertical = true
        output.backgroundColor = .themeSurface
        output.layer.cornerRadius = 10
        output.textContainerInset = UIEdgeInsets(top: 14, left: 14, bottom: 14, right: 14)
        output.accessibilityIdentifier = "jobOutput"
        if lastJob?.isSubagent == true {
            var config = UIButton.Configuration.tinted()
            config.title = "Subagent transcript"
            config.image = UIImage(systemName: "text.alignleft")
            config.imagePadding = 8
            config.buttonSize = .large
            openTranscript.configuration = config
            openTranscript.accessibilityIdentifier = "openSubagentTranscript"
            openTranscript.addAction(UIAction { [weak self] _ in
                guard let self, let job = lastJob, let start = started, model.latest?.ready == true else { return }
                let next = SubagentTranscriptViewController(client: model.client, job: job, started: start)
                transcript = next
                navigationController?.pushViewController(next, animated: true)
            }, for: .touchUpInside)
        } else {
            openTranscript.isHidden = true
        }
        let stack = UIStackView(arrangedSubviews: [summary, openTranscript, outputLabel, output])
        stack.axis = .vertical
        stack.spacing = 10
        stack.setCustomSpacing(18, after: summary)
        stack.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(stack)
        let guide = view.safeAreaLayoutGuide
        NSLayoutConstraint.activate([
            stack.topAnchor.constraint(equalTo: guide.topAnchor, constant: 12),
            stack.bottomAnchor.constraint(equalTo: guide.bottomAnchor, constant: -16),
            stack.leadingAnchor.constraint(equalTo: guide.leadingAnchor, constant: 20),
            stack.trailingAnchor.constraint(equalTo: guide.trailingAnchor, constant: -20),
        ])
        let stop = UIBarButtonItem(title: "Stop", primaryAction: UIAction { [weak self] _ in
            guard let self else { return }
            confirmStopJob(name, model: model, stops: stops, from: self)
        })
        stop.tintColor = .themeRed
        stop.accessibilityIdentifier = "stopJob"
        stopSpinner.hidesWhenStopped = true
        stopSpinner.isAccessibilityElement = true
        stopSpinner.accessibilityLabel = "Stopping job"
        stopSpinner.accessibilityIdentifier = "stoppingJob"
        let spinnerSize = stopSpinner.intrinsicContentSize
        let spinnerSlot = UIView(frame: CGRect(origin: .zero, size: spinnerSize))
        spinnerSlot.widthAnchor.constraint(equalToConstant: spinnerSize.width).isActive = true
        spinnerSlot.heightAnchor.constraint(equalToConstant: spinnerSize.height).isActive = true
        stopSpinner.frame = spinnerSlot.bounds
        spinnerSlot.addSubview(stopSpinner)
        stopItems = [stop, UIBarButtonItem(customView: spinnerSlot)]
        update(model.latest)
    }

    func update(_ s: Snapshot?) {
        guard isViewLoaded else { return }
        if let s, s.ready { lastJob = s.jobDetails.first { $0.name == name && $0.startedMs == started } }
        openTranscript.isEnabled = lastJob != nil && started != nil && s?.ready == true
        transcript?.update(s)
        elapsed.configure(lastJob?.workTiming, clock: model.elapsedClock, label: "Elapsed time for \(name)", detail: lastJob?.formattedCost)
        guard let job = lastJob else {
            stateIcon.image = nil
            header.text = "This job is no longer listed."
            stopSpinner.stopAnimating()
            navigationItem.rightBarButtonItems = nil
            return
        }
        let symbol = jobStatusSymbol(job)
        stateIcon.image = UIImage(systemName: symbol.name)
        stateIcon.tintColor = symbol.color
        let stopping = stops.isStopping(name)
        header.text = [jobFacts(job), stops.failure(name)].compactMap { $0 }.joined(separator: "\n")
        let atEnd = output.contentOffset.y + output.bounds.height >= output.contentSize.height - 24
        var text = job.tail.joined(separator: "\n")
        if text.isEmpty {
            text = [job.result, job.output].first { !$0.isEmpty }
                ?? (job.isActive ? "No output yet." : "No output was kept.")
        }
        // A command can run to thousands of characters, so it scrolls with the output rather than sitting in the header.
        if !job.isSubagent, !job.task.isEmpty { text = "$ \(job.task)\n\n\(text)" }
        if output.text != text {
            let offset = output.contentOffset
            output.text = text
            if atEnd {
                output.scrollRangeToVisible(NSRange(location: max(0, output.textStorage.length - 1), length: 1))
            } else {
                output.setContentOffset(offset, animated: false)
            }
        }
        stopItems.first?.isEnabled = !stopping
        if stopping { stopSpinner.startAnimating() } else { stopSpinner.stopAnimating() }
        navigationItem.rightBarButtonItems = stopping || stops.canStop(name, in: s) ? stopItems : nil
    }
}

extension JobDetail {
    var isActive: Bool { state == "running" || state == "queued" }
    var workTiming: WorkTiming? { WorkTiming(started: isActive ? startedMs : nil, duration: durationMs) }
    var formattedCost: String? {
        guard let cost, cost > 0 else { return nil }
        return formatCost(cost)
    }
}

func jobStatusSymbol(_ job: JobDetail) -> (name: String, color: UIColor) {
    switch job.state {
    case "queued": return ("clock", .themeTertiaryLabel)
    case "running": return ("circle.dotted.circle", .tintColor)
    case "done": return ("checkmark.circle", .themeGreen)
    case "failed": return ("xmark.circle", .themeRed)
    default: return ("circle", .themeSecondaryLabel)
    }
}

final class JobStops {
    private enum State: Equatable {
        case pending(UUID)
        case failed(String)
    }

    private var states: [String: State] = [:]
    var onChange: (() -> Void)?

    func isStopping(_ name: String) -> Bool {
        if case .pending = states[name] { return true }
        return false
    }

    func failure(_ name: String) -> String? {
        if case .failed(let message) = states[name] { return message }
        return nil
    }

    func canStop(_ name: String, in snapshot: Snapshot?) -> Bool {
        guard let snapshot, snapshot.control, snapshot.ready, !isStopping(name) else { return false }
        return snapshot.jobDetails.contains { $0.name == name && $0.isActive }
    }

    /// Empty job lists during reconnect do not confirm a stop.
    func reconcile(_ snapshot: Snapshot) {
        guard snapshot.ready, !states.isEmpty else { return }
        let active = Set(snapshot.jobDetails.filter(\.isActive).map(\.name))
        states = states.filter { active.contains($0.key) }
    }

    func request(_ name: String, model: SessionModel) {
        guard canStop(name, in: model.latest) else { return }
        let attempt = State.pending(UUID())
        states[name] = attempt
        onChange?()
        model.run({ try $0.stopJob(name: name) }) { [weak self] error in
            if let error {
                self?.fail(name, attempt: attempt, message: "Could not stop the job: \(inspectionMessage(error))")
                return
            }
            // Enqueuing the command is not confirmation from the agent.
            DispatchQueue.main.asyncAfter(deadline: .now() + 15) { [weak self] in
                self?.fail(name, attempt: attempt, message: "Stop not confirmed. Check this job before trying again.")
            }
        }
    }

    private func fail(_ name: String, attempt: State, message: String) {
        guard states[name] == attempt else { return }
        states[name] = .failed(message)
        onChange?()
    }
}

func confirmStopJob(_ name: String, model: SessionModel, stops: JobStops, from host: UIViewController) {
    guard stops.canStop(name, in: model.latest) else { return }
    let sheet = UIAlertController(title: "Stop \(name)?", message: "Request that the agent stop this job.", preferredStyle: .alert)
    sheet.addAction(UIAlertAction(title: "Cancel", style: .cancel))
    sheet.addAction(UIAlertAction(title: "Stop job", style: .destructive) { _ in
        stops.request(name, model: model)
    })
    host.present(sheet, animated: true)
}

private let startedFormatter = RelativeDateTimeFormatter()

func jobSummary(_ job: JobDetail) -> String {
    var parts = [job.kind, job.state]
    if !job.model.isEmpty { parts.append(job.model) }
    if job.started > 0, job.workTiming == nil {
        parts.append("started " + startedFormatter.localizedString(for: Date(timeIntervalSince1970: TimeInterval(job.started)), relativeTo: Date()))
    }
    return parts.joined(separator: " · ")
}

private func jobFacts(_ job: JobDetail) -> String {
    var parts = [jobSummary(job)]
    if !job.note.isEmpty { parts.append(job.note) }
    if job.tools > 0 { parts.append("\(job.tools) tool call\(job.tools == 1 ? "" : "s")") }
    if !job.ports.isEmpty { parts.append("port " + job.ports.map(String.init).joined(separator: ", ")) }
    var text = parts.joined(separator: " · ")
    if job.isSubagent, !job.task.isEmpty { text += "\n" + job.task }
    return text
}
