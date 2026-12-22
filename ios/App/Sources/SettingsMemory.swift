import UIKit

func makeMemorySettings(host: SettingsHost, scope: String) -> UIViewController {
    MemorySettingsController(host: host)
}

private final class MemorySettingsController: AccountsFormController {
    private var directory = ""

    init(host: SettingsHost) {
        super.init(host: host, title: "Memory", identifier: "settingsMemoryList")
    }

    required init?(coder: NSCoder) { fatalError() }

    override func load(done: @escaping (Result<[AccountsFormSection], Error>) -> Void) {
        let dir = directory
        host.load({ try $0.memoryFiles(dir: dir) }, done: { [weak self] result in
            guard let self else { return }
            done(result.map { self.contents($0) })
        })
    }

    private func contents(_ facts: MemoryFiles) -> [AccountsFormSection] {
        let files = facts.files.enumerated().map { index, file in
            AccountsFormRow(title: file.label, value: "\(file.size) of \(file.cap) characters", identifier: "settingsMemoryFile-\(index)",
                            kind: .disclosure, warning: file.size > file.cap) { [weak self] in
                self?.openFile(title: file.label, path: file.path)
            }
        }
        let notes = facts.notes.map { note in
            AccountsFormRow(title: note.slug, value: note.description, identifier: "settingsMemoryNote-\(note.slug)", kind: .disclosure) { [weak self] in
                self?.openFile(title: note.slug, path: note.path)
            }
        }
        let history = AccountsFormRow(title: "History", value: facts.history ? "Last 50 changes" : "No history yet",
                                      identifier: "settingsMemoryHistory", kind: .disclosure) { [weak self] in
            guard let self else { return }
            self.navigationController?.pushViewController(MemoryHistoryController(host: self.host), animated: true)
        }
        let review = AccountsFormRow(title: "Background review", identifier: "settingsMemoryReview",
                                     kind: .toggle(facts.review, { [weak self] on in
            self?.perform("Could not change background review", work: { try $0.memorySetReview(on: on) }) { _ in }
        }))
        let caps = facts.files.enumerated().map { index, file in
            let project = index == 1
            let name = project ? "Repository character limit" : "User character limit"
            return AccountsFormRow(title: name, value: "\(file.cap)", identifier: "settingsMemoryLimit-\(index)", kind: .disclosure) { [weak self] in
                self?.changeLimit(title: name, project: project, cap: file.cap)
            }
        }
        let directory = AccountsFormRow(title: "Project directory", value: facts.checkout, identifier: "settingsMemoryDirectory",
                                        kind: .disclosure) { [weak self] in
            self?.chooseDirectory(checkout: facts.checkout)
        }
        let queue = facts.queue == 1 ? "1 review queued" : "\(facts.queue) reviews queued"
        var sections = [AccountsFormSection(title: "Files", rows: files, footer: nil)]
        if !notes.isEmpty { sections.append(AccountsFormSection(title: "Notes", rows: notes, footer: nil)) }
        sections += [AccountsFormSection(title: "Changes", rows: [history], footer: nil),
                     AccountsFormSection(title: "Configuration", rows: [review] + caps,
                                         footer: "Applies to this host profile. \(queue)."),
                     AccountsFormSection(title: "Location", rows: [directory],
                                         footer: "Repository memory is shared by worktrees of the same checkout.")]
        return sections
    }

    private func openFile(title: String, path: String) {
        let editor = MemoryDocumentController(host: host, title: title, document: .file(dir: directory, path: path))
        let nav = UINavigationController(rootViewController: editor)
        nav.modalPresentationStyle = .fullScreen
        present(nav, animated: true)
    }

    private func chooseDirectory(checkout: String) {
        prompt(title: "Project directory", message: "Enter an absolute directory on the host. Clear the field to use the host's starting directory.",
               placeholder: "/path/to/project", text: checkout, identifier: "settingsMemoryDirectoryField", action: "Use") { [weak self] value in
            guard let self else { return }
            let dir = value.trimmingCharacters(in: .whitespacesAndNewlines)
            self.perform("Could not open project memory", work: { try $0.memoryFiles(dir: dir) }) { [weak self] _ in
                self?.directory = dir
            }
        }
    }

    private func changeLimit(title: String, project: Bool, cap: UInt64) {
        prompt(title: title, message: "A positive limit in characters. Lowering it does not truncate existing memory.",
               placeholder: "Characters", text: "\(cap)", identifier: "settingsMemoryLimitField") { [weak self] value in
            guard let self else { return }
            guard let cap = Int64(value.trimmingCharacters(in: .whitespacesAndNewlines)), cap > 0 else {
                self.presentNotice(title: "Invalid character limit", message: "Enter a positive whole number.")
                return
            }
            self.perform("Could not save character limit", work: { try $0.memorySetCap(project: project, cap: cap) }) { _ in }
        }
    }
}

private final class MemoryHistoryController: AccountsFormController {
    init(host: SettingsHost) {
        super.init(host: host, title: "Memory History", identifier: "settingsMemoryHistoryList")
    }

    required init?(coder: NSCoder) { fatalError() }

    override func load(done: @escaping (Result<[AccountsFormSection], Error>) -> Void) {
        host.load({ try $0.memoryHistory() }, done: { [weak self] result in
            guard let self else { return }
            done(result.map { self.contents($0) })
        })
    }

    private func contents(_ log: MemoryHistory) -> [AccountsFormSection] {
        let rows = log.commits.map { commit in
            let detail = ([String(commit.sha.prefix(7)), commit.time] + commit.files).joined(separator: " · ")
            return AccountsFormRow(title: commit.message, value: detail, identifier: "settingsMemoryCommit-\(commit.sha.prefix(7))",
                                   kind: .disclosure) { [weak self] in
                guard let self else { return }
                let patch = MemoryDocumentController(host: self.host, title: "Memory Change", document: .commit(commit))
                self.navigationController?.pushViewController(patch, animated: true)
            }
        }
        let empty = AccountsFormRow(title: "No memory history yet", identifier: "settingsMemoryNoHistory")
        return [AccountsFormSection(title: "", rows: rows.isEmpty ? [empty] : rows,
                                    footer: log.history ? nil : "Nothing has been committed, or Git is unavailable on the host.")]
    }
}
