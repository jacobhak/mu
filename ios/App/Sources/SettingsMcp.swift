import UIKit

func makeMcpSettings(host: SettingsHost, scope: String) -> UIViewController {
    McpSettingsController(host: host, scope: scope)
}

class McpFormController: AccountsFormController {
    private let progress = UIActivityIndicatorView(style: .medium)

    func updateMcp(_ failure: String, work: @escaping (HostChannel) throws -> Void, then: (() -> Void)? = nil) {
        performMcp(failure, work: { channel -> String? in
            try work(channel)
            do { _ = try channel.mcpApply(); return nil }
            catch { return accountsMessage(error) }
        }) { [weak self] warning in
            guard let self else { return }
            if let warning {
                self.presentNotice(title: "Saved, but could not reload MCP servers", message: warning, then: then)
            } else {
                then?()
            }
        }
    }

    func performMcp<T>(_ failure: String, work: @escaping (HostChannel) throws -> T, then: @escaping (T) -> Void) {
        guard !progress.isAnimating else { return }
        setBusy(true)
        navigationItem.rightBarButtonItem = UIBarButtonItem(customView: progress)
        progress.startAnimating()
        host.load(work) { [weak self] result in
            guard let self else { return }
            self.progress.stopAnimating()
            self.navigationItem.rightBarButtonItem = nil
            self.setBusy(false)
            guard self.navigationController?.topViewController === self else { return }
            switch result {
            case .success(let value): then(value)
            case .failure(let error): self.presentFailure(error, title: failure)
            }
            if self.navigationController?.topViewController === self { self.reload() }
        }
    }
}

private final class McpSettingsController: McpFormController {
    private let scope: String

    init(host: SettingsHost, scope: String) {
        self.scope = scope
        super.init(host: host, title: "MCP", identifier: "settingsMcpList")
    }

    required init?(coder: NSCoder) { fatalError() }

    override func load(done: @escaping (Result<[AccountsFormSection], Error>) -> Void) {
        host.load({ try $0.mcpServers(withImports: false) }) { [weak self] result in
            guard let self else { return }
            done(result.map { self.rows($0) })
        }
    }

    private func rows(_ facts: McpFacts) -> [AccountsFormSection] {
        let actions = AccountsFormSection(title: "", rows: [
            AccountsFormRow(title: "Add server", identifier: "settingsMcpAdd", kind: .disclosure) { [weak self] in
                guard let self else { return }
                self.navigationController?.pushViewController(McpAddController(host: self.host), animated: true)
            },
            AccountsFormRow(title: "Import servers", identifier: "settingsMcpImport", kind: .disclosure) { [weak self] in
                guard let self else { return }
                self.navigationController?.pushViewController(McpImportController(host: self.host), animated: true)
            },
        ], footer: scope == "sample" ? "Sample workspace" : scope)
        var servers = facts.servers.map { server in
            AccountsFormRow(title: server.name, value: "\(server.kind) · \(server.source)\n\(server.state)",
                            identifier: "settingsMcpServer-\(server.name)", kind: .disclosure) { [weak self] in
                guard let self else { return }
                self.navigationController?.pushViewController(McpDetailsController(host: self.host, name: server.name), animated: true)
            }
        }
        if servers.isEmpty { servers = [AccountsFormRow(title: "No servers configured", identifier: "settingsMcpEmpty")] }
        var sections = [actions, AccountsFormSection(title: "Servers", rows: servers)]
        if !facts.warnings.isEmpty {
            sections.append(AccountsFormSection(title: "Warnings", rows: facts.warnings.enumerated().map {
                AccountsFormRow(title: $1, identifier: "settingsMcpWarning-\($0)", warning: true)
            }))
        }
        return sections
    }
}

private final class McpDetailsController: McpFormController {
    private let name: String
    private var result: String?

    init(host: SettingsHost, name: String) {
        self.name = name
        super.init(host: host, title: name, identifier: "settingsMcpDetails")
    }

    required init?(coder: NSCoder) { fatalError() }

    override func load(done: @escaping (Result<[AccountsFormSection], Error>) -> Void) {
        let name = self.name
        host.load({ try $0.mcpInspect(name: name) }) { [weak self] result in
            guard let self else { return }
            done(result.map { self.rows($0) })
        }
    }

    private func rows(_ facts: McpDetails) -> [AccountsFormSection] {
        let server = facts.server
        let state = AccountsFormSection(title: "Server", rows: [
            AccountsFormRow(title: "Source", value: server.source, identifier: "settingsMcpSource"),
            AccountsFormRow(title: server.kind == "http" ? "Endpoint origin" : "Command", value: server.target,
                            identifier: "settingsMcpTarget", monospaced: true),
            AccountsFormRow(title: "Status", value: server.state, identifier: "settingsMcpState", warning: !facts.trusted),
            AccountsFormRow(title: "Enabled", identifier: "settingsMcpEnabled", kind: .toggle(server.enabled, { [weak self] on in
                self?.updateMcp("Could not change availability", work: { _ = try $0.mcpSetEnabled(name: server.name, on: on) })
            })),
        ], footer: facts.trusted ? nil : "Trust this file on the host before connecting its servers.")
        var actions: [AccountsFormRow] = []
        if facts.trusted && server.enabled {
            if server.needsLogin || server.wantsOauth {
                actions.append(AccountsFormRow(title: "OAuth sign-in", identifier: "settingsMcpAuth", kind: .disclosure) { [weak self] in
                    guard let self else { return }
                    self.navigationController?.pushViewController(McpLoginController(host: self.host, name: server.name), animated: true)
                })
            }
            actions.append(AccountsFormRow(title: "Reconnect", value: result ?? "", identifier: "settingsMcpReconnect", kind: .action) { [weak self] in
                self?.performMcp("Could not reconnect", work: { try $0.mcpReconnect(name: server.name) }) { [weak self] tools in
                    self?.result = "\(tools) tools"
                }
            })
        }
        let timeout = facts.timeoutMs.map { $0 == 0 ? "No timeout" : "\($0) ms" } ?? "Default"
        var options = [
            AccountsFormRow(title: "Request timeout", value: timeout, identifier: "settingsMcpTimeout"),
            AccountsFormRow(title: "Server instructions", value: facts.instructions ? "On" : "Off", identifier: "settingsMcpInstructions"),
        ]
        if let level = facts.editableLevel {
            options[0].kind = .disclosure
            options[0].select = { [weak self] in self?.setTimeout(level, current: facts.timeoutMs) }
            options[1].value = ""
            options[1].kind = .toggle(facts.instructions, { [weak self] on in
                self?.updateMcp("Could not edit server", work: { _ = try $0.mcpSetInstructions(level: level, name: server.name, on: on) })
            })
        }
        let tools: [AccountsFormRow]
        if let names = facts.tools, !names.isEmpty {
            tools = names.enumerated().map { AccountsFormRow(title: $1, identifier: "settingsMcpTool-\($0)", monospaced: true) }
        } else {
            tools = [AccountsFormRow(title: facts.tools == nil ? "No tool list yet" : "No tools reported", identifier: "settingsMcpNoTools")]
        }
        var sections = [state]
        if !actions.isEmpty { sections.append(AccountsFormSection(title: "Connection", rows: actions)) }
        sections.append(AccountsFormSection(title: "Tools", rows: tools, footer: "Tools last reported on this host connection."))
        let footer: String?
        switch facts.editableLevel {
        case .none: footer = "Edit this definition in its source file. mu does not write to it."
        case .project: footer = "Editing this project file may require trusting it again on the host."
        case .profile: footer = nil
        }
        sections.append(AccountsFormSection(title: "Options", rows: options, footer: footer))
        if facts.editableLevel != nil {
            sections.append(AccountsFormSection(title: "", rows: [
                AccountsFormRow(title: "Remove server", identifier: "settingsMcpRemove", kind: .destructive) { [weak self] in
                    self?.remove()
                },
            ]))
        }
        return sections
    }

    private func setTimeout(_ level: McpLevel, current: UInt64?) {
        let name = self.name
        prompt(title: "Request timeout", message: "Milliseconds. Use 0 for no timeout, or leave empty for the default.",
               placeholder: "Default", text: current.map { String($0) } ?? "", identifier: "settingsMcpTimeoutInput") { [weak self] input in
            guard let self else { return }
            let text = input.trimmingCharacters(in: .whitespacesAndNewlines)
            let millis = UInt64(text)
            guard text.isEmpty || millis != nil else {
                self.presentNotice(title: "Invalid timeout", message: "Enter a whole number of milliseconds.")
                return
            }
            self.updateMcp("Could not edit server", work: { _ = try $0.mcpSetTimeout(level: level, name: name, millis: millis) })
        }
    }

    private func remove() {
        let name = self.name
        confirm(title: "Remove \(name)?", message: "This removes the server from every mu configuration file that defines it on this host.",
                action: "Remove") { [weak self] in
            self?.updateMcp("Could not remove server", work: { _ = try $0.mcpRemove(name: name) }) { [weak self] in
                self?.navigationController?.popViewController(animated: true)
            }
        }
    }
}
