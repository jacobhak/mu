import UIKit

final class SessionArchiveViewController: ThemedTableViewController, UISearchResultsUpdating {
    private var query: String
    private let loadRecent: (@escaping (Result<Overview, Error>) -> Void) -> Void
    private let onOpen: (Agent) -> Void
    private var rows: [EndedSession] = []
    private var cursor: String?
    private var legacy: Overview?
    private let relative = RelativeDateTimeFormatter()
    private var generation = 0
    private var pending: DispatchWorkItem?
    private var wantsFirstPage = false
    private var inFlight = false
    private var failure: String?
    private var resuming: String?
    /// Set on hosts with lifecycle state: choosing a session reads it without starting an agent.
    var read: ((EndedSession) -> Void)?

    init(query: String, loadRecent: @escaping (@escaping (Result<Overview, Error>) -> Void) -> Void,
         onOpen: @escaping (Agent) -> Void) {
        self.query = query
        self.loadRecent = loadRecent
        self.onOpen = onOpen
        super.init(style: .insetGrouped)
        title = "Session Archive"
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        tableView.accessibilityIdentifier = "sessionArchive"
        tableView.register(UITableViewCell.self, forCellReuseIdentifier: "archiveRow")
        tableView.rowHeight = UITableView.automaticDimension
        tableView.estimatedRowHeight = 64
        tableView.keyboardDismissMode = .onDrag
        relative.unitsStyle = .abbreviated
        definesPresentationContext = true
        navigationItem.largeTitleDisplayMode = .never
        let close = UIBarButtonItem(systemItem: .close, primaryAction: UIAction { [weak self] _ in
            self?.navigationController?.presentingViewController?.dismiss(animated: true)
        })
        close.accessibilityIdentifier = "closeSessionArchive"
        navigationItem.leftBarButtonItem = close
        let search = UISearchController(searchResultsController: nil)
        search.obscuresBackgroundDuringPresentation = false
        search.searchBar.placeholder = "Search the archive"
        search.searchBar.text = query
        search.searchBar.searchTextField.accessibilityIdentifier = "searchSessionArchive"
        search.searchBar.autocapitalizationType = .none
        search.searchBar.autocorrectionType = .no
        search.searchResultsUpdater = self
        navigationItem.searchController = search
        navigationItem.hidesSearchBarWhenScrolling = false
        load(after: nil)
    }

    func updateSearchResults(for searchController: UISearchController) {
        let text = (searchController.searchBar.text ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        guard resuming == nil, text != query else { return }
        query = text
        generation += 1
        cursor = nil
        failure = nil
        pending?.cancel()
        wantsFirstPage = false
        if let legacy {
            showRecent(legacy)
            return
        }
        rows = []
        let search = DispatchWorkItem { [weak self] in
            guard let self else { return }
            self.pending = nil
            self.wantsFirstPage = true
            self.loadFirstPageIfReady()
        }
        pending = search
        DispatchQueue.main.asyncAfter(deadline: .now() + .milliseconds(250), execute: search)
        render()
    }

    private func loadFirstPageIfReady() {
        guard wantsFirstPage, !inFlight else { return }
        wantsFirstPage = false
        load(after: nil)
    }

    private func load(after token: String?) {
        let mine = generation
        let text = query
        inFlight = true
        failure = nil
        render()
        AppModel.shared.call({ try $0.sessionArchive(query: text, cursor: token) }) { [weak self] result in
            guard let self else { return }
            if case .success(nil) = result {
                self.readRecent()
                return
            }
            self.inFlight = false
            guard mine == self.generation else {
                self.loadFirstPageIfReady()
                return
            }
            switch result {
            case .success(let page?):
                var seen = Set(self.rows.map(\.path))
                self.rows.append(contentsOf: page.rows.filter { seen.insert($0.path).inserted })
                self.cursor = page.nextCursor
            case .success(nil): break
            case .failure(let error): self.failure = inspectionMessage(error)
            }
            self.render()
        }
    }

    private func readRecent() {
        loadRecent { [weak self] result in
            guard let self else { return }
            self.inFlight = false
            self.pending?.cancel()
            self.pending = nil
            self.wantsFirstPage = false
            switch result {
            case .success(let overview):
                self.legacy = overview
                self.showRecent(overview)
            case .failure(let error):
                self.failure = inspectionMessage(error)
                self.render()
            }
        }
    }

    private func showRecent(_ overview: Overview) {
        rows = searchOverview(overview: overview, query: query).ended
        render()
    }

    private var recentOnly: String? {
        legacy.map { (["This host only offers recent sessions. Update mu to search the full archive."] + $0.warnings)
            .joined(separator: "\n") }
    }

    private func render() {
        if rows.isEmpty {
            if let failure {
                var content = UIContentUnavailableConfiguration.empty()
                content.text = "Cannot load sessions"
                content.secondaryText = failure
                content.button = .bordered()
                content.button.title = "Retry"
                content.buttonProperties.primaryAction = UIAction { [weak self] _ in self?.load(after: nil) }
                contentUnavailableConfiguration = content
            } else if inFlight || pending != nil || wantsFirstPage {
                var content = UIContentUnavailableConfiguration.loading()
                content.text = "Searching sessions"
                contentUnavailableConfiguration = content
            } else {
                var content = UIContentUnavailableConfiguration.empty()
                content.text = query.isEmpty ? "No saved sessions" : "No matching sessions"
                content.secondaryText = recentOnly
                contentUnavailableConfiguration = content
            }
        } else {
            contentUnavailableConfiguration = nil
        }
        tableView.reloadData()
    }

    override func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int {
        rows.count + (cursor == nil ? 0 : 1)
    }

    override func tableView(_ tableView: UITableView, titleForHeaderInSection section: Int) -> String? {
        rows.isEmpty ? nil : recentOnly
    }

    override func tableView(_ tableView: UITableView, titleForFooterInSection section: Int) -> String? {
        rows.isEmpty ? nil : failure
    }

    override func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        let cell = tableView.dequeueReusableCell(withIdentifier: "archiveRow", for: indexPath)
        var content = cell.defaultContentConfiguration().themed()
        content.textProperties.font = MobileStyle.heading
        content.secondaryTextProperties.font = MobileStyle.secondary
        let progress: String?
        if indexPath.row == rows.count {
            content.text = failure == nil ? "Load More Sessions" : "Retry Loading More"
            cell.accessibilityIdentifier = "loadMoreArchiveSessions"
            progress = inFlight ? "Loading more sessions" : nil
        } else {
            let row = rows[indexPath.row]
            content.text = row.listTitle
            content.secondaryText = row.cwd
            if row.modified > 0 {
                let date = Date(timeIntervalSince1970: TimeInterval(row.modified))
                content.secondaryText?.append(" · \(relative.localizedString(for: date, relativeTo: Date()))")
            }
            cell.accessibilityIdentifier = "archive-\(row.id)"
            progress = resuming == row.path ? "Opening session" : nil
        }
        cell.contentConfiguration = content
        cell.isAccessibilityElement = true
        cell.accessibilityLabel = [content.text, content.secondaryText].compactMap { $0 }.joined(separator: ", ")
        cell.accessibilityValue = progress
        cell.selectionStyle = progress == nil ? .default : .none
        if progress != nil {
            let spinner = UIActivityIndicatorView(style: .medium)
            spinner.startAnimating()
            cell.accessoryView = spinner
        } else {
            cell.accessoryView = nil
        }
        return cell
    }

    override func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) {
        tableView.deselectRow(at: indexPath, animated: true)
        guard resuming == nil else { return }
        if indexPath.row == rows.count {
            if let cursor, !inFlight { load(after: cursor) }
            return
        }
        let row = rows[indexPath.row]
        if let read {
            navigationItem.searchController?.searchBar.resignFirstResponder()
            navigationController?.presentingViewController?.dismiss(animated: true) { read(row) }
            return
        }
        resuming = row.path
        navigationItem.searchController?.searchBar.resignFirstResponder()
        navigationItem.searchController?.searchBar.isUserInteractionEnabled = false
        navigationItem.leftBarButtonItem?.isEnabled = false
        navigationController?.isModalInPresentation = true
        render()
        Lifecycle.resume(row) { [weak self] result in
            guard let self else { return }
            switch result {
            case .success(let agent):
                self.navigationController?.presentingViewController?.dismiss(animated: true) { [onOpen = self.onOpen] in
                    onOpen(Agent(id: agent.id, title: row.title, cwd: agent.cwd))
                }
            case .failure(let error):
                self.resuming = nil
                self.navigationController?.isModalInPresentation = false
                self.navigationItem.leftBarButtonItem?.isEnabled = true
                self.navigationItem.searchController?.searchBar.isUserInteractionEnabled = true
                self.render()
                presentError(error, from: self, title: "Could not open session")
            }
        }
    }
}
