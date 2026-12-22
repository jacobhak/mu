import UIKit

func makeDependenciesSettings(host: SettingsHost, scope: String) -> UIViewController {
    DependenciesSettingsViewController(host: host, scope: scope)
}

private extension DependencyAction {
    var title: String {
        switch self {
        case .install: return "Install"
        case .update: return "Update"
        case .remove: return "Remove"
        case .activate: return "Activate"
        }
    }
}

private final class DependenciesSettingsViewController: AccountsFormController {
    private enum Phase { case idle, planning, starting, running, cancelling }

    private let scope: String
    private var dependency: DependencyInfo?
    private var phase: Phase = .idle
    private var output = ""
    private var notice: (title: String, detail: String, warning: Bool)?
    private let activity = UIActivityIndicatorView(style: .medium)
    private var checkButton: UIBarButtonItem?
    private var previousModalLock: Bool?
    private var runChannel: HostChannel?

    init(host: SettingsHost, scope: String, dependency: DependencyInfo? = nil) {
        self.scope = scope
        self.dependency = dependency
        super.init(host: host, title: dependency?.label ?? "Dependencies",
                   identifier: dependency == nil ? "settingsDependenciesList" : "settingsDependencyDetail")
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        let check = UIBarButtonItem(systemItem: .refresh, primaryAction: UIAction { [weak self] _ in
            self?.reload()
        })
        check.accessibilityLabel = "Check again"
        check.accessibilityIdentifier = "settingsDependenciesCheck"
        checkButton = check
        activity.accessibilityIdentifier = "settingsDependencyProgress"
        navigationItem.rightBarButtonItem = check
    }

    override func load(done: @escaping (Result<[AccountsFormSection], Error>) -> Void) {
        guard phase == .idle else {
            done(.success(sections))
            return
        }
        host.load({ channel in try channel.dependencies() }) { [weak self] result in
            guard let self else { return }
            done(result.map { [weak self] found in
                guard let self else { return [] }
                if let current = self.dependency {
                    guard let checked = found.first(where: { $0.id == current.id }) else {
                        return [AccountsFormSection(title: "On the host", rows: [
                            AccountsFormRow(title: "This dependency is no longer listed", identifier: "settingsDependencyMissing"),
                        ])]
                    }
                    self.dependency = checked
                    return self.details(checked)
                }
                return self.catalog(found)
            })
        }
    }

    private func catalog(_ found: [DependencyInfo]) -> [AccountsFormSection] {
        let rows = found.map { [weak self] dep in
            AccountsFormRow(title: dep.label, value: dep.summary, identifier: "settingsDependency-\(dep.id)",
                            kind: .disclosure, warning: dep.warning) { [weak self] in
                guard let self else { return }
                let detail = DependenciesSettingsViewController(host: self.host, scope: self.scope, dependency: dep)
                self.navigationController?.pushViewController(detail, animated: true)
            }
        }
        let empty = AccountsFormRow(title: "No dependencies reported", identifier: "settingsDependenciesEmpty")
        return [AccountsFormSection(title: scope == "sample" ? "Sample workspace" : "On the SSH host",
                                    rows: rows.isEmpty ? [empty] : rows,
                                    footer: "Checks do not download anything. Review the host’s plan before making changes.")]
    }

    private func details(_ dep: DependencyInfo) -> [AccountsFormSection] {
        var sections: [AccountsFormSection] = []
        if let notice {
            sections.append(AccountsFormSection(title: "Result", rows: [
                AccountsFormRow(title: notice.title, value: notice.detail,
                                identifier: "settingsDependencyResult", warning: notice.warning),
            ]))
        }
        if phase == .starting || phase == .running || phase == .cancelling {
            var rows = [AccountsFormRow(title: phase == .cancelling ? "Cancel requested" : "Operation on the host",
                                        value: output, identifier: "settingsDependencyOutput")]
            if phase == .running {
                rows.append(AccountsFormRow(title: "Cancel operation", identifier: "settingsDependencyCancel",
                                            kind: .destructive) { [weak self] in self?.cancel() })
            }
            sections.append(AccountsFormSection(title: "Progress", rows: rows))
        }
        var facts = [AccountsFormRow(title: "Status", value: dep.summary,
                                     identifier: "settingsDependencyState", warning: dep.warning)]
        if let path = dep.path {
            facts.append(AccountsFormRow(title: "Host path", value: path,
                                         identifier: "settingsDependencyPath", monospaced: true))
        }
        if let detail = dep.detail {
            facts.append(AccountsFormRow(title: "Details", value: detail, identifier: "settingsDependencyNotes"))
        }
        sections.append(AccountsFormSection(title: "On the host", rows: facts, footer: dep.purpose))
        if !dep.actions.isEmpty && phase == .idle {
            let rows = dep.actions.map { [weak self] action in
                AccountsFormRow(title: dep.external ? "Installation guidance" : action.title,
                                identifier: "settingsDependencyAction-\(action.title)",
                                kind: action == .remove ? .destructive : .action) { [weak self] in
                    self?.plan(dep, action: action)
                }
            }
            sections.append(AccountsFormSection(title: "Actions", rows: rows))
        } else if dep.actions.isEmpty && !dep.guidance.isEmpty {
            sections.append(AccountsFormSection(title: "Guidance", rows: [
                AccountsFormRow(title: dep.guidance.joined(separator: "\n"), identifier: "settingsDependencyGuidance"),
            ]))
        }
        return sections
    }

    private func redraw() {
        if phase == .idle {
            activity.stopAnimating()
            navigationItem.rightBarButtonItem = checkButton
        } else {
            activity.startAnimating()
            navigationItem.rightBarButtonItem = UIBarButtonItem(customView: activity)
        }
        if let dependency { render(details(dependency)) }
    }

    private func plan(_ dep: DependencyInfo, action: DependencyAction) {
        guard phase == .idle else { return }
        phase = .planning
        notice = nil
        redraw()
        host.load({ channel in
            (try channel.dependencyPlan(id: dep.id, label: dep.label, action: action), channel)
        }) { [weak self] result in
            guard let self, self.navigationController?.topViewController === self, self.viewIfLoaded?.window != nil else { return }
            self.phase = .idle
            self.redraw()
            switch result {
            case .success((.confirm(let token, let detail), let plannedOn)):
                self.confirm(title: "\(action.title) \(dep.label)?", message: detail,
                             action: action.title, destructive: action == .remove) { [weak self] in
                    self?.run(token: token, plannedOn: plannedOn)
                }
            case .success((.guidance(let detail), _)):
                self.presentNotice(title: "Installation guidance", message: detail)
            case .failure(let error):
                self.presentFailure(error, title: "Could not plan the change")
            }
        }
    }

    private func run(token: String, plannedOn: HostChannel) {
        guard phase == .idle else { return }
        phase = .starting
        output = ""
        previousModalLock = navigationController?.isModalInPresentation
        navigationController?.isModalInPresentation = true
        navigationItem.setHidesBackButton(true, animated: false)
        redraw()
        host.load({ channel in
            guard channel === plannedOn else { throw AccountsMessage(text: "The host connection changed. Review a new plan.") }
            try channel.dependencyRun(token: token)
        }) { [weak self] result in
            guard let self else { return }
            switch result {
            case .success:
                self.runChannel = plannedOn
                self.phase = .running
                self.redraw()
                self.poll()
            case .failure(let error):
                self.finish("Could not start the operation", detail: accountsMessage(error), warning: true)
            }
        }
    }

    private func poll() {
        guard let runChannel else { return }
        host.load({ channel in
            guard channel === runChannel else { throw AccountsMessage(text: "The host connection changed during the operation.") }
            return try channel.dependencyPoll(millis: 500)
        }) { [weak self] result in
            guard let self else { return }
            switch result {
            case .success(let steps):
                for step in steps {
                    switch step {
                    case .output(let line):
                        self.output = line
                    case .completed(let summary):
                        self.finish("Completed", detail: summary, warning: false)
                        return
                    case .failed(let reason):
                        self.finish("Operation ended", detail: reason, warning: true)
                        return
                    }
                }
                if !steps.isEmpty { self.redraw() }
                self.poll()
            case .failure(let error):
                self.finish("Could not read progress", detail: accountsMessage(error), warning: true)
            }
        }
    }

    private func cancel() {
        guard phase == .running, let runChannel else { return }
        phase = .cancelling
        redraw()
        host.load({ channel in
            guard channel === runChannel else { throw AccountsMessage(text: "The host connection changed during the operation.") }
            try channel.dependencyCancel()
        }) { [weak self] result in
            guard let self, self.phase == .cancelling else { return }
            if case .failure(let error) = result {
                self.phase = .running
                self.notice = ("Could not cancel", accountsMessage(error), true)
                self.redraw()
            }
        }
    }

    private func finish(_ title: String, detail: String, warning: Bool) {
        phase = .idle
        runChannel = nil
        if let previousModalLock { navigationController?.isModalInPresentation = previousModalLock }
        previousModalLock = nil
        navigationItem.setHidesBackButton(false, animated: false)
        notice = (title, detail, warning)
        redraw()
        reload()
    }
}
