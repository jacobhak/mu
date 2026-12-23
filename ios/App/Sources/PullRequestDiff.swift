import UIKit

/// Files changed: a file list, with the chosen file's diff beside it on a wide screen and pushed on a narrow one.
final class PullRequestDiffViewController: UIViewController, PullRequestDiffObserver {
    private let model: PullRequestDiffModel
    private let startFilename: String?
    private let files: PullRequestDiffFilesController
    private let spinner = UIActivityIndicatorView(style: .large)
    private let failure = UILabel.themed()
    private let retry = UIButton(type: .system)
    private let divider = UIView()
    private var pane: PullRequestFileDiffController?
    private var loaded = false
    private var split = false
    private var selected: Int?
    /// The reader's choice to show or hide the list beside the diff; nil follows the room there is.
    private var listChosen: Bool?
    private var sideBySide = false
    private var sheetSize: CGSize?
    private var windowSize: CGSize?

    init(host: SettingsHost, detail: PullRequestDetail, filename: String?) {
        model = PullRequestDiffModel(host: host, detail: detail)
        startFilename = filename
        files = PullRequestDiffFilesController(model: model)
        super.init(nibName: nil, bundle: nil)
        title = "Files changed"
        files.onSelect = { [weak self] index in self?.open(index) }
        model.add(self)
    }

    func diffModelDidUpdate() {
        if model.sideBySide != sideBySide {
            sideBySide = model.sideBySide
            listChosen = nil
        }
        viewIfLoaded?.setNeedsLayout()
    }

    // A form sheet is too narrow for a list and a diff, so it takes the window's width while the diff is open.
    override func viewWillAppear(_ animated: Bool) {
        super.viewWillAppear(animated)
        resizeSheet()
    }

    private func resizeSheet() {
        guard let navigationController, navigationController.modalPresentationStyle == .formSheet,
              let window = navigationController.view.window, window.traitCollection.horizontalSizeClass == .regular,
              window.bounds.size != windowSize else { return }
        if sheetSize == nil { sheetSize = navigationController.preferredContentSize }
        windowSize = window.bounds.size
        navigationController.preferredContentSize = CGSize(width: window.bounds.width - 40, height: window.bounds.height - 40)
    }

    override func viewWillDisappear(_ animated: Bool) {
        super.viewWillDisappear(animated)
        guard isMovingFromParent, let sheetSize else { return }
        navigationController?.preferredContentSize = sheetSize
    }

    override func viewWillTransition(to size: CGSize, with coordinator: UIViewControllerTransitionCoordinator) {
        super.viewWillTransition(to: size, with: coordinator)
        coordinator.animate(alongsideTransition: nil) { [weak self] _ in self?.resizeSheet() }
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .themeBackground
        view.accessibilityIdentifier = "prDiff"
        spinner.translatesAutoresizingMaskIntoConstraints = false
        spinner.hidesWhenStopped = true
        spinner.accessibilityIdentifier = "prDiffLoading"
        failure.font = MobileStyle.body
        failure.adjustsFontForContentSizeCategory = true
        failure.textColor = .themeSecondaryLabel
        failure.numberOfLines = 0
        failure.textAlignment = .center
        failure.accessibilityIdentifier = "prDiffError"
        retry.setTitle("Try again", for: .normal)
        retry.titleLabel?.font = MobileStyle.emphasis
        retry.titleLabel?.adjustsFontForContentSizeCategory = true
        retry.accessibilityIdentifier = "prDiffRetry"
        retry.addAction(UIAction { [weak self] _ in self?.load() }, for: .touchUpInside)
        let stack = UIStackView(arrangedSubviews: [failure, retry])
        stack.axis = .vertical
        stack.spacing = 12
        stack.isHidden = true
        stack.tag = 7
        stack.translatesAutoresizingMaskIntoConstraints = false
        divider.backgroundColor = .themeSeparator
        divider.isHidden = true
        view.addSubview(stack)
        view.addSubview(spinner)
        NSLayoutConstraint.activate([
            spinner.centerXAnchor.constraint(equalTo: view.centerXAnchor),
            spinner.centerYAnchor.constraint(equalTo: view.centerYAnchor),
            stack.centerYAnchor.constraint(equalTo: view.centerYAnchor),
            stack.leadingAnchor.constraint(equalTo: view.layoutMarginsGuide.leadingAnchor),
            stack.trailingAnchor.constraint(equalTo: view.layoutMarginsGuide.trailingAnchor),
        ])
        load()
    }

    private func load() {
        view.viewWithTag(7)?.isHidden = true
        spinner.startAnimating()
        model.reload { [weak self] result in
            guard let self else { return }
            spinner.stopAnimating()
            switch result {
            case .success: ready()
            case .failure(let error):
                failure.text = accountsMessage(error)
                view.viewWithTag(7)?.isHidden = false
            }
        }
    }

    // A reload after a comment lands here too; only the first one lays the screen out.
    private func ready() {
        guard !loaded else { return }
        loaded = true
        addChild(files)
        view.addSubview(files.view)
        files.didMove(toParent: self)
        view.addSubview(divider)
        updateLayoutMode()
        let start = model.index(of: startFilename)
        if split {
            open(start ?? (model.files.isEmpty ? nil : 0))
        } else if let start {
            open(start, animated: false)
        }
        view.setNeedsLayout()
    }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        guard loaded else { return }
        updateLayoutMode()
        let bounds = view.bounds
        if split {
            let width = model.sideBySide ? min(260, (bounds.width * 0.28).rounded()) : min(360, (bounds.width * 0.4).rounded())
            let shown = listShown
            files.view.isHidden = !shown
            divider.isHidden = !shown
            files.view.frame = CGRect(x: 0, y: 0, width: width, height: bounds.height)
            divider.frame = CGRect(x: width, y: 0, width: 1 / max(1, traitCollection.displayScale), height: bounds.height)
            let start = shown ? width + divider.frame.width : 0
            pane?.view.frame = CGRect(x: start, y: 0, width: bounds.width - start, height: bounds.height)
            pane?.showsFileList = shown
        } else {
            files.view.isHidden = false
            files.view.frame = bounds
        }
        updateListButton()
    }

    /// Two columns of code need the list's room when the screen is not wide.
    private var listShown: Bool {
        listChosen ?? !model.sideBySide
    }

    private func updateListButton() {
        guard split else {
            navigationItem.rightBarButtonItem = nil
            return
        }
        if navigationItem.rightBarButtonItem == nil {
            let item = UIBarButtonItem(image: UIImage(systemName: "sidebar.left"), primaryAction: UIAction { [weak self] _ in
                guard let self else { return }
                listChosen = !listShown
                view.setNeedsLayout()
            })
            item.accessibilityIdentifier = "prDiffToggleFiles"
            navigationItem.rightBarButtonItem = item
        }
        navigationItem.rightBarButtonItem?.accessibilityLabel = listShown ? "Hide file list" : "Show file list"
    }

    private func updateLayoutMode() {
        let wide = view.window?.traitCollection.horizontalSizeClass == .regular && view.bounds.width >= 700
        guard wide != split else { return }
        split = wide
        divider.isHidden = !wide
        if wide {
            if navigationController?.topViewController !== self {
                navigationController?.popToViewController(self, animated: false)
            }
            let pane = PullRequestFileDiffController(model: model, index: selected ?? 0)
            pane.onIndexChange = { [weak self] index in self?.select(index) }
            pane.sideBySideAvailable = true
            self.pane = pane
            addChild(pane)
            view.insertSubview(pane.view, belowSubview: divider)
            pane.didMove(toParent: self)
            if selected == nil, !model.files.isEmpty { select(0) }
        } else if let pane {
            // The window narrowed while reading: keep reading the same line, on a screen of its own.
            model.anchor = pane.readingAnchor()
            let index = pane.index
            pane.willMove(toParent: nil)
            pane.view.removeFromSuperview()
            pane.removeFromParent()
            self.pane = nil
            DispatchQueue.main.async { [weak self] in
                guard let self, !split, navigationController?.topViewController === self else { return }
                open(index, animated: false)
            }
        }
    }

    private func select(_ index: Int?) {
        selected = index
        files.highlight(index)
    }

    private func open(_ index: Int?, animated: Bool = true) {
        guard let index else { return }
        select(index)
        if split {
            pane?.show(index)
        } else {
            let diff = PullRequestFileDiffController(model: model, index: index)
            diff.onIndexChange = { [weak self] index in self?.select(index) }
            diff.onWide = { [weak self, weak diff] in
                guard let self, let diff else { return }
                model.anchor = diff.readingAnchor()
                selected = diff.index
                navigationController?.popToViewController(self, animated: false)
                view.setNeedsLayout()
            }
            navigationController?.pushViewController(diff, animated: animated)
        }
    }
}

/// The files of a pull request, narrowed by a filter over their names.
final class PullRequestDiffFilesController: UIViewController, UITableViewDataSource, UITableViewDelegate, UISearchBarDelegate, PullRequestDiffObserver {
    var onSelect: ((Int) -> Void)?
    private let model: PullRequestDiffModel
    private let table = UITableView(frame: .zero, style: .plain)
    private let search = UISearchBar()
    private var shown: [Int] = []
    private var filter = ""
    private var highlighted: Int?

    init(model: PullRequestDiffModel) {
        self.model = model
        super.init(nibName: nil, bundle: nil)
        model.add(self)
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        table.backgroundColor = .themeBackground
        table.separatorColor = .themeSeparator
        table.dataSource = self
        table.delegate = self
        table.accessibilityIdentifier = "prDiffFiles"
        table.rowHeight = UITableView.automaticDimension
        table.estimatedRowHeight = 64
        table.sectionFooterHeight = UITableView.automaticDimension
        table.estimatedSectionFooterHeight = 44
        table.keyboardDismissMode = .onDrag
        table.register(UITableViewCell.self, forCellReuseIdentifier: "file")
        table.frame = view.bounds
        table.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        view.addSubview(table)
        search.placeholder = "Filter files"
        search.autocapitalizationType = .none
        search.autocorrectionType = .no
        search.delegate = self
        search.searchTextField.accessibilityIdentifier = "prDiffFilter"
        search.sizeToFit()
        table.tableHeaderView = search
        refilter()
    }

    func highlight(_ index: Int?) {
        highlighted = index
        guard isViewLoaded else { return }
        if let index, let row = shown.firstIndex(of: index) {
            table.selectRow(at: IndexPath(row: row, section: 0), animated: false, scrollPosition: .none)
        } else if let selected = table.indexPathForSelectedRow {
            table.deselectRow(at: selected, animated: false)
        }
    }

    func diffModelDidUpdate() {
        guard isViewLoaded else { return }
        refilter()
    }

    private func refilter() {
        let query = filter.trimmingCharacters(in: .whitespaces)
        shown = model.files.indices.filter { index in
            let file = model.files[index]
            return query.isEmpty || file.filename.localizedCaseInsensitiveContains(query)
                || (file.previousFilename?.localizedCaseInsensitiveContains(query) ?? false)
        }
        table.reloadData()
        highlight(highlighted)
    }

    func searchBar(_ searchBar: UISearchBar, textDidChange searchText: String) {
        filter = searchText
        refilter()
    }

    func searchBarSearchButtonClicked(_ searchBar: UISearchBar) { searchBar.resignFirstResponder() }

    func numberOfSections(in tableView: UITableView) -> Int { 1 }

    func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int { shown.count }

    private var heading: String? {
        switch model.scope {
        case .whole: model.viewedProgress
        case .commit(let sha): "Commit \(sha.prefix(7))"
        case .sinceReview: "Since your last review"
        }
    }

    func tableView(_ tableView: UITableView, viewForHeaderInSection section: Int) -> UIView? {
        guard let heading else { return nil }
        let header = MobileStyle.sectionLabel(heading)
        header.accessibilityIdentifier = "prDiffProgress"
        return header
    }

    func tableView(_ tableView: UITableView, heightForHeaderInSection section: Int) -> CGFloat {
        heading == nil ? CGFloat.leastNormalMagnitude : UITableView.automaticDimension
    }

    func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        let file = model.files[shown[indexPath.row]]
        let cell = tableView.dequeueReusableCell(withIdentifier: "file", for: indexPath)
        var content = UIListContentConfiguration.subtitleCell().themed()
        content.text = file.previousFilename.map { "\($0) → \(file.filename)" } ?? file.filename
        content.textProperties.font = MobileStyle.font(16, weight: .semibold, monospaced: true)
        content.textProperties.numberOfLines = 0
        content.textProperties.lineBreakMode = .byCharWrapping
        content.textProperties.adjustsFontForContentSizeCategory = true
        content.secondaryText = summary(of: file)
        content.secondaryTextProperties.font = MobileStyle.secondary
        content.secondaryTextProperties.color = .themeSecondaryLabel
        content.secondaryTextProperties.numberOfLines = 0
        content.secondaryTextProperties.adjustsFontForContentSizeCategory = true
        cell.contentConfiguration = content
        cell.applyThemeBackground()
        cell.accessoryType = .disclosureIndicator
        cell.accessibilityIdentifier = "prDiffFile-\(file.filename)"
        return cell
    }

    private func summary(of file: DiffFileView) -> String {
        var parts = ["+\(file.additions) −\(file.deletions)"]
        switch model.state(of: file.filename) {
        case .viewed: parts.insert("✓ Viewed", at: 0)
        case .dismissed: parts.insert("Changed since viewed", at: 0)
        case .unviewed, nil: break
        }
        if model.onlyWhitespace(file) { parts.append("Only whitespace") }
        let threads = model.threadCount(in: file)
        let pending = model.pendingCount(in: file)
        if threads > 0 { parts.append(threads == 1 ? "1 thread" : "\(threads) threads") }
        if pending > 0 { parts.append(pending == 1 ? "1 pending comment" : "\(pending) pending comments") }
        if file.noPatch { parts.append("No diff: binary or too large") }
        else if file.truncated { parts.append("Diff cut short") }
        return parts.joined(separator: " · ")
    }

    func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) {
        search.resignFirstResponder()
        onSelect?(shown[indexPath.row])
    }

    func tableView(_ tableView: UITableView, viewForFooterInSection section: Int) -> UIView? {
        var notes: [String] = []
        if model.files.isEmpty { notes.append("No files changed in this scope.") }
        else if shown.isEmpty { notes.append("No files match the filter.") }
        if model.diff?.truncated == true {
            notes.append("This diff is incomplete. Open the pull request on GitHub to see the full diff.")
        }
        guard !notes.isEmpty else { return nil }
        let footer = MobileStyle.sectionLabel(notes.joined(separator: "\n"), footer: true)
        footer.accessibilityIdentifier = "prDiffFilesNote"
        return footer
    }

    func tableView(_ tableView: UITableView, heightForFooterInSection section: Int) -> CGFloat {
        let empty = model.files.isEmpty || shown.isEmpty || model.diff?.truncated == true
        return empty ? UITableView.automaticDimension : CGFloat.leastNormalMagnitude
    }
}
