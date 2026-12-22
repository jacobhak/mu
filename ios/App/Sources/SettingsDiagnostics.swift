import UIKit

func makeDiagnosticsSettings(host: SettingsHost, scope: String, cwd: String?) -> UIViewController {
    DiagnosticsSettingsController(host: host, cwd: cwd)
}

/// A symbol in front of a row's text, for rows whose state is more than words.
func addRowSymbol(_ cell: UITableViewCell, name: String?, color: UIColor) {
    guard let name, var content = cell.contentConfiguration as? UIListContentConfiguration else { return }
    content.image = UIImage(systemName: name)
    content.imageProperties.tintColor = color
    cell.contentConfiguration = content
}

/// Puts text on the pasteboard and says so.
func copyToPasteboard(_ text: String, from controller: AccountsFormController, what: String) {
    UIPasteboard.general.string = text
    controller.presentNotice(title: "Copied", message: what)
}

/// What `mu doctor` prints on the host, read only. mu runs none of the fixes.
private final class DiagnosticsSettingsController: AccountsFormController {
    private let cwd: String?
    private var facts: DiagnosticsFacts?
    private var symbols: [String: (name: String, color: UIColor)] = [:]

    init(host: SettingsHost, cwd: String?) {
        self.cwd = cwd
        super.init(host: host, title: "Diagnostics", identifier: "settingsDiagnosticsList")
    }

    required init?(coder: NSCoder) { fatalError() }

    override func load(done: @escaping (Result<[AccountsFormSection], Error>) -> Void) {
        let cwd = cwd
        host.load({ try $0.diagnostics(cwd: cwd) }, done: { [weak self] result in
            guard let self else { return }
            done(result.map { found in
                self.facts = found
                return self.contents(found)
            })
        })
    }

    private func severityWord(_ severity: FindingSeverity) -> String {
        switch severity {
        case .error: return "Error"
        case .warning: return "Warning"
        case .info: return "Info"
        }
    }

    private func severitySymbol(_ severity: FindingSeverity) -> (name: String, color: UIColor) {
        switch severity {
        case .error: return ("xmark.octagon.fill", .systemRed)
        case .warning: return ("exclamationmark.triangle.fill", .systemOrange)
        case .info: return ("info.circle.fill", .systemBlue)
        }
    }

    private func fileTitle(_ file: DiagnosticFile) -> String { file.shared ? "Shared config" : "This profile" }

    private func contents(_ found: DiagnosticsFacts) -> [AccountsFormSection] {
        symbols = [:]
        var sections = [
            AccountsFormSection(title: "Host", rows: [
                AccountsFormRow(title: "mu home", value: found.muHome, identifier: "diagHome", monospaced: true),
                AccountsFormRow(title: "Profile", value: found.profile ?? "Default", identifier: "diagProfile"),
                AccountsFormRow(title: "System", value: "\(found.os) \(found.arch)", identifier: "diagSystem"),
                AccountsFormRow(title: "Protocol", value: "Wire \(found.minWire)–\(found.wire)", identifier: "diagWire"),
            ], footer: nil),
            AccountsFormSection(title: "Gateway", rows: [
                AccountsFormRow(title: found.gateway, identifier: "diagGateway"),
            ], footer: nil),
            AccountsFormSection(title: "Findings", rows: findingRows(found), footer: "mu runs none of these fixes. Run them on the host yourself."),
            AccountsFormSection(title: "GitHub", rows: [githubRow(found.github)], footer: nil),
            AccountsFormSection(title: "Config files", rows: found.files.map { file in
                AccountsFormRow(title: fileTitle(file), value: file.path + (file.exists ? "" : "\nNot created yet"),
                                identifier: "diagFile-\(file.shared ? "shared" : "profile")", monospaced: true)
            }, footer: nil),
        ]
        if !found.warnings.isEmpty {
            sections.append(AccountsFormSection(title: "Warnings", rows: found.warnings.enumerated().map {
                AccountsFormRow(title: $1, identifier: "diagWarning-\($0)", warning: true)
            }, footer: nil))
        }
        sections.append(AccountsFormSection(title: "", rows: [
            AccountsFormRow(title: "Refresh", identifier: "diagRefresh", kind: .action) { [weak self] in
                self?.perform("Could not refresh", work: { _ in () }, then: { _ in })
            },
            AccountsFormRow(title: "Copy report", identifier: "diagCopy", kind: .action) { [weak self] in
                guard let self, let facts else { return }
                copyToPasteboard(report(facts), from: self, what: "The report is on the pasteboard.")
            },
        ]))
        return sections
    }

    private func findingRows(_ found: DiagnosticsFacts) -> [AccountsFormRow] {
        if found.findings.isEmpty {
            symbols["diagNone"] = ("checkmark.circle.fill", .systemGreen)
            return [AccountsFormRow(title: "No problems", identifier: "diagNone")]
        }
        var rows: [AccountsFormRow] = []
        for finding in found.findings {
            let id = "diag-\(finding.id)"
            symbols[id] = severitySymbol(finding.severity)
            rows.append(AccountsFormRow(title: finding.message, value: severityWord(finding.severity), identifier: id,
                                        warning: finding.severity != .info))
            for (index, step) in finding.fix.enumerated() {
                rows.append(AccountsFormRow(title: "Fix \(index + 1)", value: step, identifier: "\(id)-fix-\(index)", monospaced: true) { [weak self] in
                    guard let self else { return }
                    copyToPasteboard(step, from: self, what: "The step is on the pasteboard.")
                })
            }
        }
        return rows
    }

    private func githubRow(_ github: GithubFacts) -> AccountsFormRow {
        var lines = [github.signedIn
            ? "Host is signed in. The token stays on the host and is never shown here."
            : "Host is not signed in. Sign in on the host; the token stays there and is never shown here."]
        if let repo = github.repo { lines.append("Repository \(repo)") }
        return AccountsFormRow(title: "GitHub", value: lines.joined(separator: "\n"), identifier: "diagGithub")
    }

    private func report(_ found: DiagnosticsFacts) -> String {
        var lines = [
            "mu home: \(found.muHome)",
            "Profile: \(found.profile ?? "Default")",
            "System: \(found.os) \(found.arch)",
            "Wire: \(found.minWire)-\(found.wire)",
            "Gateway: \(found.gateway)",
            "GitHub: " + (found.github.signedIn ? "host signed in" : "host not signed in")
                + (found.github.repo.map { ", repository \($0)" } ?? ""),
        ]
        for file in found.files {
            lines.append("\(fileTitle(file)): \(file.path)" + (file.exists ? "" : " (not created)"))
        }
        lines.append("Findings:")
        if found.findings.isEmpty { lines.append("  none") }
        for finding in found.findings {
            lines.append("  [\(severityWord(finding.severity))] \(finding.id): \(finding.message)")
            for step in finding.fix { lines.append("    fix: \(step)") }
        }
        for warning in found.warnings { lines.append("Warning: \(warning)") }
        return lines.joined(separator: "\n")
    }

    override func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        let cell = super.tableView(tableView, cellForRowAt: indexPath)
        if let symbol = symbols[cell.accessibilityIdentifier ?? ""] { addRowSymbol(cell, name: symbol.name, color: symbol.color) }
        return cell
    }
}
