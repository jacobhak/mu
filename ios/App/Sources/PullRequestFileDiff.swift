import UIKit

enum PRDiffItem {
    case header(String, String)
    case notice(String)
    /// The diff of a viewed file, put away.
    case collapsed
    case line(PRDiffLine)
    case pair(PRDiffLine?, PRDiffLine?)
    case block(PRDiffBlock)

    var lines: [PRDiffLine] {
        switch self {
        case .line(let line): [line]
        case .pair(let old, let new): [old, new].compactMap { $0 }
        default: []
        }
    }
}

struct PRDiffSection {
    var title: String?
    var items: [PRDiffItem]
}

/// One file's diff as numbered rows with its threads and pending comments inline. Everything a row shows is
/// built when the file or the pull request changes, never while scrolling.
final class PullRequestFileDiffController: UIViewController, UITableViewDataSource, UITableViewDelegate, PullRequestDiffObserver {
    var onIndexChange: ((Int) -> Void)?
    /// Set on a pushed screen: the window became wide enough to show this beside the file list.
    var onWide: (() -> Void)?
    var sideBySideAvailable = false {
        didSet { if sideBySideAvailable != oldValue, isViewLoaded { rebuild(keepingPosition: true) } }
    }
    var showsFileList = false {
        didSet { if showsFileList != oldValue, isViewLoaded { refreshStatus() } }
    }
    private let model: PullRequestDiffModel
    private(set) var index: Int
    private var filename: String?
    private let findBar = FindBar()
    private let status = UILabel.themed()
    private let statusBar = UIStackView()
    private let previousCommit = UIButton(type: .system)
    private let nextCommit = UIButton(type: .system)
    private let table = UITableView(frame: .zero, style: .plain)
    private let previous = UIButton(type: .system)
    private let following = UIButton(type: .system)
    private let fileStepLabel = UILabel.themed()
    private let previousThread = UIButton(type: .system)
    private let nextThread = UIButton(type: .system)
    private let findButton = UIButton(type: .system)
    private let viewedButton = UIButton(type: .system)
    private let more = UIButton(type: .system)
    private var sections: [PRDiffSection] = []
    private var gutterWidth: CGFloat = 60
    private var halfGutterWidth: CGFloat = 40
    private var sharedOffset: CGFloat = 0
    private var currentThread: String?
    private var anchor: PRDiffAnchor?
    private var width: CGFloat = 0

    private var splitColumns: Bool { sideBySideAvailable && model.sideBySide }

    init(model: PullRequestDiffModel, index: Int) {
        self.model = model
        self.index = index
        filename = model.files.indices.contains(index) ? model.files[index].filename : nil
        super.init(nibName: nil, bundle: nil)
        model.add(self)
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .themeBackground
        table.backgroundColor = .themeBackground
        table.separatorColor = .themeSeparator
        table.dataSource = self
        table.delegate = self
        table.accessibilityIdentifier = "prDiffLines"
        table.separatorStyle = .none
        table.rowHeight = UITableView.automaticDimension
        table.estimatedRowHeight = 24
        table.sectionHeaderHeight = UITableView.automaticDimension
        table.estimatedSectionHeaderHeight = 40
        table.sectionFooterHeight = UITableView.automaticDimension
        table.estimatedSectionFooterHeight = 0
        table.sectionHeaderTopPadding = 0
        table.keyboardDismissMode = .onDrag
        table.register(UITableViewCell.self, forCellReuseIdentifier: "notice")
        table.register(PRDiffBlockCell.self, forCellReuseIdentifier: "block")
        table.register(PRDiffSplitCell.self, forCellReuseIdentifier: "split")

        findBar.field.accessibilityLabel = "Find in diff"
        findBar.onQuery = { [weak self] query in self?.model.search(query) }
        findBar.onStep = { [weak self] step in self?.stepMatch(step) }
        findBar.onClose = { [weak self] in self?.closeFind() }

        status.font = MobileStyle.secondary
        status.setContentHuggingPriority(.defaultLow, for: .horizontal)
        status.adjustsFontForContentSizeCategory = true
        status.textColor = .themeSecondaryLabel
        status.numberOfLines = 0
        status.accessibilityIdentifier = "prDiffStatus"
        arm(previousCommit, "arrow.left.circle", "Previous commit", "prDiffPrevCommit") { $0.stepCommit(-1) }
        arm(nextCommit, "arrow.right.circle", "Next commit", "prDiffNextCommit") { $0.stepCommit(1) }
        statusBar.addArrangedSubview(previousCommit)
        statusBar.addArrangedSubview(status)
        statusBar.addArrangedSubview(nextCommit)
        statusBar.addArrangedSubview(viewedButton)
        statusBar.spacing = 8
        statusBar.alignment = .center
        statusBar.isLayoutMarginsRelativeArrangement = true
        statusBar.directionalLayoutMargins = NSDirectionalEdgeInsets(top: 4, leading: 12, bottom: 4, trailing: 12)
        statusBar.backgroundColor = .themeSurface

        arm(previous, "chevron.left", "Previous file", "prDiffPrev") { $0.step(-1) }
        arm(following, "chevron.right", "Next file", "prDiffNext") { $0.step(1) }
        arm(previousThread, "arrow.up.message", "Previous review thread", "prDiffPrevThread") { $0.jump(-1) }
        arm(nextThread, "arrow.down.message", "Next review thread", "prDiffNextThread") { $0.jump(1) }
        arm(findButton, "magnifyingglass", "Find in diff", "prDiffFind") { $0.openFind() }
        arm(viewedButton, "circle", "Mark viewed", "prDiffViewed") { $0.toggleViewed() }
        viewedButton.setContentHuggingPriority(.required, for: .horizontal)
        arm(more, "ellipsis.circle", "Diff options", "prDiffOptions", nil)
        more.showsMenuAsPrimaryAction = true
        more.menu = UIMenu(children: [UIDeferredMenuElement.uncached { [weak self] done in done(self?.options() ?? []) }])

        let gaps = [UIView(), UIView()]
        for gap in gaps { gap.setContentHuggingPriority(.defaultLow, for: .horizontal) }
        fileStepLabel.text = "File"
        fileStepLabel.font = MobileStyle.secondary
        fileStepLabel.adjustsFontForContentSizeCategory = true
        fileStepLabel.textColor = .themeSecondaryLabel
        fileStepLabel.isAccessibilityElement = false
        let bar = UIStackView(arrangedSubviews: [previous, fileStepLabel, following, gaps[0], previousThread, nextThread, gaps[1], findButton, more])
        bar.alignment = .center
        bar.isLayoutMarginsRelativeArrangement = true
        bar.directionalLayoutMargins = NSDirectionalEdgeInsets(top: 2, leading: 8, bottom: 2, trailing: 8)
        bar.backgroundColor = .themeSurface
        gaps[0].widthAnchor.constraint(equalTo: gaps[1].widthAnchor).isActive = true

        let stack = UIStackView(arrangedSubviews: [findBar, statusBar, table, bar])
        stack.axis = .vertical
        stack.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(stack)
        NSLayoutConstraint.activate([
            stack.topAnchor.constraint(equalTo: view.safeAreaLayoutGuide.topAnchor),
            stack.leadingAnchor.constraint(equalTo: view.safeAreaLayoutGuide.leadingAnchor),
            stack.trailingAnchor.constraint(equalTo: view.safeAreaLayoutGuide.trailingAnchor),
            stack.bottomAnchor.constraint(equalTo: view.keyboardLayoutGuide.topAnchor),
        ])
        registerForTraitChanges([UITraitPreferredContentSizeCategory.self]) { (self: Self, _) in
            self.rebuild(keepingPosition: true)
        }
        if model.findOpen {
            findBar.field.text = model.query
            findBar.isHidden = false
        }
        rebuild()
    }

    private func arm(_ button: UIButton, _ symbol: String, _ label: String, _ identifier: String,
                     _ action: ((PullRequestFileDiffController) -> Void)?) {
        button.setImage(UIImage(systemName: symbol), for: .normal)
        button.accessibilityLabel = label
        button.accessibilityIdentifier = identifier
        let width = button.widthAnchor.constraint(greaterThanOrEqualToConstant: 48)
        width.priority = .defaultHigh
        width.isActive = true
        let height = button.heightAnchor.constraint(greaterThanOrEqualToConstant: 48)
        height.priority = .defaultHigh
        height.isActive = true
        if let action {
            button.addAction(UIAction { [weak self] _ in if let self { action(self) } }, for: .touchUpInside)
        }
    }

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        becomeFirstResponder()
    }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        if let onWide, view.window?.traitCollection.horizontalSizeClass == .regular, view.bounds.width >= 700 {
            self.onWide = nil
            DispatchQueue.main.async { onWide() }
            return
        }
        guard table.bounds.width != width else { return }
        width = table.bounds.width
        fileStepLabel.isHidden = width < 360 || model.findOpen
        // Rows reflow with the width; the line being read stays at the top.
        let target = model.anchor.flatMap { $0.filename == filename ? $0 : nil } ?? anchor
        model.anchor = nil
        if let target { scroll(to: target) }
    }

    func readingAnchor() -> PRDiffAnchor? { anchor }

    func show(_ newIndex: Int) {
        index = newIndex
        filename = model.files.indices.contains(index) ? model.files[index].filename : nil
        sharedOffset = 0
        currentThread = nil
        anchor = nil
        rebuild()
        if table.numberOfSections > 0, table.numberOfRows(inSection: 0) > 0 {
            table.scrollToRow(at: IndexPath(row: 0, section: 0), at: .top, animated: false)
        }
    }

    func diffModelDidUpdate() {
        guard isViewLoaded else { return }
        let found = model.index(of: filename)
        let next = found ?? max(0, min(index, model.files.count - 1))
        if next != index { onIndexChange?(next) }
        index = next
        let name = model.files.indices.contains(index) ? model.files[index].filename : nil
        let same = name == filename
        filename = name
        rebuild(keepingPosition: same)
    }

    func diffModelDidSearch() {
        guard isViewLoaded else { return }
        if !findBar.isHidden, model.currentMatch == nil, !model.matches.isEmpty, view.window != nil {
            reveal(0)
        } else {
            updateFindBar()
            repaintVisible()
        }
    }

    private func step(_ delta: Int) {
        let target = index + delta
        guard model.files.indices.contains(target) else { return }
        show(target)
        onIndexChange?(target)
    }

    private func go(to file: Int) {
        guard file != index else { return }
        show(file)
        onIndexChange?(file)
    }

    private func reload() {
        model.reload { [weak self] result in
            if case .failure(let error) = result { self?.showGithubFailure(error, title: "Could not reload") }
        }
    }

    private func toggleViewed() {
        guard model.viewedShown, let filename else { return }
        model.setViewed(filename, model.state(of: filename) != .viewed) { [weak self] error in
            self?.showGithubFailure(error, title: "Could not save the viewed mark")
        }
    }

    // MARK: Scope

    private var commitIndex: Int? {
        guard case .commit(let sha) = model.scope else { return nil }
        return model.detail.commits.firstIndex { $0.sha == sha }
    }

    private func stepCommit(_ delta: Int) {
        guard let at = commitIndex, model.detail.commits.indices.contains(at + delta) else { return }
        show(scope: .commit(model.detail.commits[at + delta].sha))
    }

    private func show(scope: PRDiffScopeChoice) {
        model.show(scope) { [weak self] result in
            if case .failure(let error) = result { self?.showGithubFailure(error, title: "Could not show this scope") }
        }
    }

    private func options() -> [UIMenuElement] {
        func toggle(_ title: String, _ on: Bool, attributes: UIMenuElement.Attributes = [], _ action: @escaping () -> Void) -> UIAction {
            UIAction(title: title, attributes: attributes, state: on ? .on : .off) { _ in action() }
        }
        let wrap = toggle("Wrap lines", model.wrap || splitColumns, attributes: splitColumns ? .disabled : []) { [model] in
            model.wrap.toggle()
        }
        var display: [UIMenuElement] = [wrap, toggle("Hide whitespace", model.hideWhitespace) { [model] in model.hideWhitespace.toggle() }]
        if sideBySideAvailable {
            display.append(toggle("Side by side", model.sideBySide) { [model] in model.sideBySide.toggle() })
        }

        let detail = model.detail
        let reviewed = detail.lastReviewCommit
        let since = UIAction(title: "Since my last review",
                             attributes: reviewed == nil || reviewed == detail.summary.headSha ? .disabled : [],
                             state: model.scope == .sinceReview ? .on : .off) { [weak self] _ in self?.show(scope: .sinceReview) }
        if reviewed == nil { since.subtitle = "You have not reviewed it" }
        else if reviewed == detail.summary.headSha { since.subtitle = "No new commits since your review" }
        let commits = detail.commits.map { commit in
            UIAction(title: commit.headline, subtitle: String(commit.sha.prefix(7)),
                     state: model.scope == .commit(commit.sha) ? .on : .off) { [weak self] _ in self?.show(scope: .commit(commit.sha)) }
        }
        let scope = UIMenu(title: "Scope", image: UIImage(systemName: "clock.arrow.circlepath"), children: [
            toggle("Whole PR", model.scope == .whole) { [weak self] in self?.show(scope: .whole) },
            since,
            UIMenu(title: "One commit", options: .displayInline, children: commits),
        ])
        var elements: [UIMenuElement] = [UIMenu(options: .displayInline, children: display)]
        if model.canManage { elements.append(scope) }
        if let why = model.viewedUnavailable {
            elements.append(UIAction(title: "Viewed marks unavailable", subtitle: why, attributes: .disabled) { _ in })
        }
        elements.append(UIAction(title: "Reload", image: UIImage(systemName: "arrow.clockwise")) { [weak self] _ in self?.reload() })
        return elements
    }

    // MARK: Find

    private func openFind() {
        guard !model.findOpen else { findBar.field.becomeFirstResponder(); return }
        model.findOpen = true
        findBar.show(true)
        refreshStatus()
        model.search(findBar.field.text ?? "")
    }

    private func closeFind() {
        findBar.show(false)
        findBar.field.text = ""
        model.closeFind()
        refreshStatus()
        becomeFirstResponder()
    }

    private func updateFindBar() {
        findBar.update(current: model.currentMatch, total: model.matches.count, query: model.query)
    }

    private func stepMatch(_ step: Int) {
        let count = model.matches.count
        guard count > 0 else { return }
        reveal(model.currentMatch.map { ($0 + step + count) % count } ?? (step < 0 ? count - 1 : 0))
    }

    private func reveal(_ matchIndex: Int) {
        let match = model.matches[matchIndex]
        guard let file = model.index(of: match.filename) else { return }
        model.currentMatch = matchIndex
        model.open(match.filename)
        go(to: file)
        updateFindBar()
        if !model.wrap, !splitColumns, let ranges = model.ranges[match.filename]?[match.row], ranges.indices.contains(match.occurrence) {
            let text = model.files[file].rows[match.row].text as NSString
            let prefix = text.substring(to: ranges[match.occurrence].location) as NSString
            sharedOffset = max(0, prefix.size(withAttributes: [.font: MobileStyle.font(14, monospaced: true)]).width - 40)
        }
        repaintVisible()
        center { $0.lines.contains { $0.position == match.row } }
    }

    private func repaintVisible() {
        if let paths = table.indexPathsForVisibleRows {
            UIView.performWithoutAnimation { table.reloadRows(at: paths, with: .none) }
        }
    }

    private func center(_ wanted: (PRDiffItem) -> Bool) {
        for (section, group) in sections.enumerated() {
            guard let row = group.items.firstIndex(where: wanted) else { continue }
            let path = IndexPath(row: row, section: section)
            table.scrollToRow(at: path, at: .middle, animated: false)
            // Self-sizing rows above settle only once they are on screen.
            table.layoutIfNeeded()
            table.scrollToRow(at: path, at: .middle, animated: false)
            anchor = currentAnchor()
            return
        }
    }

    // MARK: Threads

    private func jump(_ delta: Int) {
        let stops = model.threadStops
        guard !stops.isEmpty else { return }
        let target: PRDiffThreadStop
        if let at = stops.firstIndex(where: { $0.thread == currentThread }) {
            target = stops[(at + delta + stops.count) % stops.count]
        } else {
            let here = (index, topRow())
            target = delta > 0
                ? stops.first { ($0.file, $0.row) >= here } ?? stops[0]
                : stops.last { ($0.file, $0.row) < here } ?? stops[stops.count - 1]
        }
        model.open(model.files[target.file].filename)
        go(to: target.file)
        currentThread = target.thread
        repaintVisible()
        center {
            if case .block(let block) = $0 { return block.thread == target.thread }
            return false
        }
        table.layoutIfNeeded()
        let cell = table.visibleCells.first { $0.accessibilityValue == "Current thread" }
        UIAccessibility.post(notification: .layoutChanged, argument: cell)
    }

    // MARK: Position

    private func topLine() -> PRDiffLine? {
        let edge = table.contentOffset.y + table.adjustedContentInset.top
        let visible = (table.indexPathsForVisibleRows ?? []).filter { table.rectForRow(at: $0).maxY > edge + 2 }
        return visible.lazy.compactMap { self.sections[$0.section].items[$0.row].lines.last }
            .first { $0.newLine != nil || $0.oldLine != nil }
    }

    private func topRow() -> Int {
        table.contentOffset.y <= -table.adjustedContentInset.top + 1 ? 0 : topLine()?.position ?? 0
    }

    private func currentAnchor() -> PRDiffAnchor? {
        guard let filename, table.contentOffset.y > -table.adjustedContentInset.top + 1, let line = topLine() else { return nil }
        return PRDiffAnchor(filename: filename, oldLine: line.oldLine, newLine: line.newLine)
    }

    private func scroll(to target: PRDiffAnchor) {
        func matches(_ line: PRDiffLine) -> Bool {
            if let new = target.newLine { return (line.newLine ?? 0) >= new }
            if let old = target.oldLine { return (line.oldLine ?? 0) >= old }
            return false
        }
        for (section, group) in sections.enumerated() {
            guard let row = group.items.firstIndex(where: { $0.lines.contains(where: matches) }) else { continue }
            let path = IndexPath(row: row, section: section)
            table.scrollToRow(at: path, at: .top, animated: false)
            table.layoutIfNeeded()
            table.scrollToRow(at: path, at: .top, animated: false)
            anchor = target
            return
        }
    }

    func scrollViewDidScroll(_ scrollView: UIScrollView) {
        // A change of width moves the offset on its own; only the reader's scrolling moves the place.
        if scrollView === table, table.bounds.width == width, table.isDragging || table.isDecelerating {
            anchor = currentAnchor()
        }
    }

    func scrollViewWillBeginDragging(_ scrollView: UIScrollView) {
        currentThread = nil
    }

    // MARK: Rows

    private var file: DiffFileView? { model.files.indices.contains(index) ? model.files[index] : nil }

    private func rebuild(keepingPosition: Bool = false) {
        let kept = keepingPosition ? currentAnchor() : nil
        previous.isEnabled = index > 0
        following.isEnabled = index + 1 < model.files.count
        let threads = !model.threadStops.isEmpty
        previousThread.isEnabled = threads
        nextThread.isEnabled = threads
        refreshViewed()
        refreshStatus()
        updateFindBar()
        guard let file else {
            title = "Files changed"
            sections = [PRDiffSection(title: nil, items: [.notice("There is no file to show.")])]
            table.reloadData()
            return
        }
        title = (file.filename as NSString).lastPathComponent
        let digits = max(2, String(file.rows.compactMap { max($0.oldLine ?? 0, $0.newLine ?? 0) }.max() ?? 0).count)
        func measure(_ characters: Int) -> CGFloat {
            let sample = String(repeating: "0", count: characters) as NSString
            return ceil(sample.size(withAttributes: [.font: MobileStyle.font(12, monospaced: true)]).width)
        }
        gutterWidth = measure(digits * 2 + 1) + 20
        halfGutterWidth = measure(digits) + 16
        sections = build(file, digits: digits)
        table.reloadData()
        if let kept { scroll(to: kept) }
    }

    private func refreshViewed() {
        viewedButton.isHidden = !model.viewedShown || file == nil
        viewedButton.isEnabled = filename.map { !model.savingViewed($0) } ?? false
        let viewed = model.state(of: filename ?? "") == .viewed
        var configuration = UIButton.Configuration.plain()
        configuration.image = UIImage(systemName: viewed ? "checkmark.circle.fill" : "circle")
        configuration.imagePadding = 6
        configuration.title = viewed ? "Viewed" : "Mark viewed"
        viewedButton.configuration = configuration
        viewedButton.accessibilityLabel = viewed ? "Mark unviewed" : "Mark viewed"
        viewedButton.accessibilityValue = viewed ? "Viewed" : "Not viewed"
    }

    private func refreshStatus() {
        let at = commitIndex
        previousCommit.isHidden = at == nil
        nextCommit.isHidden = at == nil
        var text: String?
        switch model.scope {
        case .whole:
            text = showsFileList ? nil : model.viewedProgress
        case .commit:
            if let at {
                previousCommit.isEnabled = at > 0
                nextCommit.isEnabled = at + 1 < model.detail.commits.count
                text = "Commit \(at + 1) of \(model.detail.commits.count) · \(model.detail.commits[at].headline)"
            }
        case .sinceReview:
            text = "Changes since your last review"
        }
        if let refusal = model.commentRefusal { text = [text, refusal].compactMap { $0 }.joined(separator: "\n") }
        status.text = text
        statusBar.isHidden = model.scope == .whole && (model.findOpen || (text == nil && viewedButton.isHidden))
        findButton.isHidden = model.findOpen
        fileStepLabel.isHidden = width < 360 || model.findOpen
    }

    private func build(_ file: DiffFileView, digits: Int) -> [PRDiffSection] {
        var counts = "+\(file.additions) −\(file.deletions)"
        if model.state(of: file.filename) == .dismissed { counts += " · Changed since you viewed it" }
        var items: [PRDiffItem] = [.header(file.previousFilename.map { "\($0) → \(file.filename)" } ?? file.filename, counts)]
        if model.isCollapsed(file.filename) {
            items.append(.collapsed)
            return [PRDiffSection(title: nil, items: items)]
        }
        if file.noPatch { items.append(.notice("No diff is shown for this file: it is binary or too large.")) }
        if file.truncated { items.append(.notice("This diff was cut short. Open the pull request on GitHub for the rest.")) }
        if model.onlyWhitespace(file) { items.append(.notice("Only whitespace changed in this file.")) }

        var anchored: [String: [PRDiffBlock]] = [:]
        var loose: [PRDiffBlock] = []
        for thread in model.detail.threads where thread.path == file.filename {
            if let line = thread.line { anchored[Self.key(thread.side, line), default: []].append(Self.block(thread)) }
            else { loose.append(Self.block(thread, placed: "Its line is no longer in the pull request")) }
        }
        for pending in model.pending(in: file.filename) {
            anchored[Self.key(pending.side, pending.line), default: []].append(Self.block(pending))
        }

        func pad(_ line: UInt32?) -> String {
            let text = line.map { String($0) } ?? ""
            return String(repeating: " ", count: max(0, digits - text.count)) + text
        }
        let lines = file.rows.enumerated().map { position, row in
            let old = row.oldLine.map { String($0) } ?? "-"
            let new = row.newLine.map { String($0) } ?? "-"
            let sign: String
            switch row.kind {
            case .added: sign = "+"
            case .removed: sign = "-"
            default: sign = " "
            }
            let note = row.kind == .hunk || row.kind == .note
            return PRDiffLine(position: position, kind: row.kind, oldLine: row.oldLine, newLine: row.newLine,
                              gutter: note ? "" : pad(row.oldLine) + " " + pad(row.newLine), sign: sign, text: row.text,
                              identifier: note ? "prDiffHunk-\(position)" : "prDiffRow-\(old)-\(new)")
        }
        func place(_ shown: [PRDiffLine]) {
            let keys = shown.flatMap { line in
                [line.newLine.map { Self.key(.right, $0) }, line.oldLine.map { Self.key(.left, $0) }].compactMap { $0 }
            }
            for key in keys {
                if let blocks = anchored.removeValue(forKey: key) { items += blocks.map { .block($0) } }
            }
        }
        if splitColumns {
            for pair in githubDiffSideBySide(rows: file.rows) {
                let old = pair.left.map { lines[Int($0)] }
                let new = pair.right.map { lines[Int($0)] }
                if let old, old.kind == .hunk || old.kind == .note {
                    items.append(.line(old))
                } else {
                    items.append(.pair(old, new))
                }
                // A row's left side only speaks for its old line, its right side for its new one.
                place([old.map { $0.only(old: true) }, new.map { $0.only(old: false) }].compactMap { $0 })
            }
        } else {
            for line in lines {
                items.append(.line(line))
                place([line])
            }
        }
        for (_, blocks) in anchored.sorted(by: { $0.key < $1.key }) { loose += blocks }
        var result = [PRDiffSection(title: nil, items: items)]
        if !loose.isEmpty {
            result.append(PRDiffSection(title: "Threads not on a visible line", items: loose.map { .block($0) }))
        }
        if model.commentRefusal == nil {
            result[result.count - 1].items.append(.notice("Tap a line number to comment. Submit the review from the pull request."))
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
        func add(_ string: String, _ font: UIFont, _ color: UIColor = .themeLabel) {
            text.append(NSAttributedString(string: string, attributes: [.font: font, .foregroundColor: color]))
        }
        var badges: [String] = []
        if thread.resolved { badges.append("Resolved") }
        if thread.outdated { badges.append("Outdated") }
        let heading = ([note ?? self.place(thread.side, thread.line)].filter { !$0.isEmpty } + badges).joined(separator: " · ")
        if !heading.isEmpty { add(heading + "\n", MobileStyle.font(13, weight: .semibold), .themeSecondaryLabel) }
        for (offset, comment) in thread.comments.enumerated() {
            if offset > 0 { add("\n", MobileStyle.secondary) }
            add(comment.author + "\n", MobileStyle.font(14, weight: .semibold))
            add(comment.body, MobileStyle.font(15))
        }
        if thread.omittedComments > 0 {
            add("\n\(thread.omittedComments) more comments not shown", MobileStyle.font(13), .themeSecondaryLabel)
        }
        return PRDiffBlock(identifier: "prDiffThread-\(thread.id)", text: text, plain: text.string, pending: false, thread: thread.id)
    }

    private static func block(_ pending: PrPendingComment) -> PRDiffBlock {
        let text = NSMutableAttributedString()
        text.append(NSAttributedString(string: "Pending - not yet sent\n",
                                       attributes: [.font: MobileStyle.font(13, weight: .semibold), .foregroundColor: UIColor.themeOrange]))
        text.append(NSAttributedString(string: pending.body, attributes: [.font: MobileStyle.font(15), .foregroundColor: UIColor.themeLabel]))
        return PRDiffBlock(identifier: "prDiffPending-\(pending.id)", text: text, plain: text.string, pending: true)
    }

    // MARK: Table

    func numberOfSections(in tableView: UITableView) -> Int { sections.count }

    func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int { sections[section].items.count }

    private func marks(_ line: PRDiffLine) -> PRDiffMarks? {
        guard let filename, let ranges = model.ranges[filename]?[line.position] else { return nil }
        let current = model.currentMatch.flatMap { model.matches.indices.contains($0) ? model.matches[$0] : nil }
        return PRDiffMarks(ranges: ranges,
                           current: current.flatMap { $0.filename == filename && $0.row == line.position ? $0.occurrence : nil })
    }

    func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        switch sections[indexPath.section].items[indexPath.row] {
        case .header(let name, let counts):
            let cell = tableView.dequeueReusableCell(withIdentifier: "notice", for: indexPath)
            var content = UIListContentConfiguration.subtitleCell().themed()
            content.text = name
            content.textProperties.font = MobileStyle.font(15, weight: .semibold, monospaced: true)
            content.textProperties.numberOfLines = 0
            content.textProperties.lineBreakMode = .byCharWrapping
            content.secondaryText = counts
            content.secondaryTextProperties.font = MobileStyle.secondary
            content.secondaryTextProperties.color = .themeSecondaryLabel
            cell.contentConfiguration = content
            cell.applyThemeBackground()
            cell.selectionStyle = .none
            cell.accessibilityTraits = .header
            cell.accessibilityIdentifier = "prDiffTitle"
            return cell
        case .notice(let text):
            let cell = tableView.dequeueReusableCell(withIdentifier: "notice", for: indexPath)
            var content = UIListContentConfiguration.cell().themed()
            content.text = text
            content.textProperties.font = MobileStyle.summary
            content.textProperties.color = .themeSecondaryLabel
            content.textProperties.numberOfLines = 0
            cell.contentConfiguration = content
            cell.applyThemeBackground()
            cell.selectionStyle = .none
            cell.accessibilityTraits = .staticText
            cell.accessibilityIdentifier = "prDiffNotice"
            return cell
        case .collapsed:
            let cell = tableView.dequeueReusableCell(withIdentifier: "notice", for: indexPath)
            var content = UIListContentConfiguration.cell().themed()
            content.text = "Viewed. Show the diff"
            content.textProperties.font = MobileStyle.body
            content.textProperties.color = .tintColor
            content.textProperties.numberOfLines = 0
            cell.contentConfiguration = content
            cell.applyThemeBackground()
            cell.selectionStyle = .default
            cell.accessibilityIdentifier = "prDiffCollapsed"
            cell.accessibilityTraits = .button
            return cell
        case .block(let block):
            let cell = tableView.dequeueReusableCell(withIdentifier: "block", for: indexPath) as! PRDiffBlockCell
            cell.configure(block, current: block.thread != nil && block.thread == currentThread)
            return cell
        case .line(let line):
            let wrap = model.wrap || splitColumns
            let id = wrap ? "lineWrap" : "lineScroll"
            let cell = (tableView.dequeueReusableCell(withIdentifier: id) as? PRDiffLineCell) ?? PRDiffLineCell(wrap: wrap, reuseIdentifier: id)
            cell.configure(line, gutterWidth: gutterWidth, offset: sharedOffset, marks: marks(line), refusal: model.commentRefusal)
            cell.onComment = { [weak self] in self?.comment(on: line) }
            cell.onScroll = { [weak self] x in self?.scrolled(to: x) }
            return cell
        case .pair(let old, let new):
            let cell = tableView.dequeueReusableCell(withIdentifier: "split", for: indexPath) as! PRDiffSplitCell
            cell.configure(old, new, gutterWidth: halfGutterWidth, refusal: model.commentRefusal) { marks($0) }
            cell.onComment = { [weak self] line in self?.comment(on: line) }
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

    func tableView(_ tableView: UITableView, heightForFooterInSection section: Int) -> CGFloat {
        CGFloat.leastNormalMagnitude
    }

    func tableView(_ tableView: UITableView, shouldHighlightRowAt indexPath: IndexPath) -> Bool {
        if case .collapsed = sections[indexPath.section].items[indexPath.row] { return true }
        return false
    }

    func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) {
        guard case .collapsed = sections[indexPath.section].items[indexPath.row], let filename else { return }
        model.open(filename)
    }

    func tableView(_ tableView: UITableView, contextMenuConfigurationForRowAt indexPath: IndexPath, point: CGPoint) -> UIContextMenuConfiguration? {
        var lines = sections[indexPath.section].items[indexPath.row].lines.filter { $0.kind != .note }
        // In two columns the menu is about the side under the finger.
        if lines.count == 2 {
            lines = [lines[point.x < tableView.bounds.midX ? 0 : 1]]
        }
        guard let line = lines.first else { return nil }
        let refusal = model.commentRefusal
        return UIContextMenuConfiguration(identifier: nil, previewProvider: nil) { [weak self] _ in
            var actions: [UIAction] = []
            if line.commentable {
                actions.append(UIAction(title: "Comment on this line", subtitle: refusal, image: UIImage(systemName: "text.bubble"),
                                        attributes: refusal == nil ? [] : .disabled) { _ in self?.comment(on: line) })
            }
            actions.append(UIAction(title: "Copy line", image: UIImage(systemName: "doc.on.doc")) { _ in UIPasteboard.general.string = line.text })
            return UIMenu(children: actions)
        }
    }

    // MARK: Commenting

    private func comment(on line: PRDiffLine) {
        guard model.commentRefusal == nil, line.commentable, let file, let headSha = model.diff?.headSha else { return }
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
                host: host, repo: summary.repo, number: summary.number, headSha: headSha,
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

    // MARK: Hardware keyboard

    override var canBecomeFirstResponder: Bool { true }

    override var keyCommands: [UIKeyCommand]? {
        let routes: [(DeviceShortcut, Selector)] = [
            (.find, #selector(keyFind)),
            (.nextMatch, #selector(keyNextMatch)),
            (.previousMatch, #selector(keyPreviousMatch)),
            (.interrupt, #selector(keyClose)),
            (.diffPreviousFile, #selector(keyPreviousFile)),
            (.diffNextFile, #selector(keyNextFile)),
            (.diffPreviousThread, #selector(keyPreviousThread)),
            (.diffNextThread, #selector(keyNextThread)),
            (.diffViewed, #selector(keyViewed)),
        ]
        return routes.compactMap { $0.0.command(action: $0.1) }
    }

    @objc private func keyFind() { openFind() }
    @objc private func keyNextMatch() { stepMatch(1) }
    @objc private func keyPreviousMatch() { stepMatch(-1) }
    @objc private func keyClose() { if !findBar.isHidden { closeFind() } }
    @objc private func keyPreviousFile() { step(-1) }
    @objc private func keyNextFile() { step(1) }
    @objc private func keyPreviousThread() { jump(-1) }
    @objc private func keyNextThread() { jump(1) }
    @objc private func keyViewed() { toggleViewed() }
}

private extension PRDiffLine {
    func only(old: Bool) -> PRDiffLine {
        PRDiffLine(position: position, kind: kind, oldLine: old ? oldLine : nil, newLine: old ? nil : newLine,
                   gutter: gutter, sign: sign, text: text, identifier: identifier)
    }
}
