import UIKit

/// Accounts and endpoints: the host's own semantics over `host`'s channel.
func makeAccountsSettings(host: SettingsHost, scope: String) -> UIViewController {
    AccountsListController(host: host)
}

/// The `/login` rows for ChatGPT, gateway providers, API keys and custom endpoints.
final class AccountsListController: AccountsFormController {
    init(host: SettingsHost) {
        super.init(host: host, title: "Accounts and endpoints", identifier: "settingsAccountsList")
    }

    required init?(coder: NSCoder) { fatalError() }

    override func load(done: @escaping (Result<[AccountsFormSection], Error>) -> Void) {
        host.load({ channel in (try channel.accountRows(), try channel.gatewayLogins()) }) { [weak self] result in
            guard let self else { return }
            done(result.map { facts, logins in self.build(facts, logins: logins) })
        }
    }

    private func build(_ facts: AccountsFacts, logins: [GatewayLoginRow]) -> [AccountsFormSection] {
        let host = host
        var found: [AccountsFormSection] = []
        if let error = facts.error {
            found.append(AccountsFormSection(title: "", rows: [
                AccountsFormRow(title: "Custom endpoints are missing", value: error, identifier: "settingsAccountsError", warning: true),
            ]))
        }
        let gateway = logins.map { login in
            AccountsFormRow(title: login.label, value: "Through the gateway",
                            identifier: login.provider.map { "settingsAccountGateway-\($0)" } ?? "settingsAccountGatewayPicker",
                            kind: .disclosure) { [weak self] in
                self?.navigationController?.pushViewController(GatewayLoginController(host: host, login: login), animated: true)
            }
        }
        found.append(AccountsFormSection(title: "Sign in", rows: [
            AccountsFormRow(title: "ChatGPT", value: facts.chatgpt.detail, identifier: "settingsAccountChatgpt", kind: .disclosure) { [weak self] in
                self?.navigationController?.pushViewController(ChatgptController(host: host), animated: true)
            },
        ] + gateway))
        let row = { [weak self] (account: AccountRow) -> AccountsFormRow in
            AccountsFormRow(
                title: account.kind == .search ? "\(account.label) (web search)" : account.label,
                value: account.detail, identifier: "settingsAccount-\(account.id)", kind: .disclosure) { [weak self] in
                    self?.navigationController?.pushViewController(KeyDetailController(host: host, id: account.id), animated: true)
                }
        }
        found.append(AccountsFormSection(title: "API keys", rows: facts.rows.filter { $0.kind != .custom }.map(row),
                                         footer: "A key can be stored on the host, read from an environment variable there, or fetched by a command."))
        let customs = facts.rows.filter { $0.kind == .custom }.map(row)
        found.append(AccountsFormSection(title: "Custom endpoints", rows: customs + [
            AccountsFormRow(title: "Add a custom endpoint…", identifier: "settingsAccountAddEndpoint", kind: .action) { [weak self] in
                self?.navigationController?.pushViewController(EndpointController(host: host, id: nil), animated: true)
            },
        ]))
        return found
    }
}

final class LogoutListController: AccountsFormController {
    init(host: SettingsHost) {
        super.init(host: host, title: "Sign Out", identifier: "settingsLogoutList")
    }

    required init?(coder: NSCoder) { fatalError() }

    override func load(done: @escaping (Result<[AccountsFormSection], Error>) -> Void) {
        host.load({ try $0.logoutList() }) { [weak self] result in
            guard let self else { return }
            done(result.map(self.build))
        }
    }

    private func build(_ facts: LogoutFacts) -> [AccountsFormSection] {
        let host = host
        var rows = facts.rows.map { row in
            AccountsFormRow(title: row.label, value: row.chatgpt ? "Sign out of ChatGPT" : "Remove the stored key",
                            identifier: "settingsLogout-\(row.id)", kind: .disclosure) { [weak self] in
                let detail: UIViewController = row.chatgpt ? ChatgptController(host: host) : KeyDetailController(host: host, id: row.id)
                self?.navigationController?.pushViewController(detail, animated: true)
            }
        }
        if let error = facts.error {
            rows.append(AccountsFormRow(title: "Custom endpoints are missing", value: error,
                                       identifier: "settingsLogoutError", warning: true))
        } else if rows.isEmpty {
            rows.append(AccountsFormRow(title: "No stored keys or ChatGPT sign-in", identifier: "settingsLogoutEmpty"))
        }
        return [AccountsFormSection(title: "Stored sign-ins and keys", rows: rows)]
    }
}

/// One key target: its state, the chat routing the host asks about, replacing and removing the key.
final class KeyDetailController: AccountsFormController {
    private let id: String

    init(host: SettingsHost, id: String) {
        self.id = id
        super.init(host: host, title: "", identifier: "settingsKeyDetail")
    }

    required init?(coder: NSCoder) { fatalError() }

    private struct Facts {
        let row: AccountRow
        let target: KeyTargetFacts
        let removable: Bool
    }

    override func load(done: @escaping (Result<[AccountsFormSection], Error>) -> Void) {
        let id = id
        host.load({ channel -> Facts in
            let rows = try channel.accountRows().rows
            guard let row = rows.first(where: { $0.id == id }), let target = try channel.keyTarget(id: id) else {
                throw AccountsMessage(text: "The host no longer knows `\(id)`.")
            }
            return Facts(row: row, target: target, removable: try channel.logoutList().rows.contains { $0.id == id })
        }) { [weak self] result in
            guard let self else { return }
            done(result.map { self.build($0) })
        }
    }

    private func build(_ facts: Facts) -> [AccountsFormSection] {
        let (row, target) = (facts.row, facts.target)
        title = target.label
        let host = host
        var state = [AccountsFormRow(title: "Key", value: row.detail, identifier: "settingsKeyStatus")]
        if !target.envHint.isEmpty {
            state.append(AccountsFormRow(title: "Environment variable", value: target.envSet ? "\(target.envHint) · set on the host" : "\(target.envHint) · not set on the host",
                                         identifier: "settingsKeyEnv", monospaced: true))
        }
        var found = [AccountsFormSection(title: "State", rows: state)]
        if target.kind == .provider, target.asksChat, target.storedChat != nil {
            let on = target.storedChat == true
            let change: (Bool) -> Void = { [weak self] value in
                self?.perform("Could not change the routing", work: { try $0.setChat(id: target.id, chat: value) }) { changed in
                    if !changed { self?.presentNotice(title: "Nothing changed", message: "The host does not have a stored \(target.label) key.") }
                }
            }
            found.append(AccountsFormSection(title: "Chat", rows: [
                AccountsFormRow(title: "Chat models use this key", identifier: "settingsKeyChat", kind: .toggle(on, change)),
            ], footer: on ? target.savedChat : target.savedGateway))
        }
        var actions: [AccountsFormRow] = []
        if target.keyless {
            actions.append(AccountsFormRow(title: "Takes no key", value: "Its address and models are in \(target.providersPath).", identifier: "settingsKeyKeyless"))
        } else {
            actions.append(AccountsFormRow(title: facts.row.stored ? "Replace the key…" : "Add a key…", identifier: "settingsKeyReplace", kind: .action) { [weak self] in
                self?.navigationController?.pushViewController(KeyEntryController(host: host, target: target), animated: true)
            })
        }
        if target.kind == .custom {
            actions.append(AccountsFormRow(title: "Edit the endpoint…", identifier: "settingsKeyEditEndpoint", kind: .action) { [weak self] in
                self?.navigationController?.pushViewController(EndpointController(host: host, id: target.id), animated: true)
            })
        }
        if facts.removable, !target.keyless {
            actions.append(AccountsFormRow(title: "Remove the key", identifier: "settingsKeyRemove", kind: .destructive) { [weak self] in
                self?.confirmRemove(target)
            })
        }
        found.append(AccountsFormSection(title: "Key", rows: actions,
                                         footer: target.keyUrl.isEmpty ? nil : "Get a key at \(target.keyUrl)"))
        return found
    }

    private func confirmRemove(_ target: KeyTargetFacts) {
        var consequence = "The stored \(target.label) key is deleted from the host."
        if target.kind == .custom { consequence += " \(target.id)/* models need a key again." }
        else if target.kind == .provider, target.storedChat == true { consequence += " \(target.id)/* models then require a configured gateway." }
        confirm(title: "Remove the \(target.label) key?", message: consequence, action: "Remove") { [weak self] in
            self?.perform("Could not remove the key", work: { try $0.removeKey(id: target.id) }) { removed in
                self?.presentNotice(title: removed.removed ? "Key removed" : "Nothing removed", message: removed.notice)
            }
        }
    }
}
