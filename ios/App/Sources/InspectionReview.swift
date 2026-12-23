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
    private let feedback: ((String) -> Void)?
    private var review: Review?
    private var unfolded: [String: [DiffLine]] = [:]
    private var picked: Set<Pick> = []
    private var lastJump: IndexPath?
    private let bar = UIStackView()
    private let previousButton = UIButton(type: .system)
    private let nextButton = UIButton(type: .system)
    private let quoteButton = UIButton(type: .system)
    private let summary = UILabel.themed()

    init(agent: Agent, model: SessionModel, feedback: ((String) -> Void)?) {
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
        tableView.separatorStyle = .none
        summary.font = MobileStyle.summary
        summary.adjustsFontForContentSizeCategory = true
        summary.numberOfLines = 0
        summary.accessibilityIdentifier = "reviewSummary"
        tableView.refreshControl = UIRefreshControl()
        tableView.refreshControl?.addAction(UIAction { [weak self] _ in self?.reload() }, for: .valueChanged)
        installBar()
        registerForTraitChanges([UITraitPreferredContentSizeCategory.self]) { (controller: InspectionReviewController, _) in
            controller.quoteButton.setNeedsUpdateConfiguration()
            controller.view.setNeedsLayout()
        }
    }

    private func installBar() {
        func style(_ button: UIButton, _ title: String?, _ symbol: String, _ label: String, _ id: String) {
            var config = UIButton.Configuration.plain()
            config.title = title
            config.image = UIImage(systemName: symbol, withConfiguration: UIImage.SymbolConfiguration(pointSize: 17, weight: .medium))
            config.imagePadding = 6
            config.contentInsets = .init(top: 10, leading: 12, bottom: 10, trailing: 12)
            config.titleTextAttributesTransformer = UIConfigurationTextAttributesTransformer { incoming in
                var attributes = incoming
                attributes.font = MobileStyle.emphasis
                return attributes
            }
            button.configuration = config
            button.widthAnchor.constraint(greaterThanOrEqualToConstant: 48).isActive = true
            button.heightAnchor.constraint(greaterThanOrEqualToConstant: 48).isActive = true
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
        if feedback != nil { bar.addArrangedSubview(quoteButton) }
        bar.backgroundColor = .themeSurface
        bar.layer.cornerRadius = 10
        bar.layer.zPosition = 10
        bar.isHidden = true
        tableView.addSubview(bar)
        updateBar()
    }

    private func updateBar() {
        guard bar.superview != nil else { return }
        if bar.isHidden {
            setBarInset(0)
            return
        }
        let count = picked.count
        quoteButton.isEnabled = count > 0
        let title = count > 0 ? "Quote \(count)" : "Quote"
        if quoteButton.configuration?.title != title { quoteButton.configuration?.title = title }
        let area = tableView.bounds.inset(by: tableView.safeAreaInsets)
        let available = max(144, area.width - 32)
        var size = bar.systemLayoutSizeFitting(UIView.layoutFittingCompressedSize)
        if size.width > available {
            size = bar.systemLayoutSizeFitting(CGSize(width: available, height: 0),
                                               withHorizontalFittingPriority: .required,
                                               verticalFittingPriority: .fittingSizeLevel)
        }
        bar.frame = CGRect(x: area.midX - size.width / 2, y: area.maxY - size.height - 12, width: size.width, height: size.height)
        tableView.bringSubviewToFront(bar)
        setBarInset(size.height + 24)
    }

    private func setBarInset(_ bottom: CGFloat) {
        guard tableView.contentInset.bottom != bottom else { return }
        tableView.verticalScrollIndicatorInsets.bottom = bottom
        tableView.contentInset.bottom = bottom
    }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        if !files.isEmpty { layoutSummary() }
        updateBar()
    }

    private func layoutSummary() {
        let width = tableView.bounds.width
        let insets = tableView.safeAreaInsets
        let available = width - insets.left - insets.right - 32
        guard available > 0 else { return }
        let height = ceil(summary.sizeThatFits(CGSize(width: available, height: .greatestFiniteMagnitude)).height)
        summary.frame = CGRect(x: insets.left + 16, y: 12, width: available, height: height)
        if tableView.tableHeaderView?.frame.size != CGSize(width: width, height: height + 24) {
            let header = UIView(frame: CGRect(x: 0, y: 0, width: width, height: height + 24))
            header.addSubview(summary)
            tableView.tableHeaderView = header
        }
    }

    private func counts(_ plus: UInt64, _ minus: UInt64) -> NSAttributedString {
        let text = NSMutableAttributedString(string: "+\(plus)", attributes: [.foregroundColor: UIColor.themeGreen])
        text.append(NSAttributedString(string: "  −\(minus)", attributes: [.foregroundColor: UIColor.themeRed]))
        return text
    }

    private func showSummary(_ review: Review) {
        let text = NSMutableAttributedString(string: review.scope + "  ", attributes: [.foregroundColor: UIColor.themeSecondaryLabel])
        text.append(counts(review.files.reduce(0) { $0 + $1.plus }, review.files.reduce(0) { $0 + $1.minus }))
        summary.attributedText = text
        layoutSummary()
    }

    override func scrollViewDidScroll(_ scrollView: UIScrollView) { updateBar() }

    override func reload() {
        guard beginLoad(keepingContent: !files.isEmpty) else { return }
        let cwd = agent.cwd
        model.load({ try $0.review(cwd: cwd) }) { [weak self] result in
            guard let self else { return }
            endLoad()
            switch result {
            case .success(let found):
                if review?.files != found.files { picked = []; lastJump = nil }
                review = found
                if found.files.isEmpty { tableView.tableHeaderView = nil } else { showSummary(found) }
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
                showFailure(inspectionMessage(error), keepingContent: !files.isEmpty)
            }
        }
    }

    private var files: [ChangedFile] { review?.files ?? [] }

    override func numberOfSections(in tableView: UITableView) -> Int { files.count }

    override func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int {
        unfolded[files[section].path]?.count ?? 0
    }

    override func tableView(_ tableView: UITableView, viewForFooterInSection section: Int) -> UIView? {
        guard section == files.count - 1, let review, review.omitted > 0 else { return nil }
        return MobileStyle.sectionLabel("\(review.omitted) more files not shown; totals reflect listed files.", footer: true)
    }

    override func tableView(_ tableView: UITableView, viewForHeaderInSection section: Int) -> UIView? {
        let file = files[section]
        let button = UIButton(type: .system)
        let open = unfolded[file.path] != nil
        let icon = UIImageView(image: UIImage(systemName: open ? "chevron.down" : "chevron.right"))
        icon.preferredSymbolConfiguration = UIImage.SymbolConfiguration(textStyle: .subheadline, scale: .small)
        icon.tintColor = .themeSecondaryLabel
        icon.contentMode = .center
        let path = UILabel.themed()
        path.font = inspectionCodeFont()
        path.adjustsFontForContentSizeCategory = true
        path.lineBreakMode = .byTruncatingHead
        path.text = file.path
        path.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        let totals = UILabel.themed()
        totals.font = MobileStyle.secondary
        totals.adjustsFontForContentSizeCategory = true
        totals.textColor = .themeSecondaryLabel
        if file.binary { totals.text = "Binary" } else { totals.attributedText = counts(file.plus, file.minus) }
        let name = UIStackView(arrangedSubviews: [icon, path])
        name.alignment = .center
        name.spacing = 8
        let large = traitCollection.preferredContentSizeCategory.isAccessibilityCategory
        let row = UIStackView(arrangedSubviews: [name, totals])
        row.axis = large ? .vertical : .horizontal
        row.alignment = large ? .fill : .center
        row.spacing = large ? 4 : 12
        row.isUserInteractionEnabled = false
        row.accessibilityElementsHidden = true
        row.translatesAutoresizingMaskIntoConstraints = false
        button.addSubview(row)
        NSLayoutConstraint.activate([
            icon.widthAnchor.constraint(equalToConstant: 16),
            row.leadingAnchor.constraint(equalTo: button.safeAreaLayoutGuide.leadingAnchor, constant: 16),
            row.trailingAnchor.constraint(equalTo: button.safeAreaLayoutGuide.trailingAnchor, constant: -16),
            row.centerYAnchor.constraint(equalTo: button.centerYAnchor),
        ])
        button.backgroundColor = open ? .themeSurface : .themeBackground
        button.accessibilityIdentifier = "reviewFile.\(file.path)"
        button.accessibilityLabel = file.path
        button.accessibilityValue = "\(open ? "Expanded" : "Collapsed"), \(file.binary ? "binary" : "\(file.plus) additions, \(file.minus) deletions")"
        button.addAction(UIAction { [weak self] _ in self?.toggle(section) }, for: .touchUpInside)
        return button
    }

    override func tableView(_ tableView: UITableView, heightForHeaderInSection section: Int) -> CGFloat {
        let path = inspectionCodeFont().lineHeight
        let totals = MobileStyle.secondary.lineHeight
        let large = traitCollection.preferredContentSizeCategory.isAccessibilityCategory
        return max(48, ceil(large ? path + 4 + totals : max(path, totals)) + 16)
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

    override func tableView(_ tableView: UITableView, willSelectRowAt indexPath: IndexPath) -> IndexPath? {
        guard feedback != nil, let line = unfolded[files[indexPath.section].path]?[indexPath.row],
              line.newLine != nil || line.oldLine != nil else { return nil }
        return indexPath
    }

    override func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) {
        tableView.deselectRow(at: indexPath, animated: false)
        let pick = Pick(path: files[indexPath.section].path, row: indexPath.row)
        if picked.remove(pick) == nil { picked.insert(pick) }
        tableView.reloadRows(at: [indexPath], with: .none)
        updateBar()
    }

    /// Walk files in reading order, opening the first one with an eligible change.
    private func step(_ direction: Int) {
        let sections = direction > 0 ? Array(files.indices) : Array(files.indices.reversed())
        for section in sections {
            if let lastJump, (direction > 0 ? section < lastJump.section : section > lastJump.section) { continue }
            let file = files[section]
            guard !file.binary, file.plus > 0 || file.minus > 0 else { continue }
            let lines = unfolded[file.path] ?? parseDiff(diff: file.diff)
            var starts: [IndexPath] = []
            var inRun = false
            for (row, line) in lines.enumerated() {
                let changed = line.kind == .add || line.kind == .del
                if changed && !inRun { starts.append(IndexPath(row: row, section: section)) }
                inRun = changed
            }
            let to = direction > 0
                ? starts.first { candidate in lastJump.map { candidate > $0 } ?? true }
                : starts.last { candidate in lastJump.map { candidate < $0 } ?? true }
            guard let to else { continue }
            if unfolded[file.path] == nil {
                unfolded[file.path] = lines
                tableView.reloadSections([section], with: .none)
            }
            lastJump = to
            tableView.scrollToRow(at: to, at: .middle, animated: true)
            UIAccessibility.post(notification: .announcement, argument: file.path)
            return
        }
    }

    private func quotePicked() {
        guard let feedback else { return }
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
        return "Feedback on changes in \(path)\(place):\n```diff\n\(text)\n```"
    }
}

private final class DiffCell: UITableViewCell {
    static let reuse = "diff"
    private let number = UILabel.themed()
    private let label = UILabel.themed()
    private lazy var touchHeight = contentView.heightAnchor.constraint(greaterThanOrEqualToConstant: 48)
    private lazy var gutterWidth = number.widthAnchor.constraint(equalToConstant: 0)

    override init(style: UITableViewCell.CellStyle, reuseIdentifier: String?) {
        super.init(style: style, reuseIdentifier: reuseIdentifier)
        selectionStyle = .none
        label.adjustsFontForContentSizeCategory = true
        number.textAlignment = .right
        number.adjustsFontSizeToFitWidth = true
        number.minimumScaleFactor = 0.6
        label.font = inspectionCodeFont()
        label.numberOfLines = 0
        label.lineBreakMode = .byWordWrapping
        let row = UIStackView(arrangedSubviews: [number, label])
        row.spacing = 8
        row.alignment = .firstBaseline
        row.translatesAutoresizingMaskIntoConstraints = false
        contentView.addSubview(row)
        gutterWidth.priority = UILayoutPriority(999)
        NSLayoutConstraint.activate([
            gutterWidth,
            number.widthAnchor.constraint(lessThanOrEqualTo: contentView.widthAnchor, multiplier: 0.24),
            row.topAnchor.constraint(greaterThanOrEqualTo: contentView.topAnchor, constant: 4),
            row.bottomAnchor.constraint(lessThanOrEqualTo: contentView.bottomAnchor, constant: -4),
            row.centerYAnchor.constraint(equalTo: contentView.centerYAnchor),
            row.leadingAnchor.constraint(equalTo: contentView.safeAreaLayoutGuide.leadingAnchor, constant: 12),
            row.trailingAnchor.constraint(equalTo: contentView.safeAreaLayoutGuide.trailingAnchor, constant: -12),
        ])
        updateGutter()
        registerForTraitChanges([UITraitPreferredContentSizeCategory.self]) { (cell: DiffCell, _) in cell.updateGutter() }
    }

    required init?(coder: NSCoder) { fatalError() }

    private func updateGutter() {
        let font = MobileStyle.font(14, monospaced: true)
        number.font = font
        gutterWidth.constant = ceil(("+0000" as NSString).size(withAttributes: [.font: font]).width)
    }

    func configure(_ line: DiffLine, picked: Bool) {
        let marker: String
        switch line.kind {
        case .add: marker = "+"; contentView.backgroundColor = .themeGreen.withAlphaComponent(0.18)
        case .del: marker = "−"; contentView.backgroundColor = .themeRed.withAlphaComponent(0.18)
        case .hunk: marker = ""; contentView.backgroundColor = .themeBlue.withAlphaComponent(0.12)
        case .meta, .note: marker = ""; contentView.backgroundColor = nil
        case .context: marker = " "; contentView.backgroundColor = nil
        }
        let shown = line.newLine ?? line.oldLine
        touchHeight.isActive = shown != nil
        number.text = shown.map { marker.trimmingCharacters(in: .whitespaces) + String($0) }
        number.textColor = line.kind == .add ? .themeGreen : line.kind == .del ? .themeRed : .themeSecondaryLabel
        label.text = line.text
        label.textColor = line.kind == .meta || line.kind == .note || line.kind == .hunk ? .themeSecondaryLabel : .themeLabel
        if picked { contentView.backgroundColor = .tintColor.withAlphaComponent(0.25) }
        isAccessibilityElement = true
        accessibilityIdentifier = "diffLine"
        accessibilityLabel = marker + line.text
        accessibilityTraits = picked ? .selected : []
    }
}
