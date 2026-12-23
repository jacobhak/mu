import UIKit

final class MemoryDocumentController: UIViewController, UITextViewDelegate {
    enum Document {
        case file(dir: String, path: String)
        case commit(MemoryCommit)
    }

    private let host: SettingsHost
    private let document: Document
    private let textView = UITextView.themed()
    private let spinner = UIActivityIndicatorView(style: .medium)
    private var original: String?
    private var busy = false

    init(host: SettingsHost, title: String, document: Document) {
        self.host = host
        self.document = document
        super.init(nibName: nil, bundle: nil)
        self.title = title
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .themeBackground
        textView.font = MobileStyle.code
        textView.adjustsFontForContentSizeCategory = true
        textView.textContainerInset = UIEdgeInsets(top: 14, left: 16, bottom: 14, right: 16)
        textView.keyboardDismissMode = .interactive
        textView.autocorrectionType = .no
        textView.spellCheckingType = .no
        textView.autocapitalizationType = .none
        textView.smartQuotesType = .no
        textView.smartDashesType = .no
        textView.delegate = self
        textView.translatesAutoresizingMaskIntoConstraints = false
        textView.isEditable = false
        textView.accessibilityIdentifier = "settingsMemoryText"
        spinner.hidesWhenStopped = true
        spinner.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(textView)
        view.addSubview(spinner)
        NSLayoutConstraint.activate([
            textView.topAnchor.constraint(equalTo: view.safeAreaLayoutGuide.topAnchor),
            textView.leadingAnchor.constraint(equalTo: view.safeAreaLayoutGuide.leadingAnchor),
            textView.trailingAnchor.constraint(equalTo: view.safeAreaLayoutGuide.trailingAnchor),
            textView.bottomAnchor.constraint(equalTo: view.keyboardLayoutGuide.topAnchor),
            spinner.centerXAnchor.constraint(equalTo: view.safeAreaLayoutGuide.centerXAnchor),
            spinner.centerYAnchor.constraint(equalTo: view.safeAreaLayoutGuide.centerYAnchor),
        ])
        if case .file = document {
            navigationItem.leftBarButtonItem = UIBarButtonItem(systemItem: .cancel, primaryAction: UIAction { [weak self] _ in
                self?.closeEditor()
            })
        }
        read()
    }

    func textViewDidChange(_ textView: UITextView) {
        navigationItem.rightBarButtonItem?.isEnabled = !busy && textView.text != original
    }

    private func updateAction() {
        if busy {
            navigationItem.rightBarButtonItem?.isEnabled = false
            navigationItem.leftBarButtonItem?.isEnabled = false
            return
        }
        navigationItem.leftBarButtonItem?.isEnabled = true
        let action: UIBarButtonItem
        if let original {
            switch document {
            case .file:
                action = UIBarButtonItem(systemItem: .save, primaryAction: UIAction { [weak self] _ in self?.save() })
                action.accessibilityIdentifier = "settingsMemorySave"
                action.isEnabled = textView.text != original
            case .commit:
                action = UIBarButtonItem(title: "Revert", primaryAction: UIAction { [weak self] _ in self?.confirmRevert() })
                action.accessibilityIdentifier = "settingsMemoryRevert"
            }
        } else {
            action = UIBarButtonItem(title: "Retry", primaryAction: UIAction { [weak self] _ in self?.read() })
        }
        navigationItem.rightBarButtonItem = action
    }

    private func setBusy(_ on: Bool) {
        busy = on
        if on { spinner.startAnimating() } else { spinner.stopAnimating() }
        if case .file = document { textView.isEditable = !on && original != nil }
        updateAction()
    }

    private func read() {
        guard !busy else { return }
        let doc = document
        setBusy(true)
        host.load({ channel -> String in
            switch doc {
            case let .file(dir, path): return try channel.memoryReadFile(dir: dir, path: path)
            case .commit(let commit): return try channel.memoryDiff(sha: commit.sha)
            }
        }, done: { [weak self] result in
            guard let self else { return }
            switch result {
            case .success(let text):
                self.original = text
                self.textView.text = text
            case .failure(let error):
                modelsAlert("Could not open memory", accountsMessage(error), from: self)
            }
            self.setBusy(false)
        })
    }

    private func closeEditor() {
        guard !busy else { return }
        if let original, textView.text != original {
            modelsConfirm("Discard unsaved changes?", "The file on the host will not change.", action: "Discard", from: self) { [weak self] in
                self?.dismiss(animated: true)
            }
        } else {
            dismiss(animated: true)
        }
    }

    private func save() {
        guard !busy, case let .file(dir, path) = document, let text = textView.text else { return }
        textView.resignFirstResponder()
        setBusy(true)
        host.load({ try $0.memoryWriteFile(dir: dir, path: path, text: text) }, done: { [weak self] result in
            guard let self else { return }
            self.setBusy(false)
            switch result {
            case .success: self.dismiss(animated: true)
            case .failure(let error): modelsAlert("Could not save memory", accountsMessage(error), from: self)
            }
        })
    }

    private func confirmRevert() {
        guard !busy, case .commit(let commit) = document else { return }
        modelsConfirm("Revert this change?", "A new commit undoes this change in the host's memory files.", action: "Revert", from: self) { [weak self] in
            self?.revert(sha: commit.sha)
        }
    }

    private func revert(sha: String) {
        setBusy(true)
        host.load({ try $0.memoryRevert(sha: sha) }, done: { [weak self] result in
            guard let self else { return }
            self.setBusy(false)
            switch result {
            case .success:
                if self.navigationController?.topViewController === self {
                    self.navigationController?.popViewController(animated: true)
                }
            case .failure(let error): modelsAlert("Could not revert memory change", accountsMessage(error), from: self)
            }
        })
    }
}
