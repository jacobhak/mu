import UIKit

/// Seven-day usage and limits as the host or attached agent reports them; a host without the call says so.
final class InspectionUsageController: InspectionTableController {
    private let model: SessionModel
    private var usage: UsageSummary?
    private var generation = 0

    init(model: SessionModel) {
        self.model = model
        super.init(style: .insetGrouped)
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        tableView.accessibilityIdentifier = "inspectionUsage"
        tableView.allowsSelection = false
    }

    override func reload() {
        generation += 1
        let mine = generation
        if usage == nil { showStatus("Loading…") }
        model.load({ try $0.usage() }) { [weak self] result in
            guard let self, mine == self.generation else { return }
            switch result {
            case .success(let found):
                usage = found
                showStatus(nil)
                tableView.reloadData()
            case .failure(let error):
                usage = nil
                tableView.reloadData()
                showStatus("Usage is not available here: \(inspectionMessage(error))", retry: true)
            }
        }
    }

    private var sections: [(String, [(String, String)])] {
        guard let u = usage else { return [] }
        let tokens = { (n: UInt64) in n.formatted(.number.notation(.compactName)) }
        var totals = [
            ("Replies", "\(u.replies)"),
            ("Input", tokens(u.input)),
            ("Output", tokens(u.output)),
            ("Cache read / write", "\(tokens(u.cacheRead)) / \(tokens(u.cacheWrite))"),
            ("Cost", u.cost.formatted(.currency(code: "USD"))),
        ]
        if u.unpricedReplies > 0 { totals.append(("Unpriced replies", "\(u.unpricedReplies)")) }
        var result = [("Last 7 days · \(u.host)", totals)]
        if !u.models.isEmpty {
            result.append(("Models", u.models.map { ($0.name, "\(tokens($0.tokens)) · \($0.cost.formatted(.currency(code: "USD")))") }))
        }
        if !u.limits.isEmpty {
            result.append(("Limits", u.limits.map { limit in
                let used = limit.usedPercent.map { "\(Int($0.rounded()))% used" } ?? "unknown"
                return ("\(limit.account) · \(limit.label)", used)
            }))
        }
        if !u.limitsError.isEmpty { result.append(("Limits unavailable", [("", u.limitsError)])) }
        return result
    }

    override func numberOfSections(in tableView: UITableView) -> Int { sections.count }

    override func tableView(_ tableView: UITableView, titleForHeaderInSection section: Int) -> String? {
        sections[section].0
    }

    override func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int {
        sections[section].1.count
    }

    override func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        let (name, value) = sections[indexPath.section].1[indexPath.row]
        let cell = UITableViewCell(style: .value1, reuseIdentifier: nil)
        var content = cell.defaultContentConfiguration()
        content.text = name
        content.secondaryText = value
        content.textProperties.numberOfLines = 0
        cell.contentConfiguration = content
        return cell
    }
}
