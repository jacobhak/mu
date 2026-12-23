import UIKit

let prManagementWire: UInt32 = 49

func makePullRequestsSettings(host: SettingsHost, scope: String, cwd: String?, ask: PrAsk? = nil) -> UIViewController {
    PullRequestsListController(host: host, cwd: cwd, ask: ask)
}

/// A piece of a status line: a symbol and words, so a state never rests on colour alone.
struct PrPart {
    var symbol: String?
    var color: UIColor = .themeSecondaryLabel
    var text: String

    init(_ text: String, symbol: String? = nil, color: UIColor = .themeSecondaryLabel) {
        self.text = text
        self.symbol = symbol
        self.color = color
    }
}

struct PrDecor {
    var symbol: String?
    var color: UIColor = .themeSecondaryLabel
    var lines: [[PrPart]]?
}

func prPlain(_ lines: [[PrPart]]) -> String {
    lines.map { $0.map(\.text).joined(separator: " · ") }.joined(separator: "\n")
}

func prAttributed(_ lines: [[PrPart]], font: UIFont = MobileStyle.summary) -> NSAttributedString {
    let result = NSMutableAttributedString()
    for (index, line) in lines.enumerated() {
        if index > 0 { result.append(NSAttributedString(string: "\n")) }
        for (offset, part) in line.enumerated() {
            if offset > 0 { result.append(NSAttributedString(string: "   ")) }
            if let symbol = part.symbol,
               let image = UIImage(systemName: symbol, withConfiguration: UIImage.SymbolConfiguration(font: font)) {
                result.append(NSAttributedString(attachment: NSTextAttachment(image: image.withTintColor(part.color, renderingMode: .alwaysOriginal))))
                result.append(NSAttributedString(string: " "))
            }
            result.append(NSAttributedString(string: part.text, attributes: [.font: font, .foregroundColor: part.color]))
        }
    }
    return result
}

private let relativeFormatter = RelativeDateTimeFormatter()
private let isoFormatter = ISO8601DateFormatter()

func prRelative(_ iso: String) -> String {
    guard let date = isoFormatter.date(from: iso) else { return iso }
    return relativeFormatter.localizedString(for: date, relativeTo: Date())
}

func prStatusPart(_ status: PrStatus) -> PrPart {
    switch status {
    case .open: PrPart("Open", symbol: "arrow.triangle.pull", color: .themeGreen)
    case .draft: PrPart("Draft", symbol: "circle.dashed")
    case .merged: PrPart("Merged", symbol: "arrow.triangle.merge", color: .themePurple)
    case .closed: PrPart("Closed", symbol: "xmark.circle", color: .themeRed)
    }
}

func prChecksPart(_ checks: PrChecks) -> PrPart {
    switch checks {
    case .failing: PrPart("Checks failing", symbol: "xmark.circle.fill", color: .themeRed)
    case .pending: PrPart("Checks running", symbol: "clock", color: .themeOrange)
    case .passing: PrPart("Checks passing", symbol: "checkmark.circle.fill", color: .themeGreen)
    case .none: PrPart("No checks", symbol: "minus.circle")
    }
}

func prReviewPart(_ review: PrReviewState) -> PrPart {
    switch review {
    case .approved: PrPart("Approved", symbol: "checkmark.seal.fill", color: .themeGreen)
    case .changesRequested: PrPart("Changes requested", symbol: "exclamationmark.bubble.fill", color: .themeRed)
    case .reviewRequired: PrPart("Review required", symbol: "eye", color: .themeOrange)
    case .none: PrPart("No review", symbol: "minus.circle")
    }
}

/// Rows whose symbols and coloured status lines come from `decor`, keyed by row identifier.
class PullRequestFormController: AccountsFormController {
    var decor: [String: PrDecor] = [:]

    override func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        let cell = super.tableView(tableView, cellForRowAt: indexPath)
        guard let id = cell.accessibilityIdentifier, let found = decor[id],
              var content = cell.contentConfiguration as? UIListContentConfiguration else { return cell }
        if let symbol = found.symbol {
            content.image = UIImage(systemName: symbol)
            content.imageProperties.tintColor = found.color
        }
        if let lines = found.lines { content.secondaryAttributedText = prAttributed(lines) }
        cell.contentConfiguration = content
        return cell
    }
}

private struct PullRequestListing {
    var facts: GithubFacts
    var list: PullRequestList?
    var refusal: String?
}

private final class PullRequestsListController: PullRequestFormController, UISearchBarDelegate {
    private enum Source: Int {
        case reviewRequested, mine, repository, search
    }

    private let cwd: String?
    private let ask: PrAsk?
    /// The pages read so far of the feed `loadedKey` names.
    private var listing: PullRequestListing?
    private var loadedKey = ""
    private var generation = 0
    private var refreshing = false
    private var paging = false
    private var pageProblem: String?
    private var source = Source.reviewRequested
    private var query = ""
    private let segments = UISegmentedControl(items: ["Review requested", "Mine"])
    private let searchController = UISearchController(searchResultsController: nil)

    private var feedKey: String { "\(source.rawValue):\(query)" }

    private var feed: PrFeed {
        switch source {
        case .reviewRequested: .reviewRequested
        case .mine: .authored
        case .repository: .repository(repo: nil)
        case .search: .search(query: query)
        }
    }

    init(host: SettingsHost, cwd: String?, ask: PrAsk?) {
        self.cwd = cwd
        self.ask = ask
        super.init(host: host, title: "Pull Requests", identifier: "settingsPullRequestsList")
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        segments.selectedSegmentIndex = 0
        segments.apportionsSegmentWidthsByContent = true
        segments.accessibilityIdentifier = "prFeed"
        segments.translatesAutoresizingMaskIntoConstraints = false
        segments.addAction(UIAction { [weak self] _ in self?.segmentChanged() }, for: .valueChanged)
        let header = UIView(frame: CGRect(x: 0, y: 0, width: 0, height: 52))
        header.directionalLayoutMargins = NSDirectionalEdgeInsets(top: 0, leading: 20, bottom: 0, trailing: 20)
        header.addSubview(segments)
        NSLayoutConstraint.activate([
            segments.leadingAnchor.constraint(equalTo: header.layoutMarginsGuide.leadingAnchor),
            segments.trailingAnchor.constraint(equalTo: header.layoutMarginsGuide.trailingAnchor),
            segments.centerYAnchor.constraint(equalTo: header.centerYAnchor),
        ])
        tableView.tableHeaderView = header

        searchController.searchBar.placeholder = "Search pull requests"
        searchController.searchBar.searchTextField.accessibilityIdentifier = "prSearch"
        searchController.searchBar.autocapitalizationType = .none
        searchController.searchBar.autocorrectionType = .no
        searchController.searchBar.delegate = self
        searchController.obscuresBackgroundDuringPresentation = false
        navigationItem.searchController = searchController
        navigationItem.hidesSearchBarWhenScrolling = false
    }

    private func segmentChanged() {
        guard let chosen = Source(rawValue: segments.selectedSegmentIndex) else { return }
        source = chosen
        query = ""
        searchController.searchBar.text = nil
        render([])
        reload()
    }

    func searchBarSearchButtonClicked(_ searchBar: UISearchBar) {
        let entered = (searchBar.text ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        searchBar.resignFirstResponder()
        guard !entered.isEmpty else { return }
        source = .search
        query = entered
        segments.selectedSegmentIndex = UISegmentedControl.noSegment
        render([])
        reload()
    }

    func searchBarCancelButtonClicked(_ searchBar: UISearchBar) {
        guard source == .search else { return }
        source = .reviewRequested
        query = ""
        segments.selectedSegmentIndex = 0
        render([])
        reload()
    }

    private func updateSegments(hasRepository: Bool) {
        if hasRepository, segments.numberOfSegments == 2 {
            segments.insertSegment(withTitle: "This repository", at: 2, animated: false)
            if source == .repository { segments.selectedSegmentIndex = 2 }
        } else if !hasRepository, segments.numberOfSegments == 3 {
            segments.removeSegment(at: 2, animated: false)
        }
    }

    override func load(done: @escaping (Result<[AccountsFormSection], Error>) -> Void) {
        let (key, cwd, feed) = (feedKey, cwd, feed)
        // A refresh reads as far as was shown, so the reader keeps their place.
        let wanted = loadedKey == key ? listing?.list?.rows.count ?? 0 : 0
        generation += 1
        refreshing = true
        paging = false
        host.load({ channel -> PullRequestListing in
            let facts = try channel.githubStatus(cwd: cwd)
            do {
                var list = try channel.githubPullRequests(feed: feed, cwd: cwd, limit: nil)
                if channel.facts().wire < prManagementWire { list.nextCursor = nil }
                while list.rows.count < wanted, let cursor = list.nextCursor {
                    let next = try channel.githubPullRequests(feed: feed, cwd: cwd, limit: nil, cursor: cursor)
                    Self.append(next, to: &list)
                }
                return PullRequestListing(facts: facts, list: list, refusal: nil)
            } catch {
                if facts.signedIn { throw error }
                return PullRequestListing(facts: facts, list: nil, refusal: accountsMessage(error))
            }
        }, done: { [weak self] result in
            guard let self else { return }
            if key != feedKey {
                load(done: done)
                return
            }
            refreshing = false
            done(result.map { found in
                self.listing = found
                self.loadedKey = key
                self.pageProblem = nil
                return self.contents(found)
            })
        })
    }

    private static func append(_ page: PullRequestList, to list: inout PullRequestList) {
        // A pull request that moved between pages is already listed.
        let seen = Set(list.rows.map { "\($0.repo)#\($0.number)" })
        list.rows += page.rows.filter { !seen.contains("\($0.repo)#\($0.number)") }
        list.nextCursor = page.nextCursor == list.nextCursor ? nil : page.nextCursor
    }

    private func loadMore() {
        guard !refreshing, !paging, loadedKey == feedKey, var found = listing, var list = found.list, let cursor = list.nextCursor else { return }
        paging = true
        pageProblem = nil
        let (cwd, feed, asked) = (cwd, feed, generation)
        DispatchQueue.main.async { [weak self] in
            guard let self, asked == generation else { return }
            render(contents(found))
        }
        host.load({ try $0.githubPullRequests(feed: feed, cwd: cwd, limit: nil, cursor: cursor) }) { [weak self] result in
            guard let self, asked == generation else { return }
            paging = false
            switch result {
            case .success(let next):
                Self.append(next, to: &list)
                found.list = list
                listing = found
            case .failure(let error):
                pageProblem = accountsMessage(error)
            }
            render(contents(found))
        }
    }

    override func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        let cell = super.tableView(tableView, cellForRowAt: indexPath)
        if cell.accessibilityIdentifier == "prLoadingMore" {
            let spinner = UIActivityIndicatorView(style: .medium)
            spinner.startAnimating()
            cell.accessibilityLabel = "Loading more pull requests"
            cell.accessoryView = spinner
        }
        return cell
    }

    override func tableView(_ tableView: UITableView, willDisplay cell: UITableViewCell, forRowAt indexPath: IndexPath) {
        super.tableView(tableView, willDisplay: cell, forRowAt: indexPath)
        guard indexPath.section == 0, pageProblem == nil, indexPath.row >= (listing?.list?.rows.count ?? 0) - 1 else { return }
        loadMore()
    }

    private func contents(_ listing: PullRequestListing) -> [AccountsFormSection] {
        updateSegments(hasRepository: cwd != nil && listing.facts.repo != nil)
        decor = [:]
        guard let list = listing.list else {
            return [AccountsFormSection(title: "GitHub", rows: [
                AccountsFormRow(title: "Not signed in to GitHub", value: listing.refusal ?? "", identifier: "prSignedOut", warning: true),
            ], footer: "The host keeps the token; this app never asks for or holds one.")]
        }
        var rows = list.rows.map { row -> AccountsFormRow in
            let id = "pr-\(row.number)"
            decor[id] = PrDecor(lines: [
                [prStatusPart(row.status), PrPart("\(row.repo)#\(row.number)"), PrPart("Updated \(prRelative(row.updatedAt))")],
                [prChecksPart(row.checks), prReviewPart(row.review)],
            ])
            let value = prPlain(decor[id]?.lines ?? [])
            let (repo, number) = (row.repo, row.number)
            return AccountsFormRow(title: row.title, value: value, identifier: id, kind: .disclosure) { [weak self] in
                guard let self else { return }
                navigationController?.pushViewController(PullRequestDetailController(host: host, repo: repo, number: number, ask: ask), animated: true)
            }
        }
        if paging {
            rows.append(AccountsFormRow(title: "", identifier: "prLoadingMore"))
        } else if let pageProblem {
            rows.append(AccountsFormRow(title: "Retry loading more", value: pageProblem, identifier: "prLoadMoreRetry",
                                        kind: .action) { [weak self] in
                self?.loadMore()
            })
        }
        if rows.isEmpty {
            let none = source == .search ? "Nothing matches “\(query)”" : "No pull requests"
            rows = [AccountsFormRow(title: none, identifier: "prEmpty")]
        }
        var footer: String?
        if source == .repository, let repo = listing.list?.repo ?? listing.facts.repo { footer = repo }
        if cwd != nil, listing.facts.repo == nil {
            footer = "This agent's directory is not a GitHub repository, so there is no list for it."
        }
        return [
            AccountsFormSection(title: sectionTitle, rows: rows, footer: footer),
            AccountsFormSection(title: "GitHub", rows: [
                AccountsFormRow(title: "Signed in to GitHub on the host", value: "The token stays on the host; this app never holds one.", identifier: "prHostStatus"),
            ], footer: nil),
        ]
    }

    private var sectionTitle: String {
        switch source {
        case .reviewRequested: "Review requested"
        case .mine: "Mine"
        case .repository: "This repository"
        case .search: "Search: \(query)"
        }
    }
}
