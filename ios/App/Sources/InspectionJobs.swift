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
        let cell = tableView.dequeueReusableCell(withIdentifier: "jobRow")
            ?? UITableViewCell(style: .subtitle, reuseIdentifier: "jobRow")
        var content = cell.defaultContentConfiguration()
        content.text = job.name
        content.textProperties.font = MobileStyle.heading
        content.textProperties.numberOfLines = 0
        let stopFailure = stops.failure(job.name)
        content.secondaryText = [jobSummary(job), stopFailure].compactMap { $0 }.joined(separator: "\n")
        content.secondaryTextProperties.font = MobileStyle.summary
        content.secondaryTextProperties.numberOfLines = 0
        content.secondaryTextProperties.color = .secondaryLabel
        content.textToSecondaryTextVerticalPadding = 4
        content.directionalLayoutMargins = .init(top: 12, leading: 16, bottom: 12, trailing: 16)
        let symbol = jobStatusSymbol(job)
        content.image = UIImage(systemName: symbol.name)
        content.imageProperties.tintColor = symbol.color
        content.imageProperties.reservedLayoutSize = CGSize(width: 22, height: 22)
        cell.contentConfiguration = content
        let stopping = stops.isStopping(job.name)
        let accessory: UIView
        if stopping {
            let spinner = UIActivityIndicatorView(style: .medium)
            spinner.isAccessibilityElement = false
            spinner.startAnimating()
            accessory = spinner
        } else {
            let symbolSize = UIImage.SymbolConfiguration(textStyle: .footnote, scale: .small)
            let chevron = UIImageView(image: UIImage(systemName: "chevron.forward", withConfiguration: symbolSize))
            chevron.tintColor = .tertiaryLabel
            chevron.contentMode = .center
            accessory = chevron
        }
        accessory.frame.size = CGSize(width: 20, height: 20)
        cell.accessoryView = accessory
        cell.accessibilityIdentifier = "job-\(job.name)"
        cell.accessibilityValue = stopping ? "Stopping job" : stopFailure
        return cell
    }
}
