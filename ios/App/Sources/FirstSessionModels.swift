import Foundation

/// The host's answer can only authorize the exact submission that requested it.
struct PendingFirstTask<Draft: Equatable> {
    let model: String
    let draft: Draft
    let images: [Data]

    func canResume(visible: Bool, model: String, draft: Draft, images: [Data]) -> Bool {
        visible && self.model == model && self.draft == draft && self.images == images
    }
}

/// What a submission does with the host's readiness answer. A host too old to answer sends.
enum SetupStep: Equatable {
    case send, setUp
    /// The agent has no model yet: select this ready one and wait until the agent reports it.
    case select(String)

    init(model: String, canSend: Bool?, readyModel: String?) {
        if canSend == false { self = .setUp }
        else if model.isEmpty, let readyModel { self = .select(readyModel) }
        else { self = .send }
    }

    /// Whether the model the agent reports is the selected one, which may carry a thinking level.
    static func confirms(_ model: String, selected: String) -> Bool {
        !model.isEmpty && (selected == model || selected.hasPrefix(model + ":"))
    }

    /// Whether `/name` is a mode, skill or custom prompt. Naming the mode that is on, alone, only leaves it.
    static func slashStartsTask(name: String, argument: String?, builtins: [String], mode: String) -> Bool {
        !builtins.contains(name) && !(argument == nil && name == mode)
    }
}

struct FirstSessionModels {
    private var models: [String: String] = [:]

    subscript(scope: String) -> String? { models[scope] }

    /// An open session takes the choice now; otherwise it waits for the next new agent.
    mutating func choose(_ model: String, in scope: String, openSession: ((String) -> Void)?) {
        if let openSession { openSession(model) } else { models[scope] = model }
    }

    /// A saved default replaces the one-off choice.
    mutating func savedDefault(in scope: String) {
        models[scope] = nil
    }

    /// A failed start keeps the choice for the retry, and a start cannot consume a newer choice.
    mutating func started<Value>(_ result: Result<Value, Error>, model: String, in scope: String) {
        if case .success = result, models[scope] == model { models[scope] = nil }
    }
}
