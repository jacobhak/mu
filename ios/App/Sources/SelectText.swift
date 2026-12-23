import UIKit

/// A whole reply as one selectable document, so the system's selection handles cross its blocks.
final class SelectTextViewController: UIViewController, UITextViewDelegate {
    private let reply: String
    private let onCopy: (String) -> Void
    private let onQuote: (String) -> Void
    private let text = UITextView.themed()
    private lazy var copyButton = UIBarButtonItem(title: "Copy", primaryAction: UIAction { [weak self] _ in
        guard let self, let selected = self.selection else { return }
        self.onCopy(selected)
    })
    private lazy var quoteButton = UIBarButtonItem(title: "Quote", primaryAction: UIAction { [weak self] _ in
        guard let self, let selected = self.selection else { return }
        self.quote(selected)
    })

    /// `onQuote` runs once the sheet is gone.
    static func present(_ reply: String, from presenter: UIViewController,
                        onCopy: @escaping (String) -> Void, onQuote: @escaping (String) -> Void) {
        guard presenter.presentedViewController == nil else { return }
        let sheet = SelectTextViewController(reply: reply, onCopy: onCopy, onQuote: onQuote)
        presenter.present(UINavigationController(rootViewController: sheet), animated: true)
    }

    private init(reply: String, onCopy: @escaping (String) -> Void, onQuote: @escaping (String) -> Void) {
        self.reply = reply
        self.onCopy = onCopy
        self.onQuote = onQuote
        super.init(nibName: nil, bundle: nil)
        title = "Select Text"
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = MobileStyle.transcriptBackground
        navigationItem.rightBarButtonItem = UIBarButtonItem(systemItem: .done, primaryAction: UIAction { [weak self] _ in
            self?.dismiss(animated: true)
        })
        navigationItem.rightBarButtonItem?.accessibilityIdentifier = "selectTextDone"
        copyButton.accessibilityIdentifier = "selectTextCopy"
        quoteButton.accessibilityIdentifier = "selectTextQuote"
        let selectAll = UIBarButtonItem(title: "Select All", primaryAction: UIAction { [weak self] _ in
            guard let self else { return }
            self.text.selectedRange = NSRange(location: 0, length: self.text.textStorage.length)
            self.textViewDidChangeSelection(self.text)
        })
        selectAll.accessibilityIdentifier = "selectTextAll"
        toolbarItems = [selectAll, .flexibleSpace(), copyButton, quoteButton]
        text.isEditable = false
        text.alwaysBounceVertical = true
        text.backgroundColor = .clear
        text.textContainerInset = UIEdgeInsets(top: 16, left: 12, bottom: 16, right: 12)
        text.adjustsFontForContentSizeCategory = true
        text.accessibilityIdentifier = "selectTextDocument"
        text.attributedText = Self.document(reply)
        text.delegate = self
        SyntaxHighlighter.highlightCodeBlocks(in: text)
        text.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(text)
        NSLayoutConstraint.activate([
            text.topAnchor.constraint(equalTo: view.safeAreaLayoutGuide.topAnchor),
            text.bottomAnchor.constraint(equalTo: view.safeAreaLayoutGuide.bottomAnchor),
            text.leadingAnchor.constraint(equalTo: view.safeAreaLayoutGuide.leadingAnchor),
            text.trailingAnchor.constraint(equalTo: view.safeAreaLayoutGuide.trailingAnchor),
        ])
        textViewDidChangeSelection(text)
    }

    override func viewWillAppear(_ animated: Bool) {
        super.viewWillAppear(animated)
        navigationController?.setToolbarHidden(false, animated: false)
    }

    private static func document(_ reply: String) -> NSAttributedString {
        let out = NSMutableAttributedString()
        for part in Markdown.parts(reply, palette: DeviceAppearance.customPalette) {
            if out.length > 0 { out.append(NSAttributedString(string: "\n", attributes: [.font: MobileStyle.body])) }
            switch part {
            case .text(let value):
                out.append(value)
            case .table(let rows):
                for (index, row) in rows.enumerated() {
                    if index > 0 { out.append(NSAttributedString(string: "\n", attributes: [.font: MobileStyle.body])) }
                    for (column, cell) in row.enumerated() {
                        if column > 0 {
                            out.append(NSAttributedString(string: " | ", attributes: [
                                .font: MobileStyle.body, .foregroundColor: UIColor.themeSecondaryLabel,
                            ]))
                        }
                        out.append(cell)
                    }
                }
            }
        }
        return out
    }

    /// The selected text, with a list marker's tab read as a space.
    private var selection: String? {
        guard text.selectedRange.length > 0 else { return nil }
        return (text.text as NSString).substring(with: text.selectedRange)
            .replacingOccurrences(of: "(?m)^([•☐☑]|[0-9]{1,3}\\.)\t", with: "$1 ", options: .regularExpression)
    }

    private func quote(_ selected: String) {
        let onQuote = onQuote
        dismiss(animated: true) { onQuote(selected) }
    }

    func textViewDidChangeSelection(_ textView: UITextView) {
        copyButton.isEnabled = selection != nil
        quoteButton.isEnabled = selection != nil
    }

    func textView(
        _ textView: UITextView, editMenuForTextIn range: NSRange, suggestedActions: [UIMenuElement]
    ) -> UIMenu? {
        guard range.length > 0 else { return nil }
        let quote = UIAction(title: "Quote", image: UIImage(systemName: "text.quote")) { [weak self] _ in
            guard let self, let selected = self.selection else { return }
            self.quote(selected)
        }
        return UIMenu(children: suggestedActions + [quote])
    }
}
