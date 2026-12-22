import UIKit

struct PRDiffEarlierLine {
    let line: UInt32
    let text: String
}

/// A line comment for the pending review: the text, and optionally an earlier line of the same side to start a
/// range from. The host's confirmation happens over this screen, so a refusal keeps what was typed.
final class PullRequestLineCommentController: UIViewController, UITextViewDelegate {
    var onAdd: ((String, UInt32?) -> Void)?
    private let path: String
    private let line: UInt32
    private let side: PrSide
    private let earlier: [PRDiffEarlierLine]
    private var start: UInt32?
    private let heading = UILabel()
    private let range = UIButton(type: .system)
    private let text = UITextView()
    private var addItem: UIBarButtonItem!

    init(path: String, line: UInt32, side: PrSide, earlier: [PRDiffEarlierLine]) {
        self.path = path
        self.line = line
        self.side = side
        self.earlier = earlier
        super.init(nibName: nil, bundle: nil)
        title = "Comment"
        isModalInPresentation = true
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .systemBackground
        navigationItem.leftBarButtonItem = UIBarButtonItem(systemItem: .cancel, primaryAction: UIAction { [weak self] _ in
            self?.dismiss(animated: true)
        })
        navigationItem.leftBarButtonItem?.accessibilityIdentifier = "prLineCommentCancel"
        addItem = UIBarButtonItem(primaryAction: UIAction(title: "Add") { [weak self] _ in self?.submit() })
        addItem.style = .prominent
        addItem.isEnabled = false
        addItem.accessibilityIdentifier = "prLineCommentAdd"
        navigationItem.rightBarButtonItem = addItem

        heading.font = MobileStyle.summary
        heading.adjustsFontForContentSizeCategory = true
        heading.numberOfLines = 0
        heading.text = "\(path)\nLine \(line), \(side == .left ? "removed side" : "new side")"
        heading.accessibilityIdentifier = "prLineCommentTarget"
        range.contentHorizontalAlignment = .leading
        range.titleLabel?.font = MobileStyle.summary
        range.titleLabel?.adjustsFontForContentSizeCategory = true
        range.titleLabel?.numberOfLines = 0
        range.showsMenuAsPrimaryAction = true
        range.accessibilityIdentifier = "prLineCommentRange"
        range.isHidden = earlier.isEmpty
        refreshRange()

        text.font = MobileStyle.body
        text.adjustsFontForContentSizeCategory = true
        text.delegate = self
        text.alwaysBounceVertical = true
        text.autocapitalizationType = .sentences
        text.accessibilityIdentifier = "prLineCommentBody"
        text.layer.cornerRadius = 10
        text.backgroundColor = .secondarySystemBackground
        text.textContainerInset = UIEdgeInsets(top: 10, left: 8, bottom: 10, right: 8)

        let top = UIStackView(arrangedSubviews: [heading, range])
        top.axis = .vertical
        top.spacing = 6
        top.translatesAutoresizingMaskIntoConstraints = false
        text.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(top)
        view.addSubview(text)
        let margins = view.layoutMarginsGuide
        NSLayoutConstraint.activate([
            top.topAnchor.constraint(equalTo: view.safeAreaLayoutGuide.topAnchor, constant: 8),
            top.leadingAnchor.constraint(equalTo: margins.leadingAnchor),
            top.trailingAnchor.constraint(equalTo: margins.trailingAnchor),
            text.topAnchor.constraint(equalTo: top.bottomAnchor, constant: 12),
            text.leadingAnchor.constraint(equalTo: margins.leadingAnchor),
            text.trailingAnchor.constraint(equalTo: margins.trailingAnchor),
            text.bottomAnchor.constraint(equalTo: view.keyboardLayoutGuide.topAnchor, constant: -8),
        ])
    }

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        text.becomeFirstResponder()
    }

    func textViewDidChange(_ textView: UITextView) {
        addItem.isEnabled = !textView.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    private func submit() {
        let body = text.text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !body.isEmpty else { return }
        onAdd?(body, start)
    }

    private func refreshRange() {
        let current = start.map { "Lines \($0)–\(line)" } ?? "Only line \(line)"
        range.setTitle(current + " · change", for: .normal)
        var actions = [UIAction(title: "Only line \(line)", state: start == nil ? .on : .off) { [weak self] _ in
            self?.start = nil
            self?.refreshRange()
        }]
        for candidate in earlier {
            let from = candidate.line
            actions.append(UIAction(title: "Lines \(from)–\(line)", subtitle: candidate.text, state: start == from ? .on : .off) { [weak self] _ in
                self?.start = from
                self?.refreshRange()
            })
        }
        range.menu = UIMenu(title: "Start the comment at", children: actions)
    }
}
