import UIKit

/// The host's ChatGPT sign-in. The host mints the flow id, sends the URL and Done on the same stream, and keeps the
/// tokens until Save. The device opens only the permitted link, after confirmation, and never shows a pasted redirect.
final class ChatgptController: AccountsFormController {
    private var facts: ChatgptFacts?
    private var registered = false
    private var generation = 0
    private var flow: UInt64?
    private var starting = false
    private var active = false
    private var waiting = false
    private var polling = false
    private var link: ChatgptLink?
    private var notice = ""
    private var revoke: UInt64?

    init(host: SettingsHost) {
        super.init(host: host, title: "ChatGPT", identifier: "settingsChatgpt")
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewWillAppear(_ animated: Bool) {
        active = true
        super.viewWillAppear(animated)
    }

    override func viewWillDisappear(_ animated: Bool) {
        super.viewWillDisappear(animated)
        if isMovingFromParent || navigationController?.isBeingDismissed == true {
            active = false
            cancelFlow(showMessage: false)
        }
    }

    override func load(done: @escaping (Result<[AccountsFormSection], Error>) -> Void) {
        if starting || flow != nil {
            done(.success(build()))
            return
        }
        host.load({ channel in (try channel.accountRows().chatgpt, try channel.chatgptStatus() != nil) }) { [weak self] result in
            guard let self else { return }
            done(result.map { facts, registered in
                self.facts = facts
                self.registered = registered
                return self.build()
            })
        }
    }

    private func refresh() { render(build()) }

    private func build() -> [AccountsFormSection] {
        var rows: [AccountsFormRow] = []
        if let facts {
            rows.append(AccountsFormRow(title: "Account", value: facts.detail, identifier: "settingsChatgptStatus"))
        }
        if !notice.isEmpty {
            rows.append(AccountsFormRow(title: notice, identifier: "settingsChatgptNotice"))
        }
        if let link {
            if link.openable {
                rows.append(AccountsFormRow(title: "Open the sign-in page", value: link.host, identifier: "settingsChatgptOpen", kind: .action) { [weak self] in
                    self?.open(link)
                })
            } else {
                rows.append(AccountsFormRow(title: "The link is not on the ChatGPT sign-in host", identifier: "settingsChatgptUnsafe", warning: true))
            }
        }
        if starting || flow != nil {
            if waiting, flow != nil {
                rows.append(AccountsFormRow(title: "Paste the redirect URL…", identifier: "settingsChatgptPaste", kind: .action) { [weak self] in
                    self?.paste()
                })
            }
            rows.append(AccountsFormRow(title: "Cancel sign-in", identifier: "settingsChatgptCancel", kind: .destructive) { [weak self] in
                self?.cancelFlow(showMessage: true)
            })
        } else {
            if facts?.signedIn == true {
                rows.append(AccountsFormRow(title: "Sign out", identifier: "settingsChatgptSignOut", kind: .destructive) { [weak self] in self?.dropAccount(forget: false) })
            } else {
                rows.append(AccountsFormRow(title: "Continue with ChatGPT", identifier: "settingsChatgptStart", kind: .action) { [weak self] in self?.start() })
            }
            if registered {
                rows.append(AccountsFormRow(title: "Forget this registration", identifier: "settingsChatgptForget", kind: .destructive) { [weak self] in self?.dropAccount(forget: true) })
            }
        }
        if let revoke {
            rows.append(AccountsFormRow(title: "Revoke the sign-in", identifier: "settingsChatgptRevoke", kind: .destructive) { [weak self] in self?.confirmRevoke(revoke) })
        }
        return [AccountsFormSection(title: "ChatGPT", rows: rows,
                                    footer: link == nil ? nil : "If the browser cannot reach the host, paste the final redirect URL here to finish.")]
    }

    private func start() {
        guard !starting, flow == nil else { return }
        generation += 1
        let attempt = generation
        starting = true
        waiting = true
        notice = "Sign-in requested"
        refresh()
        let host = host
        host.load({ channel in try channel.chatgptStart() }) { [weak self] result in
            guard let self, active, starting, generation == attempt else {
                if case .success(let id) = result { host.load({ channel in try channel.chatgptCancel(flow: id) }) { _ in } }
                return
            }
            starting = false
            switch result {
            case .success(let id):
                flow = id
                notice = "Sign-in pending"
                refresh()
                poll()
            case .failure(let error):
                waiting = false
                notice = ""
                refresh()
                presentFailure(error, title: "Could not start sign-in")
            }
        }
    }

    private func poll() {
        guard active, waiting, !polling, let id = flow else { return }
        polling = true
        host.load({ channel in try channel.chatgptPoll(flow: id, millis: 500) }) { [weak self] result in
            guard let self else { return }
            polling = false
            guard active, waiting, flow == id else {
                poll()
                return
            }
            switch result {
            case .failure(let error):
                clear()
                reload()
                presentFailure(error, title: "Could not finish sign-in")
            case .success(let step):
                if let found = step.link { link = found }
                if let message = step.notices.last { notice = message }
                if let done = step.done {
                    finish(id, error: done.error)
                } else {
                    if step.link != nil || !step.notices.isEmpty { refresh() }
                    poll()
                }
            }
        }
    }

    private func open(_ link: ChatgptLink) {
        guard let url = URL(string: link.url), link.openable, url.host?.lowercased() == link.host.lowercased() else { return }
        confirm(title: "Open \(link.host)?", message: "It opens outside mu, in the system's browser.", action: "Open", destructive: false) { [weak self] in
            guard let self, active, waiting else { return }
            UIApplication.shared.open(url)
        }
    }

    private func paste() {
        guard let id = flow, waiting else { return }
        prompt(title: "Redirect URL", message: "Paste the browser's final address. The code is sent to the host and never shown again.",
               placeholder: "Paste the full URL", secret: true, identifier: "settingsChatgptRedirect", action: "Send") { [weak self] text in
            guard let self, active, waiting, flow == id, !text.isEmpty else { return }
            notice = "Redirect submitted"
            refresh()
            host.load({ channel in try channel.chatgptPaste(flow: id, text: text) }) { [weak self] result in
                guard let self, active, flow == id else { return }
                if case .failure(let error) = result {
                    clear()
                    reload()
                    presentFailure(error, title: "Could not send the redirect")
                }
            }
        }
    }

    private func clear() {
        flow = nil
        waiting = false
        link = nil
        notice = ""
    }

    private func cancelFlow(showMessage: Bool) {
        guard starting || waiting else { return }
        generation += 1
        starting = false
        let id = flow
        clear()
        if showMessage {
            notice = "Sign-in cancelled; nothing changed."
            refresh()
        }
        guard let id else { return }
        host.load({ channel in try channel.chatgptCancel(flow: id) }) { [weak self] result in
            guard let self, showMessage, active else { return }
            if case .failure(let error) = result { presentFailure(error, title: "Could not cancel sign-in") }
            reload()
        }
    }

    private func finish(_ id: UInt64, error: String?) {
        waiting = false
        link = nil
        if let error {
            clear()
            reload()
            presentNotice(title: "ChatGPT sign-in did not finish", message: "\(error). Nothing was saved.")
            return
        }
        notice = "Save requested"
        refresh()
        perform("Could not save the sign-in", work: { channel -> (Result<ChatgptSaved, Error>, ChatgptFacts?) in
            let result = Result { try channel.chatgptSave(flow: id) }
            return (result, try? channel.accountRows().chatgpt)
        }) { [weak self] saved in
            guard let self else { return }
            clear()
            if let facts = saved.1 { self.facts = facts }
            refresh()
            switch saved.0 {
            case .success(let done): presentNotice(title: "Signed in", message: done.notice)
            case .failure(let error): presentFailure(error, title: "Could not save the sign-in")
            }
        }
    }

    private func dropAccount(forget: Bool) {
        let title = forget ? "Forget the registration?" : "Sign out of ChatGPT?"
        let stop = "openai-chatgpt/* models stop running until you sign in again."
        let message = forget
            ? "\(stop) The next sign-in may use another ChatGPT account. The old app stays listed under your ChatGPT settings, apps, until you disconnect it there."
            : stop
        confirm(title: title, message: message, action: forget ? "Forget" : "Sign out") { [weak self] in
            self?.perform(forget ? "Could not forget the registration" : "Could not sign out", work: { channel in
                if forget { return try channel.chatgptForget() }
                return try channel.chatgptSignOut()
            }) { [weak self] gone in
                guard let self else { return }
                if let token = gone?.revoke { revoke = token }
                notice = gone?.notice ?? "Not signed in with ChatGPT."
                refresh()
            }
        }
    }

    private func confirmRevoke(_ id: UInt64) {
        confirm(title: "Revoke the sign-in?", message: "The host asks the issuer to revoke the dropped sign-in's refresh token. You can also disconnect mu in ChatGPT settings, under Apps.", action: "Revoke") { [weak self] in
            self?.perform("Could not revoke the sign-in", work: { channel in try channel.chatgptRevoke(revoke: id) }) { [weak self] _ in
                self?.revoke = nil
                self?.notice = "ChatGPT sign-in revoked."
                self?.refresh()
            }
        }
    }
}
