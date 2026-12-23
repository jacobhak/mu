import UIKit

protocol PullRequestDiffObserver: AnyObject {
    func diffModelDidUpdate()
    func diffModelDidSearch()
}

extension PullRequestDiffObserver {
    func diffModelDidSearch() {}
}

enum PRDiffScopeChoice: Equatable {
    case whole
    case commit(String)
    case sinceReview
}

/// A place in a file by line numbers, which survive a change of layout or of hidden whitespace.
struct PRDiffAnchor {
    let filename: String
    let oldLine: UInt32?
    let newLine: UInt32?
}

struct PRDiffMatch: Equatable {
    let filename: String
    /// Index into the file's shown rows.
    let row: Int
    let occurrence: Int
}

struct PRDiffThreadStop: Equatable {
    let file: Int
    let row: Int
    let thread: String
}

/// One pull request's diff and detail, shared by the file list and every diff screen that shows it.
final class PullRequestDiffModel {
    let host: SettingsHost
    private(set) var detail: PullRequestDetail
    private(set) var diff: PullRequestDiff?
    /// The files as shown: the diff's, less whitespace-only edits when those are hidden.
    private(set) var files: [DiffFileView] = []
    private(set) var scope = PRDiffScopeChoice.whole
    private(set) var canManage = false
    var wrap = true {
        didSet { if wrap != oldValue { notify() } }
    }
    var sideBySide = false {
        didSet { if sideBySide != oldValue { notify() } }
    }
    var hideWhitespace = false {
        didSet { if hideWhitespace != oldValue { refreshFiles() } }
    }

    /// Nil until the host has said; `viewedUnavailable` then says why.
    private(set) var viewed: [String: PrViewedState]?
    private(set) var viewedUnavailable: String?
    /// Viewed files the reader opened again.
    private var opened: Set<String> = []
    private var writingViewed: Set<String> = []

    var findOpen = false
    private(set) var query = ""
    private(set) var matches: [PRDiffMatch] = []
    private(set) var ranges: [String: [Int: [NSRange]]] = [:]
    var currentMatch: Int?
    var anchor: PRDiffAnchor?

    private let observers = NSHashTable<AnyObject>.weakObjects()
    private let worker = DispatchQueue(label: "mu.pr.diff", qos: .userInitiated)
    private var loads = 0
    private var processing = 0
    private var searching = 0
    private var pendingPatch: (diff: PullRequestDiff, scope: PRDiffScopeChoice)?

    init(host: SettingsHost, detail: PullRequestDetail) {
        self.host = host
        self.detail = detail
    }

    func add(_ observer: PullRequestDiffObserver) { observers.add(observer) }

    func index(of filename: String?) -> Int? {
        guard let filename else { return nil }
        return files.firstIndex { $0.filename == filename }
    }

    func threadCount(in file: DiffFileView) -> Int { detail.threads.filter { $0.path == file.filename }.count }

    func pendingCount(in file: DiffFileView) -> Int { pending(in: file.filename).count }

    /// Pending comments are anchored to the whole diff.
    func pending(in filename: String) -> [PrPendingComment] {
        scope == .whole ? detail.pending.filter { $0.path == filename } : []
    }

    /// Why a line cannot be commented on, or nil when it can.
    var commentRefusal: String? {
        scope == .whole ? nil : "Comments need the whole pull request: GitHub anchors them to its diff."
    }

    // MARK: Loading

    private static func apiScope(_ scope: PRDiffScopeChoice, _ detail: PullRequestDetail) -> PrDiffScope? {
        switch scope {
        case .whole: nil
        case .commit(let sha): .commit(sha: sha)
        case .sinceReview: detail.lastReviewCommit.map { .compare(base: $0, head: detail.summary.headSha) }
        }
    }

    /// Reads the detail and the diff again; a refused write against an old head is cured by this.
    func reload(done: @escaping (Result<Void, Error>) -> Void) {
        let (repo, number, scope) = (detail.summary.repo, detail.summary.number, scope)
        loads += 1
        let load = loads
        host.load({ channel in
            let detail = try channel.githubPullRequest(repo: repo, number: number)
            let diff = try channel.githubPullRequestDiff(repo: repo, number: number, scope: Self.apiScope(scope, detail))
            return (detail, diff, channel.facts().wire >= 49)
        }) { [weak self] result in
            guard let self, load == loads else { return }
            switch result {
            case .success(let (detail, diff, canManage)):
                self.detail = detail
                self.canManage = canManage
                pendingPatch = (diff, scope)
                refreshFiles()
                if canManage { loadViewed() }
                done(.success(()))
            case .failure(let error): done(.failure(error))
            }
        }
    }

    /// The scope changes only once its diff arrived, so a refusal leaves the reader where they were.
    func show(_ next: PRDiffScopeChoice, done: @escaping (Result<Void, Error>) -> Void) {
        guard next != scope else { return }
        let (repo, number, api) = (detail.summary.repo, detail.summary.number, Self.apiScope(next, detail))
        loads += 1
        let load = loads
        host.load({ try $0.githubPullRequestDiff(repo: repo, number: number, scope: api) }) { [weak self] result in
            guard let self, load == loads else { return }
            switch result {
            case .success(let diff):
                pendingPatch = (diff, next)
                refreshFiles()
                done(.success(()))
            case .failure(let error): done(.failure(error))
            }
        }
    }

    private func refreshFiles() {
        processing += 1
        let patch = pendingPatch ?? diff.map { (diff: $0, scope: scope) }
        guard let patch else { return }
        let (run, source, hide) = (processing, patch.diff.files, hideWhitespace)
        let publish: ([DiffFileView]) -> Void = { [weak self] shown in
            guard let self, run == processing else { return }
            pendingPatch = nil
            diff = patch.diff
            scope = patch.scope
            files = shown
            matches = []
            ranges = [:]
            currentMatch = nil
            notify()
            if !query.isEmpty { search(query) }
        }
        guard hide else { return publish(source) }
        worker.async {
            let shown = source.map { file in
                var file = file
                file.rows = githubDiffHideWhitespace(rows: file.rows)
                return file
            }
            DispatchQueue.main.async { publish(shown) }
        }
    }

    /// Whether hiding whitespace left a file that had changes without any.
    func onlyWhitespace(_ file: DiffFileView) -> Bool {
        hideWhitespace && (file.additions > 0 || file.deletions > 0) && !file.noPatch && !file.truncated
            && !file.rows.contains { $0.kind == .added || $0.kind == .removed }
    }

    // MARK: Viewed marks

    private func loadViewed() {
        let (repo, number) = (detail.summary.repo, detail.summary.number)
        host.load({ try $0.githubViewedFiles(repo: repo, number: number) }) { [weak self] result in
            guard let self else { return }
            switch result {
            case .success(let states):
                var received = Dictionary(states.map { ($0.path, $0.state) }, uniquingKeysWith: { _, last in last })
                for path in writingViewed { received[path] = viewed?[path] }
                viewed = received
                viewedUnavailable = nil
            case .failure(let error):
                viewedUnavailable = accountsMessage(error)
            }
            notify()
        }
    }

    /// The marks are about the whole pull request's files.
    var viewedShown: Bool { scope == .whole && viewed != nil }

    var viewedProgress: String? {
        guard viewedShown, !files.isEmpty else { return nil }
        let count = files.filter { viewed?[$0.filename] == .viewed }.count
        return "\(count) of \(files.count) viewed"
    }

    func state(of filename: String) -> PrViewedState? { viewedShown ? viewed?[filename] : nil }

    func savingViewed(_ filename: String) -> Bool { writingViewed.contains(filename) }

    func isCollapsed(_ filename: String) -> Bool { state(of: filename) == .viewed && !opened.contains(filename) }

    func open(_ filename: String) {
        guard isCollapsed(filename) else { return }
        opened.insert(filename)
        notify()
    }

    /// A private mark that is as easily undone: shown at once, and put back if the host refuses it.
    func setViewed(_ filename: String, _ on: Bool, failed: @escaping (Error) -> Void) {
        guard writingViewed.insert(filename).inserted else { return }
        let before = viewed?[filename]
        let next: PrViewedState = on ? .viewed : .unviewed
        viewed?[filename] = next
        let wasOpen = opened.remove(filename) != nil
        notify()
        let (repo, number) = (detail.summary.repo, detail.summary.number)
        host.load({
            try $0.githubWrite(repo: repo, number: number, headSha: nil, write: .setViewed(path: filename, viewed: on), confirm: true)
        }) { [weak self] result in
            guard let self else { return }
            writingViewed.remove(filename)
            let result: Result<Void, Error> = result.flatMap { reply in
                reply.done ? .success(()) : .failure(AccountsMessage(text: reply.summary))
            }
            switch result {
            case .success: notify()
            case .failure(let error):
                viewed?[filename] = before
                if wasOpen { opened.insert(filename) }
                notify()
                failed(error)
            }
        }
    }

    // MARK: Find

    func search(_ text: String) {
        query = text
        searching += 1
        let (run, files) = (searching, files)
        if text.isEmpty {
            matches = []
            ranges = [:]
            currentMatch = nil
            notifySearch()
            return
        }
        worker.async { [weak self] in
            var found: [PRDiffMatch] = []
            var ranges: [String: [Int: [NSRange]]] = [:]
            for file in files {
                for (row, line) in file.rows.enumerated() where line.kind != .hunk && line.kind != .note {
                    let marks = FindMark.ranges(of: text, in: line.text)
                    guard !marks.isEmpty else { continue }
                    ranges[file.filename, default: [:]][row] = marks
                    found += marks.indices.map { PRDiffMatch(filename: file.filename, row: row, occurrence: $0) }
                }
            }
            DispatchQueue.main.async {
                guard let self, run == self.searching else { return }
                self.matches = found
                self.ranges = ranges
                self.currentMatch = nil
                self.notifySearch()
            }
        }
    }

    func closeFind() {
        findOpen = false
        search("")
    }

    // MARK: Threads

    /// Every thread of the shown files, in the order the diffs show them.
    var threadStops: [PRDiffThreadStop] {
        files.enumerated().flatMap { index, file in
            detail.threads.filter { $0.path == file.filename }
                .map { thread in
                    let row = thread.line.flatMap { line in
                        file.rows.firstIndex { (thread.side == .left ? $0.oldLine : $0.newLine) == line }
                    }
                    return PRDiffThreadStop(file: index, row: row ?? file.rows.count, thread: thread.id)
                }
                .sorted { $0.row < $1.row }
        }
    }

    private func notifySearch() {
        for case let observer as PullRequestDiffObserver in observers.allObjects { observer.diffModelDidSearch() }
    }

    private func notify() {
        for case let observer as PullRequestDiffObserver in observers.allObjects { observer.diffModelDidUpdate() }
    }
}
