import UIKit

final class SubagentTranscriptViewController: InspectionTableController {
    private struct Stamp: Equatable {
        let model: String
        let state: String
        let tools: UInt32
        let last: String
        let result: String

        init(_ job: JobDetail) {
            model = job.model
            state = job.state
            tools = job.tools
            last = job.output
            result = job.result
        }
    }

    private let client: MobileClient
    private let name: String
    private let started: Int64
    private var job: JobDetail?
    private var ready = true
    private var requested: Stamp?
    private var transcript: SubagentTranscript?

    init(client: MobileClient, job: JobDetail, started: Int64) {
        self.client = client
        name = job.name
        self.started = started
        self.job = job
        super.init(style: .insetGrouped)
        title = "Subagent transcript"
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        tableView.accessibilityIdentifier = "subagentTranscript"
        tableView.allowsSelection = false
        navigationItem.rightBarButtonItem = UIBarButtonItem(
            systemItem: .refresh, primaryAction: UIAction { [weak self] _ in self?.reload() })
        navigationItem.rightBarButtonItem?.accessibilityIdentifier = "refreshSubagentTranscript"
    }

    func update(_ snapshot: Snapshot?) {
        ready = snapshot?.ready == true
        guard isViewLoaded else { return }
        guard let snapshot, ready else {
            requested = nil
            navigationItem.rightBarButtonItem?.isEnabled = false
            return
        }
        let previousModel = job?.model
        job = snapshot.jobDetails.first { $0.isSubagent && $0.name == name && $0.startedMs == started }
        if job?.model != previousModel {
            tableView.reloadRows(at: [IndexPath(row: 0, section: 0)], with: .none)
        }
        navigationItem.rightBarButtonItem?.isEnabled = job != nil
        if let job, Stamp(job) != requested { reload() }
        if job == nil { showStatus("This subagent is no longer listed.") }
    }

    override func reload() {
        guard ready else {
            showStatus("Not connected", retry: true)
            return
        }
        guard let job else { return }
        let keeping = !(transcript?.rows.isEmpty ?? true)
        guard beginLoad(keepingContent: keeping) else { return }
        let stamp = Stamp(job)
        requested = stamp
        DispatchQueue.global(qos: .userInitiated).async { [weak self, client, name, started] in
            let result = Result { try client.subagentTranscript(name: name, startedMs: started) }
            DispatchQueue.main.async { [weak self] in self?.loaded(result, stamp: stamp) }
        }
    }

    private func loaded(_ result: Result<SubagentTranscript, Error>, stamp: Stamp) {
        endLoad()
        guard let job, ready else { return }
        switch result {
        case .success(let found):
            if transcript != found {
                transcript = found
                tableView.reloadSections(IndexSet(integer: 1), with: .none)
            }
            if found.rows.isEmpty {
                showStatus(found.available ? "No transcript messages yet." : "The subagent has not opened a transcript yet.")
            } else {
                showStatus(nil)
            }
        case .failure(let error):
            showStatus(inspectionMessage(error), retry: true)
        }
        if Stamp(job) != stamp || requested == nil { reload() }
    }

    override func numberOfSections(in tableView: UITableView) -> Int { 2 }

    override func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int {
        section == 0 ? 1 : (transcript?.rows.count ?? 0)
    }

    override func tableView(_ tableView: UITableView, titleForHeaderInSection section: Int) -> String? {
        section == 0 ? name : nil
    }

    override func tableView(_ tableView: UITableView, titleForFooterInSection section: Int) -> String? {
        section == 1 && transcript?.truncated == true ? "Some transcript content is outside the retained view." : nil
    }

    override func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        let cell = tableView.dequeueReusableCell(withIdentifier: "childLine")
            ?? UITableViewCell(style: .subtitle, reuseIdentifier: "childLine")
        var content = UIListContentConfiguration.subtitleCell().themed()
        content.textProperties.font = MobileStyle.summary
        content.textProperties.color = .themeSecondaryLabel
        content.secondaryTextProperties.font = MobileStyle.body
        content.secondaryTextProperties.color = .themeLabel
        content.secondaryTextProperties.numberOfLines = 0
        content.textToSecondaryTextVerticalPadding = 5
        if indexPath.section == 0 {
            let model = job?.model ?? ""
            content.text = "Actual model"
            content.secondaryText = model.isEmpty ? "Not reported yet" : model
            cell.accessibilityIdentifier = "subagentModel"
        } else if let line = transcript?.rows[indexPath.row] {
            switch line.role {
            case .user: content.text = "Task"
            case .assistant: content.text = "Subagent"
            case .tool: content.text = "Tool"
            }
            content.secondaryText = line.text
            cell.accessibilityIdentifier = "subagentTranscriptLine"
        }
        cell.contentConfiguration = content
        cell.isAccessibilityElement = true
        cell.accessibilityLabel = [content.text, content.secondaryText].compactMap { $0 }.joined(separator: ", ")
        return cell
    }
}
