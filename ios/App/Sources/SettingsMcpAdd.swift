import UIKit

final class McpImportController: AccountsFormController {
    init(host: SettingsHost) {
        super.init(host: host, title: "Import MCP", identifier: "settingsMcpImports")
    }

    required init?(coder: NSCoder) { fatalError() }

    override func load(done: @escaping (Result<[AccountsFormSection], Error>) -> Void) {
        host.load({ try $0.mcpServers(withImports: true) }) { [weak self] result in
            guard let self else { return }
            done(result.map { self.sections(for: $0.imports) })
        }
    }

    private func sections(for imports: [McpImport]) -> [AccountsFormSection] {
        var rows = imports.map { row in
            let credentials = row.secrets == 0 ? "" : "\n\(row.secrets) literal values may contain credentials"
            return AccountsFormRow(title: row.name, value: "\(row.tool) · \(row.kind)\n\(row.target)\(credentials)",
                                   identifier: "settingsMcpImport-\(row.name)", kind: .disclosure) { [weak self] in
                guard let self else { return }
                self.navigationController?.pushViewController(McpAddController(host: self.host, imported: row), animated: true)
            }
        }
        if rows.isEmpty { rows = [AccountsFormRow(title: "Nothing to import", identifier: "settingsMcpImportEmpty")] }
        return [AccountsFormSection(title: "Found on the host", rows: rows,
                                    footer: "Imported configuration, including credentials, is copied on the SSH host and never read into this device.")]
    }
}

final class McpAddController: McpFormController {
    private let imported: McpImport?
    private var paths: (profile: String, project: String?)?
    private var level: McpLevel = .profile
    private var http = true
    private var name = ""
    private var command = ""
    private var arguments = ""
    private var url = ""
    private var oauth = false

    init(host: SettingsHost, imported: McpImport? = nil) {
        self.imported = imported
        super.init(host: host, title: imported.map { "Import \($0.name)" } ?? "Add MCP Server",
                   identifier: "settingsMcpEditor")
    }

    required init?(coder: NSCoder) { fatalError() }

    override func load(done: @escaping (Result<[AccountsFormSection], Error>) -> Void) {
        host.load({ $0.facts() }) { [weak self] result in
            guard let self else { return }
            done(result.map { facts in
                let profile = (facts.profileHome as NSString).appendingPathComponent("mcp.json")
                let project = (facts.cwd as NSString).appendingPathComponent(".mu/mcp.json")
                let distinct = !facts.cwd.isEmpty && !facts.profileHome.isEmpty && project != profile
                self.paths = (facts.profileHome.isEmpty ? "This host profile" : profile, distinct ? project : nil)
                return self.rows()
            })
        }
    }

    private func rows() -> [AccountsFormSection] {
        var details: [AccountsFormRow] = []
        if let imported {
            details = [AccountsFormRow(title: "Source", value: "\(imported.tool) · \(imported.target)",
                                       identifier: "settingsMcpImportSource")]
        } else {
            details = [
                AccountsFormRow(title: "Name", value: name, identifier: "settingsMcpName", kind: .disclosure) { [weak self] in
                    self?.enter("Server name", field: "settingsMcpNameInput", key: \.name)
                },
                AccountsFormRow(title: "Transport", value: http ? "HTTP" : "Command", identifier: "settingsMcpTransport", kind: .disclosure) { [weak self] in
                    self?.chooseTransport()
                },
            ]
            if http {
                details.append(AccountsFormRow(title: "Endpoint URL", value: url.isEmpty ? "" : "Entered",
                                               identifier: "settingsMcpUrl", kind: .disclosure) { [weak self] in
                    self?.enter("Endpoint URL", field: "settingsMcpUrlInput", key: \.url)
                })
                details.append(AccountsFormRow(title: "OAuth", identifier: "settingsMcpNewOAuth", kind: .toggle(oauth, { [weak self] on in
                    self?.oauth = on
                })))
            } else {
                details.append(AccountsFormRow(title: "Command", value: command, identifier: "settingsMcpCommand", kind: .disclosure) { [weak self] in
                    self?.enter("Command", field: "settingsMcpCommandInput", key: \.command)
                })
                details.append(AccountsFormRow(title: "Arguments", value: arguments.isEmpty ? "Optional" : "Entered",
                                               identifier: "settingsMcpArguments", kind: .disclosure) { [weak self] in
                    self?.enter("Arguments", field: "settingsMcpArgumentsInput", key: \.arguments)
                })
            }
        }
        let destination = level == .project ? (paths?.project ?? "") : (paths?.profile ?? "")
        let canChoose = paths?.project != nil
        let location = AccountsFormRow(title: level == .project ? "Host directory" : "Host profile", value: destination,
                                       identifier: "settingsMcpLocation", kind: canChoose ? .disclosure : .info, monospaced: true,
                                       select: canChoose ? { [weak self] in self?.chooseLocation() } : nil)
        return [
            AccountsFormSection(title: "Server", rows: details),
            AccountsFormSection(title: "Save to", rows: [location], footer: level == .project
                                ? "The host directory is where this SSH connection started, not the current conversation. Untrusted definitions stay off."
                                : "Enabled servers can run when mu loads them on this host."),
            AccountsFormSection(title: "", rows: [
                AccountsFormRow(title: imported == nil ? "Add server" : "Import server", identifier: "settingsMcpSave", kind: .action) { [weak self] in
                    self?.save()
                },
            ]),
        ]
    }

    private func enter(_ title: String, field: String, key: ReferenceWritableKeyPath<McpAddController, String>) {
        prompt(title: title, placeholder: title, text: self[keyPath: key], identifier: field) { [weak self] value in
            guard let self else { return }
            self[keyPath: key] = value
            self.render(self.rows())
        }
    }

    private func chooseTransport() {
        let alert = UIAlertController(title: "Transport", message: nil, preferredStyle: .alert)
        for (label, http) in [("HTTP", true), ("Command", false)] {
            alert.addAction(UIAlertAction(title: label, style: .default) { [weak self] _ in
                guard let self else { return }
                self.http = http
                self.render(self.rows())
            })
        }
        alert.addAction(UIAlertAction(title: "Cancel", style: .cancel))
        present(alert, animated: true)
    }

    private func chooseLocation() {
        let alert = UIAlertController(title: "Save to", message: nil, preferredStyle: .alert)
        let choices: [(String, McpLevel)] = [("Host profile", .profile), ("Host directory", .project)]
        for (label, level) in choices {
            alert.addAction(UIAlertAction(title: label, style: .default) { [weak self] _ in
                guard let self else { return }
                self.level = level
                self.render(self.rows())
            })
        }
        alert.addAction(UIAlertAction(title: "Cancel", style: .cancel))
        present(alert, animated: true)
    }

    private func save() {
        let (level, name, imported) = (self.level, self.name, self.imported)
        let server: McpNewServer = http ? .http(url: url, oauth: oauth) : .command(command: command, arguments: arguments)
        let action = imported == nil ? "Add" : "Import"
        let destination = level == .project ? paths?.project : paths?.profile
        confirm(title: "\(action) MCP server?", message: "Save to \(destination ?? "the selected host configuration")? An enabled server may connect or run on this host.",
                action: action, destructive: false) { [weak self] in
            self?.updateMcp("Could not save server", work: { channel in
                if let imported { _ = try channel.mcpImport(level: level, row: imported) }
                else { _ = try channel.mcpAdd(level: level, name: name, server: server) }
            }) { [weak self] in
                self?.navigationController?.popViewController(animated: true)
            }
        }
    }
}
