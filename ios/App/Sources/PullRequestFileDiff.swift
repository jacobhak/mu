import UIKit

struct PRDiffLine {
    let position: Int
    let kind: DiffRowKind
    let oldLine: UInt32?
    let newLine: UInt32?
    let gutter: String
    let sign: String
    let text: String
    let identifier: String

    var commentable: Bool { kind == .added || kind == .removed || kind == .context }
}

struct PRDiffBlock {
    let identifier: String
    let text: NSAttributedString
    let plain: String
    let pending: Bool
}

enum PRDiffItem {
    case header(String, String)
    case notice(String)
    case line(PRDiffLine)
    case block(PRDiffBlock)
}

struct PRDiffSection {
    var title: String?
    var items: [PRDiffItem]
}

/// One file's diff as numbered rows with its threads and pending comments inline. Everything a row shows is
/// built when the file or the pull request changes, never while scrolling.
final class PullRequestFileDiffController: UIViewController, UITableViewDataSource, UITableViewDelegate, PullRequestDiffObserver {
    var onIndexChange: ((Int) -> Void)?
    private let model: PullRequestDiffModel
    private var index: Int
    private let table = UITableView(frame: .zero, style: .plain)
    private let toolbar = UIToolbar()
    private let previous = UIBarButtonItem()
    private let following = UIBarButtonItem()
    private let wrapItem = UIBarButtonItem()
    private let reloadItem = UIBarButtonItem()
    private var sections: [PRDiffSection] = []
    private var gutterWidth: CGFloat = 60
    private var sharedOffset: CGFloat = 0

    init(model: PullRequestDiffModel, index: Int) {
        self.model = model
        self.index = index
        super.init(nibName: nil, bundle: nil)
        model.add(self)
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .systemBackground
        table.dataSource = self
        table.delegate = self
        table.accessibilityIdentifier = "prDiffLines"
        table.separatorStyle = .none
        table.rowHeight = UITableView.automaticDimension
        table.estimatedRowHeight = 24
        table.sectionHeaderHeight = UITableView.automaticDimension
        table.estimatedSectionHeaderHeight = 40
        table.sectionFooterHeight = UITableView.automaticDimension
        table.estimatedSectionFooterHeight = 40
        table.sectionHeaderTopPadding = 0
        table.register(UITableViewCell.self, forCellReuseIdentifier: "notice")
        table.register(PRDiffBlockCell.self, forCellReuseIdentifier: "block")
        table.translatesAutoresizingMaskIntoConstraints = false
        toolbar.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(table)
        view.addSubview(toolbar)
        NSLayoutConstraint.activate([
            table.topAnchor.constraint(equalTo: view.topAnchor),
            table.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            table.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            table.bottomAnchor.constraint(equalTo: toolbar.topAnchor),
            toolbar.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            toolbar.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            toolbar.bottomAnchor.constraint(equalTo: view.safeAreaLayoutGuide.bottomAnchor),
        ])
        previous.accessibilityIdentifier = "prDiffPrev"
        following.accessibilityIdentifier = "prDiffNext"
        wrapItem.accessibilityIdentifier = "prDiffWrap"
        reloadItem.accessibilityIdentifier = "prDiffReload"
        previous.primaryAction = UIAction(title: "Previous") { [weak self] _ in self?.step(-1) }
        following.primaryAction = UIAction(title: "Next") { [weak self] _ in self?.step(1) }
        wrapItem.primaryAction = UIAction(title: "Wrap") { [weak self] _ in
            guard let self else { return }
            model.wrap.toggle()
        }
        reloadItem.primaryAction = UIAction(title: "Reload") { [weak self] _ in self?.reload() }
        toolbar.items = [previous, following, UIBarButtonItem.flexibleSpace(), wrapItem, reloadItem]
        registerForTraitChanges([UITraitPreferredContentSizeCategory.self]) { (self: Self, _) in
            self.rebuild()
        }
        rebuild()
    }

    func show(_ newIndex: Int) {
        index = newIndex
        sharedOffset = 0
        rebuild()
        if table.numberOfSections > 0, table.numberOfRows(inSection: 0) > 0 {
            table.scrollToRow(at: IndexPath(row: 0, section: 0), at: .top, animated: false)
        }
    }

    func diffModelDidUpdate() {
        guard isViewLoaded else { return }
        rebuild()
    }

    private func step(_ delta: Int) {
        let target = index + delta
        guard model.files.indices.contains(target) else { return }
        show(target)
        onIndexChange?(target)
    }

    private func reload() {
        model.reload { [weak self] result in
            if case .failure(let error) = result { self?.showGithubFailure(error, title: "Could not reload") }
        }
    }

    // MARK: Rows

    private var file: DiffFileView? { model.files.indices.contains(index) ? model.files[index] : nil }

    private func rebuild() {
        previous.isEnabled = index > 0
        following.isEnabled = index + 1 < model.files.count
        wrapItem.style = model.wrap ? .prominent : .plain
        wrapItem.accessibilityValue = model.wrap ? "On" : "Off"
        guard let file else {
            title = "Files changed"
            sections = [PRDiffSection(title: nil, items: [.notice("There is no file to show.")])]
            table.reloadData()
            return
        }
        title = (file.filename as NSString).lastPathComponent
        let digits = max(2, String(file.rows.compactMap { max($0.oldLine ?? 0, $0.newLine ?? 0) }.max() ?? 0).count)
        let sample = String(repeating: "0", count: digits * 2 + 1) as NSString
        gutterWidth = ceil(sample.size(withAttributes: [.font: MobileStyle.font(12, monospaced: true)]).width) + 20
        sections = build(file, digits: digits)
        table.reloadData()
    }

    private func build(_ file: DiffFileView, digits: Int) -> [PRDiffSection] {
        var items: [PRDiffItem] = [.header(file.previousFilename.map { "\($0) → \(file.filename)" } ?? file.filename,
                                           "+\(file.additions) −\(file.deletions)")]
        if file.noPatch { items.append(.notice("No diff is shown for this file: it is binary or too large.")) }
        if file.truncated { items.append(.notice("This diff was cut short. Open the pull request on GitHub for the rest.")) }

        var anchored: [String: [PRDiffBlock]] = [:]
        var loose: [PRDiffBlock] = []
        for thread in model.detail.threads where thread.path == file.filename {
            let block = Self.block(thread)
            if let line = thread.line { anchored[Self.key(thread.side, line), default: []].append(block) }
            else { loose.append(Self.block(thread, placed: "Its line is no longer in the pull request")) }
        }
        for pending in model.detail.pending where pending.path == file.filename {
            anchored[Self.key(pending.side, pending.line), default: []].append(Self.block(pending))
        }

        func pad(_ line: UInt32?) -> String {
            let text = line.map { String($0) } ?? ""
            return String(repeating: " ", count: max(0, digits - text.count)) + text
        }
        for (position, row) in file.rows.enumerated() {
            let old = row.oldLine.map { String($0) } ?? "-"
            let new = row.newLine.map { String($0) } ?? "-"
            let sign: String
            switch row.kind {
            case .added: sign = "+"
            case .removed: sign = "-"
            default: sign = " "
            }
            let identifier = row.kind == .hunk || row.kind == .note ? "prDiffHunk-\(position)" : "prDiffRow-\(old)-\(new)"
            let gutter = row.kind == .hunk || row.kind == .note ? "" : pad(row.oldLine) + " " + pad(row.newLine)
            items.append(.line(PRDiffLine(position: position, kind: row.kind, oldLine: row.oldLine, newLine: row.newLine,
                                          gutter: gutter, sign: sign, text: row.text, identifier: identifier)))
            for key in [row.newLine.map { Self.key(.right, $0) }, row.oldLine.map { Self.key(.left, $0) }].compactMap({ $0 }) {
                if let blocks = anchored.removeValue(forKey: key) { items += blocks.map { PRDiffItem.block($0) } }
            }
        }
        for (_, blocks) in anchored.sorted(by: { $0.key < $1.key }) { loose += blocks }
        var result = [PRDiffSection(title: nil, items: items)]
        if !loose.isEmpty {
            result.append(PRDiffSection(title: "Threads not on a visible line", items: loose.map { PRDiffItem.block($0) }))
        }
        return result
    }

    private static func key(_ side: PrSide, _ line: UInt32) -> String { (side == .left ? "L" : "R") + String(line) }

    private static func place(_ side: PrSide, _ line: UInt32?) -> String {
        guard let line else { return "" }
        return "Line \(line), \(side == .left ? "removed side" : "new side")"
    }

    private static func block(_ thread: PrThreadRow, placed note: String? = nil) -> PRDiffBlock {
        let text = NSMutableAttributedString()
        func add(_ string: String, _ font: UIFont, _ color: UIColor = .label) {
            text.append(NSAttributedString(string: string, attributes: [.font: font, .foregroundColor: color]))
        }
        var badges: [String] = []
        if thread.resolved { badges.append("Resolved") }
        if thread.outdated { badges.append("Outdated") }
        let heading = ([note ?? self.place(thread.side, thread.line)].filter { !$0.isEmpty } + badges).joined(separator: " · ")
        if !heading.isEmpty { add(heading + "\n", MobileStyle.font(13, weight: .semibold), .secondaryLabel) }
        for (offset, comment) in thread.comments.enumerated() {
            if offset > 0 { add("\n", MobileStyle.secondary) }
            add(comment.author + "\n", MobileStyle.font(14, weight: .semibold))
            add(comment.body, MobileStyle.font(15))
        }
        if thread.omittedComments > 0 {
            add("\n\(thread.omittedComments) more comments not shown", MobileStyle.font(13), .secondaryLabel)
        }
        return PRDiffBlock(identifier: "prDiffThread-\(thread.id)", text: text, plain: text.string, pending: false)
    }

    private static func block(_ pending: PrPendingComment) -> PRDiffBlock {
        let text = NSMutableAttributedString()
        text.append(NSAttributedString(string: "Pending - not yet sent\n",
                                       attributes: [.font: MobileStyle.font(13, weight: .semibold), .foregroundColor: UIColor.systemOrange]))
        text.append(NSAttributedString(string: pending.body, attributes: [.font: MobileStyle.font(15), .foregroundColor: UIColor.label]))
        return PRDiffBlock(identifier: "prDiffPending-\(pending.id)", text: text, plain: text.string, pending: true)
    }

    // MARK: Table

    func numberOfSections(in tableView: UITableView) -> Int { sections.count }

    func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int { sections[section].items.count }

    func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        switch sections[indexPath.section].items[indexPath.row] {
        case .header(let name, let counts):
            let cell = tableView.dequeueReusableCell(withIdentifier: "notice", for: indexPath)
            var content = UIListContentConfiguration.subtitleCell()
            content.text = name
            content.textProperties.font = MobileStyle.font(15, weight: .semibold, monospaced: true)
            content.textProperties.numberOfLines = 0
            content.textProperties.lineBreakMode = .byCharWrapping
            content.secondaryText = counts
            content.secondaryTextProperties.font = MobileStyle.secondary
            content.secondaryTextProperties.color = .secondaryLabel
            cell.contentConfiguration = content
            cell.selectionStyle = .none
            cell.accessibilityIdentifier = "prDiffTitle"
            return cell
        case .notice(let text):
            let cell = tableView.dequeueReusableCell(withIdentifier: "notice", for: indexPath)
            var content = UIListContentConfiguration.cell()
            content.text = text
            content.textProperties.font = MobileStyle.summary
            content.textProperties.color = .secondaryLabel
            content.textProperties.numberOfLines = 0
            cell.contentConfiguration = content
            cell.selectionStyle = .none
            cell.accessibilityIdentifier = "prDiffNotice"
            return cell
        case .block(let block):
            let cell = tableView.dequeueReusableCell(withIdentifier: "block", for: indexPath) as! PRDiffBlockCell
            cell.configure(block)
            return cell
        case .line(let line):
            let wrap = model.wrap
            let id = wrap ? "lineWrap" : "lineScroll"
            let cell = (tableView.dequeueReusableCell(withIdentifier: id) as? PRDiffLineCell) ?? PRDiffLineCell(wrap: wrap, reuseIdentifier: id)
            cell.configure(line, gutterWidth: gutterWidth, offset: sharedOffset)
            cell.onComment = { [weak self] in self?.comment(on: line) }
            cell.onScroll = { [weak self] x in self?.scrolled(to: x) }
            return cell
        }
    }

    private func scrolled(to x: CGFloat) {
        sharedOffset = x
        for case let cell as PRDiffLineCell in table.visibleCells { cell.apply(offset: x) }
    }

    func tableView(_ tableView: UITableView, viewForHeaderInSection section: Int) -> UIView? {
        sections[section].title.map { MobileStyle.sectionLabel($0) }
    }

    func tableView(_ tableView: UITableView, heightForHeaderInSection section: Int) -> CGFloat {
        sections[section].title == nil ? CGFloat.leastNormalMagnitude : UITableView.automaticDimension
    }

    func tableView(_ tableView: UITableView, viewForFooterInSection section: Int) -> UIView? {
        guard section == sections.count - 1 else { return nil }
        let footer = MobileStyle.sectionLabel("Tap a line number to comment. Submit the review from the pull request.", footer: true)
        footer.accessibilityIdentifier = "prDiffHint"
        return footer
    }

    func tableView(_ tableView: UITableView, heightForFooterInSection section: Int) -> CGFloat {
        section == sections.count - 1 ? UITableView.automaticDimension : CGFloat.leastNormalMagnitude
    }

    func tableView(_ tableView: UITableView, shouldHighlightRowAt indexPath: IndexPath) -> Bool { false }

    func tableView(_ tableView: UITableView, contextMenuConfigurationForRowAt indexPath: IndexPath, point: CGPoint) -> UIContextMenuConfiguration? {
        guard case .line(let line) = sections[indexPath.section].items[indexPath.row], line.kind != .note else { return nil }
        return UIContextMenuConfiguration(identifier: nil, previewProvider: nil) { [weak self] _ in
            var actions: [UIAction] = []
            if line.commentable {
                actions.append(UIAction(title: "Comment on this line", image: UIImage(systemName: "text.bubble")) { _ in self?.comment(on: line) })
            }
            actions.append(UIAction(title: "Copy line", image: UIImage(systemName: "doc.on.doc")) { _ in UIPasteboard.general.string = line.text })
            return UIMenu(children: actions)
        }
    }

    // MARK: Commenting

    private func comment(on line: PRDiffLine) {
        guard line.commentable, let file else { return }
        let side: PrSide = line.kind == .removed ? .left : .right
        guard let number = side == .left ? line.oldLine : line.newLine else { return }
        var earlier: [PRDiffEarlierLine] = []
        for row in file.rows[..<line.position].reversed() {
            if row.kind == .hunk { break }
            let candidate: UInt32?
            switch (side, row.kind) {
            case (.right, .added), (.right, .context): candidate = row.newLine
            case (.left, .removed), (.left, .context): candidate = row.oldLine
            default: candidate = nil
            }
            if let candidate, candidate < number { earlier.append(PRDiffEarlierLine(line: candidate, text: row.text)) }
            if earlier.count >= 30 { break }
        }
        let composer = PullRequestLineCommentController(path: file.filename, line: number, side: side, earlier: earlier)
        let (path, summary, host) = (file.filename, model.detail.summary, model.host)
        composer.onAdd = { [weak self, weak composer] body, start in
            composer?.confirmGithubWrite(
                host: host, repo: summary.repo, number: summary.number, headSha: summary.headSha,
                write: .lineComment(path: path, line: number, side: side, startLine: start, body: body),
                confirmTitle: "Add to pending review", action: "Add comment"
            ) { _ in
                composer?.dismiss(animated: true) { self?.reload() }
            }
        }
        let navigation = UINavigationController(rootViewController: composer)
        navigation.modalPresentationStyle = .pageSheet
        present(navigation, animated: true)
    }
}

final class PRDiffLineCell: UITableViewCell, UIScrollViewDelegate {
    var onComment: (() -> Void)?
    var onScroll: ((CGFloat) -> Void)?
    private let gutter = UIButton(type: .system)
    private let sign = UILabel()
    private let code = UILabel()
    private let scroll = UIScrollView()
    private let wrap: Bool
    private var gutterWidth: NSLayoutConstraint!
    private var offset: CGFloat = 0
    private var applying = false

    init(wrap: Bool, reuseIdentifier: String?) {
        self.wrap = wrap
        super.init(style: .default, reuseIdentifier: reuseIdentifier)
        selectionStyle = .none
        backgroundColor = .clear
        var configuration = UIButton.Configuration.plain()
        configuration.contentInsets = NSDirectionalEdgeInsets(top: 4, leading: 6, bottom: 4, trailing: 6)
        configuration.baseForegroundColor = .secondaryLabel
        configuration.titleLineBreakMode = .byClipping
        configuration.titleTextAttributesTransformer = UIConfigurationTextAttributesTransformer { attributes in
            var attributes = attributes
            attributes.font = MobileStyle.font(12, monospaced: true)
            return attributes
        }
        gutter.configuration = configuration
        gutter.addAction(UIAction { [weak self] _ in self?.onComment?() }, for: .touchUpInside)
        sign.font = MobileStyle.font(14, weight: .semibold, monospaced: true)
        sign.adjustsFontForContentSizeCategory = true
        sign.setContentHuggingPriority(.required, for: .horizontal)
        sign.setContentCompressionResistancePriority(.required, for: .horizontal)
        code.font = MobileStyle.font(14, monospaced: true)
        code.adjustsFontForContentSizeCategory = true
        code.numberOfLines = wrap ? 0 : 1
        code.lineBreakMode = wrap ? .byCharWrapping : .byClipping
        for view in [gutter, sign, code] { view.translatesAutoresizingMaskIntoConstraints = false }
        contentView.addSubview(gutter)
        contentView.addSubview(sign)
        gutterWidth = gutter.widthAnchor.constraint(equalToConstant: 60)
        var constraints = [
            gutter.leadingAnchor.constraint(equalTo: contentView.leadingAnchor),
            gutter.topAnchor.constraint(equalTo: contentView.topAnchor),
            gutter.bottomAnchor.constraint(equalTo: contentView.bottomAnchor),
            gutterWidth!,
            sign.leadingAnchor.constraint(equalTo: gutter.trailingAnchor, constant: 2),
            sign.topAnchor.constraint(equalTo: contentView.topAnchor, constant: 4),
        ]
        if wrap {
            contentView.addSubview(code)
            let bottom = code.bottomAnchor.constraint(equalTo: contentView.bottomAnchor, constant: -4)
            bottom.priority = .init(999)
            constraints += [
                code.leadingAnchor.constraint(equalTo: sign.trailingAnchor, constant: 2),
                code.trailingAnchor.constraint(equalTo: contentView.trailingAnchor, constant: -8),
                code.topAnchor.constraint(equalTo: contentView.topAnchor, constant: 4),
                bottom,
            ]
        } else {
            scroll.translatesAutoresizingMaskIntoConstraints = false
            scroll.showsHorizontalScrollIndicator = false
            scroll.bounces = false
            scroll.isDirectionalLockEnabled = true
            scroll.delegate = self
            contentView.addSubview(scroll)
            scroll.addSubview(code)
            constraints += [
                scroll.leadingAnchor.constraint(equalTo: sign.trailingAnchor, constant: 2),
                scroll.trailingAnchor.constraint(equalTo: contentView.trailingAnchor),
                scroll.topAnchor.constraint(equalTo: contentView.topAnchor, constant: 4),
                scroll.bottomAnchor.constraint(equalTo: contentView.bottomAnchor, constant: -4),
                scroll.heightAnchor.constraint(equalTo: code.heightAnchor),
                code.leadingAnchor.constraint(equalTo: scroll.contentLayoutGuide.leadingAnchor),
                code.trailingAnchor.constraint(equalTo: scroll.contentLayoutGuide.trailingAnchor, constant: -8),
                code.topAnchor.constraint(equalTo: scroll.contentLayoutGuide.topAnchor),
                code.bottomAnchor.constraint(equalTo: scroll.contentLayoutGuide.bottomAnchor),
            ]
        }
        NSLayoutConstraint.activate(constraints)
    }

    required init?(coder: NSCoder) { fatalError() }

    func configure(_ line: PRDiffLine, gutterWidth width: CGFloat, offset: CGFloat) {
        gutterWidth.constant = width
        self.offset = offset
        accessibilityIdentifier = line.identifier
        let hunk = line.kind == .hunk || line.kind == .note
        gutter.configuration?.title = line.gutter
        gutter.isHidden = hunk
        gutter.isEnabled = line.commentable
        gutter.accessibilityIdentifier = line.commentable ? "prDiffComment-" + String(line.identifier.dropFirst("prDiffRow-".count)) : nil
        gutter.accessibilityLabel = line.commentable ? "Comment on line \(line.newLine ?? line.oldLine ?? 0)" : nil
        sign.text = hunk ? "" : line.sign
        code.text = line.text.isEmpty ? " " : line.text
        switch line.kind {
        case .added:
            contentView.backgroundColor = UIColor.systemGreen.withAlphaComponent(0.18)
            sign.textColor = .systemGreen
            code.textColor = .label
            code.font = MobileStyle.font(14, monospaced: true)
        case .removed:
            contentView.backgroundColor = UIColor.systemRed.withAlphaComponent(0.18)
            sign.textColor = .systemRed
            code.textColor = .label
            code.font = MobileStyle.font(14, monospaced: true)
        case .hunk, .note:
            contentView.backgroundColor = .secondarySystemBackground
            sign.textColor = .secondaryLabel
            code.textColor = .secondaryLabel
            code.font = MobileStyle.font(13, weight: .semibold, monospaced: true)
        case .context:
            contentView.backgroundColor = nil
            sign.textColor = .secondaryLabel
            code.textColor = .label
            code.font = MobileStyle.font(14, monospaced: true)
        }
        setNeedsLayout()
    }

    func apply(offset x: CGFloat) {
        offset = x
        guard !wrap else { return }
        let limit = max(0, scroll.contentSize.width - scroll.bounds.width)
        let target = min(x, limit)
        guard abs(scroll.contentOffset.x - target) > 0.5 else { return }
        applying = true
        scroll.contentOffset.x = target
        applying = false
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        apply(offset: offset)
    }

    func scrollViewDidScroll(_ scrollView: UIScrollView) {
        if !applying { onScroll?(scrollView.contentOffset.x) }
    }

    override func prepareForReuse() {
        super.prepareForReuse()
        onComment = nil
        onScroll = nil
    }
}

final class PRDiffBlockCell: UITableViewCell {
    private let box = UIView()
    private let label = UILabel()

    override init(style: UITableViewCell.CellStyle, reuseIdentifier: String?) {
        super.init(style: style, reuseIdentifier: reuseIdentifier)
        selectionStyle = .none
        backgroundColor = .clear
        box.layer.cornerRadius = 10
        box.layer.borderWidth = 1
        label.numberOfLines = 0
        label.adjustsFontForContentSizeCategory = true
        box.translatesAutoresizingMaskIntoConstraints = false
        label.translatesAutoresizingMaskIntoConstraints = false
        contentView.addSubview(box)
        box.addSubview(label)
        NSLayoutConstraint.activate([
            box.leadingAnchor.constraint(equalTo: contentView.layoutMarginsGuide.leadingAnchor, constant: 24),
            box.trailingAnchor.constraint(equalTo: contentView.layoutMarginsGuide.trailingAnchor),
            box.topAnchor.constraint(equalTo: contentView.topAnchor, constant: 6),
            box.bottomAnchor.constraint(equalTo: contentView.bottomAnchor, constant: -6),
            label.leadingAnchor.constraint(equalTo: box.leadingAnchor, constant: 10),
            label.trailingAnchor.constraint(equalTo: box.trailingAnchor, constant: -10),
            label.topAnchor.constraint(equalTo: box.topAnchor, constant: 8),
            label.bottomAnchor.constraint(equalTo: box.bottomAnchor, constant: -8),
        ])
        isAccessibilityElement = true
    }

    required init?(coder: NSCoder) { fatalError() }

    private var pending = false

    func configure(_ block: PRDiffBlock) {
        label.attributedText = block.text
        accessibilityIdentifier = block.identifier
        accessibilityLabel = block.plain
        pending = block.pending
        applyColors()
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        applyColors()
    }

    private func applyColors() {
        box.backgroundColor = pending ? UIColor.systemYellow.withAlphaComponent(0.16) : .tertiarySystemBackground
        box.layer.borderColor = (pending ? UIColor.systemOrange : UIColor.separator).resolvedColor(with: traitCollection).cgColor
    }
}
