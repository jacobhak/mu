import Foundation

// MARK: depth

/// How much of the transcript is open: groups folded, groups open with their calls folded, or everything open.
enum FoldDepth: Int, CaseIterable {
    case compact, outline, expanded

    var next: FoldDepth { FoldDepth(rawValue: (rawValue + 1) % 3) ?? .compact }

    var title: String {
        switch self {
        case .compact: "Compact"
        case .outline: "Outline"
        case .expanded: "Expanded"
        }
    }

    var liveJobDepth: LiveJobFoldDepth {
        switch self {
        case .compact: .compact
        case .outline: .outline
        case .expanded: .expanded
        }
    }
}

enum Severity: Int, Comparable {
    case ok, warn, error

    static func < (a: Severity, b: Severity) -> Bool { a.rawValue < b.rawValue }
}

extension ToolRun {
    /// The call's human verb, falling back to its tool name.
    var shownLabel: String { label.isEmpty ? name : label }
    /// A hard error or a non-zero exit.
    var isFailure: Bool { status == .failed || warning }
    /// A non-zero exit is a warning; red is for calls that errored.
    var severity: Severity { isFailure ? (status == .failed && !warning ? .error : .warn) : .ok }
}

// MARK: projection

enum GroupKind: Equatable {
    case work, explore, job
}

/// What a group says of itself while folded and open.
struct Heading: Equatable {
    var kind: GroupKind
    var label: String
    var subject: String
    var facts: String
    var severity: Severity
    var running: Bool
    var timing: WorkTiming?

    var summary: String {
        let title = [label, subject].filter { !$0.isEmpty }.joined(separator: " ")
        return facts.isEmpty ? title : "\(title) · \(facts)"
    }
}

/// One visible row of the transcript. Rows of the conversation are the sources; an item shows one or several of
/// them, or a group of them.
struct OutlineItem: Equatable {
    enum Kind: Equatable {
        case group(Heading)
        case liveJobGroup(String, subagents: Bool)
        case liveJob(String, Double?, command: Bool)
        case row
        case thought
    }

    var key: String
    var kind: Kind
    /// Source rows this item shows itself; a group has none.
    var own: [Int]
    /// The rows' values, so a change in them is a change of the item.
    var rows: [Row]
    /// Own rows and everything below them, shown or folded.
    var all: [Int]
    /// Keys of the groups that hold this item, outermost first.
    var ancestors: [String]
    var indent: Int
    /// Foldable items: whether they are open. Plain messages have none.
    var open: Bool?
    var required: Bool
}

struct Outline {
    static let backgroundJobsKey = liveJobsGroupKey(isSubagent: false)
    static let subagentsKey = liveJobsGroupKey(isSubagent: true)

    var items: [OutlineItem] = []
    var index: [String: Int] = [:]
    /// Per source row, the keys to open to show it, outermost first; a fold-away thought ends with its own key.
    var chains: [Int: [String]] = [:]
    /// Per source row, the item that shows it, or the folded item that hides it.
    var owner: [Int: Int] = [:]
    var historyCount = 0

    static func liveJobEntries(_ jobs: [JobDetail]) -> [LiveJobEntry] {
        jobs.map { job in
            LiveJobEntry(name: job.name, isSubagent: job.isSubagent, running: job.state == "running")
        }
    }

    mutating func updateJobs(_ jobs: [JobDetail], depth: FoldDepth, folds: [String: Bool]) {
        for item in items[historyCount...] { index.removeValue(forKey: item.key) }
        items.removeSubrange(historyCount...)
        let entries = Self.liveJobEntries(jobs)
        for planned in planLiveJobs(jobs: entries, depth: depth.liveJobDepth, folds: folds) {
            if planned.isGroup {
                index[planned.key] = items.count
                items.append(OutlineItem(
                    key: planned.key, kind: .liveJobGroup(planned.title, subagents: planned.isSubagent),
                    own: [], rows: [], all: [], ancestors: [], indent: 0, open: planned.open, required: false))
            } else {
                let job = jobs[Int(planned.jobIndex)]
                let ancestors = planned.groupKey.map { [$0] } ?? []
                appendJob(job, key: planned.key, open: planned.open, ancestors: ancestors, command: !planned.isSubagent)
            }
        }
    }

    private mutating func appendJob(_ job: JobDetail, key: String, open: Bool, ancestors: [String], command: Bool) {
        let title = [job.name, job.state.capitalized]
            .filter { !$0.isEmpty }.joined(separator: " · ")
        var text = ""
        if open {
            let tools = job.tools == 0 ? "" : plural(Int(job.tools), "tool", "tools")
            let meta = command ? "" : [job.model, tools].filter { !$0.isEmpty }.joined(separator: " · ")
            let output = job.tail.isEmpty ? job.output : job.tail.joined(separator: "\n")
            let task = job.task.isEmpty ? "" : (command ? "$ \(job.task)" : job.task)
            let parts = task == output ? [meta, output] : [meta, task, output]
            text = parts.filter { !$0.isEmpty }.joined(separator: "\n")
        }
        let row = Row(role: "job", text: text, tool: nil, images: [],
                      startedMs: job.startedMs, durationMs: job.durationMs)
        index[key] = items.count
        items.append(OutlineItem(
            key: key, kind: .liveJob(title, job.cost, command: command), own: [], rows: [row], all: [], ancestors: ancestors,
            indent: ancestors.count, open: open, required: false))
    }
}

private func plural(_ n: Int, _ one: String, _ many: String) -> String { "\(n) \(n == 1 ? one : many)" }

private struct Node {
    enum Kind { case group, row, thought }

    var kind: Kind
    var key: String
    var own: [Int]
    var all: [Int]
    var children: [Node] = []
    var heading: Heading?
    var tool: ToolRun?
    /// A thought that folds into a neighbouring run of calls: Show Thinking is off.
    var folds = false
    var calls = 0
    var failures = 0
    var severity = Severity.ok
    var running = false
    var timing: WorkTiming?
    var current: [String] = []
    var required = false

    var completedJob: String?
    var isWork: Bool { completedJob != nil || (kind == .row && tool?.barrier == false && tool?.rich == nil) }
    var isExplore: Bool { isWork && ["read", "search"].contains(tool?.activity ?? "") }
    var job: String? { tool?.job ?? completedJob }
    var foldsIntoRun: Bool { kind == .thought && folds }

    static func leaf(_ i: Int, _ row: Row, key: String) -> Node {
        var node = Node(kind: .row, key: key, own: [i], all: [i])
        if let run = row.tool {
            node.tool = run
            node.calls = 1
            node.failures = run.isFailure ? 1 : 0
            node.severity = run.severity
            node.running = run.status == .running
            if node.running {
                node.timing = row.workTiming
                node.current = [[run.shownLabel, run.title].filter { !$0.isEmpty }.joined(separator: " ")]
            } else if let live = run.liveJob, let job = run.job, ["command", "delegate"].contains(run.activity) {
                node.running = true
                node.timing = WorkTiming(started: run.liveJobStartedMs, duration: nil)
                node.current = ["\(job) \(live.lowercased())"]
            }
            node.required = run.barrier && run.status == .running
        } else if row.role == "jobTiming" {
            node.completedJob = row.text
        } else if row.role == "error" {
            node.severity = .error
        }
        return node
    }

    static func thought(_ rows: [Int], key: String, folds: Bool) -> Node {
        var node = Node(kind: .thought, key: key, own: rows, all: rows)
        node.folds = folds
        return node
    }

    static func summarize(_ current: [String]) -> String {
        guard let last = current.last else { return "Running" }
        return current.count > 1 ? "\(last) (+\(current.count - 1))" : last
    }

    static func group(_ kind: GroupKind, key: String, label: String, subject: String, children: [Node]) -> Node {
        var node = Node(kind: .group, key: key, own: [], all: children.flatMap(\.all))
        node.children = children
        node.calls = children.reduce(0) { $0 + $1.calls }
        node.failures = children.reduce(0) { $0 + $1.failures }
        node.running = children.contains { $0.running }
        node.timing = children.compactMap(\.timing).last
        node.required = children.contains { $0.required }
        node.current = children.flatMap(\.current)
        let live = kind == .job ? children.first?.tool?.liveJob : nil
        if let live {
            node.running = true
            node.timing = WorkTiming(started: children.first?.tool?.liveJobStartedMs, duration: nil)
            node.current = ["\(subject) \(live.lowercased())"]
        }
        let anyError = children.contains { $0.severity == .error }
        let severity: Severity = switch kind {
        case .job: anyError ? .error : node.failures > 0 ? .warn : .ok
        default:
            node.calls > 0 && node.failures == node.calls && anyError ? .error : node.failures > 0 ? .warn : .ok
        }
        node.severity = severity
        let failure: String? = node.failures == 0 ? nil
            : kind == .job ? "Failed" : "\(node.failures) of \(node.calls) failed"
        let activity = live ?? (node.running ? summarize(node.current) : nil)
        node.heading = Heading(
            kind: kind, label: label, subject: subject,
            facts: [failure, activity].compactMap { $0 }.joined(separator: " · "), severity: severity,
            running: node.running, timing: node.timing)
        return node
    }
}

/// Work groups, explorations and same-job runs from the retained rows, with folds applied.
struct OutlineBuilder {
    let rows: [Row]
    let depth: FoldDepth
    let showThinking: Bool
    let folds: [String: Bool]
    /// Keys of items that must stay on screen, such as selected ones.
    let pinned: Set<String>
    /// Current turn activity (for example "Thinking" or "Compacting") when the agent is busy between tool calls.
    let activeActivity: String?

    private var keys: [String] = []
    private var out = Outline()

    static func build(
        rows: [Row], depth: FoldDepth, showThinking: Bool, folds: [String: Bool], pinned: Set<String> = [],
        activeActivity: String? = nil
    ) -> Outline {
        var builder = OutlineBuilder(
            rows: rows, depth: depth, showThinking: showThinking, folds: folds, pinned: pinned,
            activeActivity: activeActivity)
        return builder.run()
    }

    private init(
        rows: [Row], depth: FoldDepth, showThinking: Bool, folds: [String: Bool], pinned: Set<String>,
        activeActivity: String?
    ) {
        self.rows = rows
        self.depth = depth
        self.showThinking = showThinking
        self.folds = folds
        self.pinned = pinned
        self.activeActivity = activeActivity
    }

    /// Identity that survives streaming and older history arriving above: calls by id, thinking by what precedes
    /// it, other messages by their role, start and how many are alike.
    static func keys(for rows: [Row]) -> [String] {
        var seen: [String: Int] = [:]
        var out: [String] = []
        for (i, row) in rows.enumerated() {
            if let run = row.tool {
                // Providers can reuse a call ID in different turns. Keep the entry identity after expansion.
                if let token = run.deferred ?? run.loadedToken {
                    out.append("history-tool:\(token)")
                } else {
                    out.append("t:\(run.id)")
                }
            } else if row.role == "thinking" {
                if i > 0, rows[i - 1].role == "thinking" { out.append(out[i - 1]) } else {
                    out.append("th:" + (i > 0 ? out[i - 1] : "start"))
                }
            } else {
                let base = messageKeyBase(row)
                let n = seen[base, default: 0]
                seen[base] = n + 1
                out.append("\(base)#\(n)")
            }
        }
        return out
    }

    static func messageKeyBase(_ row: Row) -> String {
        if row.isHistoryTiming, let start = row.startedMs { return "\(row.role):\(start):\(row.text)" }
        return "\(row.role):\(row.text.prefix(24))"
    }

    private mutating func run() -> Outline {
        keys = Self.keys(for: rows)
        var top = runs(leaves())
        if let activeActivity, !activeActivity.isEmpty, var last = top.popLast() {
            if last.kind == .group, !last.running, let heading = last.heading {
                last.running = true
                let facts = [heading.facts.isEmpty ? nil : heading.facts, activeActivity]
                    .compactMap { $0 }.joined(separator: " · ")
                // Thinking folded into the group's end is what the agent is doing now: time it.
                let thought = activeActivity == "Thinking"
                    ? last.children.last.flatMap { $0.foldsIntoRun ? $0.own.last : nil } : nil
                let thinking = thought.flatMap { WorkTiming(started: rows[$0].startedMs, duration: nil) }
                last.heading = Heading(
                    kind: heading.kind, label: heading.label, subject: heading.subject,
                    facts: facts, severity: heading.severity, running: true, timing: thinking ?? heading.timing)
            }
            top.append(last)
        }
        for node in top {
            emit(node, chain: [], indent: 0, visible: true)
        }
        for (i, item) in out.items.enumerated() { out.index[item.key] = i }
        out.historyCount = out.items.count
        return out
    }

    private func redundantTurnTimings() -> Set<Int> {
        // Live turns emit usage first; stored history can place the timing first. Request-only usage isn't a turn summary.
        var unmatched: Int?
        var redundant: Set<Int> = []
        for (i, row) in rows.enumerated() {
            let timing = row.role == "timing" && row.text == "Turn"
            if timing || (row.role == "usage" && row.text.hasSuffix(" this turn")) {
                if let previous = unmatched, rows[previous].role != row.role {
                    redundant.insert(timing ? i : previous)
                    unmatched = nil
                } else {
                    unmatched = i
                }
            } else if !["notice", "jobTiming", "usage"].contains(row.role) {
                unmatched = nil
            }
        }
        return redundant
    }

    private func leaves() -> [Node] {
        let redundant = redundantTurnTimings()
        var nodes: [Node] = []
        var i = 0
        while i < rows.count {
            if redundant.contains(i) {
                i += 1
            } else if rows[i].role == "thinking" {
                let start = i
                while i < rows.count, rows[i].role == "thinking" { i += 1 }
                nodes.append(.thought(Array(start..<i), key: keys[start], folds: !showThinking))
            } else {
                nodes.append(.leaf(i, rows[i], key: keys[i]))
                i += 1
            }
        }
        return nodes
    }

    /// Calls, completed jobs and folded thoughts form a work group.
    private func runs(_ nodes: [Node]) -> [Node] {
        var result: [Node] = []
        var i = 0
        while i < nodes.count {
            let first = nodes[i]
            guard first.isWork || first.foldsIntoRun else {
                result.append(first)
                i += 1
                continue
            }
            var run = [first]
            i += 1
            while i < nodes.count, nodes[i].isWork || nodes[i].foldsIntoRun {
                run.append(nodes[i])
                i += 1
            }
            guard run.contains(where: \.isWork) else {
                result.append(contentsOf: run)
                continue
            }
            let children = specialize(run)
            if children.count == 1 && children[0].completedJob == nil {
                result.append(children[0])
            } else {
                let calls = children.reduce(0) { $0 + $1.calls }
                let label = calls > 0 ? plural(calls, "tool call", "tool calls")
                    : plural(run.compactMap(\.completedJob).count, "job result", "job results")
                result.append(.group(
                    .work, key: "work:\(children[0].key)", label: label, subject: "", children: children))
            }
        }
        return result
    }

    /// Two or more reads and searches in a row are an exploration; two or more calls of one job are that job.
    private func specialize(_ run: [Node]) -> [Node] {
        var result: [Node] = []
        var k = 0
        while k < run.count {
            let first = run[k]
            if first.isExplore, k + 1 < run.count, run[k + 1].isExplore {
                var group = [first]
                k += 1
                while k < run.count, run[k].isExplore {
                    group.append(run[k])
                    k += 1
                }
                result.append(.group(
                    .explore, key: "explore:\(first.key)", label: Self.exploreLabel(group), subject: "",
                    children: group))
            } else if let job = first.job, !job.isEmpty {
                var group = [first]
                k += 1
                while k < run.count, run[k].job == job {
                    group.append(run[k])
                    k += 1
                }
                if group.count == 1 {
                    result.append(first)
                } else {
                    let label = group.contains { $0.tool?.activity == "delegate" } ? "Subagent" : "Job"
                    result.append(.group(
                        .job, key: "job:\(first.key)", label: label, subject: job, children: group))
                }
            } else {
                result.append(first)
                k += 1
            }
        }
        return result
    }

    private static func exploreLabel(_ nodes: [Node]) -> String {
        var reads = 0
        var searches = 0
        var paths = Set<String>()
        var allPaths = true
        for run in nodes.compactMap(\.tool) {
            if run.activity == "read" {
                reads += 1
                allPaths = allPaths && !run.title.isEmpty
                paths.insert(run.title)
            } else if run.activity == "search" {
                searches += 1
            }
        }
        let read = allPaths ? "Read \(plural(paths.count, "file", "files"))" : "Ran \(plural(reads, "read", "reads"))"
        let search = plural(searches, "search", "searches")
        switch (reads, searches) {
        case (0, _): return "Ran \(search)"
        case (_, 0): return read
        default: return "\(read) and ran \(search)"
        }
    }

    // MARK: folding

    private func detailOpen(_ node: Node) -> Bool {
        folds[node.key] ?? (depth == .expanded)
    }

    private func holdsOpenDetail(_ node: Node) -> Bool {
        switch node.kind {
        case .row: node.tool?.detail == true && detailOpen(node)
        case .thought: node.folds && detailOpen(node)
        default: node.children.contains { holdsOpenDetail($0) }
        }
    }

    private func holdsPinned(_ node: Node) -> Bool {
        pinned.contains(node.key) || node.children.contains { holdsPinned($0) }
    }

    private func isOpen(_ node: Node) -> Bool? {
        switch node.kind {
        case .group:
            node.required || (folds[node.key]
                ?? (depth != .compact || node.children.contains { holdsOpenDetail($0) } || holdsPinned(node)))
        case .row:
            node.tool?.detail == true ? node.required || detailOpen(node) : nil
        case .thought:
            node.folds ? detailOpen(node) : nil
        }
    }

    private mutating func emit(_ node: Node, chain: [String], indent: Int, visible: Bool) {
        let open = isOpen(node)
        let own = node.own
        let ownChain = node.kind == .thought && node.folds ? chain + [node.key] : chain
        var at: Int?
        if visible {
            at = out.items.count
            let kind: OutlineItem.Kind = switch node.kind {
            case .group: .group(node.heading ?? Heading(kind: .work, label: "", subject: "", facts: "", severity: .ok, running: false))
            case .row: .row
            case .thought: .thought
            }
            out.items.append(OutlineItem(
                key: node.key, kind: kind, own: own, rows: own.map { rows[$0] }, all: node.all, ancestors: chain,
                indent: indent, open: open, required: node.required))
            for s in own { out.owner[s] = at }
        }
        for s in own { out.chains[s] = ownChain }
        guard node.kind == .group else { return }
        let shown = visible && (open ?? false)
        let below = chain + [node.key]
        for child in node.children {
            emit(child, chain: below, indent: indent + 1, visible: shown)
        }
        if visible, !shown, let at {
            for s in node.all where out.owner[s] == nil { out.owner[s] = at }
        }
    }
}
