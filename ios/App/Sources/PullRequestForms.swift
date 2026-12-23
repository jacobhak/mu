import UIKit

func prMethodName(_ method: PrMergeMethod) -> String {
    switch method {
    case .squash: "Squash and merge"
    case .merge: "Merge commit"
    case .rebase: "Rebase and merge"
    }
}

/// A scrolling column of fields and buttons. A refused or failed write leaves the screen, and what was typed, as
/// it was.
class PullRequestScrollForm: UIViewController {
    let host: SettingsHost
    let stack = UIStackView()

    init(host: SettingsHost, title: String) {
        self.host = host
        super.init(nibName: nil, bundle: nil)
        self.title = title
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .themeGroupedBackground
        stack.axis = .vertical
        stack.spacing = 12
        stack.translatesAutoresizingMaskIntoConstraints = false
        let scroll = UIScrollView()
        scroll.keyboardDismissMode = .interactive
        scroll.alwaysBounceVertical = true
        scroll.translatesAutoresizingMaskIntoConstraints = false
        scroll.addSubview(stack)
        view.addSubview(scroll)
        NSLayoutConstraint.activate([
            scroll.topAnchor.constraint(equalTo: view.safeAreaLayoutGuide.topAnchor),
            scroll.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            scroll.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            scroll.bottomAnchor.constraint(equalTo: view.keyboardLayoutGuide.topAnchor),
            stack.topAnchor.constraint(equalTo: scroll.contentLayoutGuide.topAnchor, constant: 16),
            stack.bottomAnchor.constraint(equalTo: scroll.contentLayoutGuide.bottomAnchor, constant: -16),
            stack.leadingAnchor.constraint(equalTo: view.readableContentGuide.leadingAnchor),
            stack.trailingAnchor.constraint(equalTo: view.readableContentGuide.trailingAnchor),
        ])
    }

    func label(_ text: String, font: UIFont = MobileStyle.body, color: UIColor = .themeLabel, identifier: String? = nil) -> UILabel {
        let label = UILabel.themed()
        label.text = text
        label.font = font
        label.textColor = color
        label.adjustsFontForContentSizeCategory = true
        label.numberOfLines = 0
        label.accessibilityIdentifier = identifier
        return label
    }

    func heading(_ text: String) -> UILabel {
        let label = label(text, font: MobileStyle.emphasis, color: .themeSecondaryLabel)
        label.accessibilityTraits.insert(.header)
        return label
    }

    func field(_ text: String, label: String, identifier: String) -> UITextField {
        let field = UITextField()
        field.text = text
        field.font = MobileStyle.body
        field.adjustsFontForContentSizeCategory = true
        field.applyThemedBorder()
        field.backgroundColor = .themeGroupedSurface
        field.accessibilityLabel = label
        field.accessibilityIdentifier = identifier
        field.smartQuotesType = .no
        field.smartDashesType = .no
        field.heightAnchor.constraint(greaterThanOrEqualToConstant: 48).isActive = true
        return field
    }

    func textView(_ text: String, label: String, identifier: String) -> UITextView {
        let view = UITextView.themed()
        view.text = text
        view.font = MobileStyle.body
        view.adjustsFontForContentSizeCategory = true
        view.isScrollEnabled = false
        view.textContainerInset = UIEdgeInsets(top: 12, left: 8, bottom: 12, right: 8)
        view.backgroundColor = .themeGroupedSurface
        view.layer.cornerRadius = 10
        view.smartQuotesType = .no
        view.smartDashesType = .no
        view.accessibilityLabel = label
        view.accessibilityIdentifier = identifier
        view.heightAnchor.constraint(greaterThanOrEqualToConstant: 96).isActive = true
        return view
    }

    func button(_ title: String, identifier: String, prominent: Bool = true, _ go: @escaping () -> Void) -> UIButton {
        var configuration = prominent ? UIButton.Configuration.themedFilled() : .tinted()
        configuration.title = title
        configuration.buttonSize = .large
        configuration.titleLineBreakMode = .byWordWrapping
        let button = UIButton(configuration: configuration, primaryAction: UIAction { _ in go() })
        button.accessibilityIdentifier = identifier
        return button
    }

    /// Confirms `write` and goes back once it is done.
    func submit(_ write: GithubWrite, detail: PullRequestDetail, headSha: String?, title: String, action: String,
                destructive: Bool = false) {
        view.endEditing(true)
        confirmGithubWrite(host: host, repo: detail.summary.repo, number: detail.summary.number, headSha: headSha,
                           write: write, confirmTitle: title, action: action, destructive: destructive) { [weak self] _ in
            self?.navigationController?.popViewController(animated: true)
        }
    }
}

/// An optional one-line title and a longer text: editing a pull request or a comment, and dismissing a review.
final class PullRequestTextForm: PullRequestScrollForm {
    private let heading: String?
    private let bodyLabel: String
    private let text: String
    private let action: String
    private let send: (PullRequestTextForm, String, String) -> Void

    init(host: SettingsHost, title: String, heading: String? = nil, bodyLabel: String, text: String, action: String,
         send: @escaping (PullRequestTextForm, String, String) -> Void) {
        self.heading = heading
        self.bodyLabel = bodyLabel
        self.text = text
        self.action = action
        self.send = send
        super.init(host: host, title: title)
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        var titleField: UITextField?
        if let heading {
            let field = field(heading, label: "Title", identifier: "prEditTitle")
            stack.addArrangedSubview(self.heading("Title"))
            stack.addArrangedSubview(field)
            titleField = field
        }
        let body = textView(text, label: bodyLabel, identifier: "prFormText")
        stack.addArrangedSubview(self.heading(bodyLabel))
        stack.addArrangedSubview(body)
        stack.addArrangedSubview(button(action, identifier: "prFormSubmit") { [weak self, weak titleField, weak body] in
            guard let self else { return }
            send(self, titleField?.text ?? "", body?.text ?? "")
        })
    }
}

/// Merging now, through the queue or automatically, with the reason when it cannot happen.
final class PullRequestMergeForm: PullRequestScrollForm {
    private let detail: PullRequestDetail
    private let methods = UIButton(type: .system)
    private var messages: [(title: String, message: String)] = []
    private var shown = 0
    private lazy var commitTitle = field("", label: "Commit title", identifier: "prMergeTitle")
    private lazy var commitMessage = textView("", label: "Commit message", identifier: "prMergeMessage")
    private lazy var commit = UIStackView(arrangedSubviews: [heading("Commit title"), commitTitle, heading("Commit message"), commitMessage])
    private let deleteBranch = UISwitch()

    init(host: SettingsHost, detail: PullRequestDetail) {
        self.detail = detail
        super.init(host: host, title: "Merge #\(detail.summary.number)")
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        let actions = detail.actions
        let summary = detail.summary
        stack.addArrangedSubview(label("\(summary.headRef) → \(summary.baseRef)", color: .themeSecondaryLabel))
        if let why = actions.mergeBlocked {
            stack.addArrangedSubview(label(why, font: MobileStyle.emphasis, color: .themeOrange, identifier: "prMergeBlocked"))
        }
        if let method = actions.autoMerge {
            stack.addArrangedSubview(label("Auto-merge is on: \(prMethodName(method).lowercased())."))
            stack.addArrangedSubview(button("Turn off auto-merge", identifier: "prAutoMergeOff", prominent: false) { [weak self] in
                self?.send(.disableAutoMerge, title: "Turn off auto-merge?", action: "Turn Off")
            })
        }
        let open = summary.status == .open && actions.canMerge
        if actions.requiresQueue {
            guard open, !actions.inQueue else { return }
            stack.addArrangedSubview(button("Add to merge queue", identifier: "prEnqueue") { [weak self] in
                self?.send(.enqueue, title: "Add to merge queue?", action: "Add")
            })
            return
        }
        let automatic = actions.autoMergeAllowed && actions.autoMerge == nil && actions.canMerge
        guard open, actions.mergeBlocked == nil || automatic, !actions.methods.isEmpty else { return }

        messages = actions.methods.map { ($0.title, $0.message) }
        shown = actions.methods.firstIndex { $0.method == actions.defaultMethod } ?? 0
        methods.accessibilityIdentifier = "prMergeMethod"
        methods.showsMenuAsPrimaryAction = true
        commit.axis = .vertical
        commit.spacing = 8
        if actions.methods.count > 1 { stack.addArrangedSubview(methods) }
        else { stack.addArrangedSubview(label(prMethodName(method))) }
        stack.addArrangedSubview(commit)
        showMessage()
        if actions.headDeletable {
            deleteBranch.isOn = actions.deleteBranchByDefault
            deleteBranch.accessibilityIdentifier = "prMergeDeleteBranch"
            deleteBranch.accessibilityLabel = "Delete branch after merging"
            let row = UIStackView(arrangedSubviews: [label("Delete branch after merging"), deleteBranch])
            row.spacing = 12
            row.alignment = .center
            stack.addArrangedSubview(row)
        }
        if actions.mergeBlocked == nil {
            stack.addArrangedSubview(button("Merge", identifier: "prMergeNow") { [weak self] in
                guard let self else { return }
                let (title, message) = entered
                let deleting = actions.headDeletable && deleteBranch.isOn
                send(.merge(method: method, title: title, message: message, deleteBranch: deleting),
                     title: "Merge #\(summary.number)?", action: "Merge", destructive: deleting)
            })
        }
        if automatic {
            stack.addArrangedSubview(button("Enable auto-merge", identifier: "prAutoMergeOn", prominent: actions.mergeBlocked != nil) { [weak self] in
                guard let self else { return }
                let (title, message) = entered
                send(.enableAutoMerge(method: method, title: title, message: message), title: "Enable auto-merge?", action: "Enable")
            })
        }
    }

    private var method: PrMergeMethod { detail.actions.methods[shown].method }

    /// A rebase takes neither a title nor a message.
    private var entered: (String?, String?) {
        method == .rebase ? (nil, nil) : (commitTitle.text ?? "", commitMessage.text ?? "")
    }

    private func methodChanged(_ index: Int) {
        messages[shown] = (commitTitle.text ?? "", commitMessage.text ?? "")
        shown = index
        showMessage()
    }

    private func showMessage() {
        var configuration = UIButton.Configuration.themedGray()
        configuration.title = prMethodName(method)
        configuration.buttonSize = .large
        configuration.image = UIImage(systemName: "chevron.up.chevron.down")
        configuration.imagePlacement = .trailing
        configuration.imagePadding = 8
        configuration.titleLineBreakMode = .byWordWrapping
        methods.configuration = configuration
        methods.accessibilityLabel = "Merge method: \(prMethodName(method))"
        methods.menu = UIMenu(title: "Merge method", options: .singleSelection, children: detail.actions.methods.enumerated().map { index, choice in
            UIAction(title: prMethodName(choice.method), state: index == shown ? .on : .off) { [weak self] _ in
                self?.methodChanged(index)
            }
        })
        commitTitle.text = messages[shown].title
        commitMessage.text = messages[shown].message
        commit.isHidden = method == .rebase
    }

    private func send(_ write: GithubWrite, title: String, action: String, destructive: Bool = false) {
        submit(write, detail: detail, headSha: detail.summary.headSha, title: title, action: action, destructive: destructive)
    }
}
