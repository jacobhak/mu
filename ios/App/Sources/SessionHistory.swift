import UIKit

enum Lifecycle {
    private static func call<T>(_ work: @escaping (MobileClient) throws -> T, _ done: @escaping (Result<T, Error>) -> Void) {
        var value: T?
        AppModel.shared.run({ value = try work($0) }) { error in
            if let error { done(.failure(error)) } else if let value { done(.success(value)) }
        }
    }

    static func overview(_ done: @escaping (Result<Overview, Error>) -> Void) {
        inspectionLoad({ try $0.agentOverview() }, done: done)
    }

    static func recent(_ overview: Overview, dirs: [String], _ done: @escaping (Result<Overview, Error>) -> Void) {
        inspectionLoad({ try $0.withRecent(overview: overview, dirs: dirs) }, done: done)
    }

    static func destinations(_ done: @escaping (Result<[Destination], Error>) -> Void) {
        inspectionLoad({ try $0.destinations() }, done: done)
    }

    static func select(_ name: String, _ done: @escaping (Result<Overview, Error>) -> Void) {
        call({ try $0.selectDestination(name: name) }, done)
    }

    static func start(cwd: String, _ done: @escaping (Result<Agent, Error>) -> Void) {
        call({ try $0.startAgent(cwd: cwd) }, done)
    }

    static func resume(_ session: EndedSession, _ done: @escaping (Result<Agent, Error>) -> Void) {
        call({ try $0.resumeSession(path: session.path, cwd: session.cwd) }, done)
    }

    enum Action: String {
        case cancel = "Cancel Turn", restart = "Restart", stop = "Stop"

        /// The name the Rust core uses in `AgentStatus.actions`.
        init?(core: String) {
            switch core {
            case "cancel": self = .cancel
            case "restart": self = .restart
            case "stop": self = .stop
            default: return nil
            }
        }

        var accessibilityProgress: String {
            switch self {
            case .cancel: return "Canceling turn"
            case .restart: return "Restarting agent"
            case .stop: return "Stopping agent"
            }
        }

        var message: String {
            switch self {
            case .cancel: return "Interrupts the running turn. The agent keeps running."
            case .restart: return "Replaces the agent process and keeps its session. A busy agent restarts when its turn ends."
            case .stop: return "Ends the agent process. Its session can be resumed later."
            }
        }
    }

    static func perform(_ action: Action, id: String, _ done: @escaping (Error?) -> Void) {
        #if DEBUG
        if action == .stop, AppModel.shared.isDemo, ProcessInfo.processInfo.arguments.contains("-MuHoldAgentStop") { return }
        #endif
        AppModel.shared.run({
            switch action {
            case .cancel: try $0.cancelAgent(id: id)
            case .restart: try $0.restartAgent(id: id)
            case .stop: try $0.stopAgent(id: id)
            }
        }, completion: done)
    }
}

private func sessionTitle(_ title: String, id: String) -> String? {
    let name = title.trimmingCharacters(in: .whitespacesAndNewlines)
    return name.isEmpty || name == id || UUID(uuidString: name) != nil ? nil : name
}

extension Agent {
    static let firstMessageTitle = "Waiting for the first message"

    var displayTitle: String { sessionTitle(title, id: id) ?? Self.firstMessageTitle }
    var listRowID: String { "agent-\(id)" }

    var projectName: String {
        cwd.split(separator: "/").last.map(String.init) ?? cwd
    }
}

extension AgentStatus {
    var listRowID: String { agent.listRowID }
    var agent: Agent { Agent(id: id, title: title, cwd: cwd) }

    var listTitle: String {
        sessionTitle(title, id: id) ?? (state == "idle" ? Agent.firstMessageTitle : "Untitled session")
    }

    var badge: (text: String, color: UIColor, symbol: String) {
        if !note.isEmpty { return ("Unavailable", .secondaryLabel, "exclamationmark.circle") }
        switch state {
        case "waiting": return ("Needs you", .systemOrange, "flag.fill")
        case "running": return ("Working", .tintColor, "circle.dotted")
        case "locked": return ("Locked", .systemRed, "lock.fill")
        default: return ("Idle", .secondaryLabel, "circle")
        }
    }

    init(_ agent: Agent) {
        self.init(
            id: agent.id, title: agent.title, cwd: agent.cwd, started: 0, state: "idle", controller: "",
            actions: [], note: "")
    }
}

extension EndedSession {
    var listRowID: String { "ended-\(id)" }
    var listTitle: String { sessionTitle(title, id: id) ?? "Untitled session" }
}

/// Directories used for new agents and read for ended sessions, scoped so two hosts or profiles never share them.
struct RecentDirectories {
    let scope: String
    private var key: String { "mu.recentDirs.\(scope)" }
    static let limit = 8

    var all: [String] {
        if scope == "sample" { return [] }
        return UserDefaults.standard.stringArray(forKey: key) ?? []
    }

    func remember(_ dir: String) {
        guard scope != "sample" else { return }
        let d = dir.trimmingCharacters(in: .whitespaces)
        guard !d.isEmpty else { return }
        let updated = [d] + all.filter { $0 != d }
        UserDefaults.standard.set(Array(updated.prefix(Self.limit)), forKey: key)
    }
}
