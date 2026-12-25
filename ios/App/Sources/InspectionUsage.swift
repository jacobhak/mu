import Charts
import SwiftUI
import UIKit

/// Profile usage and account limits: Limits, Cost and Tokens tabs, selectable ranges, charts and model breakdowns.
final class InspectionUsageController: UIViewController, UITableViewDataSource, UITableViewDelegate {
    enum Tab: Int, CaseIterable {
        case limits = 0
        case cost = 1
        case tokens = 2

        var title: String {
            switch self {
            case .limits: "Limits"
            case .cost: "Cost"
            case .tokens: "Tokens"
            }
        }
    }

    private enum Row {
        case notice(String)
        case limitsHeader(fetchedAt: Int64?, host: String)
        case account(UsageAccount)
        case empty(String)
        case costSummary(UsageSummary)
        case tokenSummary(UsageSummary)
        case chart(UsageSummary, metric: UsageChartMetric)
        case modelTable(UsageSummary, metric: UsageChartMetric)
    }

    private static let ranges: [(MobileUsageRange, String)] = [
        (.hours24, "24h"),
        (.days7, "7d"),
        (.days30, "30d"),
        (.days90, "90d"),
    ]

    private let loadUsage: (MobileUsageRange, Bool, @escaping (Result<UsageSummary, Error>) -> Void) -> Void
    private var selectedTab: Tab = .limits
    private var selectedRange: MobileUsageRange = .days7
    private var summary: UsageSummary?
    private var bannerError: String?
    private var sections: [Row] = []
    private var busy = false
    private var requestID = 0
    private var loaded = false

    private let tableView = UITableView(frame: .zero, style: .insetGrouped)
    private let tabControl = UISegmentedControl(items: Tab.allCases.map(\.title))
    private let rangeControl = UISegmentedControl(items: ranges.map(\.1))
    private let headerStack = UIStackView()
    private let statusView = UIView()
    private let statusLabel = UILabel.themed()
    private let statusSpinner = UIActivityIndicatorView(style: .medium)
    private let retryButton = UIButton(type: .system)
    private lazy var refreshButton = UIBarButtonItem(
        image: UIImage(systemName: "arrow.clockwise"),
        style: .plain,
        target: self,
        action: #selector(reload)
    )
    private lazy var navSpinner: UIBarButtonItem = {
        let spinner = UIActivityIndicatorView(style: .medium)
        spinner.startAnimating()
        spinner.accessibilityIdentifier = "usageBusy"
        return UIBarButtonItem(customView: spinner)
    }()

    init(model: SessionModel? = nil) {
        if let model {
            self.loadUsage = { range, refreshLimits, done in
                model.load({ try $0.usageForRange(range: range, refreshLimits: refreshLimits) }, done: done)
            }
        } else {
            self.loadUsage = { range, refreshLimits, done in
                AppModel.shared.call({ try $0.usageForRange(range: range, refreshLimits: refreshLimits) }, completion: done)
            }
        }
        super.init(nibName: nil, bundle: nil)
        title = "Usage"
    }

    required init?(coder: NSCoder) { fatalError() }

    override var canBecomeFirstResponder: Bool { true }

    override var keyCommands: [UIKeyCommand]? {
        [
            UIKeyCommand(input: "l", modifierFlags: [], action: #selector(keyLimits)),
            UIKeyCommand(input: "c", modifierFlags: [], action: #selector(keyCost)),
            UIKeyCommand(input: "t", modifierFlags: [], action: #selector(keyTokens)),
            UIKeyCommand(input: "[", modifierFlags: [], action: #selector(keyPrevTab)),
            UIKeyCommand(input: "]", modifierFlags: [], action: #selector(keyNextTab)),
            UIKeyCommand(input: "1", modifierFlags: [], action: #selector(keyRange24h)),
            UIKeyCommand(input: "2", modifierFlags: [], action: #selector(keyRange7d)),
            UIKeyCommand(input: "3", modifierFlags: [], action: #selector(keyRange30d)),
            UIKeyCommand(input: "4", modifierFlags: [], action: #selector(keyRange90d)),
            UIKeyCommand(input: "r", modifierFlags: [], action: #selector(reload)),
        ]
    }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .themeGroupedBackground
        navigationItem.largeTitleDisplayMode = .never
        refreshButton.accessibilityLabel = "Refresh"
        refreshButton.accessibilityIdentifier = "usageRefresh"
        navigationItem.rightBarButtonItem = refreshButton

        tabControl.selectedSegmentIndex = selectedTab.rawValue
        tabControl.accessibilityIdentifier = "usageTabs"
        tabControl.addTarget(self, action: #selector(tabChanged), for: .valueChanged)

        rangeControl.selectedSegmentIndex = Self.rangeIndex(for: selectedRange)
        rangeControl.accessibilityIdentifier = "usageRange"
        rangeControl.isHidden = selectedTab == .limits
        rangeControl.addTarget(self, action: #selector(rangeChanged), for: .valueChanged)

        headerStack.axis = .vertical
        headerStack.spacing = 8
        headerStack.translatesAutoresizingMaskIntoConstraints = false
        headerStack.addArrangedSubview(tabControl)
        headerStack.addArrangedSubview(rangeControl)

        let headerBar = UIView()
        headerBar.backgroundColor = .themeGroupedBackground
        headerBar.translatesAutoresizingMaskIntoConstraints = false
        headerBar.addSubview(headerStack)

        let separator = UIView()
        separator.backgroundColor = .themeSeparator
        separator.translatesAutoresizingMaskIntoConstraints = false
        headerBar.addSubview(separator)

        tableView.translatesAutoresizingMaskIntoConstraints = false
        tableView.accessibilityIdentifier = "inspectionUsage"
        tableView.backgroundColor = .themeGroupedBackground
        tableView.allowsSelection = false
        tableView.dataSource = self
        tableView.delegate = self
        tableView.rowHeight = UITableView.automaticDimension
        tableView.estimatedRowHeight = 120
        tableView.separatorStyle = .none
        tableView.sectionHeaderHeight = 0
        tableView.sectionFooterHeight = 12
        tableView.refreshControl = UIRefreshControl()
        tableView.refreshControl?.addTarget(self, action: #selector(reload), for: .valueChanged)

        configureStatusView()

        view.addSubview(headerBar)
        view.addSubview(tableView)
        NSLayoutConstraint.activate([
            headerBar.topAnchor.constraint(equalTo: view.safeAreaLayoutGuide.topAnchor),
            headerBar.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            headerBar.trailingAnchor.constraint(equalTo: view.trailingAnchor),

            headerStack.topAnchor.constraint(equalTo: headerBar.topAnchor, constant: 10),
            headerStack.leadingAnchor.constraint(equalTo: headerBar.layoutMarginsGuide.leadingAnchor),
            headerStack.trailingAnchor.constraint(equalTo: headerBar.layoutMarginsGuide.trailingAnchor),
            headerStack.bottomAnchor.constraint(equalTo: headerBar.bottomAnchor, constant: -10),

            separator.heightAnchor.constraint(equalToConstant: 1 / max(traitCollection.displayScale, 1)),
            separator.leadingAnchor.constraint(equalTo: headerBar.leadingAnchor),
            separator.trailingAnchor.constraint(equalTo: headerBar.trailingAnchor),
            separator.bottomAnchor.constraint(equalTo: headerBar.bottomAnchor),

            tableView.topAnchor.constraint(equalTo: headerBar.bottomAnchor),
            tableView.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            tableView.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            tableView.bottomAnchor.constraint(equalTo: view.bottomAnchor),
        ])

        registerForTraitChanges([UITraitHorizontalSizeClass.self]) { (self: Self, _) in
            self.tableView.reloadData()
        }
    }

    #if DEBUG
    var smokeSummary: UsageSummary? { summary }
    var smokeRowLabels: [String] {
        sections.map { row in
            switch row {
            case .notice(let text): return "notice:\(text)"
            case .limitsHeader: return "Account limits"
            case .account(let account): return "\(account.provider) · \(account.plan ?? "")"
            case .empty(let text): return "empty:\(text)"
            case .costSummary: return "Estimated cost"
            case .tokenSummary: return "Total tokens"
            case .chart(let u, let metric):
                let cadence = u.range == .hours24 ? "Hourly" : "Daily"
                return metric == .cost ? "\(cadence) cost (USD) · UTC" : "\(cadence) tokens (millions) · UTC"
            case .modelTable: return "By model"
            }
        }
    }
    #endif

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        becomeFirstResponder()
        if !loaded {
            loaded = true
            fetch(twoStage: true)
        }
    }

    private func configureStatusView() {
        statusSpinner.hidesWhenStopped = true
        statusSpinner.accessibilityIdentifier = "inspectionLoading"
        statusLabel.font = MobileStyle.body
        statusLabel.textColor = .themeSecondaryLabel
        statusLabel.textAlignment = .center
        statusLabel.numberOfLines = 0
        statusLabel.adjustsFontForContentSizeCategory = true
        retryButton.setTitle("Retry", for: .normal)
        retryButton.titleLabel?.font = MobileStyle.emphasis
        retryButton.addTarget(self, action: #selector(reload), for: .touchUpInside)
        let stack = UIStackView(arrangedSubviews: [statusSpinner, statusLabel, retryButton])
        stack.axis = .vertical
        stack.alignment = .center
        stack.spacing = 12
        stack.translatesAutoresizingMaskIntoConstraints = false
        statusView.addSubview(stack)
        NSLayoutConstraint.activate([
            stack.centerXAnchor.constraint(equalTo: statusView.centerXAnchor),
            stack.centerYAnchor.constraint(equalTo: statusView.centerYAnchor),
            stack.widthAnchor.constraint(lessThanOrEqualTo: statusView.widthAnchor, constant: -48),
        ])
    }

    private static func rangeIndex(for range: MobileUsageRange) -> Int {
        ranges.firstIndex { $0.0 == range } ?? 1
    }

    @objc func reload() {
        fetch(twoStage: false)
    }

    @objc private func tabChanged() {
        guard let tab = Tab(rawValue: tabControl.selectedSegmentIndex) else { return }
        selectTab(tab)
    }

    @objc private func rangeChanged() {
        let idx = rangeControl.selectedSegmentIndex
        guard Self.ranges.indices.contains(idx) else { return }
        selectRange(Self.ranges[idx].0)
    }

    func selectTab(_ tab: Tab) {
        guard selectedTab != tab else { return }
        selectedTab = tab
        tabControl.selectedSegmentIndex = tab.rawValue
        rangeControl.isHidden = tab == .limits
        rebuildRows()
        if tableView.numberOfSections > 0 {
            tableView.scrollToRow(at: IndexPath(row: 0, section: 0), at: .top, animated: false)
        }
    }

    func cycleTab(_ step: Int) {
        let all = Tab.allCases
        let next = (selectedTab.rawValue + step + all.count) % all.count
        selectTab(all[next])
    }

    func selectRange(_ range: MobileUsageRange) {
        guard selectedRange != range else { return }
        selectedRange = range
        rangeControl.selectedSegmentIndex = Self.rangeIndex(for: range)
        fetch(twoStage: true)
    }

    @objc private func keyLimits() { selectTab(.limits) }
    @objc private func keyCost() { selectTab(.cost) }
    @objc private func keyTokens() { selectTab(.tokens) }
    @objc private func keyPrevTab() { cycleTab(-1) }
    @objc private func keyNextTab() { cycleTab(1) }
    @objc private func keyRange24h() { selectRange(.hours24) }
    @objc private func keyRange7d() { selectRange(.days7) }
    @objc private func keyRange30d() { selectRange(.days30) }
    @objc private func keyRange90d() { selectRange(.days90) }

    private func fetch(twoStage: Bool) {
        requestID += 1
        let currentRequest = requestID
        let range = selectedRange
        setBusy(true)
        if summary == nil {
            showStatus(nil, loading: true, retry: false)
        }

        if twoStage {
            loadUsage(range, false) { [weak self] cachedResult in
                guard let self, self.requestID == currentRequest else { return }
                switch cachedResult {
                case .success(let cached):
                    self.summary = cached
                    self.bannerError = nil
                    self.showStatus(nil, loading: false, retry: false)
                    self.rebuildRows()
                case .failure:
                    break
                }
                self.loadLive(range: range, requestID: currentRequest)
            }
        } else {
            loadLive(range: range, requestID: currentRequest)
        }
    }

    private func loadLive(range: MobileUsageRange, requestID currentRequest: Int) {
        loadUsage(range, true) { [weak self] result in
            guard let self, self.requestID == currentRequest else { return }
            self.setBusy(false)
            switch result {
            case .success(let fresh):
                self.summary = fresh
                self.bannerError = nil
                self.showStatus(nil, loading: false, retry: false)
                self.rebuildRows()
            case .failure(let error):
                let message = "Usage is not available here: \(inspectionMessage(error))"
                if self.summary != nil {
                    self.bannerError = message
                    self.rebuildRows()
                } else {
                    self.showStatus(message, loading: false, retry: true)
                }
            }
        }
    }

    private func setBusy(_ isBusy: Bool) {
        busy = isBusy
        navigationItem.rightBarButtonItem = isBusy ? navSpinner : refreshButton
        if !isBusy {
            tableView.refreshControl?.endRefreshing()
        }
    }

    private func showStatus(_ text: String?, loading: Bool, retry: Bool) {
        if text == nil && !loading {
            statusSpinner.stopAnimating()
            tableView.backgroundView = nil
            return
        }
        statusLabel.text = text
        statusLabel.isHidden = text == nil
        retryButton.isHidden = !retry
        loading ? statusSpinner.startAnimating() : statusSpinner.stopAnimating()
        tableView.backgroundView = statusView
    }

    private func rebuildRows() {
        guard let u = summary else {
            sections = []
            tableView.reloadData()
            return
        }
        var rows: [Row] = []
        if let bannerError {
            rows.append(.notice(bannerError))
        }
        if selectedTab == .limits && !u.limitsError.isEmpty {
            rows.append(.notice("\(u.host): \(u.limitsError)"))
        }

        switch selectedTab {
        case .limits:
            rows.append(.limitsHeader(fetchedAt: u.limitsFetchedAt, host: u.host))
            if u.accounts.isEmpty {
                if !busy {
                    rows.append(.empty("No account limits available."))
                }
            } else {
                rows.append(contentsOf: u.accounts.map(Row.account))
            }
        case .cost:
            rows.append(.costSummary(u))
            if u.replies == 0 {
                if !busy {
                    rows.append(.empty("No usage recorded for this range."))
                }
            } else {
                rows.append(.chart(u, metric: .cost))
                if !u.models.isEmpty {
                    rows.append(.modelTable(u, metric: .cost))
                }
            }
        case .tokens:
            rows.append(.tokenSummary(u))
            if u.replies == 0 {
                if !busy {
                    rows.append(.empty("No usage recorded for this range."))
                }
            } else {
                rows.append(.chart(u, metric: .tokens))
                if !u.models.isEmpty {
                    rows.append(.modelTable(u, metric: .tokens))
                }
            }
        }

        sections = rows
        tableView.reloadData()
    }

    func numberOfSections(in tableView: UITableView) -> Int { sections.count }

    func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int { 1 }

    func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        let row = sections[indexPath.section]
        let cell = tableView.dequeueReusableCell(withIdentifier: "usageHost")
            ?? UITableViewCell(style: .default, reuseIdentifier: "usageHost")
        cell.selectionStyle = .none
        let regular = traitCollection.horizontalSizeClass == .regular
        let nowMs = Int64((Date().timeIntervalSince1970 * 1000).rounded())

        switch row {
        case .notice(let text):
            cell.backgroundColor = .themeGroupedSurface
            cell.contentConfiguration = UIHostingConfiguration {
                HStack(alignment: .top, spacing: 10) {
                    Image(systemName: "info.circle.fill")
                        .foregroundStyle(Color(uiColor: .themeOrange))
                    Text(text)
                        .font(.subheadline)
                        .foregroundStyle(.primary)
                        .fixedSize(horizontal: false, vertical: true)
                    Spacer(minLength: 0)
                }.themed()
            }.margins(.all, 14)

        case .limitsHeader(let fetchedAt, let host):
            cell.backgroundColor = .clear
            cell.contentConfiguration = UIHostingConfiguration {
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    Text("Account limits")
                        .font(.title3.weight(.semibold))
                        .accessibilityAddTraits(.isHeader)
                    Spacer(minLength: 8)
                    VStack(alignment: .trailing, spacing: 2) {
                        if let fetchedAt {
                            Text(formatUsageAge(fetchedAt: fetchedAt, nowMs: nowMs))
                                .font(.footnote)
                                .foregroundStyle(.secondary)
                        }
                        if !host.isEmpty {
                            Text(host)
                                .font(.caption)
                                .foregroundStyle(.tertiary)
                        }
                    }
                }.themed()
            }.margins(.horizontal, 4).margins(.vertical, 4)

        case .account(let account):
            cell.backgroundColor = .clear
            cell.contentConfiguration = UIHostingConfiguration {
                UsageAccountView(account: account, nowMs: nowMs).themed()
            }.margins(.horizontal, 4).margins(.vertical, 10)

        case .empty(let message):
            cell.backgroundColor = .themeGroupedSurface
            cell.contentConfiguration = UIHostingConfiguration {
                Text(message)
                    .font(.body)
                    .foregroundStyle(.secondary)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .themed()
            }.margins(.all, 16)

        case .costSummary(let u):
            cell.backgroundColor = .themeGroupedSurface
            cell.contentConfiguration = UIHostingConfiguration {
                UsageCostSummaryView(summary: u).themed()
            }.margins(.all, 16)

        case .tokenSummary(let u):
            cell.backgroundColor = .themeGroupedSurface
            cell.contentConfiguration = UIHostingConfiguration {
                UsageTokenSummaryView(summary: u).themed()
            }.margins(.all, 16)

        case .chart(let u, let metric):
            cell.backgroundColor = .themeGroupedSurface
            cell.contentConfiguration = UIHostingConfiguration {
                UsageTrendChartView(summary: u, metric: metric).themed()
            }.margins(.all, 16)

        case .modelTable(let u, let metric):
            cell.backgroundColor = .themeGroupedSurface
            cell.contentConfiguration = UIHostingConfiguration {
                UsageModelTableView(summary: u, metric: metric, regular: regular).themed()
            }.margins(.all, 16)
        }
        return cell
    }

}

private struct UsageAccountView: View {
    let account: UsageAccount
    let nowMs: Int64

    private var title: String {
        if let plan = account.plan, !plan.isEmpty {
            return "\(account.provider) · \(plan)"
        }
        return account.provider
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Text(title)
                    .font(.headline)
                    .accessibilityAddTraits(.isHeader)
                Spacer(minLength: 8)
                if let label = account.accountLabel, !label.isEmpty {
                    Text(label)
                        .font(.footnote)
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                        .truncationMode(.middle)
                }
            }

            if account.limits.isEmpty {
                Text("No limits reported.")
                    .font(.subheadline)
                    .foregroundStyle(.secondary)
            } else {
                ForEach(Array(account.limits.enumerated()), id: \.offset) { _, limit in
                    UsageQuotaView(limit: limit, nowMs: nowMs)
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

private struct UsageQuotaView: View {
    let limit: LimitLine
    let nowMs: Int64

    private var fraction: Double? {
        guard let pct = limit.usedPercent, pct.isFinite else { return nil }
        return pct / 100.0
    }

    private var usedText: String {
        guard let fraction else { return "Not reported" }
        return "\(Int((fraction * 100).rounded()))% used"
    }

    private var barColor: Color {
        guard let fraction else { return Color(uiColor: .themeBlue) }
        if fraction >= 0.8 { return Color(uiColor: .themeRed) }
        if fraction >= 0.5 { return Color(uiColor: .themeOrange) }
        return Color(uiColor: .themeBlue)
    }

    private var resetText: String? {
        formatUsageReset(resetsAt: limit.resetsAt, nowMs: nowMs)
    }

    private var spokenValue: String {
        var parts = [usedText]
        if let resetText { parts.append(resetText) }
        if let status = limit.status, !status.isEmpty { parts.append(status) }
        return parts.joined(separator: ", ")
    }

    @ScaledMetric(relativeTo: .subheadline) private var labelWidth = 216.0
    @ScaledMetric(relativeTo: .subheadline) private var valueWidth = 84.0
    @ScaledMetric(relativeTo: .footnote) private var resetWidth = 136.0

    private var bar: some View {
        GeometryReader { geo in
            ZStack(alignment: .leading) {
                Capsule().fill(Color(uiColor: .themeFill))
                if let fraction {
                    Capsule()
                        .fill(barColor)
                        .frame(width: geo.size.width * min(max(fraction, 0), 1))
                }
            }
        }
        .frame(height: 6)
    }

    var body: some View {
        let label = Text(limit.label).font(.subheadline.weight(.medium))
        let value = Text(usedText).font(.subheadline.monospacedDigit())
        let reset = Text(resetText ?? "—").font(.footnote).foregroundStyle(.secondary)
        VStack(alignment: .leading, spacing: 6) {
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 12) {
                    label.frame(width: labelWidth, alignment: .leading)
                    bar.frame(minWidth: 120)
                    value.frame(width: valueWidth, alignment: .trailing)
                    reset.frame(width: resetWidth, alignment: .trailing)
                }
                VStack(alignment: .leading, spacing: 6) {
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        label
                        Spacer(minLength: 4)
                        value.layoutPriority(1)
                    }
                    bar
                    if resetText != nil { reset }
                }
            }
            if let status = limit.status, !status.isEmpty {
                Text(status)
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
        }
        .accessibilityElement(children: .combine)
        .accessibilityLabel(limit.label)
        .accessibilityValue(spokenValue)
    }
}

private struct UsageCostSummaryView: View {
    let summary: UsageSummary

    private var costText: String {
        String(format: "$%.2f USD", summary.cost)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Text("Estimated cost")
                    .font(.headline)
                    .accessibilityAddTraits(.isHeader)
                Spacer(minLength: 8)
                Text(costText)
                    .font(.title2.weight(.semibold).monospacedDigit())
            }
            HStack(spacing: 12) {
                Text("\(summary.replies.formatted()) replies")
                    .font(.subheadline)
                    .foregroundStyle(.secondary)
                if !summary.host.isEmpty {
                    Text("· \(summary.host)")
                        .font(.subheadline)
                        .foregroundStyle(.secondary)
                }
            }
            if let note = summary.unpricedNote, !note.isEmpty {
                Text(note)
                    .font(.footnote)
                    .foregroundStyle(.secondary)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

private struct UsageTokenSummaryView: View {
    let summary: UsageSummary

    private var cacheHitRate: String {
        guard summary.totalInput > 0 else { return "—" }
        let pct = (Double(summary.cacheRead) / Double(summary.totalInput) * 100).rounded()
        return "\(Int(pct))%"
    }

    private var metrics: [(String, String)] {
        [
            ("Total input", formatUsageTokens(count: summary.totalInput)),
            ("Output", formatUsageTokens(count: summary.output)),
            ("Cache read", formatUsageTokens(count: summary.cacheRead)),
            ("Cache write", formatUsageTokens(count: summary.cacheWrite)),
            ("Cache hit rate", cacheHitRate),
        ]
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Text("Total tokens")
                    .font(.headline)
                    .accessibilityAddTraits(.isHeader)
                Spacer(minLength: 8)
                Text(formatUsageTokens(count: summary.totalTokens))
                    .font(.title2.weight(.semibold).monospacedDigit())
            }
            LazyVGrid(columns: [GridItem(.adaptive(minimum: 112), spacing: 10, alignment: .leading)], spacing: 10) {
                ForEach(metrics, id: \.0) { label, value in
                    VStack(alignment: .leading, spacing: 2) {
                        Text(label)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                        Text(value)
                            .font(.subheadline.weight(.medium).monospacedDigit())
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

private enum UsageChartMetric {
    case cost
    case tokens
}

private struct UsageTrendChartView: View {
    let summary: UsageSummary
    let metric: UsageChartMetric

    private static let hourlyFormatter: DateFormatter = {
        let f = DateFormatter()
        f.timeZone = TimeZone(secondsFromGMT: 0)
        f.dateFormat = "HH:mm"
        return f
    }()

    private static let dailyFormatter: DateFormatter = {
        let f = DateFormatter()
        f.timeZone = TimeZone(secondsFromGMT: 0)
        f.dateFormat = "MMM d"
        return f
    }()

    private var hourly: Bool { summary.range == .hours24 }

    private var title: String {
        let period = hourly ? "Hourly" : "Daily"
        let unit = metric == .cost ? "cost (USD)" : "tokens (millions)"
        return "\(period) \(unit) · UTC"
    }

    private var tint: Color {
        Color(uiColor: metric == .cost ? .themeBlue : .themeTeal)
    }

    private func value(for point: UsagePoint) -> Double {
        metric == .cost ? point.cost : point.tokensMillions
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(title)
                .font(.subheadline.weight(.semibold))
                .foregroundStyle(.secondary)
                .accessibilityAddTraits(.isHeader)

            Chart(Array(summary.series.enumerated()), id: \.offset) { _, point in
                let date = Date(timeIntervalSince1970: point.timestampSec)
                let y = value(for: point)
                AreaMark(
                    x: .value("Time", date),
                    y: .value("Value", y)
                )
                .foregroundStyle(tint.opacity(0.16))

                LineMark(
                    x: .value("Time", date),
                    y: .value("Value", y)
                )
                .foregroundStyle(tint)
                .lineStyle(StrokeStyle(lineWidth: 2))

                if summary.series.count <= 14 {
                    PointMark(
                        x: .value("Time", date),
                        y: .value("Value", y)
                    )
                    .foregroundStyle(tint)
                    .symbolSize(24)
                }
            }
            .chartXAxis {
                AxisMarks(values: .automatic(desiredCount: 5)) { value in
                    AxisGridLine()
                    AxisValueLabel {
                        if let date = value.as(Date.self) {
                            Text(utcLabel(date))
                                .font(.caption2)
                        }
                    }
                }
            }
            .chartYAxis {
                AxisMarks(position: .leading, values: .automatic(desiredCount: 4)) { value in
                    AxisGridLine()
                    AxisValueLabel {
                        if let num = value.as(Double.self) {
                            Text(metric == .cost ? String(format: "$%.2g", num) : String(format: "%.2gM", num))
                                .font(.caption2.monospacedDigit())
                        }
                    }
                }
            }
            .frame(height: 170)
            .accessibilityIdentifier(metric == .cost ? "usageCostChart" : "usageTokensChart")
            .accessibilityLabel(title)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func utcLabel(_ date: Date) -> String {
        (hourly ? Self.hourlyFormatter : Self.dailyFormatter).string(from: date)
    }
}

private struct UsageModelTableView: View {
    let summary: UsageSummary
    let metric: UsageChartMetric
    let regular: Bool

    private var sortedModels: [UsageModelRow] {
        switch metric {
        case .cost:
            summary.models.sorted {
                if $0.cost != $1.cost { return $0.cost > $1.cost }
                return $0.totalTokens > $1.totalTokens
            }
        case .tokens:
            summary.models.sorted { $0.totalTokens > $1.totalTokens }
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("By model")
                .font(.headline)
                .accessibilityAddTraits(.isHeader)

            if regular {
                regularTable
            } else {
                compactList
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private var regularTable: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 8) {
                Text("Model").frame(maxWidth: .infinity, alignment: .leading)
                Text("Provider").frame(maxWidth: .infinity, alignment: .leading)
                if metric == .cost {
                    Text("Cost (USD)").frame(width: 96, alignment: .trailing)
                    Text("Replies").frame(width: 72, alignment: .trailing)
                } else {
                    Text("Total input").frame(width: 82, alignment: .trailing)
                    Text("Output").frame(width: 68, alignment: .trailing)
                    Text("Cache read").frame(width: 82, alignment: .trailing)
                    Text("Cache write").frame(width: 82, alignment: .trailing)
                }
            }
            .font(.caption.weight(.medium))
            .foregroundStyle(.secondary)

            ForEach(Array(sortedModels.enumerated()), id: \.offset) { _, row in
                Divider()
                HStack(spacing: 8) {
                    Text(row.model)
                        .lineLimit(1)
                        .truncationMode(.middle)
                        .frame(maxWidth: .infinity, alignment: .leading)
                    Text(row.provider)
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                        .truncationMode(.tail)
                        .frame(maxWidth: .infinity, alignment: .leading)
                    if metric == .cost {
                        Text(row.costText)
                            .monospacedDigit()
                            .frame(width: 96, alignment: .trailing)
                        Text(row.replies.formatted())
                            .foregroundStyle(.secondary)
                            .monospacedDigit()
                            .frame(width: 72, alignment: .trailing)
                    } else {
                        Text(formatUsageTokens(count: row.totalInput))
                            .monospacedDigit()
                            .frame(width: 82, alignment: .trailing)
                        Text(formatUsageTokens(count: row.output))
                            .monospacedDigit()
                            .frame(width: 68, alignment: .trailing)
                        Text(formatUsageTokens(count: row.cacheRead))
                            .monospacedDigit()
                            .frame(width: 82, alignment: .trailing)
                        Text(formatUsageTokens(count: row.cacheWrite))
                            .monospacedDigit()
                            .frame(width: 82, alignment: .trailing)
                    }
                }
                .font(.subheadline)
            }
        }
    }

    private var compactList: some View {
        VStack(alignment: .leading, spacing: 10) {
            ForEach(Array(sortedModels.enumerated()), id: \.offset) { idx, row in
                if idx > 0 { Divider() }
                VStack(alignment: .leading, spacing: 6) {
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(row.model)
                                .font(.subheadline.weight(.medium))
                                .lineLimit(1)
                                .truncationMode(.middle)
                            Text(row.provider)
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                        Spacer(minLength: 8)
                        if metric == .cost {
                            VStack(alignment: .trailing, spacing: 2) {
                                Text(row.costText)
                                    .font(.subheadline.weight(.medium).monospacedDigit())
                                Text("\(row.replies.formatted()) replies")
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                            }
                        } else {
                            Text(formatUsageTokens(count: row.totalTokens))
                                .font(.subheadline.weight(.medium).monospacedDigit())
                        }
                    }

                    if metric == .tokens {
                        HStack(spacing: 8) {
                            compactMetric("In", formatUsageTokens(count: row.totalInput))
                            compactMetric("Out", formatUsageTokens(count: row.output))
                            compactMetric("Cache R", formatUsageTokens(count: row.cacheRead))
                            compactMetric("Cache W", formatUsageTokens(count: row.cacheWrite))
                        }
                    }
                }
            }
        }
    }

    private func compactMetric(_ label: String, _ value: String) -> some View {
        VStack(alignment: .leading, spacing: 1) {
            Text(label)
                .font(.caption2)
                .foregroundStyle(.secondary)
            Text(value)
                .font(.caption.monospacedDigit())
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}
