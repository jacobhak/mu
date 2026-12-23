import UIKit

/// The session's jobs as the agent last reported them, following the session while the tab is open.
final class InspectionJobsController: InspectionTableController {
    private let model: SessionModel
    private let stops: JobStops
    private var jobs: [JobDetail] = []
    private weak var detail: JobOutputViewController?

    init(model: SessionModel) {
        self.model = model
        stops = model.jobStops
        super.init(style: .plain)
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        tableView.accessibilityIdentifier = "inspectionJobs"
        tableView.register(JobInspectionCell.self, forCellReuseIdentifier: JobInspectionCell.reuse)
        tableView.sectionHeaderTopPadding = 0
        stops.onChange = { [weak self] in
            guard let self else { return }
            show(model.latest, forceReload: true)
        }
        model.onSnapshot = { [weak self] s in self?.show(s) }
    }

    override func reload() {
        show(model.latest)
    }

    private func show(_ s: Snapshot?, forceReload: Bool = false) {
        detail?.update(s)
        let updated = s.flatMap { $0.ready ? $0.jobDetails : nil } ?? jobs
        showStatus(updated.isEmpty ? (s?.ready == true ? "No jobs" : "Not connected") : nil)
        guard forceReload || updated != jobs else { return }
        jobs = updated
        tableView.reloadData()
    }

    override func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int { jobs.count }

    override func tableView(_ tableView: UITableView, viewForHeaderInSection section: Int) -> UIView? {
        guard !jobs.isEmpty else { return nil }
        let running = jobs.filter(\.isActive).count
        return MobileStyle.sectionLabel("\(running) running · \(jobs.count - running) finished")
    }

    override func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) {
        tableView.deselectRow(at: indexPath, animated: true)
        let next = JobOutputViewController(model: model, stops: stops, job: jobs[indexPath.row])
        detail = next
        (parent?.navigationController ?? navigationController)?.pushViewController(next, animated: true)
    }

    override func tableView(_ tableView: UITableView, trailingSwipeActionsConfigurationForRowAt indexPath: IndexPath) -> UISwipeActionsConfiguration? {
        let job = jobs[indexPath.row]
        guard stops.canStop(job.name, in: model.latest) else { return nil }
        let stop = UIContextualAction(style: .destructive, title: "Stop") { [weak self] _, _, done in
            done(false)
            guard let self else { return }
            confirmStopJob(job.name, model: model, stops: stops, from: self)
        }
        let actions = UISwipeActionsConfiguration(actions: [stop])
        actions.performsFirstActionWithFullSwipe = false
        return actions
    }

    override func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        let job = jobs[indexPath.row]
        let cell = tableView.dequeueReusableCell(withIdentifier: JobInspectionCell.reuse, for: indexPath) as! JobInspectionCell
        cell.configure(job, clock: model.elapsedClock, stopping: stops.isStopping(job.name), stopFailure: stops.failure(job.name))
        return cell
    }
}

private final class JobInspectionCell: UITableViewCell {
    static let reuse = "jobRow"
    private let summary = UIListContentView(configuration: .subtitleCell())
    private let elapsed = ElapsedLabel()
    private var stopStatus: String?

    override init(style: UITableViewCell.CellStyle, reuseIdentifier: String?) {
        super.init(style: style, reuseIdentifier: reuseIdentifier)
        let stack = UIStackView(arrangedSubviews: [summary, elapsed])
        stack.axis = .vertical
        stack.spacing = 4
        stack.isLayoutMarginsRelativeArrangement = true
        stack.directionalLayoutMargins = .init(top: 12, leading: 16, bottom: 12, trailing: 12)
        stack.translatesAutoresizingMaskIntoConstraints = false
        contentView.addSubview(stack)
        NSLayoutConstraint.activate([
            stack.leadingAnchor.constraint(equalTo: contentView.leadingAnchor),
            stack.trailingAnchor.constraint(equalTo: contentView.trailingAnchor),
            stack.topAnchor.constraint(equalTo: contentView.topAnchor),
            stack.bottomAnchor.constraint(equalTo: contentView.bottomAnchor),
        ])
        isAccessibilityElement = true
        elapsed.isAccessibilityElement = false
        elapsed.onValue = { [weak self] value in self?.updateAccessibilityValue(value) }
    }

    required init?(coder: NSCoder) { fatalError() }

    func configure(_ job: JobDetail, clock: ElapsedClock, stopping: Bool, stopFailure: String?) {
        var content = UIListContentConfiguration.subtitleCell().themed()
        content.text = job.name
        content.textProperties.font = MobileStyle.heading
        content.textProperties.numberOfLines = 0
        let facts = jobSummary(job)
        content.secondaryText = [facts, stopFailure].compactMap { $0 }.joined(separator: "\n")
        content.secondaryTextProperties.font = MobileStyle.summary
        content.secondaryTextProperties.numberOfLines = 0
        content.secondaryTextProperties.color = .themeSecondaryLabel
        content.textToSecondaryTextVerticalPadding = 4
        content.directionalLayoutMargins = .zero
        let symbol = jobStatusSymbol(job)
        content.image = UIImage(systemName: symbol.name)
        content.imageProperties.tintColor = symbol.color
        content.imageProperties.reservedLayoutSize = CGSize(width: 22, height: 22)
        summary.configuration = content
        let accessory: UIView
        if stopping {
            let spinner = UIActivityIndicatorView(style: .medium)
            spinner.isAccessibilityElement = false
            spinner.startAnimating()
            accessory = spinner
        } else {
            let symbolSize = UIImage.SymbolConfiguration(textStyle: .footnote, scale: .small)
            let chevron = UIImageView(image: UIImage(systemName: "chevron.forward", withConfiguration: symbolSize))
            chevron.tintColor = .themeTertiaryLabel
            chevron.contentMode = .center
            accessory = chevron
        }
        accessory.frame.size = CGSize(width: 20, height: 20)
        accessoryView = accessory
        accessibilityIdentifier = "job-\(job.name)"
        accessibilityLabel = "\(job.name), \(facts)"
        stopStatus = stopping ? "Stopping job" : stopFailure
        elapsed.configure(job.workTiming, clock: clock, label: "Elapsed time", detail: job.formattedCost)
        updateAccessibilityValue(elapsed.accessibilityValue)
    }

    private func updateAccessibilityValue(_ time: String?) {
        if let time, let stopStatus { accessibilityValue = "\(time), \(stopStatus)" }
        else { accessibilityValue = time ?? stopStatus }
    }
}
