import UIKit

func makePullRequestsSettings(host: SettingsHost, scope: String, cwd: String?) -> UIViewController {
    PullRequestsListController(host: host, cwd: cwd)
}

/// A piece of a status line: a symbol and words, so a state never rests on colour alone.
struct PrPart {
    var symbol: String?
    var color: UIColor = .secondaryLabel
    var text: String

    init(_ text: String, symbol: String? = nil, color: UIColor = .secondaryLabel) {
        self.text = text
        self.symbol = symbol
        self.color = color
    }
}

struct PrDecor {
    var symbol: String?
    var color: UIColor = .secondaryLabel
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
    case .open: PrPart("Open", symbol: "arrow.triangle.pull", color: .systemGreen)
    case .draft: PrPart("Draft", symbol: "circle.dashed")
    case .merged: PrPart("Merged", symbol: "arrow.triangle.merge", color: .systemPurple)
    case .closed: PrPart("Closed", symbol: "xmark.circle", color: .systemRed)
    }
}

func prChecksPart(_ checks: PrChecks) -> PrPart {
    switch checks {
    case .failing: PrPart("Checks failing", symbol: "xmark.circle.fill", color: .systemRed)
    case .pending: PrPart("Checks running", symbol: "clock", color: .systemOrange)
    case .passing: PrPart("Checks passing", symbol: "checkmark.circle.fill", color: .systemGreen)
    case .none: PrPart("No checks", symbol: "minus.circle")
    }
}

func prReviewPart(_ review: PrReviewState) -> PrPart {
    switch review {
    case .approved: PrPart("Approved", symbol: "checkmark.seal.fill", color: .systemGreen)
    case .changesRequested: PrPart("Changes requested", symbol: "exclamationmark.bubble.fill", color: .systemRed)
    case .reviewRequired: PrPart("Review required", symbol: "eye", color: .systemOrange)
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
    private var source = Source.reviewRequested
    private var query = ""
    private let segments = UISegmentedControl(items: ["Review requested", "Mine"])
    private let searchController = UISearchController(searchResultsController: nil)

    private var feedKey: String { "\(source.rawValue):\(query)" }

    init(host: SettingsHost, cwd: String?) {
        self.cwd = cwd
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
        let (key, cwd) = (feedKey, cwd)
        let feed: PrFeed
        switch source {
        case .reviewRequested: feed = .reviewRequested
        case .mine: feed = .authored
        case .repository: feed = .repository(repo: nil)
        case .search: feed = .search(query: query)
        }
        host.load({ channel -> PullRequestListing in
            let facts = try channel.githubStatus(cwd: cwd)
            do {
                return PullRequestListing(facts: facts, list: try channel.githubPullRequests(feed: feed, cwd: cwd, limit: nil), refusal: nil)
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
            done(result.map { self.contents($0) })
        })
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
                navigationController?.pushViewController(PullRequestDetailController(host: host, repo: repo, number: number), animated: true)
            }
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
