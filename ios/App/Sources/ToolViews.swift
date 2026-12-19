import UIKit

// MARK: what a row says as text

extension Row {
    /// What a row reads as when copied or quoted: the call and its output for a tool, the text for the rest.
    var plainText: String {
        guard let run = tool else { return text }
        var parts = [run.name == "bash" && !run.input.isEmpty ? "$ \(run.input)" : text]
        if run.name != "bash", !run.input.isEmpty, run.input != run.title { parts.append(run.input) }
        if !run.output.isEmpty { parts.append(run.output) }
        return parts.joined(separator: "\n\n")
    }

    /// The pieces of text a row shows, in order, for find. A tool shows its label, title, input and output.
    var segments: [String] {
        if let run = tool { return [run.shownLabel, run.title, ToolCell.shownInput(run), run.detail ? run.output : ""] }
        if role == "assistant" { return [Markdown.render(text).string] }
        return [text]
    }
}

// MARK: tool card

/// A tool call as a card: one line folded, its input and output unfolded.
final class ToolCell: UITableViewCell, UITextViewDelegate, UIContextMenuInteractionDelegate {
    static let reuse = "ToolCell"
    static let previewLines = 80

    var onToggle: (() -> Void)?
    var onShowAll: (() -> Void)?
    var onQuote: ((String) -> Void)?
    var onCopy: ((String) -> Void)?
    var onSelect: (() -> Void)?

    private(set) var run: ToolRun?
    private let card = UIView()
    private let header = UIControl()
    private let statusIcon = UIImageView()
    private let nameLabel = UILabel()
    private let titleLabel = UILabel()
    private let metaLabel = UILabel()
    private let chevron = UIImageView()
    private let body = UIStackView()
    private var leadingEdge: NSLayoutConstraint!
    private let inputCaption = UILabel()
    private let inputText = UITextView()
    private let outputCaption = UILabel()
    private let outputText = UITextView()
    var currentMatchRect: CGRect {
        FindMark.rect(in: inputText, relativeTo: self) ?? FindMark.rect(in: outputText, relativeTo: self)
            ?? header.convert(header.bounds, to: self)
    }
    private let moreButton = UIButton(type: .system)
    private let copyButton = UIButton(type: .system)
    private let empty = UILabel()

    override init(style: UITableViewCell.CellStyle, reuseIdentifier: String?) {
        super.init(style: style, reuseIdentifier: reuseIdentifier)
        // Multiple selection draws its check only for a style that selects; the backgrounds stay clear.
        selectionStyle = .default
        selectedBackgroundView = UIView()
        multipleSelectionBackgroundView = UIView()
        backgroundColor = .clear
        card.backgroundColor = .tertiarySystemFill
        card.layer.cornerRadius = 12
        card.layer.cornerCurve = .continuous
        card.translatesAutoresizingMaskIntoConstraints = false

        statusIcon.contentMode = .scaleAspectFit
        statusIcon.setContentHuggingPriority(.required, for: .horizontal)
        nameLabel.font = UIFontMetrics(forTextStyle: .caption1).scaledFont(for: .systemFont(ofSize: 12, weight: .semibold))
        nameLabel.textColor = .secondaryLabel
        nameLabel.adjustsFontForContentSizeCategory = true
        titleLabel.font = Self.mono(13)
        titleLabel.adjustsFontForContentSizeCategory = true
        titleLabel.numberOfLines = 2
        titleLabel.lineBreakMode = .byTruncatingTail
        metaLabel.font = .preferredFont(forTextStyle: .caption2)
        metaLabel.adjustsFontForContentSizeCategory = true
        metaLabel.textColor = .secondaryLabel
        metaLabel.setContentHuggingPriority(.required, for: .horizontal)
        metaLabel.numberOfLines = 2
        metaLabel.lineBreakMode = .byTruncatingTail
        metaLabel.setContentCompressionResistancePriority(.defaultHigh, for: .horizontal)
        chevron.tintColor = .tertiaryLabel
        chevron.contentMode = .scaleAspectFit
        chevron.setContentHuggingPriority(.required, for: .horizontal)

        let titles = UIStackView(arrangedSubviews: [nameLabel, titleLabel])
        titles.axis = .vertical
        titles.spacing = 1
        let row = UIStackView(arrangedSubviews: [statusIcon, titles, metaLabel, chevron])
        row.spacing = 8
        row.alignment = .center
        row.isUserInteractionEnabled = false
        row.translatesAutoresizingMaskIntoConstraints = false
        header.addSubview(row)
        NSLayoutConstraint.activate([
            row.topAnchor.constraint(equalTo: header.topAnchor, constant: 10),
            row.bottomAnchor.constraint(equalTo: header.bottomAnchor, constant: -10),
            row.leadingAnchor.constraint(equalTo: header.leadingAnchor),
            row.trailingAnchor.constraint(equalTo: header.trailingAnchor),
            statusIcon.widthAnchor.constraint(equalToConstant: 20),
            metaLabel.widthAnchor.constraint(lessThanOrEqualTo: header.widthAnchor, multiplier: 0.4),
            header.heightAnchor.constraint(greaterThanOrEqualToConstant: 44),
        ])
        header.isAccessibilityElement = true
        header.accessibilityTraits = .button
        header.accessibilityIdentifier = "toolHeader"
        header.addAction(UIAction { [weak self] _ in self?.onToggle?() }, for: .touchUpInside)
        header.addInteraction(UIContextMenuInteraction(delegate: self))

        for caption in [inputCaption, outputCaption] {
            caption.font = UIFontMetrics(forTextStyle: .caption2).scaledFont(for: .systemFont(ofSize: 11, weight: .semibold))
            caption.adjustsFontForContentSizeCategory = true
            caption.textColor = .secondaryLabel
            caption.isAccessibilityElement = false
        }
        inputCaption.text = "INPUT"
        outputCaption.text = "OUTPUT"
        for (view, id) in [(inputText, "toolInput"), (outputText, "toolOutput")] {
            view.isEditable = false
            view.isSelectable = true
            view.isScrollEnabled = false
            view.backgroundColor = .clear
            view.textContainerInset = .zero
            view.textContainer.lineFragmentPadding = 0
            view.adjustsFontForContentSizeCategory = true
            view.delegate = self
            view.accessibilityIdentifier = id
        }
        empty.text = "No output"
        empty.font = .preferredFont(forTextStyle: .footnote)
        empty.adjustsFontForContentSizeCategory = true
        empty.textColor = .secondaryLabel
        var more = UIButton.Configuration.plain()
        more.contentInsets = .zero
        moreButton.configuration = more
        moreButton.contentHorizontalAlignment = .leading
        moreButton.titleLabel?.font = .preferredFont(forTextStyle: .footnote)
        moreButton.accessibilityIdentifier = "toolShowAll"
        moreButton.addAction(UIAction { [weak self] _ in self?.onShowAll?() }, for: .touchUpInside)
        var copy = UIButton.Configuration.plain()
        copy.contentInsets = .zero
        copy.image = UIImage(systemName: "doc.on.doc")
        copy.title = "Copy"
        copy.imagePadding = 4
        copyButton.configuration = copy
        copyButton.contentHorizontalAlignment = .leading
        copyButton.accessibilityIdentifier = "toolCopy"
        copyButton.addAction(UIAction { [weak self] _ in
            guard let run = self?.run else { return }
            self?.onCopy?(run.output.isEmpty ? run.input : run.output)
        }, for: .touchUpInside)

        body.axis = .vertical
        body.spacing = 4
        body.isLayoutMarginsRelativeArrangement = true
        body.layoutMargins = UIEdgeInsets(top: 0, left: 0, bottom: 2, right: 0)
        for v in [inputCaption, inputText, outputCaption, outputText, empty, moreButton, copyButton] { body.addArrangedSubview(v) }
        body.setCustomSpacing(10, after: inputText)

        let pad = UIView()
        pad.heightAnchor.constraint(equalToConstant: 10).isActive = true
        let stack = UIStackView(arrangedSubviews: [header, body, pad])
        stack.axis = .vertical
        stack.isLayoutMarginsRelativeArrangement = true
        stack.layoutMargins = UIEdgeInsets(top: 0, left: 12, bottom: 0, right: 12)
        stack.translatesAutoresizingMaskIntoConstraints = false
        card.addSubview(stack)
        contentView.addSubview(card)
        // Long unbroken lines must wrap inside the card, never widen it: the edges are required and the width
        // only prefers to fill them.
        let fill = card.trailingAnchor.constraint(equalTo: contentView.trailingAnchor, constant: -16)
        fill.priority = UILayoutPriority(999)
        for view in [titleLabel, inputText, outputText, nameLabel, empty] {
            view.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
            view.setContentHuggingPriority(.defaultLow, for: .horizontal)
        }
        leadingEdge = card.leadingAnchor.constraint(equalTo: contentView.leadingAnchor, constant: 16)
        NSLayoutConstraint.activate([
            leadingEdge,
            card.trailingAnchor.constraint(lessThanOrEqualTo: contentView.trailingAnchor, constant: -16),
            fill,
            card.widthAnchor.constraint(lessThanOrEqualToConstant: 680),
            card.topAnchor.constraint(equalTo: contentView.topAnchor, constant: 5),
            card.bottomAnchor.constraint(equalTo: contentView.bottomAnchor, constant: -5),
            stack.topAnchor.constraint(equalTo: card.topAnchor),
            stack.bottomAnchor.constraint(equalTo: card.bottomAnchor),
            stack.leadingAnchor.constraint(equalTo: card.leadingAnchor),
            stack.trailingAnchor.constraint(equalTo: card.trailingAnchor),
        ])
    }

    required init?(coder: NSCoder) { fatalError() }

    static func mono(_ size: CGFloat) -> UIFont {
        UIFontMetrics(forTextStyle: .footnote).scaledFont(for: .monospacedSystemFont(ofSize: size, weight: .regular))
    }

    static func shownInput(_ run: ToolRun) -> String { run.input == run.title ? "" : run.input }

    /// The output as shown: all of it, or its first lines and how many are left.
    static func shownOutput(_ output: String, all: Bool) -> (text: String, hidden: Int) {
        let lines = output.components(separatedBy: "\n")
        guard !all, lines.count > previewLines else { return (output, 0) }
        return (lines.prefix(previewLines).joined(separator: "\n"), lines.count - previewLines)
    }

    override func setEditing(_ editing: Bool, animated: Bool) {
        super.setEditing(editing, animated: animated)
        header.isUserInteractionEnabled = !editing
        inputText.isUserInteractionEnabled = !editing
        outputText.isUserInteractionEnabled = !editing
    }

    func configure(_ run: ToolRun, expanded: Bool, all: Bool, find: FindHighlight?, indent: Int = 0) {
        self.run = run
        leadingEdge.constant = 16 + CGFloat(indent) * 14
        let severity = run.severity
        card.layer.borderWidth = severity == .error ? 1 : 0
        card.layer.borderColor = UIColor.systemRed.withAlphaComponent(0.5).cgColor
        let (symbol, tint): (String, UIColor) = switch run.status {
        case .running: ("circle.dotted", .tintColor)
        case .done: ("checkmark.circle", severity == .warn ? .systemOrange : .secondaryLabel)
        case .failed: severity == .warn ? ("checkmark.circle", .systemOrange) : ("xmark.octagon.fill", .systemRed)
        case .skipped: ("minus.circle", .secondaryLabel)
        }
        statusIcon.image = UIImage(systemName: symbol)
        statusIcon.tintColor = tint
        let lineCount = run.output.isEmpty ? 0 : run.output.components(separatedBy: "\n").count
        let state = run.facts
        metaLabel.text = state
        metaLabel.textColor = severity == .error ? .systemRed : severity == .warn ? .systemOrange : .secondaryLabel
        chevron.image = UIImage(systemName: expanded ? "chevron.up" : "chevron.down")
        chevron.isHidden = !run.detail
        header.accessibilityTraits = run.detail ? .button : .staticText

        var counter = 0
        let current = find?.current
        func marked(_ text: String, font: UIFont, color: UIColor) -> NSAttributedString {
            let out = NSMutableAttributedString(string: text, attributes: [.font: font, .foregroundColor: color])
            if let query = find?.query { FindMark.paint(out, query: query, counter: &counter, current: current) }
            return out
        }
        nameLabel.attributedText = marked(run.shownLabel, font: nameLabel.font, color: .secondaryLabel)
        titleLabel.attributedText = marked(run.title.isEmpty ? " " : run.title, font: titleLabel.font, color: .label)
        titleLabel.numberOfLines = expanded ? 0 : 2

        let input = Self.shownInput(run)
        inputCaption.isHidden = !expanded || input.isEmpty
        inputText.isHidden = inputCaption.isHidden
        if expanded, !input.isEmpty { inputText.attributedText = marked(input, font: Self.mono(12), color: .label) }
        let shown = Self.shownOutput(run.output, all: all)
        let hasOutput = !run.output.isEmpty
        outputCaption.isHidden = !expanded || (!hasOutput && run.status == .running)
        outputText.isHidden = !expanded || !hasOutput
        empty.isHidden = !expanded || hasOutput || run.status == .running
        if expanded, hasOutput {
            outputText.attributedText = marked(shown.text, font: Self.mono(12), color: .label)
        }
        moreButton.isHidden = !expanded || shown.hidden == 0
        moreButton.configuration?.title = "Show all \(lineCount) lines (\(shown.hidden) more)"
        copyButton.isHidden = !expanded || (!hasOutput && input.isEmpty)
        body.isHidden = !expanded

        var label = "\(run.shownLabel), \(run.title)"
        if !state.isEmpty { label += ", \(state)" }
        header.accessibilityLabel = label
        header.accessibilityValue = run.detail ? (expanded ? "expanded" : "collapsed") : nil
        header.accessibilityHint = run.detail ? (expanded ? "Folds the output" : "Shows the input and output") : nil
    }

    func textView(
        _ textView: UITextView, editMenuForTextIn range: NSRange, suggestedActions: [UIMenuElement]
    ) -> UIMenu? {
        guard range.length > 0 else { return nil }
        let selected = (textView.text as NSString).substring(with: range)
        let quote = UIAction(title: "Quote", image: UIImage(systemName: "text.quote")) { [weak self] _ in self?.onQuote?(selected) }
        return UIMenu(children: suggestedActions + [quote])
    }

    func contextMenuInteraction(
        _ interaction: UIContextMenuInteraction, configurationForMenuAtLocation location: CGPoint
    ) -> UIContextMenuConfiguration? {
        guard let run else { return nil }
        return UIContextMenuConfiguration(identifier: nil, previewProvider: nil) { [weak self] _ in
            var items: [UIMenuElement] = []
            if !run.input.isEmpty {
                items.append(UIAction(title: "Copy Input", image: UIImage(systemName: "doc.on.doc")) { _ in self?.onCopy?(run.input) })
            }
            if !run.output.isEmpty {
                items.append(UIAction(title: "Copy Output", image: UIImage(systemName: "doc.on.doc")) { _ in self?.onCopy?(run.output) })
            }
            items.append(UIAction(title: "Select Messages", image: UIImage(systemName: "checkmark.circle")) { _ in self?.onSelect?() })
            return UIMenu(children: items)
        }
    }
}

// MARK: find bar

final class FindBar: UIStackView, UITextFieldDelegate {
    let field = UITextField()
    private let count = UILabel()
    private let previous = UIButton(type: .system)
    private let nextMatch = UIButton(type: .system)
    private let done = UIButton(type: .system)
    var onQuery: ((String) -> Void)?
    var onStep: ((Int) -> Void)?
    var onClose: (() -> Void)?

    override init(frame: CGRect) {
        super.init(frame: frame)
        spacing = 6
        alignment = .center
        isLayoutMarginsRelativeArrangement = true
        layoutMargins = UIEdgeInsets(top: 4, left: 12, bottom: 4, right: 8)
        backgroundColor = .secondarySystemBackground
        isHidden = true
        accessibilityIdentifier = "findBar"
        field.placeholder = "Find in conversation"
        field.borderStyle = .roundedRect
        field.font = .preferredFont(forTextStyle: .body)
        field.adjustsFontForContentSizeCategory = true
        field.returnKeyType = .search
        field.clearButtonMode = .whileEditing
        field.autocorrectionType = .no
        field.autocapitalizationType = .none
        field.accessibilityIdentifier = "findField"
        field.delegate = self
        field.addAction(UIAction { [weak self] _ in self.map { $0.onQuery?($0.field.text ?? "") } }, for: .editingChanged)
        count.font = .monospacedDigitSystemFont(ofSize: 13, weight: .regular)
        count.textColor = .secondaryLabel
        count.accessibilityIdentifier = "findCount"
        count.setContentHuggingPriority(.required, for: .horizontal)
        count.setContentCompressionResistancePriority(.required, for: .horizontal)
        previous.setImage(UIImage(systemName: "chevron.up"), for: .normal)
        previous.accessibilityLabel = "Previous match"
        previous.accessibilityIdentifier = "findPrev"
        previous.addAction(UIAction { [weak self] _ in self?.onStep?(-1) }, for: .touchUpInside)
        nextMatch.setImage(UIImage(systemName: "chevron.down"), for: .normal)
        nextMatch.accessibilityLabel = "Next match"
        nextMatch.accessibilityIdentifier = "findNext"
        nextMatch.addAction(UIAction { [weak self] _ in self?.onStep?(1) }, for: .touchUpInside)
        done.setTitle("Done", for: .normal)
        done.accessibilityIdentifier = "findClose"
        done.addAction(UIAction { [weak self] _ in self?.onClose?() }, for: .touchUpInside)
        for b in [previous, nextMatch, done] {
            b.setContentHuggingPriority(.required, for: .horizontal)
            b.setContentCompressionResistancePriority(.required, for: .horizontal)
            b.widthAnchor.constraint(greaterThanOrEqualToConstant: 44).isActive = true
            b.heightAnchor.constraint(greaterThanOrEqualToConstant: 44).isActive = true
        }
        [field, count, previous, nextMatch, done].forEach(addArrangedSubview)
    }

    required init(coder: NSCoder) { fatalError() }

    func show(_ visible: Bool) {
        isHidden = !visible
        if visible { field.becomeFirstResponder() } else { field.resignFirstResponder() }
    }

    func update(current: Int?, total: Int, query: String) {
        if query.isEmpty {
            count.text = nil
        } else if total == 0 {
            count.text = "No matches"
        } else {
            count.text = "\((current ?? 0) + 1) of \(total)"
        }
        previous.isEnabled = total > 0
        nextMatch.isEnabled = total > 0
    }

    func textFieldShouldReturn(_ textField: UITextField) -> Bool {
        onStep?(1)
        return false
    }
}

// MARK: selection bar

final class SelectionBar: UIStackView {
    private let cancel = UIButton(type: .system)
    private let summary = UILabel()
    private let all = UIButton(type: .system)
    private let copy = UIButton(type: .system)
    private let quote = UIButton(type: .system)
    var onCancel: (() -> Void)?
    var onAll: (() -> Void)?
    var onCopy: (() -> Void)?
    var onQuote: (() -> Void)?

    override init(frame: CGRect) {
        super.init(frame: frame)
        spacing = 4
        alignment = .center
        isLayoutMarginsRelativeArrangement = true
        layoutMargins = UIEdgeInsets(top: 2, left: 8, bottom: 2, right: 8)
        backgroundColor = .secondarySystemBackground
        isHidden = true
        accessibilityIdentifier = "selectionBar"
        summary.font = .preferredFont(forTextStyle: .footnote)
        summary.adjustsFontForContentSizeCategory = true
        summary.textColor = .secondaryLabel
        summary.textAlignment = .center
        summary.accessibilityIdentifier = "selectionCount"
        summary.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        cancel.setTitle("Cancel", for: .normal)
        cancel.accessibilityIdentifier = "selectCancel"
        cancel.addAction(UIAction { [weak self] _ in self?.onCancel?() }, for: .touchUpInside)
        all.setTitle("All", for: .normal)
        all.accessibilityIdentifier = "selectAll"
        all.addAction(UIAction { [weak self] _ in self?.onAll?() }, for: .touchUpInside)
        var copyConfig = UIButton.Configuration.plain()
        copyConfig.image = UIImage(systemName: "doc.on.doc")
        copyConfig.title = "Copy"
        copyConfig.imagePadding = 4
        copy.configuration = copyConfig
        copy.accessibilityIdentifier = "selectCopy"
        copy.addAction(UIAction { [weak self] _ in self?.onCopy?() }, for: .touchUpInside)
        var quoteConfig = UIButton.Configuration.plain()
        quoteConfig.image = UIImage(systemName: "text.quote")
        quoteConfig.title = "Quote"
        quoteConfig.imagePadding = 4
        quote.configuration = quoteConfig
        quote.accessibilityIdentifier = "selectQuote"
        quote.addAction(UIAction { [weak self] _ in self?.onQuote?() }, for: .touchUpInside)
        for b in [cancel, all, copy, quote] {
            b.setContentHuggingPriority(.required, for: .horizontal)
            b.setContentCompressionResistancePriority(.required, for: .horizontal)
            b.heightAnchor.constraint(greaterThanOrEqualToConstant: 44).isActive = true
        }
        [cancel, summary, all, copy, quote].forEach(addArrangedSubview)
    }

    required init(coder: NSCoder) { fatalError() }

    func update(count: Int) {
        summary.text = count == 0 ? "Select messages" : "\(count) selected"
        copy.isEnabled = count > 0
        quote.isEnabled = count > 0
    }
}
