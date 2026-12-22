import UIKit

/// Edits one model in the endpoint draft. The endpoint's Save writes it along with the definition.
final class EndpointModelController: AccountsFormController {
    private let endpoint: CustomEndpoint
    private let id: String
    private var options: CustomModelOptions

    init(host: SettingsHost, endpoint: CustomEndpoint, id: String, options: CustomModelOptions) {
        self.endpoint = endpoint
        self.id = id
        self.options = options
        super.init(host: host, title: "Model options", identifier: "settingsEndpointModelOptions")
    }

    required init?(coder: NSCoder) { fatalError() }

    override func load(done: @escaping (Result<[AccountsFormSection], Error>) -> Void) {
        done(.success(build()))
    }

    private func renderOptions() { render(build()) }

    private func build() -> [AccountsFormSection] {
        let modes = ["none", "effort", "template"]
        let mode = AccountsFormRow(title: "Reasoning", value: options.reasoning.capitalized,
                                   identifier: "settingsEndpointReasoning", kind: .disclosure) { [weak self] in
            guard let self else { return }
            let alert = UIAlertController(title: "Reasoning mode", message: nil, preferredStyle: .alert)
            for choice in modes {
                alert.addAction(UIAlertAction(title: choice.capitalized, style: .default) { [weak self] _ in
                    guard let self else { return }
                    options.reasoning = choice
                    if choice == "effort", options.efforts.isEmpty { options.efforts = ["low", "medium", "high"] }
                    if choice == "none" {
                        options.thinkingOn = ""
                        options.thinkingOff = ""
                    }
                    renderOptions()
                })
            }
            alert.addAction(UIAlertAction(title: "Cancel", style: .cancel))
            present(alert, animated: true)
        }
        var reasoning = [mode]
        if options.reasoning == "effort" {
            let ladder = ["minimal", "low", "medium", "high", "xhigh", "max"]
            reasoning += ladder.map { level in
                let change: (Bool) -> Void = { [weak self] on in
                    guard let self else { return }
                    var efforts = Set(options.efforts)
                    if on { efforts.insert(level) } else { efforts.remove(level) }
                    options.efforts = ladder.filter { efforts.contains($0) }
                }
                return AccountsFormRow(title: level, identifier: "settingsEndpointEffort-\(level)", kind: .toggle(options.efforts.contains(level), change))
            }
        }
        if options.reasoning != "none" {
            reasoning.append(switches(true))
            reasoning.append(switches(false))
        }
        return [
            AccountsFormSection(title: "Reasoning", rows: reasoning),
            AccountsFormSection(title: "Token prices", rows: [
                rate("Input", \CustomModelRates.input), rate("Output", \CustomModelRates.output),
                rate("Cache read", \CustomModelRates.cacheRead), rate("Cache write", \CustomModelRates.cacheWrite),
            ], footer: "Dollars per million tokens. Leave a price blank to remove pricing for this model."),
            AccountsFormSection(title: "", rows: [
                AccountsFormRow(title: "Apply to draft", identifier: "settingsEndpointModelApply", kind: .action) { [weak self] in
                    guard let self else { return }
                    do {
                        try endpoint.setModelOptions(id: id, options: options)
                        navigationController?.popViewController(animated: true)
                    } catch { presentFailure(error, title: "Model options") }
                },
            ]),
        ]
    }

    private func rate(_ name: String, _ path: WritableKeyPath<CustomModelRates, Double>) -> AccountsFormRow {
        let text = options.rates.map { String($0[keyPath: path]) } ?? ""
        let identifier = "settingsEndpointPrice-\(name.replacingOccurrences(of: " ", with: ""))"
        return AccountsFormRow(title: name, value: text.isEmpty ? "Not priced" : "$\(text)", identifier: identifier, kind: .disclosure) { [weak self] in
            self?.prompt(title: "\(name) price", placeholder: "Dollars per million tokens", text: text, identifier: identifier + "Field") { [weak self] raw in
                guard let self else { return }
                let typed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
                if typed.isEmpty { options.rates = nil }
                else if let parsed = Double(typed), parsed.isFinite, parsed >= 0 {
                    var rates = options.rates ?? CustomModelRates(input: 0, output: 0, cacheRead: 0, cacheWrite: 0)
                    rates[keyPath: path] = parsed
                    options.rates = rates
                } else {
                    presentNotice(title: "Token price", message: "Enter a rate of zero or more.")
                    return
                }
                renderOptions()
            }
        }
    }

    private func switches(_ on: Bool) -> AccountsFormRow {
        let name = on ? "While thinking" : "While not thinking"
        let value = on ? options.thinkingOn : options.thinkingOff
        let identifier = on ? "settingsEndpointThinkingOn" : "settingsEndpointThinkingOff"
        return AccountsFormRow(title: name, value: value.isEmpty ? "No overrides" : value,
                               identifier: identifier, kind: .disclosure, monospaced: true) { [weak self] in
            self?.prompt(title: name, message: "Comma-separated path = value overrides for this request state.",
                         placeholder: "chat_template_kwargs.enable_thinking = true", text: value, identifier: identifier + "Field") { [weak self] edited in
                guard let self else { return }
                if on { options.thinkingOn = edited } else { options.thinkingOff = edited }
                renderOptions()
            }
        }
    }
}
