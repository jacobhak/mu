import UIKit

/// The same agent ID on another host or profile identifies a different session.
struct SessionKey: Hashable {
    let scope: String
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

extension Row {
    func matchesStart(of other: Row) -> Bool {
        guard role == other.role else { return false }
        if let tool { return tool.id == other.tool?.id }
        return other.tool == nil && other.text.hasPrefix(text.prefix(120))
    }
}

struct SavedTranscript {
    let rows: [Row]
    let pages: Int

    // Cursors expire on detach. Allow a few extra pages for new work, but don't search
    // the entire log for a row that was edited or removed.
    func needsEarlier(_ snapshot: Snapshot, loaded: Int) -> Bool {
        guard snapshot.earlier != nil, loaded < pages + 4, let first = rows.first else { return false }
        return !snapshot.rows.indices.contains { index in
            guard snapshot.rows.count - index >= rows.count else { return false }
            return first.matchesStart(of: snapshot.rows[index])
        }
    }
}

/// Session state kept while switching panes. Unsent text and images also go to the archive, to survive a relaunch.
final class DraftStore {
    private let archive: DraftArchive
    private var texts: [SessionKey: ComposerDraft] = [:]
    private var images: [SessionKey: [Attachment]] = [:]
    private var anchors: [SessionKey: ReadingAnchor] = [:]
    private var transcripts: [(key: SessionKey, value: SavedTranscript)] = []

    init(archive: DraftArchive = .shared) { self.archive = archive }

    func takeTranscript(_ key: SessionKey) -> SavedTranscript? {
        guard let index = transcripts.firstIndex(where: { $0.key == key }) else { return nil }
        return transcripts.remove(at: index).value
    }

    func saveTranscript(_ transcript: SavedTranscript, for key: SessionKey) {
        transcripts.removeAll { $0.key == key }
        transcripts.append((key, transcript))
        if transcripts.count > 4 { transcripts.removeFirst() }
    }

    /// Where the stored conversation of a session opened for reading is on the host; cleared once an agent runs it.
    var cold: [SessionKey: String] = [:]
    var recovered: [SessionKey: [RestoredDraft]] = [:]

    func text(_ key: SessionKey) -> ComposerDraft {
        (archive.persists(key) ? archive.text(key) : texts[key]) ?? ComposerDraft()
    }

    func attachments(_ key: SessionKey) -> [Attachment] {
        (archive.persists(key) ? archive.attachments(key) : images[key]) ?? []
    }

    func save(_ key: SessionKey, text: ComposerDraft, attachments: [Attachment]) {
        if archive.persists(key) {
            archive.set(text: text, attachments: attachments, for: key)
        } else {
            texts[key] = text.text.isEmpty ? nil : text
            images[key] = attachments.isEmpty ? nil : attachments
        }
    }

    /// Waits until unsent drafts are on disk, before the app may be terminated.
    func flush() { archive.flush() }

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
    @MainActor private(set) lazy var elapsedClock = ElapsedClock()
    /// Told of each snapshot the session shows, for views that follow the session (jobs).
    var onSnapshot: ((Snapshot) -> Void)?
    var onWorkspaceSnapshot: (@MainActor (Snapshot) -> Void)?

    init(key: SessionKey, client: MobileClient) {
        self.key = key
        self.client = client
    }

    @MainActor
    func publish(_ snapshot: Snapshot) {
        latest = snapshot
        jobStops.reconcile(snapshot)
        onSnapshot?(snapshot)
        onWorkspaceSnapshot?(snapshot)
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

    private let presenceQueue = DispatchQueue(label: "mu.session.presence", qos: .utility)

    /// The person is here (`true`) or left (`false`). Sent in order on its own queue, so it never waits behind
    /// polling; the core drops it where it cannot apply and throttles repeated active pulses.
    func presence(_ active: Bool) {
        let client = client
        presenceQueue.async { client.presence(active: active) }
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
        } else if s.cold {
            self.init(kind: .idle, text: "Idle")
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
        case .waiting: return .themeOrange
        case .running: return .themeBlue
        case .idle: return .themeGreen
        case .observing, .connecting, .detached: return .themeSecondaryLabel
        }
    }
}

enum AgentGroup: Int, CaseIterable {
    case waiting, other, running

    var title: String {
        switch self {
        case .waiting: return "Needs you"
        case .running: return "Working"
        case .other: return "Idle"
        }
    }

    var accessibilityKey: String {
        switch self {
        case .waiting: return "needsYou"
        case .other: return "idle"
        case .running: return "working"
        }
    }
}

extension AgentStatus {
    var displayName: String { title.isEmpty ? id : title }

    static func listedBefore(_ a: AgentStatus, _ b: AgentStatus) -> Bool {
        if a.group != b.group { return a.group.rawValue < b.group.rawValue }
        if (a.state == "locked") != (b.state == "locked") { return b.state == "locked" }
        return a.lastActivity > b.lastActivity
    }

    private var lastActivity: Int64 { modified > 0 ? modified : started }

    var group: AgentGroup {
        switch state {
        case "waiting": return .waiting
        case "running", "background": return .running
        default: return .other
        }
    }

    /// The state as an icon, so a list reads by shape and colour as well as by its badge text.
    var stateSymbol: String {
        switch state {
        case "waiting": return "bell.badge.fill"
        case "running", "background": return "circle.dotted"
        case "locked": return "lock.fill"
        default: return "pause.circle"
        }
    }

    /// Color for the agent's listed state.
    var stateColor: UIColor {
        switch state {
        case "waiting": return .themeOrange
        case "running", "background": return .themeBlue
        case "locked": return .themeRed
        default: return .themeSecondaryLabel
        }
    }
}

extension AppModel {
    /// A client for one session on the currently connected host.
    func openSession(_ key: SessionKey) throws -> SessionModel {
        let client = try makeClient().sessionClient()
        return SessionModel(key: key, client: client)
    }
}
