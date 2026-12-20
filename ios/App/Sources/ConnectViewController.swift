import Network
import UIKit
import UniformTypeIdentifiers

final class ConnectViewController: UIViewController, UIDocumentPickerDelegate {
    private let offlineBanner = UILabel()
    private let saved = UIStackView()
    private let sample = UIButton(type: .system)
    private let showKey = UIButton(type: .system)
    private let monitor = NWPathMonitor()
    private let importKey = UIButton(type: .system)
    private let copyKey = UIButton(type: .system)
    private let progress = UIActivityIndicatorView(style: .medium)
    private var hasPublicKey = false
    private var working: Bool { busyButton != nil }
    private var busyButton: UIButton? {
        didSet {
            progress.stopAnimating()
            progress.removeFromSuperview()
            if let busyButton {
                progress.translatesAutoresizingMaskIntoConstraints = false
                busyButton.addSubview(progress)
                NSLayoutConstraint.activate([
                    progress.centerYAnchor.constraint(equalTo: busyButton.centerYAnchor),
                    progress.trailingAnchor.constraint(equalTo: busyButton.trailingAnchor, constant: -8),
                ])
                progress.startAnimating()
            }
            connectButton.isEnabled = !working
            importKey.isEnabled = !working
            copyKey.isEnabled = !working && hasPublicKey
            saved.isUserInteractionEnabled = !working
            saved.alpha = working ? 0.6 : 1
            sample.isEnabled = !working
            showKey.isEnabled = !working
            for field in [host, port, user, pin, profile] { field.isEnabled = !working }
        }
    }
    private let host = UITextField()
    private let port = UITextField()
    private let user = UITextField()
    private let pin = UITextField()
    private let profile = UITextField()
    private let keyView = UITextView()
    private let connectButton = UIButton(type: .system)
    private let status = UILabel()
    private let scroll = UIScrollView()
    private weak var fieldToReveal: UITextField?
    private weak var invalidField: UITextField?
    private var lastScrollHeight: CGFloat = 0
    private var smokeStarted = false

    override func viewDidLoad() {
        super.viewDidLoad()
        title = "mu"
        navigationItem.backButtonTitle = "Connect"
        view.backgroundColor = .systemBackground
        progress.isAccessibilityElement = false
        progress.isUserInteractionEnabled = false

        configure(host, "Host", "host", keyboard: .URL, placeholder: "host.example.com")
        configure(port, "Port", "port", keyboard: .numberPad)
        port.text = "22"
        configure(user, "User", "user", keyboard: .default)
        configure(pin, "Host key", "pin", keyboard: .asciiCapable, placeholder: "SHA256:…")
        configure(profile, "Profile", "profile", keyboard: .asciiCapable, placeholder: "Optional")
        monitor.pathUpdateHandler = { [weak self] path in
            DispatchQueue.main.async { self?.setOnline(path.status == .satisfied) }
        }
        monitor.start(queue: .global(qos: .utility))

        let keyTitle = UILabel()
        keyTitle.text = AppModel.shared.isEphemeral
            ? "Ephemeral public key (authorize on the server; lost on quit)"
            : "Device key (kept in this device's Keychain). Authorize this public key on the server."
        keyTitle.font = MobileStyle.secondary
        keyTitle.adjustsFontForContentSizeCategory = true
        keyTitle.textColor = .secondaryLabel
        keyTitle.numberOfLines = 0
        keyView.isEditable = false
        keyView.font = MobileStyle.code
        keyView.adjustsFontForContentSizeCategory = true
        keyView.backgroundColor = .secondarySystemBackground
        keyView.accessibilityIdentifier = "publicKey"
        keyView.textContainerInset = UIEdgeInsets(top: 10, left: 10, bottom: 10, right: 10)
        keyView.heightAnchor.constraint(equalToConstant: 108).isActive = true
        keyView.layer.cornerRadius = 10

        configureAction(copyKey, title: "Copy public key", icon: "document.on.document")
        copyKey.accessibilityIdentifier = "copyKey"
        copyKey.isEnabled = false
        copyKey.addAction(UIAction { [weak self] _ in
            guard let self, self.hasPublicKey, !self.working else { return }
            UIPasteboard.general.string = self.keyView.text
            self.status.text = "Public key copied"
        }, for: .touchUpInside)

        configureAction(importKey, title: "Import Ed25519 key…", icon: "square.and.arrow.down")
        reserveProgressSpace(in: importKey)
        importKey.accessibilityIdentifier = "importKey"
        importKey.isHidden = AppModel.shared.isEphemeral
        importKey.addAction(UIAction { [weak self] _ in
            let picker = UIDocumentPickerViewController(forOpeningContentTypes: [.data, .text], asCopy: true)
            picker.delegate = self
            self?.present(picker, animated: true)
        }, for: .touchUpInside)

        offlineBanner.text = "Offline · No network connection"
        offlineBanner.textColor = .systemRed
        offlineBanner.font = MobileStyle.secondary
        offlineBanner.adjustsFontForContentSizeCategory = true
        offlineBanner.numberOfLines = 0
        offlineBanner.isHidden = true
        offlineBanner.accessibilityIdentifier = "offline"

        saved.axis = .vertical
        saved.spacing = 10
        saved.accessibilityIdentifier = "saved"
        refreshSaved()

        connectButton.configuration = .borderedProminent()
        connectButton.configuration?.title = "Connect"
        connectButton.configuration?.titleLineBreakMode = .byWordWrapping
        connectButton.configuration?.titleTextAttributesTransformer = buttonText { MobileStyle.emphasis }
        connectButton.titleLabel?.adjustsFontForContentSizeCategory = true
        connectButton.accessibilityIdentifier = "connect"
        connectButton.addAction(UIAction { [weak self] _ in
            guard let self else { return }
            self.connect(from: self.connectButton)
        }, for: .touchUpInside)

        status.font = MobileStyle.secondary
        status.adjustsFontForContentSizeCategory = true
        status.textColor = .secondaryLabel
        status.numberOfLines = 0
        status.accessibilityIdentifier = "status"

        let keys = UIStackView(arrangedSubviews: [keyTitle, keyView, copyKey, importKey])
        keys.axis = .vertical
        keys.spacing = 10
        keys.isHidden = true
        configureAction(showKey, title: "SSH key", icon: "chevron.right")
        reserveProgressSpace(in: showKey)
        showKey.accessibilityHint = "Show or import SSH key"
        showKey.accessibilityValue = "Collapsed"
        showKey.addAction(UIAction { [weak self, weak keys] _ in
            guard let self, let keys, !self.working else { return }
            keys.isHidden.toggle()
            self.showKey.configuration?.image = UIImage(systemName: keys.isHidden ? "chevron.right" : "chevron.down")
            self.showKey.accessibilityValue = keys.isHidden ? "Collapsed" : "Expanded"
            if !keys.isHidden, !self.hasPublicKey { self.loadPublicKey() }
        }, for: .touchUpInside)

        let heading = label("Connect over SSH", font: MobileStyle.heading)
        heading.accessibilityTraits.insert(.header)
        let portField = labeledField(port)
        let portWidth = portField.widthAnchor.constraint(equalToConstant: 100)
        let address = UIStackView(arrangedSubviews: [labeledField(host), portField])
        address.spacing = 10
        let layoutAddress: (UIStackView) -> Void = { address in
            let large = address.traitCollection.preferredContentSizeCategory.isAccessibilityCategory
            if large { portWidth.isActive = false }
            address.axis = large ? .vertical : .horizontal
            address.alignment = large ? .fill : .bottom
            if !large { portWidth.isActive = true }
        }
        layoutAddress(address)
        address.registerForTraitChanges([UITraitPreferredContentSizeCategory.self]) { (address: UIStackView, _) in
            layoutAddress(address)
        }
        let pinHelp = UIButton(type: .system)
        pinHelp.setImage(UIImage(systemName: "info.circle"), for: .normal)
        pinHelp.tintColor = .secondaryLabel
        pinHelp.widthAnchor.constraint(equalToConstant: 48).isActive = true
        pinHelp.accessibilityIdentifier = "fingerprintHelp"
        pinHelp.accessibilityLabel = "How to verify the server fingerprint"
        pinHelp.addAction(UIAction { [weak self] _ in self?.showFingerprintHelp() }, for: .touchUpInside)
        let fingerprint = labeledField(pin, accessory: pinHelp)
        let stack = UIStackView(arrangedSubviews: [offlineBanner, saved])
        stack.setCustomSpacing(18, after: saved)
        #if DEBUG
        var config = UIButton.Configuration.gray()
        config.title = "Explore sample workspace"
        config.subtitle = "Try mu offline"
        config.image = UIImage(systemName: "rectangle.stack")
        config.imagePadding = 10
        config.titlePadding = 4
        config.titleLineBreakMode = .byWordWrapping
        config.subtitleLineBreakMode = .byWordWrapping
        config.titleTextAttributesTransformer = buttonText { MobileStyle.emphasis }
        config.subtitleTextAttributesTransformer = buttonText { MobileStyle.secondary }
        config.baseForegroundColor = .label
        config.contentInsets = .init(top: 10, leading: 14, bottom: 10, trailing: 14)
        config.cornerStyle = .medium
        sample.configuration = config
        sample.titleLabel?.adjustsFontForContentSizeCategory = true
        sample.heightAnchor.constraint(greaterThanOrEqualToConstant: 48).isActive = true
        reserveProgressSpace(in: sample)
        sample.contentHorizontalAlignment = .leading
        sample.accessibilityIdentifier = "sampleWorkspace"
        sample.addAction(UIAction { [weak self] _ in self?.explore() }, for: .touchUpInside)
        stack.addArrangedSubview(sample)
        stack.setCustomSpacing(18, after: sample)
        #endif
        connectButton.configuration?.buttonSize = .medium
        connectButton.configuration?.cornerStyle = .medium
        reserveProgressSpace(in: connectButton, centered: true)
        connectButton.heightAnchor.constraint(greaterThanOrEqualToConstant: 48).isActive = true
        [heading, address, labeledField(user), fingerprint, labeledField(profile), connectButton, status, showKey, keys].forEach {
            stack.addArrangedSubview($0)
        }
        stack.axis = .vertical
        stack.spacing = 10
        stack.translatesAutoresizingMaskIntoConstraints = false
        scroll.keyboardDismissMode = .interactive
        scroll.translatesAutoresizingMaskIntoConstraints = false
        scroll.addSubview(stack)
        view.addSubview(scroll)
        let width = stack.widthAnchor.constraint(equalToConstant: 520)
        width.priority = UILayoutPriority(999)
        width.isActive = true
        NSLayoutConstraint.activate([
            scroll.topAnchor.constraint(equalTo: view.safeAreaLayoutGuide.topAnchor),
            scroll.leadingAnchor.constraint(equalTo: view.safeAreaLayoutGuide.leadingAnchor),
            scroll.trailingAnchor.constraint(equalTo: view.safeAreaLayoutGuide.trailingAnchor),
            scroll.bottomAnchor.constraint(equalTo: view.keyboardLayoutGuide.topAnchor),
            stack.topAnchor.constraint(equalTo: scroll.contentLayoutGuide.topAnchor, constant: 16),
            stack.bottomAnchor.constraint(equalTo: scroll.contentLayoutGuide.bottomAnchor, constant: -16),
            stack.centerXAnchor.constraint(equalTo: scroll.frameLayoutGuide.centerXAnchor),
            stack.widthAnchor.constraint(lessThanOrEqualToConstant: 520),
            stack.widthAnchor.constraint(lessThanOrEqualTo: scroll.frameLayoutGuide.widthAnchor, constant: -40),
            scroll.contentLayoutGuide.widthAnchor.constraint(equalTo: scroll.frameLayoutGuide.widthAnchor),
        ])
    }

    private func refreshSaved() {
        let list = ConnectionStore.all()
        saved.arrangedSubviews.forEach { $0.removeFromSuperview() }
        saved.isHidden = list.isEmpty
        guard !list.isEmpty else { return }
        let title = label("Connections", font: MobileStyle.heading)
        title.accessibilityTraits.insert(.header)
        saved.addArrangedSubview(title)
        for connection in list.reversed() {
            var config = UIButton.Configuration.plain()
            config.title = connection.host
            config.subtitle = "\(connection.user) · port \(connection.port)" + (connection.profile.isEmpty ? "" : " · \(connection.profile)")
            config.image = UIImage(systemName: "server.rack")
            config.imagePadding = 10
            config.titleAlignment = .leading
            config.titlePadding = 4
            config.titleLineBreakMode = .byWordWrapping
            config.subtitleLineBreakMode = .byWordWrapping
            config.titleTextAttributesTransformer = buttonText { MobileStyle.emphasis }
            config.subtitleTextAttributesTransformer = buttonText(color: .secondaryLabel) { MobileStyle.secondary }
            config.baseForegroundColor = .label
            config.contentInsets = .init(top: 10, leading: 14, bottom: 10, trailing: 0)
            let open = UIButton(configuration: config)
            open.titleLabel?.adjustsFontForContentSizeCategory = true
            reserveProgressSpace(in: open)
            open.addAction(UIAction { [weak self, weak open] _ in
                guard let self, let open, !self.working else { return }
                self.fill(connection)
                self.connect(from: open)
            }, for: .touchUpInside)
            open.contentHorizontalAlignment = .leading
            open.heightAnchor.constraint(greaterThanOrEqualToConstant: 48).isActive = true
            open.accessibilityHint = "Connect with the saved host key"
            let more = UIButton(type: .system)
            more.setImage(UIImage(systemName: "ellipsis"), for: .normal)
            more.tintColor = .secondaryLabel
            more.accessibilityLabel = "Options for \(connection.name)"
            more.widthAnchor.constraint(equalToConstant: 48).isActive = true
            more.showsMenuAsPrimaryAction = true
            more.menu = UIMenu(children: [
                UIAction(title: "Edit Details", image: UIImage(systemName: "pencil")) { [weak self] _ in
                    guard let self else { return }
                    self.fill(connection)
                    self.status.text = "Loaded \(connection.name). Verify the pin before connecting."
                    self.host.becomeFirstResponder()
                },
                UIAction(title: "Forget Connection", image: UIImage(systemName: "trash"), attributes: .destructive) { [weak self] _ in
                    self?.confirmForget(connection)
                },
            ])
            let row = UIStackView(arrangedSubviews: [open, more])
            row.backgroundColor = .secondarySystemBackground
            row.layer.cornerRadius = 8
            saved.addArrangedSubview(row)
        }
    }

    private func confirmForget(_ connection: SavedConnection) {
        let alert = UIAlertController(title: "Forget \(connection.name)?",
            message: "This removes the saved connection, not your device key or access on the server.", preferredStyle: .alert)
        alert.addAction(UIAlertAction(title: "Cancel", style: .cancel))
        alert.addAction(UIAlertAction(title: "Forget", style: .destructive) { [weak self] _ in
            ConnectionStore.delete(name: connection.name)
            self?.refreshSaved()
        })
        present(alert, animated: true)
    }

    private func showFingerprintHelp() {
        let message = """
        Ask the server owner for the Ed25519 host fingerprint over a trusted channel. On the server, they can run:

        ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub

        Paste the SHA256:… value here. It identifies the server, not your device. Verify any change independently.
        """
        let alert = UIAlertController(title: "Verify the SSH server", message: message, preferredStyle: .alert)
        alert.addAction(UIAlertAction(title: "Done", style: .default))
        present(alert, animated: true)
    }

    private func fill(_ c: SavedConnection) {
        host.text = c.host
        port.text = String(c.port)
        user.text = c.user
        pin.text = c.pin
        profile.text = c.profile
    }

    private func setOnline(_ value: Bool) {
        offlineBanner.isHidden = value
    }

    private func loadPublicKey() {
        beginProgress(on: showKey, announcement: "Loading public key")
        AppModel.shared.publicKey { [weak self] result in
            guard let self else { return }
            switch result {
            case .success(let publicKey):
                self.keyView.text = publicKey
                self.hasPublicKey = true
            case .failure(let error):
                self.keyView.text = "Key unavailable: \(error)"
            }
            self.busyButton = nil
        }
    }

    func documentPicker(_ controller: UIDocumentPickerViewController, didPickDocumentsAt urls: [URL]) {
        guard let url = urls.first else { return }
        defer { try? FileManager.default.removeItem(at: url) }
        guard let size = (try? url.resourceValues(forKeys: [.fileSizeKey]))?.fileSize, size <= 65536,
              let data = try? Data(contentsOf: url) else {
            status.text = "Could not read key file (must be an OpenSSH key under 64 KB)"
            return
        }
        let ask = UIAlertController(
            title: "Replace device key?",
            message: "The current Keychain key is overwritten and servers must authorize the new one. Enter the passphrase if the key has one.",
            preferredStyle: .alert)
        ask.addTextField { f in
            f.placeholder = "Passphrase (optional)"
            f.isSecureTextEntry = true
            f.autocorrectionType = .no
            f.autocapitalizationType = .none
        }
        ask.addAction(UIAlertAction(title: "Cancel", style: .cancel))
        ask.addAction(UIAlertAction(title: "Replace", style: .destructive) { [weak self, weak ask] _ in
            guard let self, !self.working else { return }
            let pass = ask?.textFields?.first?.text ?? ""
            ask?.textFields?.first?.text = nil
            self.beginProgress(on: self.importKey, announcement: "Unlocking key")
            AppModel.shared.importIdentity(data, passphrase: pass.isEmpty ? nil : pass) { [weak self] result in
                guard let self else { return }
                switch result {
                case .success(let publicKey):
                    self.keyView.text = publicKey
                    self.hasPublicKey = true
                    self.status.text = "Key imported"
                case .failure(let error):
                    self.status.text = "Import failed: \(error)"
                }
                self.busyButton = nil
            }
        })
        present(ask, animated: true)
    }

    #if DEBUG
    private func explore(opening agent: String? = nil) {
        guard !working else { return }
        view.endEditing(true)
        beginProgress(on: sample, announcement: "Opening sample workspace")
        AppModel.shared.startSample { [weak self] result in
            guard let self else { return }
            self.busyButton = nil
            switch result {
            case .success(let overview):
                let list = AgentsViewController(agents: overview.agents, scope: "sample")
                list.show(in: self.navigationController, animated: agent == nil)
                if let agent { list.openSample(id: agent) }
            case .failure(let error):
                presentError(error, from: self, title: "Could not open sample workspace")
            }
        }
    }
    #endif

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        AppModel.shared.leaveSample()
        AppModel.shared.client?.disconnect()
        #if DEBUG && targetEnvironment(simulator)
        if !smokeStarted, let stage = UserDefaults.standard.string(forKey: "MuSampleSmoke") {
            smokeStarted = true
            SampleSmoke.run(from: self, stage: stage)
            return
        }
        // UI tests start in a sample agent; once only, so going back stays on this screen.
        if !smokeStarted, let agent = UserDefaults.standard.string(forKey: "MuSampleAgent") {
            smokeStarted = true
            explore(opening: agent)
            return
        }
        #endif
        #if DEBUG
        if ProcessInfo.processInfo.arguments.contains("-MuIdentitySmoke") {
            SmokeConfig.checkIdentity()
            return
        }
        if !smokeStarted, let smoke = SmokeConfig.fromArguments() {
            smokeStarted = true
            runSmoke(smoke)
        }
        #endif
    }

    private func label(_ text: String, font: UIFont) -> UILabel {
        let label = UILabel()
        label.text = text
        label.font = font
        label.adjustsFontForContentSizeCategory = true
        label.numberOfLines = 0
        return label
    }

    private func labeledField(_ field: UITextField, accessory: UIButton? = nil) -> UIStackView {
        let caption = label(field.accessibilityLabel ?? "", font: MobileStyle.secondary)
        caption.textColor = .secondaryLabel
        caption.isAccessibilityElement = false
        let input: UIView
        if let accessory {
            let row = UIStackView(arrangedSubviews: [field, accessory])
            row.spacing = 6
            input = row
        } else {
            input = field
        }
        let group = UIStackView(arrangedSubviews: [caption, input])
        group.axis = .vertical
        group.spacing = 4
        return group
    }

    private func configureAction(_ button: UIButton, title: String, icon: String) {
        var config = UIButton.Configuration.plain()
        config.title = title
        config.image = UIImage(systemName: icon)
        config.imagePadding = 10
        config.titleLineBreakMode = .byWordWrapping
        config.titleTextAttributesTransformer = buttonText { MobileStyle.body }
        config.baseForegroundColor = .secondaryLabel
        config.contentInsets = .init(top: 8, leading: 0, bottom: 8, trailing: 8)
        button.configuration = config
        button.titleLabel?.adjustsFontForContentSizeCategory = true
        button.contentHorizontalAlignment = .leading
        let minHeight = button.heightAnchor.constraint(greaterThanOrEqualToConstant: 48)
        minHeight.priority = .defaultHigh
        minHeight.isActive = true
    }

    private func buttonText(color: UIColor? = nil, font: @escaping () -> UIFont) -> UIConfigurationTextAttributesTransformer {
        UIConfigurationTextAttributesTransformer { attributes in
            var attributes = attributes
            attributes.font = font()
            if let color { attributes.foregroundColor = color }
            return attributes
        }
    }

    private func reserveProgressSpace(in button: UIButton, centered: Bool = false) {
        guard var config = button.configuration else { return }
        let inset = max(config.contentInsets.trailing, progress.intrinsicContentSize.width + 16)
        config.contentInsets.trailing = inset
        if centered { config.contentInsets.leading = inset }
        button.configuration = config
    }

    private func beginProgress(on button: UIButton, announcement: String) {
        busyButton = button
        UIAccessibility.post(notification: .announcement, argument: announcement)
    }

    private func configure(_ f: UITextField, _ name: String, _ id: String, keyboard: UIKeyboardType, placeholder: String? = nil) {
        f.placeholder = placeholder
        f.accessibilityLabel = name
        f.font = MobileStyle.body
        f.adjustsFontForContentSizeCategory = true
        f.borderStyle = .roundedRect
        f.heightAnchor.constraint(greaterThanOrEqualToConstant: 48).isActive = true
        f.keyboardType = keyboard
        f.autocapitalizationType = .none
        f.autocorrectionType = .no
        f.accessibilityIdentifier = id
        f.smartDashesType = .no
        f.smartQuotesType = .no
        f.spellCheckingType = .no
        f.returnKeyType = f === profile ? .done : .next
        f.addAction(UIAction { [weak self, weak f] _ in
            self?.fieldToReveal = f
            self?.view.setNeedsLayout()
        }, for: .editingDidBegin)
        f.addAction(UIAction { [weak self, weak f] _ in
            guard let self, let f, f === self.invalidField else { return }
            self.invalidField = nil
            self.status.text = nil
        }, for: .editingChanged)
        f.addAction(UIAction { [weak self, weak f] _ in
            guard let self, let f else { return }
            switch f {
            case self.host, self.port: self.user.becomeFirstResponder()
            case self.user: self.pin.becomeFirstResponder()
            case self.pin: self.profile.becomeFirstResponder()
            default: f.resignFirstResponder()
            }
        }, for: .primaryActionTriggered)
    }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        let resized = lastScrollHeight != scroll.bounds.height
        lastScrollHeight = scroll.bounds.height
        let fields = [host, port, user, pin, profile]
        guard let field = fieldToReveal ?? (resized ? fields.first(where: { $0.isFirstResponder }) : nil) else { return }
        fieldToReveal = nil
        var visible = field.convert(field.bounds, to: scroll)
        if field === invalidField {
            let withStatus = visible.union(status.convert(status.bounds, to: scroll))
            if withStatus.height + 16 <= scroll.bounds.height { visible = withStatus }
        }
        scroll.scrollRectToVisible(visible.insetBy(dx: 0, dy: -8), animated: false)
    }

    private func connect(from button: UIButton) {
        guard !working else { return }
        invalidField = nil
        view.endEditing(true)
        let h = (host.text ?? "").trimmingCharacters(in: .whitespaces)
        let u = (user.text ?? "").trimmingCharacters(in: .whitespaces)
        let p = (pin.text ?? "").trimmingCharacters(in: .whitespaces)
        guard !h.isEmpty else { return invalid(host, "Enter the SSH host name or address.") }
        guard let portNum = UInt16(port.text ?? ""), portNum > 0 else { return invalid(port, "Use a port from 1 to 65535.") }
        guard !u.isEmpty else { return invalid(user, "Enter the SSH account name.") }
        guard p.hasPrefix("SHA256:"), Data(base64Encoded: String(p.dropFirst(7)) + "=")?.count == 32 else {
            return invalid(pin, "Paste the verified SHA256:… fingerprint. Tap ⓘ for instructions.")
        }
        start(ConnectionParams(host: h, port: portNum, user: u, pin: p,
                               profile: (profile.text ?? "").trimmingCharacters(in: .whitespaces)), from: button)
    }

    private func invalid(_ field: UITextField, _ message: String) {
        status.text = message
        invalidField = field
        UIAccessibility.post(notification: .announcement, argument: message)
        field.becomeFirstResponder()
        fieldToReveal = field
        view.setNeedsLayout()
    }

    private func start(_ params: ConnectionParams, from button: UIButton, smoke: Bool = false) {
        guard !working else { return }
        beginProgress(on: button, announcement: "Connecting to \(params.host)")
        #if DEBUG
        if smoke { SmokeConfig.beginTiming() }
        #endif
        // Prepare the table and search controller while SSH is logging in.
        let scope = "\(params.user)@\(params.host):\(params.port)/\(params.profile)"
        let list = AgentsViewController(scope: scope)
        AppModel.shared.connect(params, started: list.loadViewIfNeeded) { [weak self] result in
            guard let self else { return }
            self.busyButton = nil
            switch result {
            case .success(let discovery):
                #if DEBUG
                if smoke { SmokeConfig.elapsed("SSH discovery") }
                #endif
                list.discovered(discovery)
                let agents = discovery.agents
                self.status.text = "Connected, \(agents.count) agent(s)"
                if !smoke {
                    let name = "\(params.user)@\(params.host):\(params.port)" + (params.profile.isEmpty ? "" : " [\(params.profile)]")
                    AppModel.shared.saveConnection(params, name: name)
                    self.refreshSaved()
                }
                #if DEBUG
                if smoke {
                    if ProcessInfo.processInfo.arguments.contains("-MuSplit") {
                        guard agents.map(\.id) == ["echo-a", "echo-b"] else {
                            SmokeConfig.fail("expected two agents, got \(agents.map(\.id))")
                            return
                        }
                        self.navigationController?.pushViewController(list, animated: false)
                        list.smokeSplit()
                        return
                    }
                    if ProcessInfo.processInfo.arguments.contains("-MuResume") {
                        guard agents.map(\.id) == ["keep-1", "keep-2", "keep-3"] else {
                            SmokeConfig.fail("expected three agents, got \(agents.map(\.id))")
                            return
                        }
                        self.navigationController?.pushViewController(list, animated: false)
                        list.smokeResume()
                        return
                    }
                    if ProcessInfo.processInfo.arguments.contains("-MuSmokeLifecycle") {
                        let animate = ProcessInfo.processInfo.environment["MU_SMOKE_TIMINGS"] == nil
                        self.navigationController?.pushViewController(list, animated: animate)
                        return
                    }
                    guard agents.isEmpty else { SmokeConfig.fail("expected an empty host"); return }
                    if ProcessInfo.processInfo.arguments.contains("-MuGateway") {
                        self.startGatewaySmoke()
                    } else {
                        self.startSmokeSession()
                    }
                    return
                }
                #endif
                list.show(in: self.navigationController, animated: true)
            case .failure(let error):
                self.status.text = "Failed: \(error)"
                if !smoke { presentError(error, from: self, title: "Cannot connect to \(params.host)") }
                #if DEBUG
                if smoke { SmokeConfig.fail("connect: \(error)") }
                #endif
            }
        }
    }

    #if DEBUG
    private func startSmokeSession() {
        inspectionLoad({ client -> Agent in
            let dirs = try client.completeDirectories(partial: "/home/smoke/wo")
            guard let dir = dirs.first else { throw MobileError.Failed(message: "no completion") }
            let agent = try client.startAgent(cwd: dir)
            let review = try client.review(cwd: dir)
            let files = try client.outline(dir: dir)
            guard review.files.first?.path == "README.md", let file = files.first,
                  try client.readFile(path: file.path).text == "hello" else {
                throw MobileError.Failed(message: "incorrect inspection response")
            }
            return agent
        }) { [weak self] result in
            do {
                let list = AgentsViewController(agents: [AgentStatus(try result.get())])
                self?.navigationController?.pushViewController(list, animated: false)
                list.smokeOpen(id: "test1")
            } catch { SmokeConfig.fail("new session: \(error)") }
        }
    }

    /// The gateway journey: choose a destination, prove the SSH host's own operations are refused for it, start an
    /// agent there and open it through the source's attach command.
    private func startGatewaySmoke() {
        func refused(_ what: String, _ work: () throws -> Void) throws {
            do { try work() } catch { return }
            throw MobileError.Failed(message: "\(what) was not refused for a gateway destination")
        }
        inspectionLoad({ client -> Agent in
            let all = try client.destinations()
            guard all.map(\.name) == ["", "devbox", "island"], all[1].canStart, !all[2].canStart else {
                throw MobileError.Failed(message: "unexpected destinations \(all.map(\.name))")
            }
            let overview = try client.selectDestination(name: "devbox")
            guard overview.agents.map(\.id) == ["gw0", "gw1"], overview.agents[0].actions == ["stop", "cancel"],
                  overview.agents[0].note.isEmpty else {
                throw MobileError.Failed(message: "unexpected agents \(overview.agents.map(\.id))")
            }
            try refused("directory completion") { _ = try client.completeDirectories(partial: "/srv") }
            try refused("restart") { try client.restartAgent(id: "gw0") }
            try refused("review before attach") { _ = try client.review(cwd: "/srv/app") }
            return try client.startAgent(cwd: "/srv/app")
        }) { [weak self] result in
            do {
                let list = AgentsViewController(agents: [AgentStatus(try result.get())], destination: "devbox")
                self?.navigationController?.pushViewController(list, animated: false)
                list.smokeOpen(id: "gw1")
            } catch { SmokeConfig.fail("gateway: \(error)") }
        }
    }

    private func runSmoke(_ smoke: SmokeConfig) {
        host.text = "127.0.0.1"
        port.text = String(smoke.port)
        user.text = "smoke"
        pin.text = smoke.pin
        let arguments = ProcessInfo.processInfo.arguments
        let name = arguments.contains("-MuSplit") ? "split" : arguments.contains("-MuResume") ? "resume"
            : arguments.contains("-MuSmokeLifecycle") ? "terminals" : ""
        profile.text = name
        start(ConnectionParams(host: "127.0.0.1", port: smoke.port, user: "smoke", pin: smoke.pin, profile: name),
              from: connectButton, smoke: true)
    }
    #endif
}
