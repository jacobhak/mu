import UIKit

// MARK: transcript

/// The fold control of a message that heads or hides other rows: a turn's prompt, or a thought.
struct Disclosure: Equatable {
    var title: String
    var open: Bool
    var identifier: String
    var severity: Severity = .ok
}

final class TranscriptCell: UITableViewCell, UITextViewDelegate {
    static let reuse = "TranscriptCell"
    var onQuote: ((String) -> Void)?
    var onSelect: (() -> Void)?
    var onToggle: (() -> Void)?

    private let column = UIStackView()
    private let foldButton = UIButton(type: .system)
    private let roleLabel = UILabel()
    private let bubble = UIView()
    private let body = UITextView()
    var currentMatchRect: CGRect? { FindMark.rect(in: body, relativeTo: self) }
    private var leading: NSLayoutConstraint!
    private var trailing: NSLayoutConstraint!
    private var stackLeading: NSLayoutConstraint!
    private var stackTrailing: NSLayoutConstraint!
    private var stackTop: NSLayoutConstraint!
    private var stackBottom: NSLayoutConstraint!
    private var centered: NSLayoutConstraint!

    override init(style: UITableViewCell.CellStyle, reuseIdentifier: String?) {
        super.init(style: style, reuseIdentifier: reuseIdentifier)
        // Multiple selection draws its check only for a style that selects; the backgrounds stay clear.
        selectionStyle = .default
        selectedBackgroundView = UIView()
        multipleSelectionBackgroundView = UIView()
        backgroundColor = .clear
        roleLabel.font = UIFontMetrics(forTextStyle: .caption1).scaledFont(
            for: .systemFont(ofSize: 12, weight: .semibold))
        roleLabel.adjustsFontForContentSizeCategory = true
        roleLabel.textColor = .secondaryLabel
        roleLabel.isAccessibilityElement = false
        body.isEditable = false
        body.isSelectable = true
        body.isScrollEnabled = false
        body.backgroundColor = .clear
        body.textContainerInset = .zero
        body.textContainer.lineFragmentPadding = 0
        body.adjustsFontForContentSizeCategory = true
        body.dataDetectorTypes = .link
        body.delegate = self
        foldButton.contentHorizontalAlignment = .leading
        foldButton.addAction(UIAction { [weak self] _ in self?.onToggle?() }, for: .touchUpInside)
        let stack = column
        stack.addArrangedSubview(roleLabel)
        stack.addArrangedSubview(body)
        stack.axis = .vertical
        stack.spacing = 3
        stack.translatesAutoresizingMaskIntoConstraints = false
        bubble.layer.cornerCurve = .continuous
        bubble.translatesAutoresizingMaskIntoConstraints = false
        bubble.addSubview(stack)
        contentView.addSubview(bubble)
        leading = bubble.leadingAnchor.constraint(equalTo: contentView.leadingAnchor, constant: 16)
        trailing = bubble.trailingAnchor.constraint(equalTo: contentView.trailingAnchor, constant: -16)
        // The side that does not anchor the bubble gives way, so a wide pane keeps a readable column.
        leading.priority = UILayoutPriority(999)
        trailing.priority = UILayoutPriority(750)
        centered = bubble.centerXAnchor.constraint(equalTo: contentView.centerXAnchor)
        stackTop = stack.topAnchor.constraint(equalTo: bubble.topAnchor, constant: 10)
        stackBottom = stack.bottomAnchor.constraint(equalTo: bubble.bottomAnchor, constant: -10)
        stackLeading = stack.leadingAnchor.constraint(equalTo: bubble.leadingAnchor, constant: 14)
        stackTrailing = stack.trailingAnchor.constraint(equalTo: bubble.trailingAnchor, constant: -14)
        NSLayoutConstraint.activate([
            leading, trailing,
            bubble.widthAnchor.constraint(lessThanOrEqualToConstant: 680),
            bubble.topAnchor.constraint(equalTo: contentView.topAnchor, constant: 5),
            bubble.bottomAnchor.constraint(equalTo: contentView.bottomAnchor, constant: -5),
            stackTop, stackBottom, stackLeading, stackTrailing,
        ])
    }

    required init?(coder: NSCoder) { fatalError() }

    static func label(for role: String) -> String? {
        switch role {
        case "user": return nil
        case "assistant": return "Assistant"
        case "tool": return "Tool"
        case "error": return "Error"
        case "notice", "woken", "job": return nil
        default: return role.capitalized
        }
    }

    override func setEditing(_ editing: Bool, animated: Bool) {
        super.setEditing(editing, animated: animated)
        body.isUserInteractionEnabled = !editing
        foldButton.isUserInteractionEnabled = !editing
    }

    func configure(_ row: Row, find: FindHighlight? = nil, disclosure: Disclosure? = nil, indent: Int = 0) {
        let name = Self.label(for: row.role)
        roleLabel.text = name
        roleLabel.isHidden = name == nil || (disclosure != nil && row.role == "thinking")
        roleLabel.textColor = row.role == "error" ? .systemRed : .secondaryLabel
        var fill = UIColor.clear
        var color = UIColor.label
        var mono = false
        var small = false
        var pad = UIEdgeInsets(top: 0, left: 0, bottom: 0, right: 0)
        var corners: CACornerMask = [.layerMinXMinYCorner, .layerMaxXMinYCorner, .layerMinXMaxYCorner, .layerMaxXMaxYCorner]
        var radius: CGFloat = 16
        leading.constant = 16 + CGFloat(indent) * 14
        trailing.constant = -16
        leading.priority = UILayoutPriority(999)
        trailing.priority = UILayoutPriority(750)
        centered.isActive = false
        body.textAlignment = .natural
        body.linkTextAttributes = [.foregroundColor: UIColor.tintColor]
        switch row.role {
        case "user":
            fill = .tintColor
            color = .white
            pad = UIEdgeInsets(top: 10, left: 14, bottom: 10, right: 14)
            leading.constant = 56
            leading.priority = UILayoutPriority(750)
            trailing.priority = UILayoutPriority(999)
            corners.remove(.layerMaxXMaxYCorner)
            radius = 20
            body.linkTextAttributes = [.foregroundColor: UIColor.white, .underlineStyle: NSUnderlineStyle.single.rawValue]
        case "tool", "job":
            fill = .tertiarySystemFill
            color = .secondaryLabel
            mono = true
            radius = 10
            pad = UIEdgeInsets(top: 8, left: 12, bottom: 8, right: 12)
        case "thinking":
            color = .secondaryLabel
        case "notice", "woken":
            color = .secondaryLabel
            small = true
            body.textAlignment = .center
            leading.constant = 32
            trailing.constant = -32
        case "error":
            fill = UIColor.systemRed.withAlphaComponent(0.14)
            radius = 12
            pad = UIEdgeInsets(top: 10, left: 14, bottom: 10, right: 14)
        default:
            break
        }
        stackTop.constant = pad.top
        stackBottom.constant = -pad.bottom
        stackLeading.constant = pad.left
        stackTrailing.constant = -pad.right
        bubble.layer.cornerRadius = radius
        bubble.layer.maskedCorners = corners
        bubble.backgroundColor = fill
        centered.isActive = row.role == "notice" || row.role == "woken"
        body.accessibilityLabel = row.role == "user" ? "You" : name
        let text = row.role == "assistant"
            ? NSMutableAttributedString(attributedString: Markdown.render(row.text, color: color))
            : NSMutableAttributedString(attributedString: Self.styled(row.text, color: color, mono: mono, small: small))
        if row.role == "thinking" { Self.italicize(text) }
        if let find {
            var counter = 0
            FindMark.paint(text, query: find.query, counter: &counter, current: find.current)
        }
        body.attributedText = text
        column.removeArrangedSubview(foldButton)
        foldButton.removeFromSuperview()
        if let disclosure {
            var config = UIButton.Configuration.plain()
            config.title = disclosure.title
            config.image = UIImage(systemName: disclosure.open ? "chevron.up" : "chevron.down")
            config.imagePadding = 6
            config.contentInsets = .zero
            config.baseForegroundColor = switch disclosure.severity {
            case .error: .systemRed
            case .warn: .systemOrange
            case .ok: row.role == "user" ? .white : .secondaryLabel
            }
            config.titleTextAttributesTransformer = UIConfigurationTextAttributesTransformer { attrs in
                var attrs = attrs
                attrs.font = UIFontMetrics(forTextStyle: .caption1).scaledFont(for: .systemFont(ofSize: 12, weight: .semibold))
                return attrs
            }
            foldButton.configuration = config
            foldButton.accessibilityIdentifier = disclosure.identifier
            foldButton.accessibilityLabel = disclosure.title
            foldButton.accessibilityValue = disclosure.open ? "expanded" : "collapsed"
            column.insertArrangedSubview(foldButton, at: row.role == "user" ? column.arrangedSubviews.count : 1)
        }
        body.isHidden = disclosure.map { row.role == "thinking" && !$0.open } ?? false
    }

    private static func italicize(_ text: NSMutableAttributedString) {
        text.enumerateAttribute(.font, in: NSRange(location: 0, length: text.length)) { value, range, _ in
            guard let font = value as? UIFont,
                  let descriptor = font.fontDescriptor.withSymbolicTraits(.traitItalic) else { return }
            text.addAttribute(.font, value: UIFont(descriptor: descriptor, size: font.pointSize), range: range)
        }
    }

    static func styled(_ text: String, color: UIColor, mono: Bool, small: Bool = false) -> NSAttributedString {
        let base = UIFont.preferredFont(forTextStyle: small ? .footnote : .body)
        let code = UIFontMetrics(forTextStyle: .callout).scaledFont(
            for: .monospacedSystemFont(ofSize: 14, weight: .regular))
        let style = NSMutableParagraphStyle()
        style.lineSpacing = small || mono ? 1 : 3
        style.alignment = small ? .center : .natural
        let out = NSMutableAttributedString()
        for (i, part) in text.components(separatedBy: "```").enumerated() {
            if i % 2 == 1 {
                var block = Substring(part)
                if let nl = block.firstIndex(of: "\n"), block[..<nl].count <= 20, !block[..<nl].contains(" ") {
                    block = block[block.index(after: nl)...]
                }
                out.append(NSAttributedString(string: String(block), attributes: [
                    .font: mono ? UIFontMetrics(forTextStyle: .footnote).scaledFont(
                        for: .monospacedSystemFont(ofSize: 13, weight: .regular)) : code,
                    .foregroundColor: color,
                    .backgroundColor: UIColor.tertiarySystemFill,
                    .paragraphStyle: style,
                ]))
            } else {
                out.append(NSAttributedString(string: part, attributes: [
                    .font: mono ? UIFontMetrics(forTextStyle: .footnote).scaledFont(
                        for: .monospacedSystemFont(ofSize: 13, weight: .regular)) : base,
                    .foregroundColor: color,
                    .paragraphStyle: style,
                ]))
            }
        }
        return out
    }

    func textView(
        _ textView: UITextView, editMenuForTextIn range: NSRange, suggestedActions: [UIMenuElement]
    ) -> UIMenu? {
        guard range.length > 0 else { return nil }
        let selected = (textView.text as NSString).substring(with: range)
        let quote = UIAction(title: "Quote", image: UIImage(systemName: "text.quote")) { [weak self] _ in
            self?.onQuote?(selected)
        }
        let select = UIAction(title: "Select Messages", image: UIImage(systemName: "checkmark.circle")) { [weak self] _ in
            self?.onSelect?()
        }
        return UIMenu(children: suggestedActions + [quote, select])
    }
}

/// The heading of a work group, an exploration or a run of one job's calls: what it holds and how it went.
final class GroupCell: UITableViewCell, UIContextMenuInteractionDelegate {
    static let reuse = "GroupCell"
    var onToggle: (() -> Void)?
    var onSelect: (() -> Void)?

    private let card = UIView()
    private let header = UIControl()
    private let icon = UIImageView()
    private let titleLabel = UILabel()
    private let metaLabel = UILabel()
    private let chevron = UIImageView()
    private var leadingEdge: NSLayoutConstraint!

    override init(style: UITableViewCell.CellStyle, reuseIdentifier: String?) {
        super.init(style: style, reuseIdentifier: reuseIdentifier)
        selectionStyle = .default
        selectedBackgroundView = UIView()
        multipleSelectionBackgroundView = UIView()
        backgroundColor = .clear
        card.backgroundColor = .quaternarySystemFill
        card.layer.cornerRadius = 12
        card.layer.cornerCurve = .continuous
        card.translatesAutoresizingMaskIntoConstraints = false
        icon.contentMode = .scaleAspectFit
        icon.setContentHuggingPriority(.required, for: .horizontal)
        titleLabel.font = UIFontMetrics(forTextStyle: .subheadline).scaledFont(for: .systemFont(ofSize: 14, weight: .semibold))
        titleLabel.adjustsFontForContentSizeCategory = true
        titleLabel.numberOfLines = 2
        titleLabel.lineBreakMode = .byTruncatingTail
        titleLabel.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        metaLabel.font = .preferredFont(forTextStyle: .caption2)
        metaLabel.adjustsFontForContentSizeCategory = true
        metaLabel.numberOfLines = 2
        metaLabel.textAlignment = .right
        metaLabel.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        chevron.tintColor = .tertiaryLabel
        chevron.contentMode = .scaleAspectFit
        chevron.setContentHuggingPriority(.required, for: .horizontal)
        let row = UIStackView(arrangedSubviews: [icon, titleLabel, metaLabel, chevron])
        row.spacing = 8
        row.alignment = .center
        row.isUserInteractionEnabled = false
        row.translatesAutoresizingMaskIntoConstraints = false
        header.addSubview(row)
        header.translatesAutoresizingMaskIntoConstraints = false
        card.addSubview(header)
        contentView.addSubview(card)
        header.isAccessibilityElement = true
        header.accessibilityTraits = .button
        header.accessibilityIdentifier = "groupHeader"
        header.addAction(UIAction { [weak self] _ in self?.onToggle?() }, for: .touchUpInside)
        header.addInteraction(UIContextMenuInteraction(delegate: self))
        let fill = card.widthAnchor.constraint(equalTo: contentView.widthAnchor, constant: -32)
        fill.priority = UILayoutPriority(750)
        leadingEdge = card.leadingAnchor.constraint(equalTo: contentView.leadingAnchor, constant: 16)
        NSLayoutConstraint.activate([
            leadingEdge,
            card.trailingAnchor.constraint(lessThanOrEqualTo: contentView.trailingAnchor, constant: -16),
            fill,
            card.widthAnchor.constraint(lessThanOrEqualToConstant: 680),
            card.topAnchor.constraint(equalTo: contentView.topAnchor, constant: 4),
            card.bottomAnchor.constraint(equalTo: contentView.bottomAnchor, constant: -4),
            header.topAnchor.constraint(equalTo: card.topAnchor),
            header.bottomAnchor.constraint(equalTo: card.bottomAnchor),
            header.leadingAnchor.constraint(equalTo: card.leadingAnchor, constant: 12),
            header.trailingAnchor.constraint(equalTo: card.trailingAnchor, constant: -12),
            row.topAnchor.constraint(equalTo: header.topAnchor, constant: 10),
            row.bottomAnchor.constraint(equalTo: header.bottomAnchor, constant: -10),
            row.leadingAnchor.constraint(equalTo: header.leadingAnchor),
            row.trailingAnchor.constraint(equalTo: header.trailingAnchor),
            icon.widthAnchor.constraint(equalToConstant: 20),
            header.heightAnchor.constraint(greaterThanOrEqualToConstant: 44),
        ])
    }

    required init?(coder: NSCoder) { fatalError() }

    override func setEditing(_ editing: Bool, animated: Bool) {
        super.setEditing(editing, animated: animated)
        header.isUserInteractionEnabled = !editing
    }

    func configure(_ heading: Heading, open: Bool, indent: Int) {
        leadingEdge.constant = 16 + CGFloat(indent) * 14
        let symbol = switch heading.kind {
        case .explore: "magnifyingglass"
        case .job: "person.2"
        default: "list.bullet"
        }
        let tint: UIColor = switch heading.severity {
        case .error: .systemRed
        case .warn: .systemOrange
        case .ok: heading.running ? .tintColor : .secondaryLabel
        }
        icon.image = UIImage(systemName: heading.running && heading.severity == .ok ? "circle.dotted" : symbol)
        icon.tintColor = tint
        titleLabel.text = [heading.label, heading.subject].filter { !$0.isEmpty }.joined(separator: " ")
        metaLabel.text = heading.facts
        metaLabel.isHidden = heading.facts.isEmpty
        metaLabel.textColor = tint
        card.layer.borderWidth = heading.severity == .error ? 1 : 0
        card.layer.borderColor = UIColor.systemRed.withAlphaComponent(0.5).cgColor
        chevron.image = UIImage(systemName: open ? "chevron.up" : "chevron.down")
        header.accessibilityLabel = heading.summary
        header.accessibilityValue = open ? "expanded" : "collapsed"
        header.accessibilityHint = open ? "Folds the group" : "Shows what it holds"
    }

    func contextMenuInteraction(
        _ interaction: UIContextMenuInteraction, configurationForMenuAtLocation location: CGPoint
    ) -> UIContextMenuConfiguration? {
        UIContextMenuConfiguration(identifier: nil, previewProvider: nil) { [weak self] _ in
            UIMenu(children: [
                UIAction(title: "Select Messages", image: UIImage(systemName: "checkmark.circle")) { _ in self?.onSelect?() },
            ])
        }
    }
}

// MARK: composer

final class ComposerTextView: UITextView {
    var onSend: (() -> Void)?
    var onContentChange: (() -> Void)?
    var onHistory: ((Int) -> Void)?
    var onPasteImages: (([UIImage]) -> Void)?
    var canHistoryDown: () -> Bool = { false }
    /// Slash suggestions are on screen: Tab completes, the arrows move the highlight, and Return still sends.
    var suggestionsVisible: () -> Bool = { false }
    var onSuggestionTab: (() -> Void)?
    var onSuggestionStep: ((Int) -> Void)?

    private let placeholderLabel = UILabel()
    private var lastWidth: CGFloat = 0

    override var text: String! {
        didSet {
            refresh()
            onContentChange?()
        }
    }

    init() {
        super.init(frame: .zero, textContainer: nil)
        font = .preferredFont(forTextStyle: .body)
        adjustsFontForContentSizeCategory = true
        layer.cornerRadius = 22
        layer.cornerCurve = .continuous
        backgroundColor = .secondarySystemBackground
        textContainerInset = UIEdgeInsets(top: 11, left: 12, bottom: 11, right: 12)
        returnKeyType = .default
        placeholderLabel.text = "Message"
        placeholderLabel.font = .preferredFont(forTextStyle: .body)
        placeholderLabel.adjustsFontForContentSizeCategory = true
        placeholderLabel.textColor = .placeholderText
        placeholderLabel.translatesAutoresizingMaskIntoConstraints = false
        placeholderLabel.isUserInteractionEnabled = false
        addSubview(placeholderLabel)
        NSLayoutConstraint.activate([
            placeholderLabel.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 17),
            placeholderLabel.topAnchor.constraint(equalTo: topAnchor, constant: textContainerInset.top),
        ])
    }

    required init?(coder: NSCoder) { fatalError() }

    func refresh() {
        placeholderLabel.isHidden = !(text ?? "").isEmpty
        let maxHeight = (font?.lineHeight ?? 20) * 6 + textContainerInset.top + textContainerInset.bottom
        let width = bounds.width > 0 ? bounds.width : 200
        isScrollEnabled = sizeThatFits(CGSize(width: width, height: .greatestFiniteMagnitude)).height > maxHeight
        invalidateIntrinsicContentSize()
    }

    override var intrinsicContentSize: CGSize {
        let maxHeight = (font?.lineHeight ?? 20) * 6 + textContainerInset.top + textContainerInset.bottom
        let width = bounds.width > 0 ? bounds.width : 200
        let h = sizeThatFits(CGSize(width: width, height: .greatestFiniteMagnitude)).height
        return CGSize(width: UIView.noIntrinsicMetric, height: min(max(h, 44), maxHeight))
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        if bounds.width != lastWidth {
            lastWidth = bounds.width
            refresh()
        }
    }

    override func pressesBegan(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
        guard markedTextRange == nil, let key = presses.first?.key else {
            super.pressesBegan(presses, with: event)
            return
        }
        let mods = key.modifierFlags.intersection([.shift, .command, .alternate, .control])
        let atStart = selectedRange.location == 0 && selectedRange.length == 0
        let atEnd = selectedRange.location == (text as NSString).length && selectedRange.length == 0
        switch key.keyCode {
        case .keyboardTab where mods.isEmpty && suggestionsVisible():
            onSuggestionTab?()
            return
        case .keyboardUpArrow where mods.isEmpty && suggestionsVisible():
            onSuggestionStep?(-1)
            return
        case .keyboardDownArrow where mods.isEmpty && suggestionsVisible():
            onSuggestionStep?(1)
            return
        case .keyboardReturnOrEnter, .keypadEnter:
            if mods.isEmpty { onSend?(); return }
        case .keyboardUpArrow where mods.isEmpty && atStart:
            onHistory?(-1)
            return
        case .keyboardDownArrow where mods.isEmpty && atEnd && canHistoryDown():
            onHistory?(1)
            return
        default:
            break
        }
        super.pressesBegan(presses, with: event)
    }

    override func canPerformAction(_ action: Selector, withSender sender: Any?) -> Bool {
        if action == #selector(paste(_:)), UIPasteboard.general.hasImages { return true }
        return super.canPerformAction(action, withSender: sender)
    }

    override func paste(_ sender: Any?) {
        if UIPasteboard.general.hasImages, let images = UIPasteboard.general.images, !images.isEmpty {
            onPasteImages?(images)
            if !UIPasteboard.general.hasStrings { return }
        }
        super.paste(sender)
    }
}

struct Attachment {
    let thumbnail: UIImage
    let data: Data

    // Longest edge is capped so a camera photo stays well under the wire's line limit.
    static func make(_ image: UIImage, maxEdge: CGFloat = 1600) -> Attachment? {
        let size = image.size
        let scale = min(1, maxEdge / max(size.width, size.height, 1))
        let target = CGSize(width: size.width * scale, height: size.height * scale)
        let format = UIGraphicsImageRendererFormat.default()
        format.scale = 1
        let scaled = UIGraphicsImageRenderer(size: target, format: format).image { _ in
            image.draw(in: CGRect(origin: .zero, size: target))
        }
        guard let data = scaled.jpegData(compressionQuality: 0.85) else { return nil }
        return Attachment(thumbnail: scaled, data: data)
    }
}

final class AttachmentStrip: UIScrollView {
    private let stack = UIStackView()

    init() {
        super.init(frame: .zero)
        showsHorizontalScrollIndicator = false
        stack.spacing = 8
        stack.translatesAutoresizingMaskIntoConstraints = false
        addSubview(stack)
        NSLayoutConstraint.activate([
            stack.leadingAnchor.constraint(equalTo: contentLayoutGuide.leadingAnchor, constant: 12),
            stack.trailingAnchor.constraint(equalTo: contentLayoutGuide.trailingAnchor, constant: -12),
            stack.topAnchor.constraint(equalTo: contentLayoutGuide.topAnchor, constant: 4),
            stack.bottomAnchor.constraint(equalTo: contentLayoutGuide.bottomAnchor, constant: -4),
            stack.heightAnchor.constraint(equalTo: frameLayoutGuide.heightAnchor, constant: -8),
            heightAnchor.constraint(equalToConstant: 72),
        ])
        isHidden = true
    }

    required init?(coder: NSCoder) { fatalError() }

    func set(_ items: [Attachment], onRemove: @escaping (Int) -> Void, onOpen: @escaping (Int) -> Void = { _ in }) {
        stack.arrangedSubviews.forEach { $0.removeFromSuperview() }
        isHidden = items.isEmpty
        for (i, item) in items.enumerated() {
            let image = UIImageView(image: item.thumbnail)
            image.contentMode = .scaleAspectFill
            image.clipsToBounds = true
            image.layer.cornerRadius = 8
            image.isUserInteractionEnabled = true
            let open = UIButton(primaryAction: UIAction { _ in onOpen(i) })
            open.accessibilityLabel = "Attachment \(i + 1), preview"
            open.accessibilityHint = "Opens the image to zoom or remove it"
            open.accessibilityIdentifier = "attachment-\(i)"
            open.translatesAutoresizingMaskIntoConstraints = false
            image.addSubview(open)
            NSLayoutConstraint.activate([
                open.topAnchor.constraint(equalTo: image.topAnchor),
                open.bottomAnchor.constraint(equalTo: image.bottomAnchor),
                open.leadingAnchor.constraint(equalTo: image.leadingAnchor),
                open.trailingAnchor.constraint(equalTo: image.trailingAnchor),
            ])
            var config = UIButton.Configuration.plain()
            config.image = UIImage(systemName: "xmark.circle.fill")
            config.baseForegroundColor = .white
            config.contentInsets = NSDirectionalEdgeInsets(top: 2, leading: 2, bottom: 2, trailing: 2)
            let remove = UIButton(configuration: config, primaryAction: UIAction { _ in onRemove(i) })
            remove.accessibilityLabel = "Remove attachment \(i + 1)"
            remove.accessibilityIdentifier = "removeAttachment-\(i)"
            remove.translatesAutoresizingMaskIntoConstraints = false
            image.addSubview(remove)
            image.translatesAutoresizingMaskIntoConstraints = false
            NSLayoutConstraint.activate([
                image.widthAnchor.constraint(equalTo: image.heightAnchor),
                remove.topAnchor.constraint(equalTo: image.topAnchor),
                remove.trailingAnchor.constraint(equalTo: image.trailingAnchor),
            ])
            stack.addArrangedSubview(image)
        }
    }
}

// MARK: ask / plan requests

final class RequestDock: UIView {
    private var displayed: Request?
    var requestID: UInt64? { displayed?.id }
    var onSubmit: (([ReplyChoice]) -> Void)?
    var onMinimize: (() -> Void)?
    /// The user asked for the request in a full sheet.
    var onExpand: (() -> Void)?
    /// The request is shown whole, in a sheet, rather than in the conversation's few lines.
    private(set) var expanded = false
    private var cap: NSLayoutConstraint!
    private var fit: NSLayoutConstraint!
    private var headerButtons: [UIButton] = []
    /// The user asked to look at the artifact of an option: question and option, zero-based.
    var onInspect: ((Int, Int) -> Void)?

    private let scroll = UIScrollView()
    private let content = UIStackView()
    private let footer = UIStackView()
    private let submitButton = UIButton(type: .system)
    private var questions: [Question] = []
    private var optionButtons: [[UIButton]] = []
    private var fields: [UITextField] = []

    override init(frame: CGRect) {
        super.init(frame: frame)
        backgroundColor = UIColor.systemYellow.withAlphaComponent(0.18)
        accessibilityIdentifier = "request"
        submitButton.addAction(UIAction { [weak self] _ in self?.submit() }, for: .touchUpInside)
        content.axis = .vertical
        content.spacing = 8
        content.isLayoutMarginsRelativeArrangement = true
        content.layoutMargins = UIEdgeInsets(top: 8, left: 12, bottom: 8, right: 12)
        content.translatesAutoresizingMaskIntoConstraints = false
        scroll.translatesAutoresizingMaskIntoConstraints = false
        scroll.keyboardDismissMode = .interactive
        NotificationCenter.default.addObserver(self, selector: #selector(revealAnswer),
                                               name: UIResponder.keyboardDidShowNotification, object: nil)
        scroll.addSubview(content)
        submitButton.configuration = .filled()
        submitButton.setTitle("Submit", for: .normal)
        submitButton.accessibilityIdentifier = "submitRequest"
        footer.axis = .vertical
        footer.spacing = 8
        footer.addArrangedSubview(submitButton)
        footer.translatesAutoresizingMaskIntoConstraints = false
        addSubview(footer)
        addSubview(scroll)
        fit = scroll.heightAnchor.constraint(equalTo: content.heightAnchor)
        // Below the stack's compression resistance, so a tall request scrolls instead of squeezing its rows.
        fit.priority = UILayoutPriority(749)
        NSLayoutConstraint.activate([
            scroll.topAnchor.constraint(equalTo: topAnchor),
            scroll.bottomAnchor.constraint(equalTo: footer.topAnchor, constant: -4),
            footer.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -6),
            footer.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 12),
            footer.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -12),
            scroll.leadingAnchor.constraint(equalTo: leadingAnchor),
            scroll.trailingAnchor.constraint(equalTo: trailingAnchor),
            content.topAnchor.constraint(equalTo: scroll.contentLayoutGuide.topAnchor),
            content.bottomAnchor.constraint(equalTo: scroll.contentLayoutGuide.bottomAnchor),
            content.leadingAnchor.constraint(equalTo: scroll.contentLayoutGuide.leadingAnchor),
            content.trailingAnchor.constraint(equalTo: scroll.contentLayoutGuide.trailingAnchor),
            content.widthAnchor.constraint(equalTo: scroll.frameLayoutGuide.widthAnchor),
            fit,
        ])
        cap = scroll.heightAnchor.constraint(lessThanOrEqualToConstant: 320)
        cap.isActive = true
    }

    required init?(coder: NSCoder) { fatalError() }

    /// A request that does not fit a few lines: several questions, a long plan or many options.
    static func wantsRoom(_ request: Request) -> Bool {
        request.questions.count > 1 || request.questions.contains { $0.text.count > 280 || $0.options.count > 4 }
    }

    /// In a sheet the request takes the sheet's height, and its header buttons give way to the sheet's own.
    func setExpanded(_ on: Bool) {
        expanded = on
        // The sheet sets the viewport height. Matching it would stretch short questions to fill an iPad.
        fit.isActive = !on
        cap.isActive = !on
        headerButtons.forEach { $0.isHidden = on }
    }

    func configure(_ request: Request) {
        guard request != displayed else { return }
        displayed = request
        questions = request.questions
        optionButtons = []
        fields.forEach { $0.removeFromSuperview() }
        fields = []
        content.arrangedSubviews.forEach { $0.removeFromSuperview() }
        let title = UILabel()
        title.text = request.title
        title.accessibilityIdentifier = "requestTitle"
        title.font = .preferredFont(forTextStyle: .headline)
        title.adjustsFontForContentSizeCategory = true
        title.numberOfLines = 0
        let minimize = UIButton(type: .system)
        minimize.setImage(UIImage(systemName: "chevron.down"), for: .normal)
        minimize.accessibilityLabel = "Minimize question"
        minimize.accessibilityIdentifier = "minimizeQuestion"
        minimize.addAction(UIAction { [weak self] _ in self?.onMinimize?() }, for: .touchUpInside)
        minimize.widthAnchor.constraint(equalToConstant: 44).isActive = true
        minimize.heightAnchor.constraint(greaterThanOrEqualToConstant: 44).isActive = true
        headerButtons = [minimize]
        var headerViews: [UIView] = [title]
        if Self.wantsRoom(request) {
            let expand = UIButton(type: .system)
            expand.setImage(UIImage(systemName: "arrow.up.left.and.arrow.down.right"), for: .normal)
            expand.accessibilityLabel = request.questions.count > 1
                ? "Answer \(request.questions.count) questions in full screen" : "Read in full screen"
            expand.accessibilityIdentifier = "expandQuestion"
            expand.addAction(UIAction { [weak self] _ in self?.onExpand?() }, for: .touchUpInside)
            expand.widthAnchor.constraint(equalToConstant: 44).isActive = true
            expand.heightAnchor.constraint(greaterThanOrEqualToConstant: 44).isActive = true
            headerButtons.append(expand)
            headerViews.append(expand)
        }
        headerViews.append(minimize)
        headerButtons.forEach { $0.isHidden = expanded }
        let header = UIStackView(arrangedSubviews: headerViews)
        header.alignment = .center
        content.addArrangedSubview(header)
        for (q, question) in request.questions.enumerated() {
            if request.questions.count > 1 {
                let caption = UILabel()
                caption.text = "Question \(q + 1) of \(request.questions.count)"
                caption.font = .preferredFont(forTextStyle: .caption1)
                caption.textColor = .secondaryLabel
                caption.adjustsFontForContentSizeCategory = true
                content.addArrangedSubview(caption)
                if q > 0 { content.setCustomSpacing(20, after: content.arrangedSubviews[content.arrangedSubviews.count - 2]) }
            }
            let label = UILabel()
            label.text = question.text
            label.font = .preferredFont(forTextStyle: .body)
            label.adjustsFontForContentSizeCategory = true
            label.numberOfLines = 0
            content.addArrangedSubview(label)
            var buttons: [UIButton] = []
            for (o, option) in question.options.enumerated() {
                var config = UIButton.Configuration.bordered()
                if let separator = option.range(of: " — ") {
                    config.title = String(option[..<separator.lowerBound])
                    config.subtitle = String(option[separator.upperBound...])
                    config.subtitleLineBreakMode = .byWordWrapping
                } else {
                    config.title = option
                }
                config.titleAlignment = .leading
                config.image = UIImage(systemName: question.multi ? "square" : "circle")
                config.imagePadding = 8
                let button = UIButton(configuration: config)
                button.contentHorizontalAlignment = .leading
                button.accessibilityIdentifier = "option-\(q)-\(o)"
                button.addAction(UIAction { [weak self, weak button] _ in
                    guard let self, let button else { return }
                    self.toggle(q, button)
                }, for: .touchUpInside)
                buttons.append(button)
                content.addArrangedSubview(button)
                if question.artifacts.indices.contains(o), let artifact = question.artifacts[o] {
                    content.addArrangedSubview(inspectButton(q, o, artifact))
                }
            }
            optionButtons.append(buttons)
            let field = UITextField()
            field.borderStyle = .roundedRect
            field.placeholder = question.options.isEmpty ? "Answer" : "Other or note"
            field.font = .preferredFont(forTextStyle: .body)
            field.adjustsFontForContentSizeCategory = true
            field.accessibilityIdentifier = "answer-\(q)"
            field.returnKeyType = .done
            field.addAction(UIAction { [weak field] _ in field?.resignFirstResponder() }, for: .primaryActionTriggered)
            field.addAction(UIAction { [weak self] _ in self?.refresh() }, for: .editingChanged)
            field.addTarget(self, action: #selector(revealAnswer), for: [.editingDidBegin, .editingChanged])
            fields.append(field)
            if questions.count == 1 {
                footer.insertArrangedSubview(field, at: 0)
            } else {
                content.addArrangedSubview(field)
            }
        }
        scroll.contentOffset = .zero
        refresh()
    }

    @objc private func revealAnswer() {
        guard fields.count > 1, let active = fields.first(where: { $0.isFirstResponder }) else { return }
        layoutIfNeeded()
        let rect = active.convert(active.bounds, to: scroll)
        scroll.scrollRectToVisible(rect.insetBy(dx: 0, dy: -4), animated: false)
    }

    /// What the artifact of an option offers, and why not when this device cannot show it.
    static func inspectTitle(_ artifact: ArtifactRef) -> (title: String, viewable: Bool) {
        let size = ByteCountFormatter.string(fromByteCount: Int64(artifact.bytes), countStyle: .file)
        switch artifact.kind {
        case .image: return ("View image: \(artifact.name) (\(size))", true)
        case .document: return ("View document: \(artifact.name) (\(size))", true)
        case .web: return ("Open link: \(artifact.name) (asks first)", true)
        case .remote: return ("\(artifact.name) is on the agent's machine: not viewable here", false)
        }
    }

    private func inspectButton(_ q: Int, _ o: Int, _ artifact: ArtifactRef) -> UIButton {
        let (title, viewable) = Self.inspectTitle(artifact)
        var config = UIButton.Configuration.plain()
        config.title = title
        config.image = UIImage(systemName: viewable ? "eye" : "eye.slash")
        config.imagePadding = 6
        config.titleAlignment = .leading
        let button = UIButton(configuration: config)
        button.contentHorizontalAlignment = .leading
        button.isEnabled = viewable
        button.accessibilityIdentifier = "artifact-\(q)-\(o)"
        button.addAction(UIAction { [weak self] _ in self?.onInspect?(q, o) }, for: .touchUpInside)
        return button
    }

    /// Looks at the artifact of option `n` of the first question that has one there: the keyboard's way in.
    func inspectOption(_ n: Int) {
        guard let q = questions.indices.first(where: {
            questions[$0].artifacts.indices.contains(n) && questions[$0].artifacts[n] != nil
        }), let artifact = questions[q].artifacts[n], Self.inspectTitle(artifact).viewable else { return }
        onInspect?(q, n)
    }

    private func toggle(_ q: Int, _ button: UIButton) {
        let multi = questions[q].multi
        if !multi { optionButtons[q].filter { $0 !== button }.forEach { setSelected($0, false, multi: false) } }
        setSelected(button, !button.isSelected, multi: multi)
        refresh()
    }

    private func setSelected(_ button: UIButton, _ on: Bool, multi: Bool) {
        button.isSelected = on
        var config = button.configuration
        config?.image = UIImage(systemName: on ? (multi ? "checkmark.square.fill" : "largecircle.fill.circle")
                                               : (multi ? "square" : "circle"))
        button.configuration = config
        button.accessibilityTraits = on ? [.button, .selected] : .button
    }

    private func choices() -> [ReplyChoice] {
        questions.indices.map { q in
            let picked = optionButtons[q].enumerated().filter { $0.element.isSelected }.map { UInt32($0.offset) }
            return ReplyChoice(indices: picked, text: (fields[q].text ?? "").trimmingCharacters(in: .whitespacesAndNewlines))
        }
    }

    var isComplete: Bool { choices().allSatisfy { !$0.indices.isEmpty || !$0.text.isEmpty } }

    private func refresh() { submitButton.isEnabled = isComplete }

    /// Selects option `n` (zero-based) of the first question that has no answer yet.
    func selectOption(_ n: Int) {
        let answers = choices()
        guard let q = answers.firstIndex(where: { $0.indices.isEmpty && $0.text.isEmpty }) ?? answers.indices.first,
              n < optionButtons[q].count else { return }
        toggle(q, optionButtons[q][n])
    }

    func submit() {
        guard isComplete else { return }
        onSubmit?(choices())
    }
}

extension UIView {
    func findButton(_ identifier: String) -> UIButton? {
        if let button = self as? UIButton, button.accessibilityIdentifier == identifier { return button }
        return subviews.lazy.compactMap { $0.findButton(identifier) }.first
    }
}

// MARK: slash suggestions

final class SuggestionList: UIStackView {
    var onPick: ((Int) -> Void)?

    override init(frame: CGRect) {
        super.init(frame: frame)
        axis = .vertical
        isLayoutMarginsRelativeArrangement = true
        layoutMargins = UIEdgeInsets(top: 4, left: 12, bottom: 4, right: 12)
        backgroundColor = .secondarySystemBackground
        layer.cornerRadius = 12
        layer.cornerCurve = .continuous
        layer.maskedCorners = [.layerMinXMinYCorner, .layerMaxXMinYCorner]
        accessibilityIdentifier = "suggestions"
        isHidden = true
    }

    required init(coder: NSCoder) { fatalError() }

    /// One row per command; one that this client cannot run is dimmed and says why.
    func show(_ items: [Suggestion], selected: Int) {
        arrangedSubviews.forEach { $0.removeFromSuperview() }
        isHidden = items.isEmpty
        for (i, item) in items.enumerated() {
            var config = UIButton.Configuration.plain()
            config.title = "/\(item.name)"
            config.subtitle = item.available ? item.desc : "Unavailable: \(item.note)"
            config.titleAlignment = .leading
            config.baseForegroundColor = item.available ? .label : .secondaryLabel
            config.subtitleTextAttributesTransformer = UIConfigurationTextAttributesTransformer { attrs in
                var attrs = attrs
                attrs.font = UIFont.preferredFont(forTextStyle: .footnote)
                attrs.foregroundColor = UIColor.secondaryLabel
                return attrs
            }
            config.contentInsets = NSDirectionalEdgeInsets(top: 4, leading: 8, bottom: 4, trailing: 8)
            config.background.backgroundColor = i == selected ? .tertiarySystemFill : .clear
            let button = UIButton(configuration: config)
            button.contentHorizontalAlignment = .leading
            button.isEnabled = item.available
            button.accessibilityIdentifier = "suggestion-\(item.name)"
            button.accessibilityLabel = item.available ? "/\(item.name), \(item.desc)" : "/\(item.name), unavailable. \(item.note)"
            button.addAction(UIAction { [weak self] _ in self?.onPick?(i) }, for: .touchUpInside)
            addArrangedSubview(button)
        }
    }
}

// MARK: artifacts

/// An image, document or page the agent attached to a question's option, shown whole before the user decides.
final class ArtifactViewController: UIViewController, UIScrollViewDelegate {
    let content: ArtifactContent
    private let zoomView = UIImageView()
    private let scroll = UIScrollView()
    /// An image still to be sent can be taken out from here.
    private let onRemove: (() -> Void)?

    init(content: ArtifactContent, onRemove: (() -> Void)? = nil) {
        self.content = content
        self.onRemove = onRemove
        super.init(nibName: nil, bundle: nil)
        title = content.name
    }

    required init?(coder: NSCoder) { fatalError() }

    override var canBecomeFirstResponder: Bool { true }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .systemBackground
        view.accessibilityIdentifier = "artifactViewer"
        navigationItem.rightBarButtonItem = UIBarButtonItem(
            title: "Close", primaryAction: UIAction { [weak self] _ in self?.dismiss(animated: true) })
        navigationItem.rightBarButtonItem?.accessibilityIdentifier = "closeArtifact"
        if let onRemove {
            let remove = UIBarButtonItem(title: "Remove", primaryAction: UIAction { [weak self] _ in
                self?.dismiss(animated: true) { onRemove() }
            })
            remove.tintColor = .systemRed
            remove.accessibilityIdentifier = "removeFromPreview"
            navigationItem.leftBarButtonItem = remove
        }
        if let data = content.image, let image = UIImage(data: data) {
            zoomView.image = image
            zoomView.contentMode = .scaleAspectFit
            zoomView.isAccessibilityElement = true
            zoomView.accessibilityLabel = "Image \(content.name)"
            zoomView.accessibilityIdentifier = "artifactImageView"
            zoomView.accessibilityValue = "Zoom 100%"
            scroll.delegate = self
            scroll.minimumZoomScale = 1
            scroll.maximumZoomScale = 6
            scroll.translatesAutoresizingMaskIntoConstraints = false
            scroll.accessibilityIdentifier = "artifactImage"
            scroll.showsHorizontalScrollIndicator = false
            scroll.showsVerticalScrollIndicator = false
            let double = UITapGestureRecognizer(target: self, action: #selector(doubleTapped(_:)))
            double.numberOfTapsRequired = 2
            scroll.addGestureRecognizer(double)
            zoomView.translatesAutoresizingMaskIntoConstraints = false
            scroll.addSubview(zoomView)
            view.addSubview(scroll)
            NSLayoutConstraint.activate([
                scroll.topAnchor.constraint(equalTo: view.safeAreaLayoutGuide.topAnchor),
                scroll.bottomAnchor.constraint(equalTo: view.safeAreaLayoutGuide.bottomAnchor),
                scroll.leadingAnchor.constraint(equalTo: view.leadingAnchor),
                scroll.trailingAnchor.constraint(equalTo: view.trailingAnchor),
                zoomView.topAnchor.constraint(equalTo: scroll.contentLayoutGuide.topAnchor),
                zoomView.bottomAnchor.constraint(equalTo: scroll.contentLayoutGuide.bottomAnchor),
                zoomView.leadingAnchor.constraint(equalTo: scroll.contentLayoutGuide.leadingAnchor),
                zoomView.trailingAnchor.constraint(equalTo: scroll.contentLayoutGuide.trailingAnchor),
                zoomView.widthAnchor.constraint(equalTo: scroll.frameLayoutGuide.widthAnchor),
                zoomView.heightAnchor.constraint(equalTo: scroll.frameLayoutGuide.heightAnchor),
            ])
        } else {
            let text = UITextView()
            text.isEditable = false
            text.alwaysBounceVertical = true
            text.font = UIFontMetrics(forTextStyle: .body).scaledFont(
                for: .monospacedSystemFont(ofSize: 14, weight: .regular))
            text.adjustsFontForContentSizeCategory = true
            text.textContainerInset = UIEdgeInsets(top: 12, left: 12, bottom: 12, right: 12)
            text.text = content.text ?? "This image could not be decoded."
            text.accessibilityIdentifier = "artifactText"
            text.translatesAutoresizingMaskIntoConstraints = false
            view.addSubview(text)
            NSLayoutConstraint.activate([
                text.topAnchor.constraint(equalTo: view.safeAreaLayoutGuide.topAnchor),
                text.bottomAnchor.constraint(equalTo: view.safeAreaLayoutGuide.bottomAnchor),
                text.leadingAnchor.constraint(equalTo: view.safeAreaLayoutGuide.leadingAnchor),
                text.trailingAnchor.constraint(equalTo: view.safeAreaLayoutGuide.trailingAnchor),
            ])
        }
    }

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        becomeFirstResponder()
    }

    func viewForZooming(in scrollView: UIScrollView) -> UIView? { zoomView }

    func scrollViewDidZoom(_ scrollView: UIScrollView) {
        zoomView.accessibilityValue = "Zoom \(Int((scrollView.zoomScale * 100).rounded()))%"
    }

    override var keyCommands: [UIKeyCommand]? {
        var list = [UIKeyCommand(title: "Close", action: #selector(close), input: UIKeyCommand.inputEscape, modifierFlags: [])]
        if content.image != nil {
            list += [
                UIKeyCommand(title: "Zoom In", action: #selector(zoomIn), input: "+", modifierFlags: .command),
                UIKeyCommand(title: "Zoom Out", action: #selector(zoomOut), input: "-", modifierFlags: .command),
                UIKeyCommand(title: "Actual Fit", action: #selector(zoomReset), input: "0", modifierFlags: .command),
            ]
        }
        list.forEach { $0.wantsPriorityOverSystemBehavior = true }
        return list
    }

    /// Double tap: in to the tapped point, or back out to the whole image.
    @objc private func doubleTapped(_ tap: UITapGestureRecognizer) {
        guard scroll.zoomScale <= scroll.minimumZoomScale + 0.01 else {
            scroll.setZoomScale(scroll.minimumZoomScale, animated: true)
            return
        }
        let scale = min(3, scroll.maximumZoomScale)
        let point = tap.location(in: zoomView)
        let size = CGSize(width: scroll.bounds.width / scale, height: scroll.bounds.height / scale)
        scroll.zoom(to: CGRect(x: point.x - size.width / 2, y: point.y - size.height / 2, width: size.width, height: size.height), animated: true)
    }

    @objc private func close() { dismiss(animated: true) }
    @objc private func zoomIn() { scroll.setZoomScale(min(scroll.zoomScale * 1.5, scroll.maximumZoomScale), animated: true) }
    @objc private func zoomOut() { scroll.setZoomScale(max(scroll.zoomScale / 1.5, scroll.minimumZoomScale), animated: true) }
    @objc private func zoomReset() { scroll.setZoomScale(1, animated: true) }
}
