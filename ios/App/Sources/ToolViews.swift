import UIKit

// MARK: what a row says as text

extension Row {
    var isHistoryTiming: Bool { role == "timing" || role == "jobTiming" }

    var workTiming: WorkTiming? {
        WorkTiming(started: tool?.status == .running || role == "job" ? startedMs : nil, duration: durationMs)
    }

    /// What a row reads as when copied or quoted: the call and its output for a tool, the text for the rest.
    var plainText: String {
        guard let run = tool else {
            if isHistoryTiming, let time = workTiming?.display(at: Date(), estimated: false) { return "\(text) · \(time.short)" }
            return text
        }
        var parts = [run.name == "bash" && !run.input.isEmpty ? "$ \(run.input)" : text]
        if run.name != "bash", !run.input.isEmpty, run.input != run.title { parts.append(run.input) }
        if !run.output.isEmpty { parts.append(run.output) }
        return parts.joined(separator: "\n\n")
    }

    /// The pieces of text a row shows, in order, for find.
    var segments: [String] {
        if let run = tool {
            return [run.shownLabel, ToolCell.subject(run), run.facts,
                    run.detail ? ToolCell.shownInput(run) : "", run.detail ? run.output : ""]
        }
        if role == "assistant" { return Markdown.segments(text) }
        return [text]
    }
}

// MARK: tool row

/// A compact outline row with selectable detail beneath it.
final class ToolCell: UITableViewCell, UITextViewDelegate, UIContextMenuInteractionDelegate {
    static let reuse = "ToolCell"
    static let previewLines = 80

    var onToggle: (() -> Void)?
    var onShowAll: (() -> Void)?
    var onQuote: ((String) -> Void)?
    var onCopy: ((String) -> Void)?
    var onSelect: (() -> Void)?
    /// Set while the call's terminal is open on the agent.
    var onTerminal: (() -> Void)?
    /// Set when the call's file can be fetched for Quick Look.
    var filePreview: (name: String, open: () -> Void)? {
        didSet { updateActions() }
    }
    var onPreviewOutput: (() -> Void)? {
        didSet { updateActions() }
    }
    /// Set on a task call whose subagent is still listed. With no detail to unfold, the header opens the transcript.
    var onSubagentTranscript: (() -> Void)? {
        didSet {
            transcriptButton.isHidden = !expanded || onSubagentTranscript == nil
            if let run, !run.detail {
                let opens = onSubagentTranscript != nil
                chevron.image = opens ? UIImage(systemName: "chevron.forward") : nil
                header.accessibilityTraits = opens ? .button : .staticText
                header.accessibilityHint = opens ? "Opens the subagent transcript" : nil
            }
            updateActions()
        }
    }

    private(set) var run: ToolRun?
    private var expanded = false
    private let header = UIControl()
    private let statusIcon = UIImageView()
    private let titleLabel = UILabel.themed()
    private let metaLabel = UILabel.themed()
    private let elapsed = ElapsedLabel()

    private let chevron = UIImageView()
    private let body = UIStackView()
    private let detail = UIStackView()
    private var leadingEdge: NSLayoutConstraint!
    private let inputCaption = UILabel.themed()
    private let inputText = UITextView.themed()
    private let outputCaption = UILabel.themed()
    private let outputText = ToolTextView()
    var currentMatchRect: CGRect {
        FindMark.rect(in: inputText, relativeTo: self) ?? FindMark.rect(in: outputText, relativeTo: self)
            ?? header.convert(header.bounds, to: self)
    }
    private let moreButton = UIButton(type: .system)
    private let copyButton = UIButton(type: .system)
    private let transcriptButton = UIButton(type: .system)
    private let empty = UILabel.themed()
    private let progress = UIActivityIndicatorView(style: .medium)

    override init(style: UITableViewCell.CellStyle, reuseIdentifier: String?) {
        super.init(style: style, reuseIdentifier: reuseIdentifier)
        // Multiple selection draws its check only for a style that selects; the backgrounds stay clear.
        selectionStyle = .default
        selectedBackgroundView = UIView()
        multipleSelectionBackgroundView = UIView()
        backgroundColor = .clear

        statusIcon.contentMode = .scaleAspectFit
        statusIcon.preferredSymbolConfiguration = UIImage.SymbolConfiguration(textStyle: .subheadline)
        statusIcon.setContentHuggingPriority(.required, for: .horizontal)
        titleLabel.numberOfLines = 2
        titleLabel.lineBreakMode = .byTruncatingTail
        metaLabel.textColor = .themeSecondaryLabel
        metaLabel.setContentHuggingPriority(.required, for: .horizontal)
        metaLabel.numberOfLines = 2
        metaLabel.textAlignment = .natural
        metaLabel.lineBreakMode = .byTruncatingTail
        metaLabel.setContentCompressionResistancePriority(.defaultHigh, for: .horizontal)
        chevron.tintColor = .themeSecondaryLabel
        chevron.contentMode = .scaleAspectFit
        chevron.preferredSymbolConfiguration = UIImage.SymbolConfiguration(textStyle: .caption1, scale: .small)
        chevron.setContentHuggingPriority(.required, for: .horizontal)

        let row = UIStackView(arrangedSubviews: [chevron, statusIcon, titleLabel, metaLabel, UIView()])
        row.spacing = 8
        row.alignment = .center
        row.isUserInteractionEnabled = false
        row.translatesAutoresizingMaskIntoConstraints = false
        header.addSubview(row)
        NSLayoutConstraint.activate([
            row.centerYAnchor.constraint(equalTo: header.centerYAnchor),
            row.topAnchor.constraint(greaterThanOrEqualTo: header.topAnchor, constant: 6),
            row.bottomAnchor.constraint(lessThanOrEqualTo: header.bottomAnchor, constant: -6),
            row.leadingAnchor.constraint(equalTo: header.leadingAnchor, constant: 8),
            row.trailingAnchor.constraint(equalTo: header.trailingAnchor, constant: -8),
            chevron.widthAnchor.constraint(equalToConstant: 14),
            statusIcon.widthAnchor.constraint(equalToConstant: 20),
            metaLabel.widthAnchor.constraint(lessThanOrEqualTo: header.widthAnchor, multiplier: 0.4),
            header.heightAnchor.constraint(greaterThanOrEqualToConstant: 48),
        ])
        header.isAccessibilityElement = true
        header.accessibilityTraits = .button
        header.accessibilityIdentifier = "toolHeader"
        header.addAction(UIAction { [weak self] _ in
            guard let self else { return }
            if run?.detail == false, let open = onSubagentTranscript { open() } else { onToggle?() }
        }, for: .touchUpInside)
        header.addInteraction(UIContextMenuInteraction(delegate: self))

        for caption in [inputCaption, outputCaption] {
            caption.font = MobileStyle.font(15, weight: .semibold)
            caption.adjustsFontForContentSizeCategory = true
            caption.textColor = .themeSecondaryLabel
            caption.isAccessibilityElement = false
        }
        inputCaption.text = "INPUT"
        outputCaption.text = "OUTPUT"
        for (view, id) in [(inputText, "toolInput"), (outputText as UITextView, "toolOutput")] {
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
        progress.accessibilityLabel = "Loading tool output"
        empty.text = "No output"
        empty.font = MobileStyle.summary
        empty.adjustsFontForContentSizeCategory = true
        empty.textColor = .themeSecondaryLabel
        let actionText = UIConfigurationTextAttributesTransformer { attrs in
            var attrs = attrs
            attrs.font = MobileStyle.summary
            return attrs
        }
        var more = UIButton.Configuration.plain()
        more.contentInsets = .zero
        more.baseForegroundColor = .themeLabel
        more.titleTextAttributesTransformer = actionText
        moreButton.configuration = more
        moreButton.contentHorizontalAlignment = .leading
        moreButton.accessibilityIdentifier = "toolShowAll"
        moreButton.addAction(UIAction { [weak self] _ in self?.onShowAll?() }, for: .touchUpInside)
        var copy = UIButton.Configuration.plain()
        copy.contentInsets = .zero
        copy.image = UIImage(systemName: "doc.on.doc")
        copy.title = "Copy"
        copy.imagePadding = 6
        copy.baseForegroundColor = .themeSecondaryLabel
        copy.titleTextAttributesTransformer = actionText
        copyButton.configuration = copy
        copyButton.contentHorizontalAlignment = .leading
        copyButton.accessibilityIdentifier = "toolCopy"
        copyButton.addAction(UIAction { [weak self] _ in
            guard let run = self?.run else { return }
            self?.onCopy?(run.output.isEmpty ? run.input : run.output)
        }, for: .touchUpInside)
        var transcript = copy
        transcript.image = UIImage(systemName: "text.alignleft")
        transcript.title = "Subagent transcript"
        transcriptButton.configuration = transcript
        transcriptButton.contentHorizontalAlignment = .leading
        transcriptButton.accessibilityIdentifier = "toolSubagentTranscript"
        transcriptButton.isHidden = true
        transcriptButton.addAction(UIAction { [weak self] _ in self?.onSubagentTranscript?() }, for: .touchUpInside)

        body.axis = .vertical
        body.spacing = 6
        body.isLayoutMarginsRelativeArrangement = true
        body.directionalLayoutMargins = NSDirectionalEdgeInsets(top: 10, leading: 12, bottom: 4, trailing: 12)
        body.backgroundColor = .themeFill
        body.layer.cornerRadius = 8
        body.layer.cornerCurve = .continuous
        for view in [inputCaption, inputText, outputCaption, outputText, progress, empty, moreButton, transcriptButton, copyButton] {
            body.addArrangedSubview(view)
        }
        body.setCustomSpacing(10, after: inputText)
        for button in [moreButton, transcriptButton, copyButton] {
            let height = button.heightAnchor.constraint(greaterThanOrEqualToConstant: 48)
            height.priority = UILayoutPriority(999)
            height.isActive = true
        }

        detail.axis = .vertical
        detail.isLayoutMarginsRelativeArrangement = true
        detail.directionalLayoutMargins = NSDirectionalEdgeInsets(top: 2, leading: 20, bottom: 6, trailing: 8)
        detail.addArrangedSubview(body)
        elapsed.accessibilityIdentifier = "toolElapsed"
        let headerRow = ElapsedHeaderRow(header: header, elapsed: elapsed)
        let stack = UIStackView(arrangedSubviews: [headerRow, detail])

        stack.axis = .vertical
        stack.spacing = 0
        stack.translatesAutoresizingMaskIntoConstraints = false
        contentView.addSubview(stack)
        let reading = TranscriptLayout.readingColumn(in: contentView)
        titleLabel.setContentCompressionResistancePriority(UILayoutPriority(749), for: .horizontal)
        for view in [inputText, outputText, empty] {
            view.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
            view.setContentHuggingPriority(.defaultLow, for: .horizontal)
        }
        leadingEdge = stack.leadingAnchor.constraint(equalTo: reading.leadingAnchor, constant: TranscriptLayout.margin)
        NSLayoutConstraint.activate([
            leadingEdge,
            stack.trailingAnchor.constraint(equalTo: reading.trailingAnchor, constant: -TranscriptLayout.margin),
            stack.topAnchor.constraint(equalTo: contentView.topAnchor),
            stack.bottomAnchor.constraint(equalTo: contentView.bottomAnchor),
        ])
    }

    required init?(coder: NSCoder) { fatalError() }

    private static func hasCommand(_ run: ToolRun) -> Bool {
        run.name == "bash" && run.detail && !run.input.isEmpty
    }

    static func subject(_ run: ToolRun) -> String { hasCommand(run) ? "" : run.title }

    static func shownInput(_ run: ToolRun) -> String {
        !hasCommand(run) && run.input == run.title ? "" : run.input
    }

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
        moreButton.isEnabled = !editing
        transcriptButton.isEnabled = !editing
        copyButton.isEnabled = !editing
    }

    func configure(_ run: ToolRun, timing: WorkTiming?, clock: ElapsedClock,
                   expanded: Bool, all: Bool, find: FindHighlight?, indent: Int = 0) {
        let _metric = ScrollMetrics.begin("ToolCell.configure")
        defer { _metric.end() }
        self.run = run
        self.expanded = expanded
        let palette = DeviceAppearance.customPalette
        let textColor = palette?.text.color ?? .themeLabel
        let secondary = palette?.text.color ?? .themeSecondaryLabel
        elapsed.refreshFont()
        elapsed.textColor = secondary
        chevron.tintColor = secondary
        body.backgroundColor = palette?.surface.color ?? .themeFill
        for caption in [inputCaption, outputCaption] {
            caption.font = MobileStyle.font(15, weight: .semibold)
            caption.textColor = secondary
        }
        empty.font = MobileStyle.summary
        empty.textColor = secondary
        elapsed.configure(timing, clock: clock, label: "Elapsed time for \(run.shownLabel) \(run.title)")
        leadingEdge.constant = TranscriptLayout.margin + CGFloat(indent) * 14
        let severity = run.severity
        let symbol = switch run.status {
        case _ where severity == .error: "exclamationmark.circle"
        case .running: "circle.dotted"
        case .skipped: "minus.circle"
        default:
            switch run.activity {
            case "read": "doc.text"
            case "search": "magnifyingglass"
            case "change": run.name == "write" ? "doc.badge.plus" : "pencil"
            case "command": "terminal"
            case "delegate": "person.2"
            case "wait": "clock"
            default: "info.circle"
            }
        }
        let tint: UIColor = run.status == .running ? (palette?.accent.color ?? .tintColor) : secondary
        statusIcon.image = UIImage(systemName: symbol)
        statusIcon.tintColor = tint
        let state = run.facts
        metaLabel.isHidden = state.isEmpty
        chevron.image = run.detail ? UIImage(systemName: expanded ? "chevron.down" : "chevron.forward") : nil
        header.accessibilityTraits = run.detail ? .button : .staticText

        var counter = 0
        let current = find?.current
        let detailStyle = NSMutableParagraphStyle()
        detailStyle.lineSpacing = 2
        func marked(_ text: String, font: UIFont, color: UIColor, detail: Bool = false) -> NSAttributedString {
            let out = NSMutableAttributedString(string: text, attributes: [.font: font, .foregroundColor: color])
            if detail { out.addAttribute(.paragraphStyle, value: detailStyle, range: NSRange(location: 0, length: out.length)) }
            if let query = find?.query { FindMark.paint(out, query: query, counter: &counter, current: current) }
            return out
        }
        let command = Self.hasCommand(run)
        let labelFont = MobileStyle.summary
        let codeFont = MobileStyle.code
        let heading = NSMutableAttributedString(attributedString: marked(run.shownLabel, font: labelFont, color: textColor))
        if !run.title.isEmpty, !command || !expanded {
            heading.append(NSAttributedString(string: " ", attributes: [.font: labelFont]))
            if command {
                heading.append(NSAttributedString(string: run.title, attributes: [.font: codeFont, .foregroundColor: textColor]))
            } else {
                heading.append(marked(run.title, font: codeFont, color: textColor))
            }
        }
        titleLabel.attributedText = heading
        titleLabel.numberOfLines = expanded ? 0 : 2
        metaLabel.attributedText = marked(state, font: MobileStyle.secondary, color: palette?.text.color ?? tint)

        let input = Self.shownInput(run)
        let shown = Self.shownOutput(run.output, all: all)
        let hasOutput = !run.output.isEmpty
        inputCaption.isHidden = !expanded || input.isEmpty || command
        inputText.isHidden = !expanded || input.isEmpty
        if !inputText.isHidden { inputText.attributedText = marked(input, font: codeFont, color: textColor, detail: true) }
        outputCaption.isHidden = !expanded || !hasOutput || input.isEmpty || command
        outputText.isHidden = !expanded || !hasOutput
        let loading = expanded && run.deferred != nil
        if loading { progress.startAnimating() } else { progress.stopAnimating() }
        empty.isHidden = !expanded || hasOutput || run.status == .running || command || loading
        var lineFills: [(range: NSRange, color: UIColor)] = []
        if !outputText.isHidden {
            let prose = run.activity == "delegate" || run.activity == "wait" || severity == .error && !command
            let font = prose ? MobileStyle.summary : codeFont
            let diff = run.activity == "change" && run.status == .done
            let out = NSMutableAttributedString(string: shown.text, attributes: [
                .font: font, .foregroundColor: diff ? textColor : secondary, .paragraphStyle: detailStyle,
            ])
            if diff { lineFills = DiffText.paint(out) }
            if let query = find?.query { FindMark.paint(out, query: query, counter: &counter, current: current) }
            outputText.attributedText = out
            if run.name == "read", run.status == .done, let file = run.file {
                SyntaxHighlighter.highlight(outputText, range: NSRange(location: 0, length: out.length), source: .file(file))
            }
        }
        outputText.lineFills = lineFills
        filePreview = nil
        onPreviewOutput = nil
        onSubagentTranscript = nil
        moreButton.isHidden = !expanded || shown.hidden == 0
        moreButton.configuration?.title = "Show all \(Self.previewLines + shown.hidden) lines"
        copyButton.isHidden = !expanded || (!hasOutput && input.isEmpty)
        detail.isHidden = !expanded || (inputText.isHidden && outputText.isHidden && empty.isHidden && !loading)

        var label = "\(run.shownLabel), \(run.title)"
        if !state.isEmpty { label += ", \(state)" }
        header.accessibilityLabel = label
        header.accessibilityValue = run.detail ? (expanded ? "expanded" : "collapsed") : nil
        header.accessibilityHint = run.detail ? (expanded ? "Folds the output" : "Shows the input and output") : nil
    }

    /// The menu's preview items, offered to VoiceOver on the header too.
    private func previewActions() -> [(title: String, symbol: String, run: () -> Void)] {
        var actions: [(title: String, symbol: String, run: () -> Void)] = []
        if let filePreview { actions.append(("Quick Look \(filePreview.name)", "eye", filePreview.open)) }
        if let onPreviewOutput { actions.append(("Preview Output", "doc.text.magnifyingglass", onPreviewOutput)) }
        if let onSubagentTranscript { actions.append(("Subagent Transcript", "text.alignleft", onSubagentTranscript)) }
        return actions
    }

    private func updateActions() {
        header.accessibilityCustomActions = previewActions().map { action in
            UIAccessibilityCustomAction(name: action.title) { _ in
                action.run()
                return true
            }
        }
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
            var items: [UIMenuElement] = (self?.previewActions() ?? []).map { action in
                UIAction(title: action.title, image: UIImage(systemName: action.symbol)) { _ in action.run() }
            }
            if !run.input.isEmpty {
                items.append(UIAction(title: "Copy Input", image: UIImage(systemName: "doc.on.doc")) { _ in self?.onCopy?(run.input) })
            }
            if !run.output.isEmpty {
                items.append(UIAction(title: "Copy Output", image: UIImage(systemName: "doc.on.doc")) { _ in self?.onCopy?(run.output) })
            }
            if self?.onTerminal != nil {
                items.append(UIAction(title: "Open Terminal", image: UIImage(systemName: "terminal")) { _ in self?.onTerminal?() })
            }
            items.append(UIAction(title: "Select Messages", image: UIImage(systemName: "checkmark.circle")) { _ in self?.onSelect?() })
            return UIMenu(children: items)
        }
    }
}

// MARK: find bar

final class FindBar: UIStackView, UITextFieldDelegate {
    let field = UITextField()
    private let count = UILabel.themed()
    private let previous = UIButton(type: .system)
    private let nextMatch = UIButton(type: .system)
    private let done = UIButton(type: .system)
    var onQuery: ((String) -> Void)?
    var onStep: ((Int) -> Void)?
    var onClose: (() -> Void)?

    override init(frame: CGRect) {
        super.init(frame: frame)
        spacing = 2
        alignment = .center
        isLayoutMarginsRelativeArrangement = true
        directionalLayoutMargins = NSDirectionalEdgeInsets(top: 4, leading: 16, bottom: 4, trailing: 16)
        backgroundColor = .themeSurface
        tintColor = .themeLabel
        isHidden = true
        accessibilityIdentifier = "findBar"
        field.placeholder = "Find"
        field.accessibilityLabel = "Find in conversation"
        field.applyThemedBorder()
        field.font = MobileStyle.body
        field.adjustsFontForContentSizeCategory = true
        field.heightAnchor.constraint(greaterThanOrEqualToConstant: 48).isActive = true
        field.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        let fieldWidth = field.widthAnchor.constraint(greaterThanOrEqualToConstant: 96)
        fieldWidth.priority = UILayoutPriority(751)
        fieldWidth.isActive = true
        let lens = UIImageView(image: UIImage(systemName: "magnifyingglass"))
        lens.tintColor = .themeSecondaryLabel
        lens.contentMode = .center
        lens.frame.size = CGSize(width: 30, height: 24)
        field.leftView = lens
        field.leftViewMode = .always
        field.tintColor = .tintColor
        field.returnKeyType = .search
        field.clearButtonMode = .whileEditing
        field.autocorrectionType = .no
        field.autocapitalizationType = .none
        field.accessibilityIdentifier = "findField"
        field.delegate = self
        field.addAction(UIAction { [weak self] _ in self.map { $0.onQuery?($0.field.text ?? "") } }, for: .editingChanged)
        count.font = UIFontMetrics.default.scaledFont(for: .monospacedDigitSystemFont(ofSize: 15, weight: .regular))
        count.adjustsFontForContentSizeCategory = true
        count.textColor = .themeSecondaryLabel
        count.accessibilityIdentifier = "findCount"
        count.setContentHuggingPriority(.required, for: .horizontal)
        count.setContentCompressionResistancePriority(.defaultHigh, for: .horizontal)
        count.adjustsFontSizeToFitWidth = true
        count.minimumScaleFactor = 0.8
        previous.setImage(UIImage(systemName: "chevron.up"), for: .normal)
        previous.accessibilityLabel = "Previous match"
        previous.accessibilityIdentifier = "findPrev"
        previous.addAction(UIAction { [weak self] _ in self?.onStep?(-1) }, for: .touchUpInside)
        nextMatch.setImage(UIImage(systemName: "chevron.down"), for: .normal)
        nextMatch.accessibilityLabel = "Next match"
        nextMatch.accessibilityIdentifier = "findNext"
        nextMatch.addAction(UIAction { [weak self] _ in self?.onStep?(1) }, for: .touchUpInside)
        done.setImage(UIImage(systemName: "xmark"), for: .normal)
        done.accessibilityLabel = "Done"
        done.accessibilityIdentifier = "findClose"
        done.addAction(UIAction { [weak self] _ in self?.onClose?() }, for: .touchUpInside)
        for b in [previous, nextMatch, done] {
            b.setContentHuggingPriority(.required, for: .horizontal)
            b.setContentCompressionResistancePriority(.required, for: .horizontal)
            b.widthAnchor.constraint(greaterThanOrEqualToConstant: 48).isActive = true
            b.heightAnchor.constraint(greaterThanOrEqualToConstant: 48).isActive = true
        }
        [field, count, previous, nextMatch, done].forEach(addArrangedSubview)
        count.widthAnchor.constraint(lessThanOrEqualTo: widthAnchor, multiplier: 0.26).isActive = true
    }

    required init(coder: NSCoder) { fatalError() }

    func show(_ visible: Bool) {
        isHidden = !visible
        if visible { field.becomeFirstResponder() } else { field.resignFirstResponder() }
    }

    func update(current: Int?, total: Int, query: String) {
        count.isHidden = query.isEmpty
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
    private let summary = UILabel.themed()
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
        directionalLayoutMargins = NSDirectionalEdgeInsets(top: 4, leading: 16, bottom: 4, trailing: 16)
        backgroundColor = .themeSurface
        tintColor = .themeLabel
        isHidden = true
        accessibilityIdentifier = "selectionBar"
        summary.font = MobileStyle.summary
        summary.adjustsFontForContentSizeCategory = true
        summary.textColor = .themeSecondaryLabel
        summary.numberOfLines = 0
        summary.accessibilityIdentifier = "selectionCount"
        summary.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        cancel.setImage(UIImage(systemName: "xmark"), for: .normal)
        cancel.accessibilityLabel = "Cancel"
        cancel.accessibilityIdentifier = "selectCancel"
        cancel.addAction(UIAction { [weak self] _ in self?.onCancel?() }, for: .touchUpInside)
        all.setImage(UIImage(systemName: "checkmark.circle"), for: .normal)
        all.accessibilityLabel = "Select all"
        all.accessibilityIdentifier = "selectAll"
        all.addAction(UIAction { [weak self] _ in self?.onAll?() }, for: .touchUpInside)
        copy.setImage(UIImage(systemName: "doc.on.doc"), for: .normal)
        copy.accessibilityLabel = "Copy"
        copy.accessibilityIdentifier = "selectCopy"
        copy.addAction(UIAction { [weak self] _ in self?.onCopy?() }, for: .touchUpInside)
        quote.setImage(UIImage(systemName: "text.quote"), for: .normal)
        quote.accessibilityLabel = "Quote"
        quote.accessibilityIdentifier = "selectQuote"
        quote.addAction(UIAction { [weak self] _ in self?.onQuote?() }, for: .touchUpInside)
        for b in [cancel, all, copy, quote] {
            b.setContentHuggingPriority(.required, for: .horizontal)
            b.setContentCompressionResistancePriority(.required, for: .horizontal)
            b.widthAnchor.constraint(greaterThanOrEqualToConstant: 48).isActive = true
            b.heightAnchor.constraint(greaterThanOrEqualToConstant: 48).isActive = true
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
