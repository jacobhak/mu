import UIKit

func makeWebSettings(host: SettingsHost, scope: String) -> UIViewController {
    WebSettingsController(host: host)
}

private final class WebSettingsController: AccountsFormController {
    init(host: SettingsHost) {
        super.init(host: host, title: "Web Search", identifier: "settingsWebList")
    }

    required init?(coder: NSCoder) { fatalError() }

    override func load(done: @escaping (Result<[AccountsFormSection], Error>) -> Void) {
        host.load({ try $0.webSettings() }) { [weak self] result in
            guard let self else { return }
            done(result.map { self.build($0) })
        }
    }

    private func build(_ facts: WebSettingsFacts) -> [AccountsFormSection] {
        let current = facts.needsKey ? "\(facts.provider) · Key needed" : facts.provider
        var provider = [
            AccountsFormRow(title: "Provider", value: current, identifier: "settingsWebProvider",
                            kind: .disclosure, warning: facts.needsKey) { [weak self] in
                guard let self else { return }
                self.navigationController?.pushViewController(WebProvidersController(host: self.host), animated: true)
            },
        ]
        if let approved = facts.approved {
            provider.append(AccountsFormRow(title: "Free endpoint approved", value: String(approved.prefix(10)),
                                            identifier: "settingsWebApproval"))
        }
        if let model = facts.model {
            provider.append(AccountsFormRow(title: "Search model", value: model, identifier: "settingsWebModel", monospaced: true))
        }
        let credentials = facts.credentials.map { credential in
            AccountsFormRow(title: credential.label, value: credential.detail, identifier: "settingsWebKey-\(credential.id)",
                            kind: .disclosure) { [weak self] in
                guard let self else { return }
                self.navigationController?.pushViewController(KeyDetailController(host: self.host, id: credential.id), animated: true)
            }
        }
        return [
            AccountsFormSection(title: "Search", rows: provider,
                                footer: "Only the query the model writes goes to the chosen provider, not your files or conversation."),
            AccountsFormSection(title: "API keys", rows: credentials,
                                footer: "These keys are shared with Accounts. To use a host environment variable for search, add it as a key reference."),
        ]
    }
}

private final class WebProvidersController: AccountsFormController {
    init(host: SettingsHost) {
        super.init(host: host, title: "Search Provider", identifier: "settingsWebProviders")
    }

    required init?(coder: NSCoder) { fatalError() }

    override func load(done: @escaping (Result<[AccountsFormSection], Error>) -> Void) {
        host.load({ try $0.webProviders() }) { [weak self] result in
            guard let self else { return }
            done(result.map { self.build($0) })
        }
    }

    private func build(_ options: [WebProviderOption]) -> [AccountsFormSection] {
        let rows = options.map { option in
            AccountsFormRow(title: option.label, value: "\(option.detail.capitalized)\n\(option.about)",
                            identifier: "settingsWebOption-\(option.row)", kind: .action) { [weak self] in
                self?.select(option.row)
            }
        }
        return [AccountsFormSection(title: "Choose where searches go", rows: rows,
                                    footer: "If you add a key, return here to choose its provider.")]
    }

    private func select(_ row: UInt32, approved: Bool = false) {
        perform("Could not change the search provider", work: { try $0.selectWebProvider(row: row, approved: approved) }) { [weak self] selected in
            guard let self, self.navigationController?.topViewController === self else { return }
            switch selected {
            case .saved:
                self.navigationController?.popViewController(animated: true)
            case .needsApproval(let title, let message):
                self.confirm(title: title, message: message, action: "Approve", destructive: false) { [weak self] in
                    self?.select(row, approved: true)
                }
            case .needsCredential(let id):
                self.navigationController?.pushViewController(KeyDetailController(host: self.host, id: id), animated: true)
            }
        }
    }
}
