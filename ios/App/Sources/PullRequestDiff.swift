import UIKit

protocol PullRequestDiffObserver: AnyObject {
    func diffModelDidUpdate()
}

/// One pull request's diff and detail, shared by the file list and every diff screen that shows it.
final class PullRequestDiffModel {
    let host: SettingsHost
    private(set) var detail: PullRequestDetail
    private(set) var diff: PullRequestDiff?
    var wrap = true {
        didSet { if wrap != oldValue { notify() } }
    }
    private let observers = NSHashTable<AnyObject>.weakObjects()

    init(host: SettingsHost, detail: PullRequestDetail) {
        self.host = host
        self.detail = detail
    }

    var files: [DiffFileView] { diff?.files ?? [] }

    func add(_ observer: PullRequestDiffObserver) { observers.add(observer) }

    func index(of filename: String?) -> Int? {
        guard let filename else { return nil }
        return files.firstIndex { $0.filename == filename }
    }

    func threadCount(in file: DiffFileView) -> Int { detail.threads.filter { $0.path == file.filename }.count }

    func pendingCount(in file: DiffFileView) -> Int { detail.pending.filter { $0.path == file.filename }.count }

    /// Reads the detail and the diff again; a refused write against an old head is cured by this.
    func reload(done: @escaping (Result<Void, Error>) -> Void) {
        let (repo, number) = (detail.summary.repo, detail.summary.number)
        host.load({ channel in
            (try channel.githubPullRequest(repo: repo, number: number),
             try channel.githubPullRequestDiff(repo: repo, number: number))
        }) { [weak self] result in
            switch result {
            case .success(let (detail, diff)):
                self?.detail = detail
                self?.diff = diff
                self?.notify()
                done(.success(()))
            case .failure(let error): done(.failure(error))
            }
        }
    }

    private func notify() {
        for case let observer as PullRequestDiffObserver in observers.allObjects { observer.diffModelDidUpdate() }
    }
}

/// Files changed: a file list, with the chosen file's diff beside it on a wide screen and pushed on a narrow one.
final class PullRequestDiffViewController: UIViewController {
    private let model: PullRequestDiffModel
    private let startFilename: String?
    private let files: PullRequestDiffFilesController
    private let spinner = UIActivityIndicatorView(style: .large)
    private let failure = UILabel()
    private let retry = UIButton(type: .system)
    private let divider = UIView()
    private var pane: PullRequestFileDiffController?
    private var loaded = false
    private var split = false
    private var selected: Int?

    init(host: SettingsHost, detail: PullRequestDetail, filename: String?) {
        model = PullRequestDiffModel(host: host, detail: detail)
        startFilename = filename
        files = PullRequestDiffFilesController(model: model)
        super.init(nibName: nil, bundle: nil)
        title = "Files changed"
        files.onSelect = { [weak self] index in self?.open(index) }
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .systemBackground
        view.accessibilityIdentifier = "prDiff"
        spinner.translatesAutoresizingMaskIntoConstraints = false
        spinner.hidesWhenStopped = true
        spinner.accessibilityIdentifier = "prDiffLoading"
        failure.font = MobileStyle.body
        failure.adjustsFontForContentSizeCategory = true
        failure.textColor = .secondaryLabel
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
        divider.backgroundColor = .separator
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
            let width = min(360, (bounds.width * 0.4).rounded())
            files.view.frame = CGRect(x: 0, y: 0, width: width, height: bounds.height)
            divider.frame = CGRect(x: width, y: 0, width: 1 / max(1, traitCollection.displayScale), height: bounds.height)
            pane?.view.frame = CGRect(x: width + divider.frame.width, y: 0, width: bounds.width - width - divider.frame.width, height: bounds.height)
        } else {
            files.view.frame = bounds
        }
    }

    private func updateLayoutMode() {
        let wide = traitCollection.horizontalSizeClass == .regular && view.bounds.width >= 700
        guard wide != split else { return }
        split = wide
        divider.isHidden = !wide
        if wide {
            if navigationController?.topViewController !== self {
                navigationController?.popToViewController(self, animated: false)
            }
            let pane = PullRequestFileDiffController(model: model, index: selected ?? 0)
            pane.onIndexChange = { [weak self] index in self?.select(index) }
            self.pane = pane
            addChild(pane)
            view.insertSubview(pane.view, belowSubview: divider)
            pane.didMove(toParent: self)
            if selected == nil, !model.files.isEmpty { select(0) }
        } else if let pane {
            pane.willMove(toParent: nil)
            pane.view.removeFromSuperview()
            pane.removeFromParent()
            self.pane = nil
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

    func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        let file = model.files[shown[indexPath.row]]
        let cell = tableView.dequeueReusableCell(withIdentifier: "file", for: indexPath)
        var content = UIListContentConfiguration.subtitleCell()
        content.text = file.previousFilename.map { "\($0) → \(file.filename)" } ?? file.filename
        content.textProperties.font = MobileStyle.font(16, weight: .semibold, monospaced: true)
        content.textProperties.numberOfLines = 0
        content.textProperties.lineBreakMode = .byCharWrapping
        content.textProperties.adjustsFontForContentSizeCategory = true
        content.secondaryText = summary(of: file)
        content.secondaryTextProperties.font = MobileStyle.secondary
        content.secondaryTextProperties.color = .secondaryLabel
        content.secondaryTextProperties.numberOfLines = 0
        content.secondaryTextProperties.adjustsFontForContentSizeCategory = true
        cell.contentConfiguration = content
        cell.accessoryType = .disclosureIndicator
        cell.accessibilityIdentifier = "prDiffFile-\(file.filename)"
        return cell
    }

    private func summary(of file: DiffFileView) -> String {
        var parts = ["+\(file.additions) −\(file.deletions)"]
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
        if model.files.isEmpty { notes.append("This pull request changes no files.") }
        else if shown.isEmpty { notes.append("No files match the filter.") }
        if model.diff?.truncated == true {
            notes.append("This pull request has more files than were loaded. Open it on GitHub to see the rest.")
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
