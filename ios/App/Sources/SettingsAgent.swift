import UIKit

func makeAgentSettings(host: SettingsHost) -> UIViewController {
    AgentSettingsController(host: host)
}

private final class AgentSettingsController: AccountsFormController {
    init(host: SettingsHost) {
        super.init(host: host, title: "Agent Defaults", identifier: "settingsAgentList")
    }

    required init?(coder: NSCoder) { fatalError() }

    override func load(done: @escaping (Result<[AccountsFormSection], Error>) -> Void) {
        host.load({ try $0.agentDefaults() }, done: { [weak self] result in
            guard let self else { return }
            done(result.map { self.contents($0) })
        })
    }

    private func contents(_ facts: AgentDefaultsFacts) -> [AccountsFormSection] {
        let stop = field("Stop idle agents", "settingsAgentIdleStop", value: facts.idleStop ?? "Off", input: facts.idleStop ?? "off",
                         hint: "A duration such as 10m, or off.", edit: { .idleStop(duration: $0) })
        let approval = field("Unattended approval timeout", "settingsAgentApprovalTimeout",
                             value: facts.approvalTimeout == 0 ? "Wait indefinitely" : "\(facts.approvalTimeout) seconds",
                             input: "\(facts.approvalTimeout)", hint: "Seconds to wait for an approval or question with no attending client. Enter 0 to wait indefinitely.",
                             edit: { UInt64($0).map { .approvalTimeout(seconds: $0) } })
        let compact = field("Compact after idle", "settingsAgentCompactAfterIdle", value: facts.compactAfterIdle ?? "Off",
                            input: facts.compactAfterIdle ?? "off", hint: "A duration such as 4m, or off.",
                            edit: { .compactAfterIdle(duration: $0) })
        let tokens = field("Minimum context", "settingsAgentCompactMinTokens", value: "\(facts.compactMinTokens) tokens",
                           input: "\(facts.compactMinTokens)", hint: "Only contexts larger than this token count are compacted.",
                           edit: { UInt64($0).map { .compactMinTokens(tokens: $0) } })
        var sections = [
            AccountsFormSection(title: "Agent lifetime", rows: [stop, approval],
                                footer: "Idle stop only applies while no turn runs, nothing is waiting and no attending client is connected. A stopped agent's session can still be resumed."),
            AccountsFormSection(title: "Automatic compaction", rows: [compact, tokens],
                                footer: "Idle time is measured from the last reply. These settings apply to this host profile."),
        ]
        if !facts.warnings.isEmpty {
            sections.append(AccountsFormSection(title: "Configuration", rows: facts.warnings.enumerated().map {
                AccountsFormRow(title: $1, identifier: "settingsAgentWarning-\($0)", warning: true)
            }, footer: nil))
        }
        return sections
    }

    private func field(_ title: String, _ id: String, value: String, input: String, hint: String,
                       edit: @escaping (String) -> AgentDefaultEdit?) -> AccountsFormRow {
        AccountsFormRow(title: title, value: value, identifier: id, kind: .disclosure) { [weak self] in
            guard let self else { return }
            self.prompt(title: title, message: hint, placeholder: input, text: input, identifier: id + "Input") { [weak self] text in
                guard let self else { return }
                guard let change = edit(text.trimmingCharacters(in: .whitespacesAndNewlines)) else {
                    self.presentNotice(title: "Invalid value", message: "Enter a nonnegative whole number.")
                    return
                }
                self.perform("Could not save setting", work: { try $0.setAgentDefault(edit: change) }) { _ in }
            }
        }
    }
}
