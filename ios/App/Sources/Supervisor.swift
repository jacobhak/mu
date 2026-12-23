import UIKit

struct AgentTransitions {
    var waiting: [AgentStatus] = []
    var finished: [AgentStatus] = []
}

/// Follows the live agents of one host while the app is in the foreground, with a client of its own. It lists
/// states only; a session is observed through its own attachment.
@MainActor
final class Supervisor {
    private let model: SessionModel
    private(set) var agents: [AgentStatus] = []
    private(set) var failure: String?
    private var timer: Timer?
    private var inFlight = false
    private var generation = 0
    private var attachmentRevision = 0
    private var attached: Set<String> = []
    private var states: [String: String] = [:]
    private var loaded = false
    var isLoading: Bool { !loaded && failure == nil }

    var onChange: (([AgentStatus], AgentTransitions) -> Void)?

    static let interval: TimeInterval = 5

    init(model: SessionModel, initialAgents: [AgentStatus]? = nil) {
        self.model = model
        if let initialAgents {
            agents = initialAgents
            loaded = true
        }
    }

    func start() {
        guard timer == nil else { return }
        timer = Timer.scheduledTimer(withTimeInterval: Self.interval, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated { self?.refresh() }
        }
        refresh()
    }

    func stop() {
        timer?.invalidate()
        timer = nil
        generation += 1
        inFlight = false
        states.removeAll()
    }

    func setAttachedAgents(_ ids: Set<String>) {
        guard attached != ids else { return }
        for id in attached.symmetricDifference(ids) { states[id] = nil }
        attached = ids
        attachmentRevision += 1
    }

    func refresh() {
        guard timer != nil, !inFlight else { return }
        inFlight = true
        let generation = self.generation
        let revision = attachmentRevision
        model.call({ try $0.workspaceAgents() }) { [weak self] result in
            guard let self, self.generation == generation else { return }
            self.inFlight = false
            switch result {
            case .success(let agents):
                self.failure = nil
                self.loaded = true
                self.agents = agents
                // A poll straddling a pane change is useful for display, not for proving a transition.
                let transitions = self.attachmentRevision == revision ? self.updateStates(agents) : AgentTransitions()
                self.onChange?(agents, transitions)
            case .failure(let error):
                self.failure = inspectionMessage(error)
                self.states.removeAll()
                self.onChange?(self.agents, AgentTransitions())
            }
        }
    }

    private func updateStates(_ found: [AgentStatus]) -> AgentTransitions {
        var result = AgentTransitions()
        var next: [String: String] = [:]
        for agent in found where !attached.contains(agent.id) && next[agent.id] == nil {
            let before = states[agent.id]
            next[agent.id] = agent.group == .running ? "running" : agent.state
            if agent.state == "waiting", before == "idle" || before == "running" { result.waiting.append(agent) }
            if agent.state == "idle", before == "running" { result.finished.append(agent) }
        }
        states = next
        return result
    }
}
