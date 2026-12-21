import UIKit

/// A session is the connection scope, the destination and the agent: the same id on another host, profile or remote
/// is another session.
struct SessionKey: Hashable {
    let scope: String
    let destination: String
    let id: String
}

/// Where a reader stopped in a transcript: following the latest message, or at a row (found again by its text, since
/// older history may have been paged in or out) and how far into it.
struct ReadingAnchor: Equatable {
    var following: Bool
    var index: Int
    var role: String
    var text: String
    var within: CGFloat
}

/// Unsent text and reading position per session, in memory only: both survive switching away and back.
final class DraftStore {
    private var texts: [SessionKey: String] = [:]
    private var anchors: [SessionKey: ReadingAnchor] = [:]

    subscript(key: SessionKey) -> String {
        get { texts[key] ?? "" }
        set { texts[key] = newValue.isEmpty ? nil : newValue }
    }

    func reading(_ key: SessionKey) -> ReadingAnchor? { anchors[key] }

    func setReading(_ anchor: ReadingAnchor, for key: SessionKey) { anchors[key] = anchor }
}

enum TranscriptChange: Equatable {
    case unchanged, assistantTail(key: String?), other

    static func between(_ old: [Row], _ new: [Row]) -> TranscriptChange {
        guard old.count == new.count else { return .other }
        guard let before = old.last, let after = new.last else { return .unchanged }
        guard old.dropLast().elementsEqual(new.dropLast()) else { return .other }
        if before == after { return .unchanged }
        guard before.role == "assistant", after.role == "assistant", before.tool == nil, after.tool == nil,
              before.images == after.images else { return .other }
        let sameKey = OutlineBuilder.messageKeyBase(before) == OutlineBuilder.messageKeyBase(after)
        let key = sameKey ? nil : OutlineBuilder.keys(for: new).last
        return .assistantTail(key: key)
    }
}

/// One session's client, queues and snapshot. Other sessions can share its SSH transport, not its agent channel.
final class SessionModel {
    let key: SessionKey
    let client: MobileClient
    private let queue = DispatchQueue(label: "mu.session", qos: .userInitiated)
    /// Host calls that wait on the network (history pages, model lists, artifacts): they never hold up polling.
    private let slow = DispatchQueue(label: "mu.session.slow", qos: .userInitiated, attributes: .concurrent)

    private(set) var latest: Snapshot?
    let jobStops = JobStops()
    /// Told of each snapshot the session shows, for views that follow the session (jobs).
    var onSnapshot: ((Snapshot) -> Void)?

    init(key: SessionKey, client: MobileClient) {
        self.key = key
        self.client = client
    }

    func publish(_ snapshot: Snapshot) {
        latest = snapshot
        jobStops.reconcile(snapshot)
        onSnapshot?(snapshot)
    }

    func run(_ work: @escaping (MobileClient) throws -> Void, completion: @escaping (Error?) -> Void) {
        let client = client
        queue.async {
            let err: Error?
            do { try work(client); err = nil } catch { err = error }
            DispatchQueue.main.async { completion(err) }
        }
    }

    func call<T>(_ work: @escaping (MobileClient) throws -> T, completion: @escaping (Result<T, Error>) -> Void) {
        let client = client
        slow.async {
            let result = Result { try work(client) }
            DispatchQueue.main.async { completion(result) }
        }
    }

    func changedSnapshot(from rows: [Row], _ completion: @escaping (Snapshot?, TranscriptChange) -> Void) {
        let client = client
        queue.async {
            let s = client.changedSnapshot()
            let change = s.map { TranscriptChange.between(rows, $0.rows) } ?? .unchanged
            DispatchQueue.main.async { completion(s, change) }
        }
    }

    func detach() {
        let client = client
        queue.async { client.detach() }
    }

    /// Inspection reads: they neither wait behind polling nor hold it up.
    func load<T>(_ work: @escaping (MobileClient) throws -> T, done: @escaping (Result<T, Error>) -> Void) {
        let client = client
        DispatchQueue.global(qos: .userInitiated).async {
            let result = Result { try work(client) }
            DispatchQueue.main.async { done(result) }
        }
    }
}

/// What a pane tells the workspace about its session.
struct PaneState: Equatable {
    enum Kind { case connecting, idle, running, waiting, observing, detached }

    var kind: Kind
    var text: String

    static let connecting = PaneState(kind: .connecting, text: "")

    init(kind: Kind, text: String) {
        self.kind = kind
        self.text = text
    }

    init(_ s: Snapshot) {
        let pending = s.approval != nil || s.request != nil
        if !s.ready {
            self = .connecting
        } else if !s.control {
            self.init(kind: .observing, text: pending ? "Read-only, waiting" : "Read-only")
        } else if pending {
            self.init(kind: .waiting, text: "Waiting for you")
        } else if s.running {
            self.init(kind: .running, text: "Running")
        } else {
            self.init(kind: .idle, text: "Idle")
        }
    }

    var color: UIColor {
        switch kind {
        case .waiting: return .systemOrange
        case .running: return .systemBlue
        case .idle: return .systemGreen
        case .observing, .connecting, .detached: return .secondaryLabel
        }
    }
}

/// How a listed agent is grouped: what needs the reader first, then what is working, then the rest.
enum AgentGroup: Int, CaseIterable {
    case waiting, running, other

    var title: String {
        switch self {
        case .waiting: return "Needs you"
        case .running: return "Working"
        case .other: return "Idle"
        }
    }
}

extension AgentStatus {
    var displayName: String { title.isEmpty ? id : title }

    var group: AgentGroup {
        switch state {
        case "waiting": return .waiting
        case "running": return .running
        default: return .other
        }
    }

    /// The state as an icon, so a list reads by shape and colour as well as by its badge text.
    var stateSymbol: String {
        switch state {
        case "waiting": return "bell.badge.fill"
        case "running": return "circle.dotted"
        case "locked": return "lock.fill"
        default: return "pause.circle"
        }
    }

    /// Color for the agent's listed state.
    var stateColor: UIColor {
        switch state {
        case "waiting": return .systemOrange
        case "running": return .systemBlue
        case "locked": return .systemRed
        default: return .secondaryLabel
        }
    }
}

extension AppModel {
    /// A client for one session, fixed to the host and destination chosen now.
    func openSession(_ key: SessionKey) throws -> SessionModel {
        let client = try makeClient().sessionClient()
        guard client.destination() == key.destination else {
            throw MobileError.Failed(message: "Destination changed. Refresh the agent list before opening this session.")
        }
        return SessionModel(key: key, client: client)
    }
}
