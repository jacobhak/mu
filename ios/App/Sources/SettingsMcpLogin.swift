import UIKit

final class McpLoginController: AccountsFormController {
    private struct Running: Equatable {
        let channel: HostChannel
        let flow: UInt64

        static func == (lhs: Running, rhs: Running) -> Bool {
            lhs.channel === rhs.channel && lhs.flow == rhs.flow
        }
    }

    private let name: String
    private let progress = UIActivityIndicatorView(style: .medium)
    private var running: Running?
    private var active = false
    private var starting = false
    private var settling = false
    private var cancelStart = false
    private var sending = false
    private var link: (url: URL, authority: String)?
    private var refusedLink = false
    private var notice = ""
    private var status = "Not signed in on this screen"
    private var warning = false

    init(host: SettingsHost, name: String) {
        self.name = name
        super.init(host: host, title: "OAuth · \(name)", identifier: "settingsMcpLogin")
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
            cancel()
        }
    }

    override func load(done: @escaping (Result<[AccountsFormSection], Error>) -> Void) {
        done(.success(rows()))
    }

    private func redraw() {
        if starting || settling || sending {
            navigationItem.rightBarButtonItem = UIBarButtonItem(customView: progress)
            progress.startAnimating()
        } else {
            progress.stopAnimating()
            navigationItem.rightBarButtonItem = nil
        }
        render(rows())
    }

    private func rows() -> [AccountsFormSection] {
        var rows = [AccountsFormRow(title: status, identifier: "settingsMcpLoginStatus", warning: warning)]
        if !notice.isEmpty {
            rows.append(AccountsFormRow(title: notice, identifier: "settingsMcpLoginNotice"))
        }
        if let link, running != nil {
            rows.append(AccountsFormRow(title: "Open the sign-in page", value: link.authority,
                                        identifier: "settingsMcpLoginOpen", kind: .action) { [weak self] in
                self?.open(link.url, authority: link.authority)
            })
        } else if refusedLink {
            rows.append(AccountsFormRow(title: "The sign-in link is not a valid HTTPS address", identifier: "settingsMcpLoginUnsafe", warning: true))
        }
        if running != nil && !sending {
            rows.append(AccountsFormRow(title: "Paste redirect URL", identifier: "settingsMcpLoginPaste", kind: .action) { [weak self] in
                self?.paste()
            })
        }
        if running != nil || (starting && !cancelStart) {
            rows.append(AccountsFormRow(title: "Cancel sign-in", identifier: "settingsMcpLoginCancel", kind: .destructive) { [weak self] in
                self?.cancel()
            })
        } else if !starting && !settling {
            rows.append(AccountsFormRow(title: "Sign in", identifier: "settingsMcpLoginStart", kind: .action) { [weak self] in
                self?.start()
            })
        }
        return [AccountsFormSection(title: "Sign in on the SSH host", rows: rows,
                                    footer: "If the browser cannot reach the SSH host, copy the final redirect URL from the browser and paste it here. Tokens stay on the host.")]
    }

    private func start() {
        guard active, !starting, !settling, running == nil else { return }
        starting = true
        cancelStart = false
        status = "Sign-in pending"
        warning = false
        notice = ""
        redraw()
        let (host, name) = (self.host, self.name)
        host.load({ channel in Running(channel: channel, flow: try channel.mcpLoginStart(name: name)) }) { [weak self] result in
            guard let self, self.active else {
                if case .success(let run) = result { Self.cancel(run, on: host) { _ in } }
                return
            }
            self.starting = false
            switch result {
            case .success(let run):
                self.running = run
                if self.cancelStart { self.cancel() } else { self.poll(run) }
            case .failure(let error):
                self.status = self.cancelStart ? "Sign-in cancelled" : accountsMessage(error)
                self.warning = !self.cancelStart
            }
            self.redraw()
        }
    }

    private func poll(_ run: Running) {
        guard active, running == run else { return }
        host.load({ channel in
            guard channel === run.channel else { throw AccountsMessage(text: "The sign-in connection closed.") }
            return try channel.mcpLoginPoll(flow: run.flow, millis: 500)
        }) { [weak self] result in
            guard let self, self.active, self.running == run else { return }
            switch result {
            case .success(let events):
                for event in events {
                    self.receive(event, run: run)
                    if self.running != run { return }
                }
                if !events.isEmpty { self.redraw() }
                self.poll(run)
            case .failure(let error):
                self.finish(accountsMessage(error), warning: true)
            }
        }
    }

    private func receive(_ event: McpLoginStep, run: Running) {
        switch event {
        case .link(let url, let authority):
            if let parts = URLComponents(string: url), parts.scheme == "https", let host = parts.host, !host.isEmpty,
               parts.user == nil, parts.password == nil, let address = parts.url {
                link = (address, authority)
                refusedLink = false
            } else {
                link = nil
                refusedLink = true
            }
        case .unsafeLink:
            link = nil
            refusedLink = true
        case .notice(let text):
            notice = text
        case .done(let error):
            if let error {
                finish(error, warning: true)
            } else {
                settling = true
                finish("Signed in")
                let name = self.name
                host.load({ channel in
                    guard channel === run.channel else { throw AccountsMessage(text: "The sign-in connection closed.") }
                    return try channel.mcpAfterLogin(name: name)
                }) { [weak self] result in
                    guard let self, self.active else { return }
                    self.settling = false
                    switch result {
                    case .success(let tools): self.finish("Signed in · \(tools) tools")
                    case .failure(let error): self.finish("Signed in, but could not list tools: \(accountsMessage(error))", warning: true)
                    }
                }
            }
        }
    }

    private func open(_ url: URL, authority: String) {
        confirm(title: "Open \(authority)?", message: "It opens outside mu, in the system's browser.",
                action: "Open", destructive: false) { [weak self] in
            guard let self, self.active, self.running != nil, self.link?.url == url else { return }
            UIApplication.shared.open(url)
        }
    }

    private func paste() {
        guard let run = running, !sending else { return }
        prompt(title: "Redirect URL", placeholder: "Paste the redirect URL", secret: true,
               identifier: "settingsMcpRedirectInput", action: "Send") { [weak self] text in
            guard let self, self.active, self.running == run, !self.sending else { return }
            self.sending = true
            self.redraw()
            self.host.load({ channel in
                guard channel === run.channel else { throw AccountsMessage(text: "The sign-in connection closed.") }
                try channel.mcpLoginPaste(flow: run.flow, text: text)
            }) { [weak self] result in
                guard let self, self.active, self.running == run else { return }
                self.sending = false
                if case .failure(let error) = result {
                    self.status = accountsMessage(error)
                    self.warning = true
                }
                self.redraw()
            }
        }
    }

    private func cancel() {
        if starting {
            cancelStart = true
            redraw()
            return
        }
        guard let run = running else { return }
        settling = true
        finish("Cancelling sign-in")
        Self.cancel(run, on: host) { [weak self] result in
            guard let self, self.active else { return }
            self.settling = false
            switch result {
            case .success: self.finish("Sign-in cancelled")
            case .failure(let error): self.finish("Could not cancel sign-in: \(accountsMessage(error))", warning: true)
            }
        }
    }

    private static func cancel(_ run: Running, on host: SettingsHost, done: @escaping (Result<Void, Error>) -> Void) {
        host.load({ channel in
            guard channel === run.channel else { return }
            try channel.mcpLoginCancel(flow: run.flow)
        }, done: done)
    }

    private func finish(_ message: String, warning: Bool = false) {
        running = nil
        notice = ""
        link = nil
        refusedLink = false
        sending = false
        status = message
        self.warning = warning
        if active { redraw() }
    }
}
