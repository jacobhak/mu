import UIKit

/// Gives the host a key: typed (masked), read from an environment variable there, or fetched by a command there. The
/// host checks it with the provider first, as `/login` does, and nothing is stored when the provider refuses it.
final class KeyEntryController: UIViewController {
    private let host: SettingsHost
    private let target: KeyTargetFacts
    private let kind = UISegmentedControl(items: ["Key", "Variable", "Command"])
    private let field = UITextField()
    private let hint = UILabel.themed()
    private let chatChoice = UISegmentedControl(items: ["Gateway", "API key"])
    private let chatLabel = UILabel.themed()
    private let chatNote = UILabel.themed()
    private let result = UILabel.themed()
    private let save = UIButton(configuration: .themedFilled())
    private let check = UIButton(configuration: .tinted())
    private let spinner = UIActivityIndicatorView(style: .medium)
    private var working = false

    init(host: SettingsHost, target: KeyTargetFacts) {
        self.host = host
        self.target = target
        super.init(nibName: nil, bundle: nil)
        title = "\(target.label) key"
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .themeGroupedBackground
        view.accessibilityIdentifier = "settingsKeyEntry"
        let scroll = UIScrollView()
        scroll.keyboardDismissMode = .interactive
        scroll.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(scroll)

        kind.selectedSegmentIndex = 0
        kind.accessibilityIdentifier = "settingsKeyKind"
        kind.addAction(UIAction { [weak self] _ in self?.kindChanged() }, for: .valueChanged)

        field.applyThemedBorder()
        field.font = MobileStyle.body
        field.adjustsFontForContentSizeCategory = true
        field.autocorrectionType = .no
        field.autocapitalizationType = .none
        field.spellCheckingType = .no
        field.smartQuotesType = .no
        field.smartDashesType = .no
        field.clearButtonMode = .whileEditing
        field.accessibilityIdentifier = "settingsKeyInput"
        field.addAction(UIAction { [weak self] _ in self?.updateButtons() }, for: .editingChanged)
        field.addAction(UIAction { [weak self] _ in self?.view.endEditing(true) }, for: .editingDidEndOnExit)

        for label in [hint, chatNote, result] {
            label.font = MobileStyle.secondary
            label.adjustsFontForContentSizeCategory = true
            label.textColor = .themeSecondaryLabel
            label.numberOfLines = 0
        }
        result.font = MobileStyle.summary
        result.textColor = .themeLabel
        result.accessibilityIdentifier = "settingsKeyResult"
        hint.accessibilityIdentifier = "settingsKeyHint"

        chatLabel.text = "How should chat models connect?"
        chatLabel.font = MobileStyle.body
        chatLabel.adjustsFontForContentSizeCategory = true
        chatLabel.numberOfLines = 0
        chatChoice.selectedSegmentIndex = target.storedChat.map { $0 ? 1 : 0 } ?? UISegmentedControl.noSegment
        chatChoice.accessibilityIdentifier = "settingsKeyChatChoice"
        chatChoice.accessibilityLabel = chatLabel.text
        chatChoice.addAction(UIAction { [weak self] _ in self?.chatChanged() }, for: .valueChanged)

        save.configuration?.title = "Check and save"
        save.accessibilityIdentifier = "settingsKeySave"
        save.titleLabel?.adjustsFontForContentSizeCategory = true
        save.addAction(UIAction { [weak self] _ in self?.submit(store: true) }, for: .touchUpInside)
        check.configuration?.title = "Check only"
        check.accessibilityIdentifier = "settingsKeyCheck"
        check.addAction(UIAction { [weak self] _ in self?.submit(store: false) }, for: .touchUpInside)
        spinner.hidesWhenStopped = true
        spinner.accessibilityIdentifier = "settingsKeyWorking"

        var arranged: [UIView] = [kind, field, hint]
        if target.asksChat { arranged += [chatLabel, chatChoice, chatNote] }
        arranged += [save, check, spinner, result]
        let stack = UIStackView(arrangedSubviews: arranged)
        stack.axis = .vertical
        stack.spacing = 14
        stack.translatesAutoresizingMaskIntoConstraints = false
        scroll.addSubview(stack)
        NSLayoutConstraint.activate([
            scroll.topAnchor.constraint(equalTo: view.topAnchor),
            scroll.bottomAnchor.constraint(equalTo: view.bottomAnchor),
            scroll.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            scroll.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            stack.topAnchor.constraint(equalTo: scroll.contentLayoutGuide.topAnchor, constant: 16),
            stack.bottomAnchor.constraint(equalTo: scroll.contentLayoutGuide.bottomAnchor, constant: -24),
            stack.leadingAnchor.constraint(equalTo: scroll.frameLayoutGuide.leadingAnchor, constant: 20),
            stack.trailingAnchor.constraint(equalTo: scroll.frameLayoutGuide.trailingAnchor, constant: -20),
        ])
        kindChanged()
        chatChanged()
    }

    override func viewWillDisappear(_ animated: Bool) {
        super.viewWillDisappear(animated)
        field.text = nil
    }

    private var choice: KeyChoiceKind {
        switch kind.selectedSegmentIndex {
        case 1: return .env
        case 2: return .command
        default: return .literal
        }
    }

    private func kindChanged() {
        field.text = nil
        field.isSecureTextEntry = choice == .literal
        field.textContentType = choice == .literal ? UITextContentType(rawValue: "") : nil
        switch choice {
        case .literal:
            field.placeholder = "Paste the key"
            hint.text = "The key is sent to the host and stored there. It is never shown again."
        case .env:
            field.placeholder = target.envHint.isEmpty ? "ENV_NAME" : target.envHint
            hint.text = "The name of an environment variable the host reads when it needs the key."
        case .command:
            field.placeholder = "pass show \(target.id)"
            hint.text = "A command the host runs for the key each time it is needed."
        }
        updateButtons()
    }

    private var chat: Bool? {
        guard target.asksChat, chatChoice.selectedSegmentIndex != UISegmentedControl.noSegment else { return nil }
        return chatChoice.selectedSegmentIndex == 1
    }

    private func chatChanged() {
        chatNote.text = chat.map { $0 ? target.savedChat : target.savedGateway }
        updateButtons()
    }

    private func updateButtons() {
        let ready = !(field.text ?? "").trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && !working
        save.isEnabled = ready && (!target.asksChat || chat != nil)
        check.isEnabled = ready
    }

    private func setWorking(_ on: Bool) {
        working = on
        on ? spinner.startAnimating() : spinner.stopAnimating()
        kind.isEnabled = !on
        field.isEnabled = !on
        chatChoice.isEnabled = !on
        updateButtons()
    }

    private func fail(_ error: Error, title: String) {
        let alert = UIAlertController(title: title, message: accountsMessage(error), preferredStyle: .alert)
        alert.addAction(UIAlertAction(title: "OK", style: .default))
        present(alert, animated: true)
    }

    private func submit(store: Bool) {
        let text = field.text ?? ""
        guard !working, !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return }
        let (id, choice, label, chat) = (target.id, choice, target.label, chat)
        view.endEditing(true)
        field.text = nil
        setWorking(true)
        result.text = "Key check requested from \(label)"
        host.load({ channel in try channel.checkKey(id: id, kind: choice, text: text) }) { [weak self] outcome in
            guard let self, navigationController?.topViewController === self else { return }
            setWorking(false)
            let save: () -> Void = { [weak self] in self?.write(text, kind: choice, chat: chat) }
            switch outcome {
            case .failure(let error):
                result.text = nil
                fail(error, title: "Could not check the key")
            case .success(let checked):
                switch checked.outcome {
                case .valid:
                    result.text = "The key works."
                    if store { offerSave(save) }
                case .unchecked:
                    result.text = "\(label) has no free way to test a key; a bad key shows on first use."
                    if store { offerSave(save) }
                case .rejected:
                    result.text = "\(checked.message). Nothing was saved."
                case .unreachable:
                    result.text = "\(checked.message); the key is not confirmed."
                    if store { offerSave(save, unchecked: true) }
                }
            }
        }
    }

    private func offerSave(_ write: @escaping () -> Void, unchecked: Bool = false) {
        let replacing = target.storedChat != nil
        guard unchecked || replacing else { write(); return }
        let title = unchecked ? "\(target.label) did not answer" : "Replace the key?"
        let message = unchecked ? "The key was not confirmed. Save it without checking?" : "The host replaces the key it holds now."
        let alert = UIAlertController(title: title, message: message, preferredStyle: .alert)
        alert.addAction(UIAlertAction(title: "Cancel", style: .cancel) { [weak self] _ in self?.result.text = "Cancelled; no key was saved." })
        alert.addAction(UIAlertAction(title: unchecked ? "Save anyway" : "Replace", style: replacing ? .destructive : .default) { _ in write() })
        present(alert, animated: true)
    }

    private func write(_ text: String, kind: KeyChoiceKind, chat: Bool?) {
        let id = target.id
        setWorking(true)
        host.load({ channel -> Result<SavedKey, Error> in
            let answer = Result { try channel.saveKey(id: id, kind: kind, text: text, chat: chat) }
            _ = try? channel.keyTarget(id: id)
            return answer
        }) { [weak self] outcome in
            guard let self, navigationController?.topViewController === self else { return }
            setWorking(false)
            switch outcome.flatMap({ $0 }) {
            case .failure(let error):
                fail(error, title: "Could not save the key")
            case .success(let saved):
                field.text = nil
                result.text = saved.notice
                let alert = UIAlertController(title: "Key saved", message: saved.notice, preferredStyle: .alert)
                alert.addAction(UIAlertAction(title: "OK", style: .default) { [weak self] _ in
                    self?.navigationController?.popViewController(animated: true)
                })
                present(alert, animated: true)
            }
        }
    }
}
