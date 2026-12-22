import UIKit

func presentAgentMessage(from host: UIViewController, model: SessionModel, excluding sender: String, onSent: @escaping (String) -> Void) {
    guard host.presentedViewController == nil else { return }
    host.view.endEditing(true)
    let picker = PickerViewController(
        title: "Message Another Agent", noun: "agents", items: [], emptyText: "No other agents are running on this host"
    ) { [weak host] item in
        guard let host else { return }
        presentSheet(AgentMessageComposer(recipient: item, model: model, onSent: onSent), from: host)
    }
    picker.showLoading()
    presentSheet(picker, from: host)
    model.call({ try $0.workspaceAgents() }) { [weak picker] result in
        switch result {
        case .success(let agents):
            picker?.setItems(agents.filter { $0.id != sender }.map {
                PickerItem(id: $0.id, title: $0.title.isEmpty ? $0.id : $0.title, subtitle: $0.cwd)
            })
        case .failure(let error): picker?.setMessage(inspectionMessage(error))
        }
    }
}

private final class AgentMessageComposer: UIViewController, UITextViewDelegate {
    private let recipient: PickerItem
    private let model: SessionModel
    private let onSent: (String) -> Void
    private let editor = UITextView()
    private let spinner = UIActivityIndicatorView(style: .medium)
    private var send: UIBarButtonItem!
    private var cancel: UIBarButtonItem!

    init(recipient: PickerItem, model: SessionModel, onSent: @escaping (String) -> Void) {
        self.recipient = recipient
        self.model = model
        self.onSent = onSent
        super.init(nibName: nil, bundle: nil)
        navigationItem.title = "Message Agent"
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .systemBackground
        let to = UILabel()
        to.text = "To: \(recipient.title)"
        to.font = MobileStyle.emphasis
        to.adjustsFontForContentSizeCategory = true
        to.numberOfLines = 0
        editor.accessibilityIdentifier = "agentMessageText"
        editor.accessibilityLabel = "Message to \(recipient.title)"
        editor.font = MobileStyle.body
        editor.adjustsFontForContentSizeCategory = true
        editor.backgroundColor = .secondarySystemBackground
        editor.layer.cornerRadius = 12
        editor.textContainerInset = UIEdgeInsets(top: 14, left: 12, bottom: 14, right: 12)
        editor.keyboardDismissMode = .interactive
        editor.delegate = self
        let layout = UIStackView(arrangedSubviews: [to, editor])
        layout.axis = .vertical
        layout.spacing = 12
        layout.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(layout)
        NSLayoutConstraint.activate([
            layout.topAnchor.constraint(equalTo: view.safeAreaLayoutGuide.topAnchor, constant: 12),
            layout.leadingAnchor.constraint(equalTo: view.readableContentGuide.leadingAnchor),
            layout.trailingAnchor.constraint(equalTo: view.readableContentGuide.trailingAnchor),
            layout.bottomAnchor.constraint(equalTo: view.keyboardLayoutGuide.topAnchor, constant: -12),
        ])
        cancel = UIBarButtonItem(title: "Cancel", primaryAction: UIAction { [weak self] _ in self?.dismiss(animated: true) })
        send = UIBarButtonItem(title: "Send", primaryAction: UIAction { [weak self] _ in self?.sendMessage() })
        send.style = .prominent
        send.accessibilityIdentifier = "sendAgentMessage"
        send.isEnabled = false
        navigationItem.leftBarButtonItem = cancel
        navigationItem.rightBarButtonItem = send
    }

    func textViewDidChange(_ textView: UITextView) {
        send.isEnabled = !textView.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    private func sendMessage() {
        let text = editor.text ?? ""
        let recipient = recipient.id
        view.endEditing(true)
        editor.isEditable = false
        cancel.isEnabled = false
        navigationController?.isModalInPresentation = true
        spinner.startAnimating()
        navigationItem.rightBarButtonItem = UIBarButtonItem(customView: spinner)
        model.call({ try $0.sendAgentMessage(recipient: recipient, text: text) }) { [weak self] result in
            guard let self else { return }
            switch result {
            case .success(let outcome):
                self.dismiss(animated: true) { [onSent = self.onSent] in onSent(outcome) }
            case .failure(let error):
                self.spinner.stopAnimating()
                self.editor.isEditable = true
                self.cancel.isEnabled = true
                self.navigationController?.isModalInPresentation = false
                self.navigationItem.rightBarButtonItem = self.send
                presentError(error, from: self, title: "Couldn't send message")
            }
        }
    }
}
