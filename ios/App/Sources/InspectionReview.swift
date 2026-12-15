import UIKit

/// One selected diff line: the file's path and its row among that file's parsed lines.
private struct Pick: Hashable {
    let path: String
    let row: Int
}

/// The agent's changes against the branch base (or the uncommitted ones), one folding section per file.
/// Tap lines to pick them, then quote them with their file and position into the session's draft.
final class InspectionReviewController: InspectionTableController {
    private let agent: Agent
    private let model: SessionModel
    private let feedback: (String) -> Void
    private var review: Review?
    private var unfolded: [String: [DiffLine]] = [:]
    private var picked: Set<Pick> = []
    private var lastJump: IndexPath?
    private let bar = UIStackView()
    private let previousButton = UIButton(type: .system)
    private let nextButton = UIButton(type: .system)
    private let quoteButton = UIButton(type: .system)

    init(agent: Agent, model: SessionModel, feedback: @escaping (String) -> Void) {
        self.agent = agent
        self.model = model
        self.feedback = feedback
        super.init(style: .plain)
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        tableView.accessibilityIdentifier = "inspectionReview"
        tableView.register(DiffCell.self, forCellReuseIdentifier: DiffCell.reuse)
        tableView.sectionHeaderTopPadding = 0
        tableView.contentInset.bottom = 72
        tableView.verticalScrollIndicatorInsets.bottom = 72
        tableView.refreshControl = UIRefreshControl()
        tableView.refreshControl?.addAction(UIAction { [weak self] _ in self?.reload() }, for: .valueChanged)
        installBar()
    }

    private func installBar() {
        func style(_ button: UIButton, _ title: String?, _ symbol: String, _ label: String, _ id: String) {
            var config = UIButton.Configuration.plain()
            config.title = title
            config.image = UIImage(systemName: symbol)
            config.imagePadding = 4
            config.contentInsets = NSDirectionalEdgeInsets(top: 10, leading: 14, bottom: 10, trailing: 14)
            button.configuration = config
            button.accessibilityLabel = label
            button.accessibilityIdentifier = id
        }
        style(previousButton, nil, "chevron.up", "Previous change", "reviewPrev")
        style(nextButton, nil, "chevron.down", "Next change", "reviewNext")
        style(quoteButton, "Quote", "text.quote", "Quote selected lines into the draft", "reviewQuote")
        previousButton.addAction(UIAction { [weak self] _ in self?.step(-1) }, for: .touchUpInside)
        nextButton.addAction(UIAction { [weak self] _ in self?.step(1) }, for: .touchUpInside)
        quoteButton.addAction(UIAction { [weak self] _ in self?.quotePicked() }, for: .touchUpInside)
        bar.addArrangedSubview(previousButton)
        bar.addArrangedSubview(nextButton)
        bar.addArrangedSubview(quoteButton)
        bar.backgroundColor = .secondarySystemBackground
        bar.layer.cornerRadius = 22
        bar.layer.shadowOpacity = 0.25
        bar.layer.shadowRadius = 6
        bar.layer.shadowOffset = CGSize(width: 0, height: 2)
        bar.layer.zPosition = 10
        bar.isHidden = true
        tableView.addSubview(bar)
        updateBar()
    }

    private func updateBar() {
        let count = picked.count
        quoteButton.isEnabled = count > 0
        quoteButton.configuration?.title = count > 0 ? "Quote \(count)" : "Quote"
        let size = bar.systemLayoutSizeFitting(UIView.layoutFittingCompressedSize)
        let area = tableView.bounds.inset(by: tableView.safeAreaInsets)
        bar.frame = CGRect(x: area.midX - size.width / 2, y: area.maxY - size.height - 12, width: size.width, height: size.height)
        tableView.bringSubviewToFront(bar)
    }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        updateBar()
    }

    override func scrollViewDidScroll(_ scrollView: UIScrollView) { updateBar() }

    override func reload() {
        if review == nil { showStatus("Loading…") }
        let cwd = agent.cwd
        model.load({ try $0.review(cwd: cwd) }) { [weak self] result in
            guard let self else { return }
            tableView.refreshControl?.endRefreshing()
            switch result {
            case .success(let found):
                if review?.files != found.files { picked = []; lastJump = nil }
                review = found
                let open = Set(unfolded.keys)
                unfolded = [:]
                for file in found.files where open.contains(file.path) {
                    unfolded[file.path] = parseDiff(diff: file.diff)
                }
                showStatus(found.files.isEmpty ? "No changes (\(found.scope))" : nil)
                bar.isHidden = found.files.isEmpty
                tableView.reloadData()
                updateBar()
                #if DEBUG
                if ProcessInfo.processInfo.arguments.contains("-MuReview"), !files.isEmpty { toggle(0) }
                #endif
            case .failure(let error):
                review = nil
                bar.isHidden = true
                tableView.reloadData()
                showFailure(error)
            }
        }
    }

    private var files: [ChangedFile] { review?.files ?? [] }

    override func numberOfSections(in tableView: UITableView) -> Int { files.count }

    override func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int {
        unfolded[files[section].path]?.count ?? 0
    }

    override func tableView(_ tableView: UITableView, titleForFooterInSection section: Int) -> String? {
        guard section == files.count - 1, let review else { return nil }
        return review.omitted > 0 ? "\(review.scope) · \(review.omitted) more files not shown" : review.scope
    }

    override func tableView(_ tableView: UITableView, viewForHeaderInSection section: Int) -> UIView? {
        let file = files[section]
        let button = UIButton(type: .system)
        var config = UIButton.Configuration.plain()
        config.title = file.path
        config.subtitle = file.binary ? "binary" : "+\(file.plus)  −\(file.minus)"
        config.titleLineBreakMode = .byTruncatingHead
        config.image = UIImage(systemName: unfolded[file.path] == nil ? "chevron.right" : "chevron.down")
        config.imagePadding = 8
        config.baseForegroundColor = .label
        config.titleAlignment = .leading
        button.configuration = config
        button.contentHorizontalAlignment = .leading
        button.backgroundColor = .secondarySystemBackground
        button.accessibilityIdentifier = "reviewFile.\(file.path)"
        button.addAction(UIAction { [weak self] _ in self?.toggle(section) }, for: .touchUpInside)
        return button
    }

    override func tableView(_ tableView: UITableView, heightForHeaderInSection section: Int) -> CGFloat {
        UIFontMetrics.default.scaledValue(for: 52, compatibleWith: traitCollection)
    }

    private func toggle(_ section: Int) {
        let file = files[section]
        if unfolded.removeValue(forKey: file.path) != nil {
            picked = picked.filter { $0.path != file.path }
            lastJump = nil
            updateBar()
            tableView.reloadSections([section], with: .none)
            return
        }
        let diff = file.diff
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let lines = parseDiff(diff: diff)
            DispatchQueue.main.async { [weak self] in
                guard let self, let at = self.files.firstIndex(where: { $0 == file }) else { return }
                unfolded[file.path] = lines
                tableView.reloadSections([at], with: .none)
                #if DEBUG
                if ProcessInfo.processInfo.arguments.contains("-MuReview"), lines.count == 3 {
                    tableView.layoutIfNeeded()
                    guard tableView.safeAreaLayoutGuide.layoutFrame.width >= 240 else {
                        SmokeConfig.fail("diff viewport is too narrow")
                        return
                    }
                    SmokeConfig.ok("expanded diff")
                }
                #endif
            }
        }
    }

    override func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        let cell = tableView.dequeueReusableCell(withIdentifier: DiffCell.reuse, for: indexPath) as! DiffCell
        let path = files[indexPath.section].path
        if let lines = unfolded[path] { cell.configure(lines[indexPath.row], picked: picked.contains(Pick(path: path, row: indexPath.row))) }
        return cell
    }

    override func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) {
        tableView.deselectRow(at: indexPath, animated: false)
        let pick = Pick(path: files[indexPath.section].path, row: indexPath.row)
        if picked.remove(pick) == nil { picked.insert(pick) }
        tableView.reloadRows(at: [indexPath], with: .none)
        updateBar()
    }

    /// First row of every run of added or removed lines in the unfolded files, in reading order.
    private func changeStarts() -> [IndexPath] {
        var starts: [IndexPath] = []
        for (section, file) in files.enumerated() {
            guard let lines = unfolded[file.path] else { continue }
            var inRun = false
            for (row, line) in lines.enumerated() {
                let changed = line.kind == .add || line.kind == .del
                if changed && !inRun { starts.append(IndexPath(row: row, section: section)) }
                inRun = changed
            }
        }
        return starts
    }

    /// Jump to the next or previous change; going forward past the last one opens the next folded file.
    private func step(_ direction: Int) {
        let here = lastJump ?? tableView.indexPathsForVisibleRows?.first ?? IndexPath(row: 0, section: 0)
        func target() -> IndexPath? {
            let starts = changeStarts()
            return direction > 0 ? starts.first { $0 > here } : starts.last { $0 < here }
        }
        if target() == nil, direction > 0,
           let section = files.indices.first(where: { unfolded[files[$0].path] == nil && !files[$0].binary && $0 >= here.section }) {
            unfolded[files[section].path] = parseDiff(diff: files[section].diff)
            tableView.reloadSections([section], with: .none)
            tableView.layoutIfNeeded()
        }
        guard let to = target() else { return }
        lastJump = to
        tableView.scrollToRow(at: to, at: .middle, animated: true)
        UIAccessibility.post(notification: .announcement, argument: files[to.section].path)
    }

    private func quotePicked() {
        var blocks: [String] = []
        for file in files {
            guard let lines = unfolded[file.path] else { continue }
            let rows = picked.filter { $0.path == file.path }.map(\.row).sorted()
            // Separate distant selections rather than imply that all intervening lines were quoted.
            var start = 0
            for end in rows.indices where end == rows.count - 1 || rows[end + 1] != rows[end] + 1 {
                blocks.append(excerpt(file.path, rows[start...end].map { lines[$0] }))
                start = end + 1
            }
        }
        guard !blocks.isEmpty else { return }
        picked = []
        updateBar()
        tableView.reloadData()
        feedback(blocks.joined(separator: "\n\n"))
    }

    private func excerpt(_ path: String, _ chosen: [DiffLine]) -> String {
        let news = chosen.compactMap(\.newLine), olds = chosen.filter { $0.newLine == nil }.compactMap(\.oldLine)
        var place = ""
        if let a = news.first, let b = news.last { place = a == b ? ":\(a)" : ":\(a)-\(b)" }
        if let a = olds.first, let b = olds.last {
            place += (place.isEmpty ? " removed " : ", removed ") + (a == b ? "line \(a)" : "lines \(a)-\(b)")
        }
        let text = chosen.map { line -> String in
            switch line.kind {
            case .add: return "+" + line.text
            case .del: return "-" + line.text
            default: return " " + line.text
            }
        }.joined(separator: "\n")
        return "Review feedback on \(path)\(place):\n```diff\n\(text)\n```"
    }
}

private final class DiffCell: UITableViewCell {
    static let reuse = "diff"
    private let number = UILabel()
    private let label = UILabel()

    override init(style: UITableViewCell.CellStyle, reuseIdentifier: String?) {
        super.init(style: style, reuseIdentifier: reuseIdentifier)
        selectionStyle = .none
        let font = UIFontMetrics(forTextStyle: .footnote).scaledFont(for: .monospacedSystemFont(ofSize: 12, weight: .regular))
        label.adjustsFontForContentSizeCategory = true
        number.adjustsFontForContentSizeCategory = true
        number.font = font
        number.textColor = .tertiaryLabel
        number.textAlignment = .right
        number.setContentHuggingPriority(.required, for: .horizontal)
        label.font = font
        label.numberOfLines = 0
        let row = UIStackView(arrangedSubviews: [number, label])
        row.spacing = 8
        row.alignment = .firstBaseline
        row.translatesAutoresizingMaskIntoConstraints = false
        contentView.addSubview(row)
        NSLayoutConstraint.activate([
            number.widthAnchor.constraint(equalToConstant: 40),
            row.topAnchor.constraint(equalTo: contentView.topAnchor, constant: 1),
            row.bottomAnchor.constraint(equalTo: contentView.bottomAnchor, constant: -1),
            row.leadingAnchor.constraint(equalTo: contentView.leadingAnchor, constant: 8),
            row.trailingAnchor.constraint(equalTo: contentView.trailingAnchor, constant: -8),
        ])
    }

    required init?(coder: NSCoder) { fatalError() }

    func configure(_ line: DiffLine, picked: Bool) {
        let marker: String
        switch line.kind {
        case .add: marker = "+"; contentView.backgroundColor = .systemGreen.withAlphaComponent(0.18)
        case .del: marker = "−"; contentView.backgroundColor = .systemRed.withAlphaComponent(0.18)
        case .hunk: marker = ""; contentView.backgroundColor = .systemBlue.withAlphaComponent(0.12)
        case .meta, .note: marker = ""; contentView.backgroundColor = nil
        case .context: marker = " "; contentView.backgroundColor = nil
        }
        let shown = line.newLine ?? line.oldLine
        number.text = shown.map(String.init)
        label.text = marker + line.text
        label.textColor = line.kind == .meta || line.kind == .note ? .secondaryLabel : .label
        if picked { contentView.backgroundColor = .tintColor.withAlphaComponent(0.35) }
        isAccessibilityElement = true
        accessibilityIdentifier = "diffLine"
        accessibilityLabel = label.text
        accessibilityTraits = picked ? .selected : []
    }
}
