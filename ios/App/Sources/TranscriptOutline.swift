import Foundation

// MARK: depth

/// How much of the transcript is open: groups folded, groups open with their calls folded, or everything open.
enum FoldDepth: Int {
    case compact, outline, expanded

    var next: FoldDepth { FoldDepth(rawValue: (rawValue + 1) % 3) ?? .compact }

    var title: String {
        switch self {
        case .compact: "Compact"
        case .outline: "Outline"
        case .expanded: "Expanded"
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
    case turn, work, explore, job
}

/// What a group or turn says of itself while folded and open.
struct Heading: Equatable {
    var kind: GroupKind
    var label: String
    var subject: String
    var facts: String
    var severity: Severity
    var running: Bool

    var summary: String {
        let title = [label, subject].filter { !$0.isEmpty }.joined(separator: " ")
        return facts.isEmpty ? title : "\(title) · \(facts)"
    }
}

/// One visible row of the transcript. Rows of the conversation are the sources; an item shows one or several of
/// them, or a group of them.
struct OutlineItem: Equatable {
    enum Kind: Equatable {
        case turn(Heading)
        case group(Heading)
        case liveJob(String)
        case row
        case thought
    }

    var key: String
    var kind: Kind
    /// Source rows this item shows itself; a group has none, a turn has its prompt.
    var own: [Int]
    /// The rows' values, so a change in them is a change of the item.
    var rows: [Row]
    /// Own rows and everything below them, shown or folded.
    var all: [Int]
    /// Keys of the turn and groups that hold this item, outermost first.
    var ancestors: [String]
    var indent: Int
    /// Foldable items: whether they are open. Plain messages have none.
    var open: Bool?
    var required: Bool
}

struct Outline {
    var items: [OutlineItem] = []
    var index: [String: Int] = [:]
    /// Per source row, the keys to open to show it, outermost first; a fold-away thought ends with its own key.
    var chains: [Int: [String]] = [:]
    /// Per source row, the item that shows it, or the folded item that hides it.
    var owner: [Int: Int] = [:]

    // Live cards follow the history, never becoming descendants of the last prompt.
    mutating func appendJobs(_ jobs: [JobDetail], depth: FoldDepth, folds: [String: Bool]) {
        for job in jobs {
            let key = "live:\(job.started):\(job.name)"
            let bash = job.kind == "bash"
            let title = [job.name, job.state.capitalized, job.model, job.tools == 0 ? "" : "\(job.tools) tools"]
                .filter { !$0.isEmpty }.joined(separator: " · ")
            let open = folds[key] ?? (depth == .expanded)
            let tail = job.tail.suffix(open ? job.tail.count : 3)
            let summary = bash && !job.task.isEmpty ? "$ \(job.task)" : job.progress
            let output = tail.isEmpty ? job.output : tail.joined(separator: "\n")
            let text = [summary, output].filter { !$0.isEmpty }.joined(separator: "\n")
            let row = Row(role: "job", text: text.isEmpty ? title : text, tool: nil, images: [])
            index[key] = items.count
            items.append(OutlineItem(
                key: key, kind: .liveJob(title), own: [], rows: [row], all: [], ancestors: [],
                indent: 0, open: job.tail.count > 3 || text.count > 120 ? open : nil, required: false))
        }
    }
}

private func plural(_ n: Int, _ one: String, _ many: String) -> String { "\(n) \(n == 1 ? one : many)" }

private func firstLine(_ text: String) -> String {
    text.split(whereSeparator: \.isNewline).first.map { $0.trimmingCharacters(in: .whitespaces) } ?? ""
}

private struct Node {
    enum Kind { case turn, group, row, thought }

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
    var current: [String] = []
    var required = false

    var isWork: Bool { kind == .row && tool != nil && tool?.barrier == false }
    var isExplore: Bool { isWork && ["read", "search"].contains(tool?.activity ?? "") }
    var job: String? { tool?.job }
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
                node.current = [[run.shownLabel, run.title].filter { !$0.isEmpty }.joined(separator: " ")]
            } else if let live = run.liveJob, let job = run.job, ["command", "delegate"].contains(run.activity) {
                node.running = true
                node.current = ["\(job) \(live.lowercased())"]
            }
            node.required = run.barrier && run.status == .running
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
        node.required = children.contains { $0.required }
        node.current = children.flatMap(\.current)
        let live = kind == .job ? children.first?.tool?.liveJob : nil
        if let live {
            node.running = true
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
            running: node.running)
        return node
    }

    static func turn(prompt: Int, row: Row, key: String, children: [Node]) -> Node {
        var node = Node(kind: .turn, key: key, own: [prompt], all: [prompt] + children.flatMap(\.all))
        node.children = children
        node.calls = children.reduce(0) { $0 + $1.calls }
        node.failures = children.reduce(0) { $0 + $1.failures }
        node.running = children.contains { $0.running }
        node.required = children.contains { $0.required }
        node.current = children.flatMap(\.current)
        let errored = children.contains { $0.kind == .row && $0.tool == nil && $0.severity == .error }
        node.severity = errored ? .error : node.failures > 0 ? .warn : .ok
        let shown = node.all.count - 1
        let size = node.calls > 0 ? plural(node.calls, "tool call", "tool calls")
            : shown > 0 ? plural(shown, "message", "messages") : ""
        let failure = node.failures > 0 ? "\(node.failures) of \(node.calls) failed" : nil
        let activity: String? = node.running ? summarize(node.current) : nil
        let title = firstLine(row.text)
        node.heading = Heading(
            kind: .turn, label: title.isEmpty ? "Prompt" : title, subject: "",
            facts: [size.isEmpty ? nil : size, failure, activity].compactMap { $0 }.joined(separator: " · "),
            severity: node.severity, running: node.running)
        return node
    }
}

/// Turns, work groups, explorations and same-job runs from the retained rows, with folds applied.
struct OutlineBuilder {
    let rows: [Row]
    let depth: FoldDepth
    let showThinking: Bool
    let folds: [String: Bool]
    /// Keys of items that must stay on screen, such as selected ones.
    let pinned: Set<String>

    private var keys: [String] = []
    private var out = Outline()

    static func build(
        rows: [Row], depth: FoldDepth, showThinking: Bool, folds: [String: Bool], pinned: Set<String> = []
    ) -> Outline {
        var builder = OutlineBuilder(
            rows: rows, depth: depth, showThinking: showThinking, folds: folds, pinned: pinned)
        return builder.run()
    }

    private init(rows: [Row], depth: FoldDepth, showThinking: Bool, folds: [String: Bool], pinned: Set<String>) {
        self.rows = rows
        self.depth = depth
        self.showThinking = showThinking
        self.folds = folds
        self.pinned = pinned
    }

    /// Identity that survives streaming and older history arriving above: calls by id, thinking by what precedes
    /// it, other messages by their role, start and how many are alike.
    static func keys(for rows: [Row]) -> [String] {
        var seen: [String: Int] = [:]
        var out: [String] = []
        for (i, row) in rows.enumerated() {
            if let run = row.tool {
                out.append("t:\(run.id)")
            } else if row.role == "thinking" {
                if i > 0, rows[i - 1].role == "thinking" { out.append(out[i - 1]) } else {
                    out.append("th:" + (i > 0 ? out[i - 1] : "start"))
                }
            } else {
                let base = "\(row.role):\(row.text.prefix(24))"
                let n = seen[base, default: 0]
                seen[base] = n + 1
                out.append("\(base)#\(n)")
            }
        }
        return out
    }

    private mutating func run() -> Outline {
        keys = Self.keys(for: rows)
        var sections: [(prompt: Int?, body: [Int])] = []
        for i in rows.indices {
            if rows[i].role == "user" {
                sections.append((i, []))
            } else if sections.isEmpty || rows[i].role == "woken" {
                sections.append((nil, [i]))
            } else {
                sections[sections.count - 1].body.append(i)
            }
        }
        for section in sections {
            let children = runs(leaves(section.body))
            if let prompt = section.prompt {
                emit(.turn(prompt: prompt, row: rows[prompt], key: "turn:\(keys[prompt])", children: children),
                     chain: [], indent: 0, visible: true)
            } else {
                for node in children { emit(node, chain: [], indent: 0, visible: true) }
            }
        }
        for (i, item) in out.items.enumerated() { out.index[item.key] = i }
        return out
    }

    private func leaves(_ body: [Int]) -> [Node] {
        var nodes: [Node] = []
        var j = 0
        while j < body.count {
            let i = body[j]
            if rows[i].role == "thinking" {
                var chunk = [i]
                while j + 1 < body.count, rows[body[j + 1]].role == "thinking" {
                    j += 1
                    chunk.append(body[j])
                }
                nodes.append(.thought(chunk, key: keys[i], folds: !showThinking))
            } else {
                nodes.append(.leaf(i, rows[i], key: keys[i]))
            }
            j += 1
        }
        return nodes
    }

    /// Consecutive calls, and the thoughts between them when thinking is folded away, form a work group.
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
            if children.count == 1 {
                result.append(children[0])
            } else {
                let calls = children.reduce(0) { $0 + $1.calls }
                result.append(.group(
                    .work, key: "work:\(children[0].key)", label: plural(calls, "tool call", "tool calls"),
                    subject: "", children: children))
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
        case .turn:
            node.children.isEmpty ? nil : node.required || (folds[node.key] ?? true)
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
            case .turn: .turn(node.heading ?? Heading(kind: .turn, label: "", subject: "", facts: "", severity: .ok, running: false))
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
        guard node.kind == .turn || node.kind == .group else { return }
        let shown = visible && (open ?? false)
        let below = chain + [node.key]
        for child in node.children {
            emit(child, chain: below, indent: node.kind == .turn ? indent : indent + 1, visible: shown)
        }
        if visible, !shown, let at {
            for s in node.all where out.owner[s] == nil { out.owner[s] = at }
        }
    }
}
