import UIKit

/// The gateway plugin runs its sign-in on the host. This screen shows its steps and answers its prompts.
final class GatewayLoginController: AccountsFormController {
    private enum Phase { case idle, starting, running, cancelling }

    private let login: GatewayLoginRow
    private var phase: Phase = .idle
    private var active = false
    private var polling = false
    private var cancelDeadline: Date?
    private var attempt = 0
    private var link: GatewayLoginLink?
    private var refusedLink = false
    private var question: (label: String, secret: Bool)?
    private var questionID = 0
    private var sending = false
    private var notices: [String] = []
    private var status: (title: String, detail: String, warning: Bool)?

    init(host: SettingsHost, login: GatewayLoginRow) {
        self.login = login
        super.init(host: host.forGatewaySignIn(), title: login.label, identifier: "settingsGatewayLogin")
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewWillAppear(_ animated: Bool) {
        active = true
        super.viewWillAppear(animated)
        poll()
    }

    override func viewWillDisappear(_ animated: Bool) {
        super.viewWillDisappear(animated)
        if isMovingFromParent || navigationController?.isBeingDismissed == true {
            active = false
            cancel()
        }
    }

    override func load(done: @escaping (Result<[AccountsFormSection], Error>) -> Void) {
        done(.success(build()))
    }

    private let progress = UIActivityIndicatorView(style: .medium)

    private func redraw() {
        if phase == .starting || phase == .cancelling || sending {
            progress.startAnimating()
            navigationItem.rightBarButtonItem = UIBarButtonItem(customView: progress)
        } else {
            progress.stopAnimating()
            navigationItem.rightBarButtonItem = nil
        }
        render(build())
    }

    private func build() -> [AccountsFormSection] {
        var rows: [AccountsFormRow] = []
        if let status {
            rows.append(AccountsFormRow(title: status.title, value: status.detail,
                                        identifier: "settingsGatewayLoginStatus", warning: status.warning))
        }
        if phase == .running {
            if let link, browserURL(link) != nil {
                rows.append(AccountsFormRow(title: "Open the sign-in page", value: link.authority,
                                            identifier: "settingsGatewayLoginOpen", kind: .action) { [weak self] in
                    self?.open(link)
                })
            } else if refusedLink || link != nil {
                rows.append(AccountsFormRow(title: "The sign-in link is not a valid HTTPS address",
                                            identifier: "settingsGatewayLoginUnsafe", warning: true))
            }
            if let question, !sending {
                rows.append(AccountsFormRow(title: question.label, identifier: "settingsGatewayLoginPrompt", kind: .action) { [weak self] in
                    self?.answer()
                })
            }
        }
        if phase == .idle {
            rows.append(AccountsFormRow(title: "Sign in through the gateway", identifier: "settingsGatewayLoginStart", kind: .action) { [weak self] in
                self?.start()
            })
        } else if phase != .cancelling {
            rows.append(AccountsFormRow(title: "Cancel sign-in", identifier: "settingsGatewayLoginCancel", kind: .destructive) { [weak self] in
                self?.cancel()
            })
        }
        var sections = [AccountsFormSection(title: "Gateway sign-in", rows: rows,
                                            footer: "The gateway plugin signs in on the SSH host.")]
        if !notices.isEmpty {
            sections.append(AccountsFormSection(title: "From the gateway", rows: [
                AccountsFormRow(title: notices.joined(separator: "\n"), identifier: "settingsGatewayLoginNotices"),
            ]))
        }
        return sections
    }

    private func start() {
        guard phase == .idle else { return }
        attempt += 1
        phase = .starting
        status = ("Sign-in pending", "", false)
        notices.removeAll()
        redraw()
        let (host, provider) = (self.host, login.provider)
        host.load({ channel in try channel.gatewayLoginStart(provider: provider) }) { [self] result in
            switch result {
            case .success:
                if self.phase == .cancelling {
                    self.sendCancel()
                } else {
                    self.phase = .running
                    self.status = ("Sign-in pending", "", false)
                    self.redraw()
                    self.poll()
                }
            case .failure(let error):
                self.finish("Could not start sign-in", detail: accountsMessage(error), warning: true)
            }
        }
    }

    private func poll() {
        let finishingCancel = phase == .cancelling && cancelDeadline.map { $0 > Date() } == true
        guard active || finishingCancel, !polling, phase == .running || phase == .cancelling else { return }
        polling = true
        host.load({ channel in try channel.gatewayLoginPoll(millis: 500) }) { [self] result in
            self.polling = false
            switch result {
            case .success(let steps):
                for step in steps {
                    self.show(step)
                    if self.phase == .idle { return }
                }
                if !steps.isEmpty { self.redraw() }
                self.poll()
            case .failure(let error):
                self.finish("Could not read sign-in progress", detail: accountsMessage(error), warning: true)
            }
        }
    }

    private func show(_ step: GatewayLoginStep) {
        switch step {
        case .url(let link):
            self.link = link
            refusedLink = link == nil
        case .prompt(let label, let secret):
            questionID += 1
            question = (label, secret)
        case .notice(let text):
            notices.append(text)
            if notices.count > 40 { notices.removeFirst() }
        case .done(let error):
            if let error {
                finish("Sign-in ended", detail: error, warning: true)
            } else {
                finish("Signed in")
                refreshModels()
            }
        }
    }

    private func browserURL(_ link: GatewayLoginLink) -> URL? {
        guard let address = URLComponents(string: link.url), address.scheme == "https",
              address.user == nil, address.password == nil, let host = address.host, !host.isEmpty else { return nil }
        return address.url
    }

    private func open(_ link: GatewayLoginLink) {
        guard let url = browserURL(link) else { return }
        confirm(title: "Open \(link.authority)?", message: "It opens outside mu, in the system's browser.",
                action: "Open", destructive: false) { [weak self] in
            guard let self, self.active, self.phase == .running, self.link?.url == link.url else { return }
            UIApplication.shared.open(url)
        }
    }

    private func answer() {
        guard let question else { return }
        let id = questionID
        prompt(title: question.label, placeholder: "Answer", secret: question.secret,
               identifier: "settingsGatewayLoginInput", action: "Send") { [weak self] text in
            guard let self, self.active, self.phase == .running, self.questionID == id, !self.sending else { return }
            self.sendAnswer(text, question: id)
        }
    }

    private func sendAnswer(_ text: String, question id: Int) {
        let attempt = self.attempt
        sending = true
        redraw()
        host.load({ channel in try channel.gatewayLoginInput(text: text) }) { [weak self] result in
            guard let self, self.attempt == attempt else { return }
            self.sending = false
            guard self.phase == .running else { return }
            switch result {
            case .success:
                if self.questionID == id { self.question = nil }
                self.status = ("Sign-in pending", "", false)
            case .failure(let error):
                self.status = ("Could not send the answer", accountsMessage(error), true)
            }
            self.redraw()
        }
    }

    private func cancel() {
        let started = phase == .running
        guard started || phase == .starting else { return }
        phase = .cancelling
        if active { redraw() }
        if started { sendCancel() }
    }

    private func sendCancel() {
        let attempt = self.attempt
        host.load({ channel in try channel.gatewayLoginCancel() }) { [self] result in
            guard self.attempt == attempt, self.phase == .cancelling else { return }
            switch result {
            case .success:
                // The host seals what the program wrote before pushing Done, not before acknowledging cancel.
                self.cancelDeadline = Date().addingTimeInterval(25)
            case .failure(let error):
                self.phase = .running
                self.status = ("Could not cancel sign-in", accountsMessage(error), true)
                self.redraw()
            }
            self.poll()
        }
    }

    private func finish(_ title: String, detail: String = "", warning: Bool = false) {
        phase = .idle
        cancelDeadline = nil
        question = nil
        sending = false
        link = nil
        refusedLink = false
        status = (title, detail, warning)
        redraw()
    }

    private func refreshModels() {
        let attempt = self.attempt
        host.load({ channel in try channel.gatewayLoginRefreshModels() }) { [weak self] result in
            guard let self, self.attempt == attempt else { return }
            let warning: String?
            switch result {
            case .success(let message): warning = message
            case .failure(let error): warning = accountsMessage(error)
            }
            if let warning {
                self.status = ("Signed in", warning, true)
                self.redraw()
            }
        }
    }
}
