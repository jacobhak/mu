import UIKit

/// Seven-day usage and limits as the host or attached agent reports them; a host without the call says so.
final class InspectionUsageController: InspectionTableController {
    private enum Row {
        case value(String, String)
        case limit(LimitLine)
    }

    private let loadUsage: (@escaping (Result<[(String, [Row])], Error>) -> Void) -> Void
    private var sections: [(String, [Row])] = []

    init(model: SessionModel? = nil) {
        if let model {
            self.loadUsage = { done in model.load({ Self.sections(for: try $0.usage()) }, done: done) }
        } else {
            self.loadUsage = { done in AppModel.shared.call({ Self.sections(for: try $0.usage()) }, completion: done) }
        }
        super.init(style: .insetGrouped)
        title = "Usage"
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        tableView.accessibilityIdentifier = "inspectionUsage"
        tableView.allowsSelection = false
        tableView.refreshControl = UIRefreshControl()
        tableView.refreshControl?.addAction(UIAction { [weak self] _ in self?.reload() }, for: .valueChanged)
    }

    override func reload() {
        guard beginLoad(keepingContent: !sections.isEmpty) else { return }
        loadUsage { [weak self] result in

            guard let self else { return }
            endLoad()
            switch result {
            case .success(let found):
                sections = found
                showStatus(nil)
                tableView.reloadData()
            case .failure(let error):
                showFailure("Usage is not available here: \(inspectionMessage(error))", keepingContent: !sections.isEmpty)
            }
        }
    }

    nonisolated private static func sections(for u: UsageSummary) -> [(String, [Row])] {
        let tokens = { (n: Double) in n.formatted(.number.notation(.compactName)) }
        let cost = { (amount: Double) in amount.formatted(.currency(code: "USD")) }
        let input = Double(u.input) + Double(u.cacheRead) + Double(u.cacheWrite)
        var totals: [Row] = [
            .value("Estimated cost", cost(u.cost)),
            .value("Total tokens", tokens(input + Double(u.output))),
            .value("Replies", u.replies.formatted()),
        ]
        if u.unpricedReplies > 0 { totals.append(.value("Unpriced replies", u.unpricedReplies.formatted())) }
        var result: [(String, [Row])] = [("Last 7 days · \(u.host)", totals)]
        result.append(("Tokens", [
            .value("Total input", tokens(input)),
            .value("Output", tokens(Double(u.output))),
            .value("Cache read", tokens(Double(u.cacheRead))),
            .value("Cache write", tokens(Double(u.cacheWrite))),
            .value("Cache hit rate", input > 0 ? (Double(u.cacheRead) / input).formatted(.percent.precision(.fractionLength(0))) : "—"),
        ]))
        if !u.models.isEmpty {
            result.append(("Models", u.models.map { .value($0.name, "\(tokens(Double($0.tokens))) tokens · \(cost($0.cost))") }))
        }
        let accounts = Dictionary(grouping: u.limits, by: \.account)
        for account in accounts.keys.sorted() {
            result.append(("Account limits · \(account)", (accounts[account] ?? []).map(Row.limit)))
        }
        if !u.limitsError.isEmpty {
            result.append(("Account limits", [.value("Limits unavailable", u.limitsError)]))
        } else if accounts.isEmpty {
            result.append(("Account limits", [.value("No account limits reported", "")]))
        }
        return result
    }

    override func numberOfSections(in tableView: UITableView) -> Int { sections.count }

    override func tableView(_ tableView: UITableView, viewForHeaderInSection section: Int) -> UIView? {
        MobileStyle.sectionLabel(sections[section].0)
    }

    override func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int {
        sections[section].1.count
    }

    override func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        let row = sections[indexPath.section].1[indexPath.row]
        if case .limit(let limit) = row {
            let cell = (tableView.dequeueReusableCell(withIdentifier: UsageLimitCell.reuse) as? UsageLimitCell)
                ?? UsageLimitCell(style: .default, reuseIdentifier: UsageLimitCell.reuse)
            cell.update(limit)
            return cell
        }
        guard case .value(let name, let value) = row else { preconditionFailure() }
        let cell = tableView.dequeueReusableCell(withIdentifier: "usageValue")
            ?? UITableViewCell(style: .subtitle, reuseIdentifier: "usageValue")
        var content = cell.defaultContentConfiguration()
        content.text = name
        content.secondaryText = value.isEmpty ? nil : value
        content.textProperties.font = MobileStyle.body
        content.textProperties.numberOfLines = 0
        content.secondaryTextProperties.font = MobileStyle.summary
        content.secondaryTextProperties.numberOfLines = 0
        content.secondaryTextProperties.color = .secondaryLabel
        content.textToSecondaryTextVerticalPadding = 4
        content.directionalLayoutMargins = .init(top: 12, leading: 16, bottom: 12, trailing: 16)
        cell.contentConfiguration = content
        return cell
    }
}

private final class UsageLimitCell: UITableViewCell {
    static let reuse = "usageLimit"
    private let name = UILabel()
    private let status = UILabel()
    private let bar = UIProgressView(progressViewStyle: .default)

    override init(style: UITableViewCell.CellStyle, reuseIdentifier: String?) {
        super.init(style: style, reuseIdentifier: reuseIdentifier)
        name.font = MobileStyle.body
        status.font = MobileStyle.summary
        status.textColor = .secondaryLabel
        for label in [name, status] {
            label.adjustsFontForContentSizeCategory = true
            label.numberOfLines = 0
        }
        let stack = UIStackView(arrangedSubviews: [name, bar, status])
        stack.axis = .vertical
        stack.spacing = 8
        stack.translatesAutoresizingMaskIntoConstraints = false
        contentView.directionalLayoutMargins = .init(top: 12, leading: 16, bottom: 12, trailing: 16)
        contentView.addSubview(stack)
        let margins = contentView.layoutMarginsGuide
        NSLayoutConstraint.activate([
            stack.leadingAnchor.constraint(equalTo: margins.leadingAnchor),
            stack.trailingAnchor.constraint(equalTo: margins.trailingAnchor),
            stack.topAnchor.constraint(equalTo: margins.topAnchor),
            stack.bottomAnchor.constraint(equalTo: margins.bottomAnchor),
        ])
        isAccessibilityElement = true
    }

    required init?(coder: NSCoder) { fatalError() }

    func update(_ limit: LimitLine) {
        let used: Double? = limit.usedPercent.flatMap { $0.isFinite ? $0 / 100 : nil }
        var metadata = [used.map { $0.formatted(.percent.precision(.fractionLength(0))) + " used" } ?? "Not reported"]
        if let reset = formatUsageReset(
            resetsAt: limit.resetsAt,
            nowMs: Int64((Date().timeIntervalSince1970 * 1000).rounded())
        ) {
            metadata.append(reset)
        }
        name.text = limit.label
        status.text = metadata.joined(separator: " · ")
        bar.progress = Float(min(max(used ?? 0, 0), 1))
        bar.progressTintColor = (used ?? 0) >= 0.8 ? .systemRed : (used ?? 0) >= 0.5 ? .systemOrange : .tintColor
        accessibilityLabel = limit.label
        accessibilityValue = metadata.joined(separator: ", ")
    }
}
