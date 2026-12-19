import UIKit

/// The session's jobs as the agent last reported them, following the session while the tab is open.
final class InspectionJobsController: InspectionTableController {
    private let model: SessionModel
    private var jobs: [JobDetail] = []
    private weak var detail: JobOutputViewController?

    init(model: SessionModel) {
        self.model = model
        super.init(style: .insetGrouped)
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        tableView.accessibilityIdentifier = "inspectionJobs"
    }

    override func viewWillAppear(_ animated: Bool) {
        super.viewWillAppear(animated)
        model.onSnapshot = { [weak self] s in self?.show(s) }
    }

    override func viewDidDisappear(_ animated: Bool) {
        super.viewDidDisappear(animated)
        if detail == nil { model.onSnapshot = nil }
    }

    override func reload() {
        show(model.latest)
    }

    private func show(_ s: Snapshot?) {
        jobs = s?.jobDetails ?? []
        if let s { detail?.update(s) }
        showStatus(jobs.isEmpty ? (s == nil ? "Not connected" : "No jobs") : nil)
        tableView.reloadData()
    }

    override func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int { jobs.count }

    override func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) {
        tableView.deselectRow(at: indexPath, animated: true)
        let next = JobOutputViewController(model: model, name: jobs[indexPath.row].name)
        detail = next
        navigationController?.pushViewController(next, animated: true)
        if let s = model.latest { next.update(s) }
    }

    override func tableView(_ tableView: UITableView, trailingSwipeActionsConfigurationForRowAt indexPath: IndexPath) -> UISwipeActionsConfiguration? {
        let job = jobs[indexPath.row]
        guard model.latest?.control == true, job.state == "running" || job.state == "queued" else { return nil }
        let stop = UIContextualAction(style: .destructive, title: "Stop") { [model, weak self] _, _, done in
            model.run({ try $0.stopJob(name: job.name) }) { error in
                if let error, let self { presentError(error, from: self, title: "Could not stop the job") }
                done(error == nil)
            }
        }
        return UISwipeActionsConfiguration(actions: [stop])
    }

    override func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        let job = jobs[indexPath.row]
        let cell = UITableViewCell(style: .subtitle, reuseIdentifier: nil)
        var content = cell.defaultContentConfiguration()
        content.text = "\(job.kind) \(job.name)"
        content.textProperties.font = .preferredFont(forTextStyle: .headline)
        var detail = jobFacts(job)
        if !job.output.isEmpty, job.output != job.task { detail += "\n" + job.output }
        content.secondaryText = detail
        content.secondaryTextProperties.font = .monospacedSystemFont(ofSize: 12, weight: .regular)
        content.secondaryTextProperties.numberOfLines = 0
        content.secondaryTextProperties.color = .secondaryLabel
        if job.state == "failed" { content.textProperties.color = .systemRed }
        cell.contentConfiguration = content
        cell.accessoryType = .disclosureIndicator
        cell.accessibilityIdentifier = "job-\(job.name)"
        return cell
    }
}
