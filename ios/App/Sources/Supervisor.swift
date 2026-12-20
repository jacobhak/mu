import UIKit

/// Follows the live agents of one destination while the app is in the foreground, with a client of its own. It lists
/// states only; a session is observed through its own attachment.
final class Supervisor {
    private let model: SessionModel
    private(set) var agents: [AgentStatus] = []
    private(set) var failure: String?
    private var timer: Timer?
    private var inFlight = false
    private var states: [String: String] = [:]
    private var loaded = false
    var isLoading: Bool { !loaded && failure == nil }

    /// The new list, and the agents that began waiting since the last one.
    var onChange: (([AgentStatus], [AgentStatus]) -> Void)?

    static let interval: TimeInterval = 5

    /// `initialAgents` is a list just fetched by the caller: it stands for the first fetch.
    init(model: SessionModel, initialAgents: [AgentStatus]? = nil) {
        self.model = model
        if let initialAgents { remember(initialAgents) }
    }

    func start() {
        guard timer == nil else { return }
        if !loaded { refresh() }
        timer = Timer.scheduledTimer(withTimeInterval: Self.interval, repeats: true) { [weak self] _ in self?.refresh() }
    }

    func stop() {
        timer?.invalidate()
        timer = nil
    }

    func refresh() {
        guard !inFlight else { return }
        inFlight = true
        model.call({ try $0.workspaceAgents() }) { [weak self] result in
            guard let self else { return }
            self.inFlight = false
            switch result {
            case .success(let agents):
                self.failure = nil
                self.update(agents)
            case .failure(let error):
                self.failure = inspectionMessage(error)
                self.onChange?(self.agents, [])
            }
        }
    }

    private func update(_ found: [AgentStatus]) {
        let began = loaded ? found.filter { $0.state == "waiting" && states[$0.id] != "waiting" } : []
        remember(found)
        onChange?(found, began)
    }

    private func remember(_ found: [AgentStatus]) {
        states = Dictionary(found.map { ($0.id, $0.state) }, uniquingKeysWith: { _, last in last })
        loaded = true
        agents = found
    }
}
