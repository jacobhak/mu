import UIKit

// MARK: transcript

enum TranscriptLayout {
    static let maxWidth: CGFloat = 640
    static let margin: CGFloat = 16

    static func readingColumn(in view: UIView) -> UILayoutGuide {
        let guide = UILayoutGuide()
        view.addLayoutGuide(guide)
        let fill = guide.widthAnchor.constraint(equalTo: view.widthAnchor)
        fill.priority = UILayoutPriority(999)
        NSLayoutConstraint.activate([
            guide.centerXAnchor.constraint(equalTo: view.centerXAnchor),
            guide.widthAnchor.constraint(lessThanOrEqualTo: view.widthAnchor),
            guide.widthAnchor.constraint(lessThanOrEqualToConstant: maxWidth + 2 * margin),
            fill,
        ])
        return guide
    }
}

struct Disclosure: Equatable {
    var title: String
    var open: Bool
    var identifier: String
    var compact = false
}

func messageTextView() -> UITextView {
    let view = UITextView.themed()
    view.isEditable = false
    view.isSelectable = true
    view.isScrollEnabled = false
    view.backgroundColor = .clear
    view.textContainerInset = .zero
    view.textContainer.lineFragmentPadding = 0
    view.adjustsFontForContentSizeCategory = true
    view.dataDetectorTypes = .link
    view.linkTextAttributes = [.foregroundColor: UIColor.tintColor]
    return view
}

/// Pools non-scrolling message `UITextView`s across table cells and extra Markdown blocks.
@MainActor
private enum MessageTextViewPool {
    private static var pool: [UITextView] = []
    private static let limit = 64

    static func dequeue() -> UITextView {
        if let view = pool.popLast() { return view }
        return messageTextView()
    }

    static func recycle(_ view: UITextView) {
        view.removeFromSuperview()
        view.delegate = nil
        view.attributedText = nil
        view.text = nil
        view.backgroundColor = .clear
        view.textContainerInset = .zero
        view.textContainer.lineFragmentPadding = 0
        view.dataDetectorTypes = .link
        view.linkTextAttributes = [.foregroundColor: UIColor.tintColor]
        view.isHidden = false
        view.accessibilityLabel = nil
        view.accessibilityIdentifier = nil
        if pool.count < limit { pool.append(view) }
    }
}

final class MarkdownGrid: UIScrollView, UIScrollViewDelegate {
    private(set) var cells: [UITextView] = []
    private var cellConstraints: [NSLayoutConstraint] = []
    let columnCount: Int
    let preferredWidth: CGFloat
    var onSelectionLayout: (() -> Void)?
    var restoredOffset: CGFloat?
    var onScroll: ((CGFloat) -> Void)?

    init(_ rows: [[NSAttributedString]], palette: DeviceAppearance.Palette? = nil, makeCell: (NSAttributedString) -> UITextView) {
        let _metric = ScrollMetrics.begin("MarkdownGrid.init")
        defer { _metric.end() }
        columnCount = rows[0].count
        let minLimit = UIFontMetrics.default.scaledValue(for: 210)
        let expandedLimit = UIFontMetrics.default.scaledValue(for: 260)
        let naturalWidths = rows[0].indices.map { column in
            rows.reduce(CGFloat(64)) { max($0, ceil($1[column].size().width) + 26) }
        }
        let minWidths = naturalWidths.map { min(minLimit, $0) }
        let expandedWidths = naturalWidths.map { min(expandedLimit, $0) }
        let gaps = CGFloat(max(0, naturalWidths.count - 1))
        let minTotal = minWidths.reduce(0, +) + gaps
        let naturalTotal = naturalWidths.reduce(0, +) + gaps
        let expandedTotal = expandedWidths.reduce(0, +) + gaps
        let preferredWidth = max(expandedTotal, min(naturalTotal, TranscriptLayout.maxWidth))
        self.preferredWidth = preferredWidth
        let displayWidths: [CGFloat]
        if expandedTotal >= preferredWidth {
            displayWidths = expandedWidths
        } else {
            let extra = preferredWidth - expandedTotal
            let excess = zip(naturalWidths, expandedWidths).map { max(0, $0 - $1) }
            let totalExcess = excess.reduce(0, +)
            displayWidths = zip(expandedWidths, excess).map { $0 + extra * ($1 / totalExcess) }
        }
        let displayTotal = displayWidths.reduce(0, +)
        super.init(frame: .zero)
        delegate = self
        showsVerticalScrollIndicator = false
        layer.cornerRadius = 8
        let grid = UIStackView()
        grid.axis = .vertical
        grid.spacing = 1
        grid.backgroundColor = .themeSeparator
        grid.translatesAutoresizingMaskIntoConstraints = false
        addSubview(grid)
        NSLayoutConstraint.activate([
            grid.topAnchor.constraint(equalTo: contentLayoutGuide.topAnchor),
            grid.bottomAnchor.constraint(equalTo: contentLayoutGuide.bottomAnchor),
            grid.leadingAnchor.constraint(equalTo: contentLayoutGuide.leadingAnchor),
            grid.trailingAnchor.constraint(equalTo: contentLayoutGuide.trailingAnchor),
            grid.heightAnchor.constraint(equalTo: frameLayoutGuide.heightAnchor),
        ])
        let fit = grid.widthAnchor.constraint(equalTo: frameLayoutGuide.widthAnchor)
        fit.priority = UILayoutPriority(999)
        NSLayoutConstraint.activate([grid.widthAnchor.constraint(greaterThanOrEqualToConstant: minTotal), fit])
        for (index, row) in rows.enumerated() {
            let line = UIStackView()
            line.spacing = 1
            for (column, value) in row.enumerated() {
                let cell = makeCell(value)
                cell.textContainerInset = UIEdgeInsets(top: 10, left: 12, bottom: 10, right: 12)
                cell.backgroundColor = if let palette { (index == 0 ? palette.surface : palette.background).color }
                    else { index == 0 ? .themeSurface : .themeBackground }
                line.addArrangedSubview(cell)
                let minWidthConstraint = cell.widthAnchor.constraint(greaterThanOrEqualToConstant: minWidths[column])
                minWidthConstraint.isActive = true
                cellConstraints.append(minWidthConstraint)
                if column < displayWidths.count - 1 {
                    let share = displayWidths[column] / displayTotal
                    let proportional = cell.widthAnchor.constraint(equalTo: line.widthAnchor, multiplier: share, constant: -gaps * share)
                    proportional.priority = UILayoutPriority(999)
                    proportional.isActive = true
                }
                cells.append(cell)
            }
            grid.addArrangedSubview(line)
        }
    }

    required init?(coder: NSCoder) { fatalError() }

    override func layoutSubviews() {
        super.layoutSubviews()
        guard let x = restoredOffset, bounds.width > 0, contentSize.width > 0 else { return }
        restoredOffset = nil
        contentOffset.x = min(x, max(0, contentSize.width - bounds.width))
    }

    func scrollViewDidScroll(_ scrollView: UIScrollView) {
        if isDragging || isDecelerating { onScroll?(max(0, contentOffset.x)) }
        onSelectionLayout?()
    }

    func recycleCells() {
        NSLayoutConstraint.deactivate(cellConstraints)
        cellConstraints.removeAll()
        for cell in cells { MessageTextViewPool.recycle(cell) }
        cells.removeAll()
    }

    func revealMatch(relativeTo view: UIView) -> CGRect? {
        for cell in cells {
            if let rect = FindMark.rect(in: cell, relativeTo: self) {
                let column = cell.convert(cell.bounds, to: self)
                let target = column.width <= bounds.width ? column : rect.insetBy(dx: -10, dy: 0)
                scrollRectToVisible(target, animated: false)
                onScroll?(contentOffset.x)
                return convert(rect, to: view)
            }
        }
        return nil
    }
}

/// Sizes a `MarkdownGrid` to its content width, left-aligned in the reading column when narrow
/// and centered when its columns genuinely need more than `TranscriptLayout.maxWidth`.
final class MarkdownTableBox: UIView {
    let grid: MarkdownGrid

    init(_ grid: MarkdownGrid, readingColumn: Bool = false) {
        self.grid = grid
        super.init(frame: .zero)
        grid.translatesAutoresizingMaskIntoConstraints = false
        addSubview(grid)
        let target = grid.widthAnchor.constraint(equalToConstant: grid.preferredWidth)
        target.priority = UILayoutPriority(999)
        var constraints = [
            grid.topAnchor.constraint(equalTo: topAnchor),
            grid.bottomAnchor.constraint(equalTo: bottomAnchor),
            grid.widthAnchor.constraint(lessThanOrEqualTo: widthAnchor),
            grid.widthAnchor.constraint(lessThanOrEqualToConstant: grid.preferredWidth),
            target,
        ]
        if readingColumn && grid.preferredWidth > TranscriptLayout.maxWidth {
            constraints.append(grid.centerXAnchor.constraint(equalTo: centerXAnchor))
        } else if readingColumn {
            let guide = UILayoutGuide()
            addLayoutGuide(guide)
            let fill = guide.widthAnchor.constraint(equalTo: widthAnchor)
            fill.priority = UILayoutPriority(999)
            constraints.append(contentsOf: [
                guide.centerXAnchor.constraint(equalTo: centerXAnchor),
                guide.widthAnchor.constraint(lessThanOrEqualTo: widthAnchor),
                guide.widthAnchor.constraint(lessThanOrEqualToConstant: TranscriptLayout.maxWidth),
                fill,
                grid.leadingAnchor.constraint(equalTo: guide.leadingAnchor),
                grid.widthAnchor.constraint(lessThanOrEqualTo: guide.widthAnchor),
            ])
        } else {
            constraints.append(grid.leadingAnchor.constraint(equalTo: leadingAnchor))
        }
        NSLayoutConstraint.activate(constraints)
    }

    required init?(coder: NSCoder) { fatalError() }
}

final class TranscriptImageButton: UIButton {
    private var aspect: NSLayoutConstraint?
    private var ratio: CGFloat = 0

    @discardableResult
    func setAspect(_ multiplier: CGFloat) -> Bool {
        guard abs(multiplier - ratio) > 0.01 else { return false }
        ratio = multiplier
        aspect?.isActive = false
        let next = heightAnchor.constraint(equalTo: widthAnchor, multiplier: multiplier)
        next.priority = UILayoutPriority(999)
        next.isActive = true
        aspect = next
        return true
    }
}

final class TranscriptCell: UITableViewCell, UITextViewDelegate {
    static let reuse = "TranscriptCell"
    var onQuote: ((String) -> Void)?
    var onSelect: (() -> Void)?
    var onToggle: (() -> Void)?
    var onTableScroll: ((Int, CGFloat) -> Void)?
    var onFileReference: ((Markdown.FileReference) -> Void)?
    var onPullRequest: ((PrLinkRow) -> Void)?
    /// Set on an open live subagent row; shows a button under its activity.
    var onOpenTranscript: (() -> Void)? {
        didSet {
            openTranscript.removeFromSuperview()
            if onOpenTranscript != nil { column.addArrangedSubview(openTranscript) }
        }
    }

    private let column = ReplyColumn()
    private lazy var openTranscript: UIButton = {
        var config = UIButton.Configuration.plain()
        config.contentInsets = .zero
        config.image = UIImage(systemName: "text.alignleft")
        config.title = "Subagent transcript"
        config.imagePadding = 6
        config.baseForegroundColor = .themeLabel
        config.titleTextAttributesTransformer = UIConfigurationTextAttributesTransformer { attrs in
            var attrs = attrs
            attrs.font = MobileStyle.summary
            return attrs
        }
        let button = UIButton(configuration: config)
        button.contentHorizontalAlignment = .leading
        button.accessibilityIdentifier = "liveJobTranscript"
        button.heightAnchor.constraint(greaterThanOrEqualToConstant: 48).isActive = true
        button.addAction(UIAction { [weak self] _ in self?.onOpenTranscript?() }, for: .touchUpInside)
        return button
    }()
    private let foldLine = UIStackView()
    private let foldButton = UIButton(type: .system)
    private let roleLabel = UILabel.themed()
    private let elapsed = ElapsedLabel()
    private let bubble = UIView()
    private let body = messageTextView()
    private var extraBlocks: [UIView] = []
    private var images: [TranscriptImage] = []
    private var imageButtons: [TranscriptImageButton] = []

    var currentMatchRect: CGRect? {
        for block in [body] + extraBlocks {
            if let text = block as? UITextView, let rect = FindMark.rect(in: text, relativeTo: self) { return rect }
            if let box = block as? MarkdownTableBox,
               let rect = box.grid.revealMatch(relativeTo: self) { return rect }
        }
        return nil
    }
    private var blockFills: [UIView] = []
    private var palette: DeviceAppearance.Palette?
    private struct RenderedMeta: Equatable {
        let role: String
        let palette: DeviceAppearance.Palette?
        let compact: Bool
        let historyTiming: Bool
        let disclosureOpen: Bool?
        let hasImages: Bool
        let hasFind: Bool
    }
    private var renderedParts: [Markdown.Part] = []
    private var renderedMeta: RenderedMeta?
    /// True when `renderedParts[0]` occupies `body`, so `renderedParts[i]` maps to `extraBlocks[i - 1]`.
    private var bodyUsesPart0 = false

    override func prepareForReuse() {
        super.prepareForReuse()
        renderedMeta = nil
    }

    override func layoutSubviews() {
        let _metric = ScrollMetrics.begin("TranscriptCell.layoutSubviews")
        defer { _metric.end() }
        super.layoutSubviews()
        var used = 0
        for case let textView as UITextView in [body] + extraBlocks where !textView.isHidden {
            drawBlocks(in: textView, used: &used)
        }
        while blockFills.count > used { blockFills.removeLast().removeFromSuperview() }
    }

    private func drawBlocks(in body: UITextView, used: inout Int) {
        let text = body.textStorage
        text.enumerateAttribute(.markdownBlock, in: NSRange(location: 0, length: text.length)) { [self] kind, range, _ in
            guard let kind = kind as? String,
                  let start = body.position(from: body.beginningOfDocument, offset: range.location),
                  let end = body.position(from: start, offset: range.length - 1) else { return }
            let first = body.caretRect(for: start)
            let last = body.caretRect(for: end)
            let alert = Markdown.Alert(rawValue: kind)
            let bar = kind == "quote" || alert != nil
            let rect = CGRect(x: 0, y: first.minY - 3, width: bar ? 3 : body.bounds.width, height: last.maxY - first.minY + 6)
            if used == blockFills.count {
                let fill = UIView()
                fill.isUserInteractionEnabled = false
                bubble.insertSubview(fill, at: 0)
                blockFills.append(fill)
            }
            let fill = blockFills[used]
            fill.frame = body.convert(rect, to: bubble)
            fill.backgroundColor = if let alert { alert.color }
                else if let palette { (bar ? palette.accent : palette.surface).color }
                else { bar ? .themeSeparator : .themeFill }
            fill.layer.cornerRadius = bar ? 1.5 : 6
            used += 1
        }
    }
    private var leading: NSLayoutConstraint!
    private var trailing: NSLayoutConstraint!
    private var promptLimit: NSLayoutConstraint!
    private lazy var promptWidth = bubble.widthAnchor.constraint(equalToConstant: TranscriptLayout.maxWidth)
    private var stackLeading: NSLayoutConstraint!
    private var stackTrailing: NSLayoutConstraint!
    private var bubbleTop: NSLayoutConstraint!
    private var bubbleBottom: NSLayoutConstraint!
    private var stackTop: NSLayoutConstraint!
    private var stackBottom: NSLayoutConstraint!
    private var centered: NSLayoutConstraint!
    private var wideConstraints: [NSLayoutConstraint] = []
    private lazy var proseWidth = bubble.widthAnchor.constraint(lessThanOrEqualToConstant: TranscriptLayout.maxWidth)

    override init(style: UITableViewCell.CellStyle, reuseIdentifier: String?) {
        super.init(style: style, reuseIdentifier: reuseIdentifier)
        // Multiple selection draws its check only for a style that selects; the backgrounds stay clear.
        selectionStyle = .default
        selectedBackgroundView = UIView()
        multipleSelectionBackgroundView = UIView()
        backgroundColor = .clear
        roleLabel.font = MobileStyle.font(15, weight: .semibold)
        roleLabel.adjustsFontForContentSizeCategory = true
        roleLabel.textColor = .themeSecondaryLabel
        roleLabel.numberOfLines = 0
        roleLabel.lineBreakMode = .byWordWrapping
        roleLabel.isAccessibilityElement = false
        body.delegate = self
        column.menu = { [weak self] value, actions in self?.selectionMenu(value, suggestedActions: actions) }
        foldButton.translatesAutoresizingMaskIntoConstraints = false
        foldButton.addAction(UIAction { [weak self] _ in self?.onToggle?() }, for: .touchUpInside)
        foldButton.heightAnchor.constraint(greaterThanOrEqualToConstant: 48).isActive = true
        foldLine.alignment = .center
        foldLine.spacing = 8
        // Moving a hidden label from a horizontal stack into the column can pin the next message to zero width.
        foldLine.addArrangedSubview(elapsed)
        let stack = column
        stack.addArrangedSubview(roleLabel)
        stack.addArrangedSubview(body)
        stack.axis = .vertical
        stack.spacing = 8
        stack.translatesAutoresizingMaskIntoConstraints = false
        bubble.layer.cornerCurve = .continuous
        bubble.translatesAutoresizingMaskIntoConstraints = false
        bubble.addSubview(stack)
        contentView.addSubview(bubble)
        let reading = TranscriptLayout.readingColumn(in: contentView)
        leading = bubble.leadingAnchor.constraint(equalTo: reading.leadingAnchor, constant: TranscriptLayout.margin)
        promptLimit = bubble.widthAnchor.constraint(lessThanOrEqualTo: reading.widthAnchor,
                                                    constant: -2 * TranscriptLayout.margin - 48)
        promptLimit.priority = UILayoutPriority(999)
        promptWidth.priority = UILayoutPriority(800)
        trailing = bubble.trailingAnchor.constraint(equalTo: reading.trailingAnchor, constant: -TranscriptLayout.margin)
        // The side that does not anchor the bubble gives way, so a wide pane keeps a readable column.
        leading.priority = UILayoutPriority(999)
        trailing.priority = UILayoutPriority(750)
        centered = bubble.centerXAnchor.constraint(equalTo: contentView.centerXAnchor)
        bubbleTop = bubble.topAnchor.constraint(equalTo: contentView.topAnchor, constant: 9)
        bubbleBottom = bubble.bottomAnchor.constraint(equalTo: contentView.bottomAnchor, constant: -9)
        stackTop = stack.topAnchor.constraint(equalTo: bubble.topAnchor, constant: 10)
        stackBottom = stack.bottomAnchor.constraint(equalTo: bubble.bottomAnchor, constant: -10)
        stackLeading = stack.leadingAnchor.constraint(equalTo: bubble.leadingAnchor, constant: 14)
        stackTrailing = stack.trailingAnchor.constraint(equalTo: bubble.trailingAnchor, constant: -14)
        NSLayoutConstraint.activate([
            leading, trailing,
            bubble.leadingAnchor.constraint(greaterThanOrEqualTo: contentView.leadingAnchor, constant: TranscriptLayout.margin),
            bubble.trailingAnchor.constraint(lessThanOrEqualTo: contentView.trailingAnchor, constant: -TranscriptLayout.margin),
            bubbleTop, bubbleBottom,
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
        case "notice", "woken", "job", "timing", "jobTiming", "usage": return nil
        default: return role.capitalized
        }
    }

    override func setEditing(_ editing: Bool, animated: Bool) {
        super.setEditing(editing, animated: animated)
        column.isUserInteractionEnabled = !editing
        foldButton.isUserInteractionEnabled = !editing
        openTranscript.isEnabled = !editing
    }

    func configure(_ row: Row, clock: ElapsedClock, find: FindHighlight? = nil, disclosure: Disclosure? = nil,
                   indent: Int = 0, jobTitle: String? = nil, jobCost: Double? = nil, tableOffsets: [Int: CGFloat] = [:]) {
        let _metric = ScrollMetrics.begin("TranscriptCell.configure")
        defer { _metric.end() }
        onOpenTranscript = nil
        let palette = DeviceAppearance.customPalette
        self.palette = palette
        let foreground = palette?.text.color
        let surface = palette?.surface.color
        let secondary = foreground ?? .themeSecondaryLabel
        roleLabel.font = MobileStyle.font(15, weight: .semibold)
        elapsed.refreshFont()
        elapsed.textColor = secondary
        let name = disclosure == nil ? jobTitle ?? Self.label(for: row.role) : Self.label(for: row.role)
        let timing = row.workTiming
        let historyTiming = row.isHistoryTiming && timing != nil
        let jobName = disclosure?.title ?? jobTitle ?? row.text
        let compact = disclosure?.compact == true
        if !compact || foldButton.superview !== foldLine {
            foldButton.removeFromSuperview()
            if compact { foldLine.insertArrangedSubview(foldButton, at: 0) }
        }
        elapsed.setContentHuggingPriority(compact ? .defaultHigh : UILayoutPriority(251), for: .horizontal)
        elapsed.setContentCompressionResistancePriority(compact ? .required : .defaultHigh, for: .horizontal)
        elapsed.numberOfLines = compact ? 1 : 0
        elapsed.accessibilityIdentifier = historyTiming ? "historyTiming" : "liveJobElapsed"
        let timingTitle = row.role == "jobTiming" ? "Background job \(row.text)" : row.text
        let costDetail = jobCost.flatMap { $0 > 0 ? formatCost($0) : nil }
        elapsed.configure(timing, clock: clock, label: historyTiming ? timingTitle : "Elapsed time for \(jobName)",
                          title: historyTiming ? timingTitle : nil, detail: costDetail)
        if compact || !elapsed.isHidden {
            if foldLine.superview == nil { column.insertArrangedSubview(foldLine, at: 1) }
        } else {
            foldLine.removeFromSuperview()
        }
        let jobPreview = !compact && row.role == "job" && disclosure?.open == false
        body.textContainer.maximumNumberOfLines = jobPreview ? 4 : 0
        body.textContainer.lineBreakMode = jobPreview ? .byTruncatingTail : .byWordWrapping
        if row.role == "job", let name {
            let parts = name.components(separatedBy: " · ")
            let lead = parts.prefix(2).joined(separator: " · ")
            let rest = parts.dropFirst(2).joined(separator: " · ")
            let styled = NSMutableAttributedString(string: lead, attributes: [
                .font: MobileStyle.font(15, weight: .semibold),
                .foregroundColor: foreground ?? UIColor.themeLabel,
            ])
            if !rest.isEmpty {
                styled.append(NSAttributedString(string: " · " + rest, attributes: [
                    .font: MobileStyle.font(14, weight: .regular),
                    .foregroundColor: secondary,
                ]))
            }
            roleLabel.attributedText = styled
        } else {
            roleLabel.attributedText = nil
            roleLabel.text = name
            roleLabel.textColor = foreground ?? (row.role == "error" ? .themeRed : .themeSecondaryLabel)
        }
        roleLabel.isHidden = name == nil || row.role == "assistant" || (disclosure != nil && row.role == "thinking")
        var fill = UIColor.clear
        var color = foreground ?? .themeLabel
        var mono = false
        var small = false
        var pad = UIEdgeInsets(top: 0, left: 0, bottom: 0, right: 0)
        var radius: CGFloat = 16
        leading.constant = TranscriptLayout.margin + CGFloat(indent) * 14
        trailing.constant = -TranscriptLayout.margin
        leading.priority = UILayoutPriority(999)
        trailing.priority = UILayoutPriority(750)
        centered.isActive = false
        body.textAlignment = .natural
        var linkAttributes: [NSAttributedString.Key: Any] = [.foregroundColor: palette?.accent.color ?? UIColor.tintColor]
        if palette != nil || row.role == "user" { linkAttributes[.underlineStyle] = NSUnderlineStyle.single.rawValue }
        body.linkTextAttributes = linkAttributes
        switch row.role {
        case "user":
            fill = surface ?? .themeSurface
            pad = UIEdgeInsets(top: 12, left: 16, bottom: 12, right: 16)
            let size = (row.text as NSString).size(withAttributes: [.font: MobileStyle.body])
            promptWidth.constant = ceil(size.width) + pad.left + pad.right + 1
            trailing.priority = UILayoutPriority(999)
            radius = 14
        case "tool", "job":
            fill = surface ?? .themeFaintFill
            color = secondary
            mono = true
            radius = 10
            pad = UIEdgeInsets(top: 10, left: 14, bottom: 10, right: 14)
        case "thinking":
            color = secondary
        case "usage":
            color = secondary
            small = true
        case "notice", "woken":
            color = secondary
            small = true
            body.textAlignment = .center
            leading.constant = 32
            trailing.constant = -32
        case "error":
            fill = surface ?? UIColor.themeRed.withAlphaComponent(0.14)
            radius = 12
            pad = UIEdgeInsets(top: 12, left: 16, bottom: 12, right: 16)
        default:
            break
        }
        bubbleTop.constant = compact ? 1 : 9
        bubbleBottom.constant = compact ? -1 : -9
        stackTop.constant = compact ? 0 : pad.top
        stackBottom.constant = compact && row.text.isEmpty ? 0 : -pad.bottom
        stackLeading.constant = pad.left
        stackTrailing.constant = -pad.right
        bubble.layer.cornerRadius = radius
        bubble.backgroundColor = fill
        let prompt = row.role == "user" && row.images.isEmpty
        promptLimit.isActive = prompt
        promptWidth.isActive = prompt
        NSLayoutConstraint.deactivate(wideConstraints)
        wideConstraints.removeAll()
        column.alignment = .fill
        centered.isActive = row.role == "notice" || row.role == "woken"
        body.accessibilityLabel = row.role == "user" ? "You" : name
        body.accessibilityIdentifier = compact ? "transcriptJobOutput" : row.role == "user" ? "sentPrompt" : nil
        var counter = 0
        // Assistant Markdown already attaches `.link` attributes in `Markdown.parts`; avoid synchronous `NSDataDetector`.
        let detectLinks: UIDataDetectorTypes = row.role == "assistant" ? [] : .link
        let activeLinkAttributes: [NSAttributedString.Key: Any] = palette != nil ? linkAttributes : [.foregroundColor: UIColor.tintColor]
        func display(_ value: NSAttributedString, in view: UITextView) -> UITextView {
            let text = NSMutableAttributedString(attributedString: value)
            if row.role == "thinking" { Self.italicize(text) }
            if let find { FindMark.paint(text, query: find.query, counter: &counter, current: find.current) }
            if view.dataDetectorTypes != detectLinks { view.dataDetectorTypes = detectLinks }
            view.attributedText = text
            SyntaxHighlighter.highlightCodeBlocks(in: view)
            view.linkTextAttributes = activeLinkAttributes
            view.delegate = self
            return view
        }
        func recycleBlock(_ block: UIView) {
            if let box = block as? MarkdownTableBox {
                box.grid.recycleCells()
                box.removeFromSuperview()
            } else if let text = block as? UITextView {
                MessageTextViewPool.recycle(text)
            } else {
                block.removeFromSuperview()
            }
        }
        let parts: [Markdown.Part] = if compact && row.text.isEmpty { [] }
            else if row.role == "assistant" { Markdown.parts(row.text, palette: palette, hostReferences: onFileReference != nil) }
            else { [.text(Self.styled(row.text, color: color, mono: mono, small: small, codeFill: surface ?? .themeFill))] }
        let meta = RenderedMeta(
            role: row.role, palette: palette, compact: compact, historyTiming: historyTiming,
            disclosureOpen: disclosure?.open, hasImages: !row.images.isEmpty, hasFind: find != nil)
        let bodyShouldHide = historyTiming || (row.role == "thinking" && disclosure?.open == false)
            || (row.text.isEmpty && !row.images.isEmpty)
        let nextBodyUsesPart0: Bool = if case .text = parts.first { true } else { false }

        var common = 0
        if renderedMeta == meta, find == nil, bodyUsesPart0 == nextBodyUsesPart0 {
            while common < min(renderedParts.count, parts.count), renderedParts[common] == parts[common] {
                let extraIdx = nextBodyUsesPart0 ? common - 1 : common
                if extraIdx >= 0, extraIdx >= extraBlocks.count { break }
                common += 1
            }
        }
        // Rebind scroll closures on retained tables in case the row's key changed during streaming.
        for index in 0..<common {
            let extraIdx = nextBodyUsesPart0 ? index - 1 : index
            if extraIdx >= 0, extraIdx < extraBlocks.count, let box = extraBlocks[extraIdx] as? MarkdownTableBox {
                box.grid.onScroll = { [onTableScroll] in onTableScroll?(index, $0) }
            }
        }
        let tailExtraIdx = nextBodyUsesPart0 ? common - 1 : common
        var reuseTailText = false
        if common > 0, common == parts.count - 1, tailExtraIdx >= 0, tailExtraIdx < extraBlocks.count,
           case .text = parts[common], extraBlocks[tailExtraIdx] is UITextView {
            reuseTailText = true
        }
        let keptPrefixExtras = max(0, nextBodyUsesPart0 ? common - 1 : common)
        let keepExtras = reuseTailText ? keptPrefixExtras + 1 : keptPrefixExtras
        while extraBlocks.count > keepExtras {
            recycleBlock(extraBlocks.removeLast())
        }
        if parts.isEmpty || (common == 0 && !nextBodyUsesPart0) {
            body.isHidden = true
        }
        for index in common..<parts.count {
            let part = parts[index]
            let block: UIView
            switch part {
            case .text(let value):
                if index == 0 {
                    _ = display(value, in: body)
                    body.isHidden = bodyShouldHide
                    continue
                }
                if reuseTailText, index == common, let existing = extraBlocks[tailExtraIdx] as? UITextView {
                    _ = display(value, in: existing)
                    continue
                }
                block = display(value, in: MessageTextViewPool.dequeue())
            case .table(let rows):
                let grid = MarkdownGrid(rows, palette: palette) { display($0, in: MessageTextViewPool.dequeue()) }
                grid.restoredOffset = tableOffsets[index]
                grid.onSelectionLayout = { [weak column] in column?.refreshSelection() }
                grid.onScroll = { [onTableScroll] in onTableScroll?(index, $0) }
                block = MarkdownTableBox(grid, readingColumn: true)
            case .diagram(let source):
                block = DiagramBlockView(source: source)
            }
            column.insertArrangedSubview(block, at: column.arrangedSubviews.count - imageButtons.count)
            extraBlocks.append(block)
        }
        renderedParts = parts
        renderedMeta = meta
        bodyUsesPart0 = nextBodyUsesPart0
        column.selectAcrossBlocks([body] + extraBlocks.map { ($0 as? MarkdownTableBox)?.grid ?? $0 })
        let wide = !row.images.isEmpty || extraBlocks.contains {
            ($0 as? MarkdownTableBox).map { $0.grid.preferredWidth > TranscriptLayout.maxWidth } ?? false
        }
        proseWidth.isActive = !wide
        leading.isActive = !wide && !prompt
        trailing.isActive = !wide
        if wide {
            column.alignment = .center
            wideConstraints = [
                bubble.leadingAnchor.constraint(equalTo: contentView.leadingAnchor, constant: TranscriptLayout.margin + CGFloat(indent) * 14),
                bubble.trailingAnchor.constraint(equalTo: contentView.trailingAnchor, constant: -TranscriptLayout.margin),
            ]
            for block in column.arrangedSubviews where !imageButtons.contains(where: { $0 === block }) {
                let fill = block.widthAnchor.constraint(equalTo: column.widthAnchor)
                if !(block is MarkdownTableBox) {
                    fill.priority = UILayoutPriority(999)
                    wideConstraints.append(block.widthAnchor.constraint(lessThanOrEqualToConstant: TranscriptLayout.maxWidth))
                }
                wideConstraints.append(fill)
            }
            NSLayoutConstraint.activate(wideConstraints)
        }
        if let disclosure {
            var config = UIButton.Configuration.plain()
            config.title = disclosure.title
            config.titleLineBreakMode = compact ? .byTruncatingTail : .byWordWrapping
            config.titleAlignment = .leading
            config.image = UIImage(systemName: disclosure.open ? "chevron.down" : "chevron.forward",
                                   withConfiguration: UIImage.SymbolConfiguration(textStyle: .caption1, scale: .small))
            config.imagePadding = 6
            config.contentInsets = .zero
            config.baseForegroundColor = secondary
            config.titleTextAttributesTransformer = UIConfigurationTextAttributesTransformer { attrs in
                var attrs = attrs
                attrs.font = MobileStyle.font(16, weight: .semibold)
                return attrs
            }
            foldButton.configuration = config
            foldButton.contentHorizontalAlignment = .leading
            foldButton.accessibilityIdentifier = disclosure.identifier
            foldButton.accessibilityLabel = disclosure.title
            foldButton.accessibilityValue = disclosure.open ? "expanded" : "collapsed"
            if !compact { column.insertArrangedSubview(foldButton, at: 1) }
        }
        setNeedsLayout()
    }

    #if DEBUG
    var smokeSelection: UITextInput? { column.smokeSelection }

    func smokeJobReuse(in host: UIView, clock: ElapsedClock) -> String? {
        defer { removeFromSuperview() }
        func fit() {
            let width = host.bounds.width
            let size = contentView.systemLayoutSizeFitting(CGSize(width: width, height: 0),
                withHorizontalFittingPriority: .required, verticalFittingPriority: .fittingSizeLevel)
            frame = CGRect(x: 0, y: 0, width: width, height: size.height)
            setNeedsLayout()
            layoutIfNeeded()
        }
        let summary = Disclosure(title: "Background jobs · 1 running", open: false, identifier: "backgroundJobsToggle", compact: true)
        let job = Row(role: "job", text: "", tool: nil, images: [], startedMs: nil, durationMs: nil)
        let reply = String(repeating: "Checking the remaining jobs before merging. ", count: 7) + "Done."
        for (role, text) in [("user", "Full send"), ("assistant", reply)] {
            host.addSubview(self)
            configure(job, clock: clock, disclosure: summary)
            fit()
            removeFromSuperview()
            prepareForReuse()
            configure(Row(role: role, text: text, tool: nil, images: [], startedMs: nil, durationMs: nil), clock: clock)
            host.addSubview(self)
            fit()
            let width = body.bounds.width
            let height = body.sizeThatFits(CGSize(width: width, height: .greatestFiniteMagnitude)).height
            let promptWidth = ("Full send" as NSString).size(withAttributes: [.font: MobileStyle.body]).width
            if body.isHidden || body.text != text || width < promptWidth || body.bounds.height + 1 < height {
                return "\(role) frame \(body.frame) after job summary"
            }
            removeFromSuperview()
        }
        return nil
    }
    #endif

    func configureImages(_ images: [TranscriptImage], load: (TranscriptImage, TranscriptImageButton) -> Void) {
        guard images != self.images else { return }
        self.images = images
        for button in imageButtons { button.removeFromSuperview() }
        imageButtons = images.map { image in
            var config = UIButton.Configuration.plain()
            config.showsActivityIndicator = true
            config.contentInsets = .zero
            let button = TranscriptImageButton(configuration: config)
            button.accessibilityIdentifier = "transcriptImage"
            button.accessibilityLabel = "Loading attached image"
            column.addArrangedSubview(button)
            button.widthAnchor.constraint(equalTo: column.widthAnchor).isActive = true
            button.setAspect(2 / 3)
            load(image, button)
            return button
        }
    }


    private static func italicize(_ text: NSMutableAttributedString) {
        text.enumerateAttribute(.font, in: NSRange(location: 0, length: text.length)) { value, range, _ in
            guard let font = value as? UIFont,
                  let descriptor = font.fontDescriptor.withSymbolicTraits(.traitItalic) else { return }
            text.addAttribute(.font, value: UIFont(descriptor: descriptor, size: font.pointSize), range: range)
        }
    }

    static func styled(_ text: String, color: UIColor, mono: Bool, small: Bool = false,
                       codeFill: UIColor = .themeFill) -> NSAttributedString {
        let code = MobileStyle.code
        let base = mono ? code : small ? MobileStyle.summary : MobileStyle.body
        let style = NSMutableParagraphStyle()
        style.lineSpacing = small || mono ? 2 : 4
        style.alignment = small ? .center : .natural
        let out = NSMutableAttributedString()
        for (i, part) in text.components(separatedBy: "```").enumerated() {
            if i % 2 == 1 {
                var block = Substring(part)
                if let nl = block.firstIndex(of: "\n"), block[..<nl].count <= 20, !block[..<nl].contains(" ") {
                    block = block[block.index(after: nl)...]
                }
                out.append(NSAttributedString(string: String(block), attributes: [
                    .font: code,
                    .foregroundColor: color,
                    .backgroundColor: codeFill,
                    .paragraphStyle: style,
                ]))
            } else {
                out.append(NSAttributedString(string: part, attributes: [
                    .font: base,
                    .foregroundColor: color,
                    .paragraphStyle: style,
                ]))
            }
        }
        return out
    }

    func textView(_ textView: UITextView, primaryActionFor textItem: UITextItem, defaultAction: UIAction) -> UIAction? {
        guard case .link(let url) = textItem.content else { return defaultAction }
        if let onPullRequest, let link = githubPrLink(url: url.absoluteString) {
            guard !isEditing else { return nil }
            return UIAction(title: "Open Pull Request", image: UIImage(systemName: "arrow.triangle.pull")) { _ in
                onPullRequest(link)
            }
        }
        guard let reference = Markdown.FileReference(url) else { return defaultAction }
        guard !isEditing else { return nil }
        return UIAction(title: "Open Host File", image: UIImage(systemName: "doc.text")) { [weak self] _ in
            self?.onFileReference?(reference)
        }
    }

    func textView(_ textView: UITextView, menuConfigurationFor textItem: UITextItem,
                  defaultMenu: UIMenu) -> UITextItem.MenuConfiguration? {
        guard case .link(let url) = textItem.content, Markdown.FileReference(url) != nil else {
            return UITextItem.MenuConfiguration(menu: defaultMenu)
        }
        return nil
    }

    func textView(
        _ textView: UITextView, editMenuForTextIn range: NSRange, suggestedActions: [UIMenuElement]
    ) -> UIMenu? {
        guard range.length > 0 else { return nil }
        return selectionMenu(textView, suggestedActions: suggestedActions)
    }

    private func selectionMenu(_ input: UIView & UITextInput, suggestedActions: [UIMenuElement]) -> UIMenu {
        let quote = UIAction(title: "Quote", image: UIImage(systemName: "text.quote")) { [weak self, weak input] _ in
            guard let input, let range = input.selectedTextRange, let selected = input.text(in: range) else { return }
            self?.onQuote?(selected)
        }
        let select = UIAction(title: "Select Messages", image: UIImage(systemName: "checkmark.circle")) { [weak self] _ in
            self?.onSelect?()
        }
        let all = UIAction(title: "Select All", attributes: .keepsMenuPresented) { [weak input] _ in
            guard let input else { return }
            input.selectedTextRange = input.textRange(from: input.beginningOfDocument, to: input.endOfDocument)
        }
        return UIMenu(children: [quote, all] + suggestedActions + [select])
    }
}

/// The heading of a work group, an exploration or a run of one job's calls: what it holds and how it went.
final class GroupCell: UITableViewCell, UIContextMenuInteractionDelegate {
    static let reuse = "GroupCell"
    var onToggle: (() -> Void)?
    var onSelect: (() -> Void)?

    private let header = UIControl()
    private let icon = UIImageView()
    private let titleLabel = UILabel.themed()
    private let metaLabel = UILabel.themed()
    private let elapsed = ElapsedLabel()
    private let chevron = UIImageView()
    private var leadingEdge: NSLayoutConstraint!

    override init(style: UITableViewCell.CellStyle, reuseIdentifier: String?) {
        super.init(style: style, reuseIdentifier: reuseIdentifier)
        selectionStyle = .default
        selectedBackgroundView = UIView()
        multipleSelectionBackgroundView = UIView()
        backgroundColor = .clear
        icon.contentMode = .scaleAspectFit
        icon.setContentHuggingPriority(.required, for: .horizontal)
        titleLabel.font = MobileStyle.emphasis
        titleLabel.adjustsFontForContentSizeCategory = true
        titleLabel.numberOfLines = 2
        titleLabel.lineBreakMode = .byTruncatingTail
        titleLabel.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        metaLabel.font = MobileStyle.secondary
        metaLabel.adjustsFontForContentSizeCategory = true
        metaLabel.lineBreakMode = .byTruncatingTail
        metaLabel.textAlignment = .right
        chevron.tintColor = .themeSecondaryLabel
        chevron.contentMode = .scaleAspectFit
        chevron.preferredSymbolConfiguration = UIImage.SymbolConfiguration(textStyle: .caption1, scale: .small)
        chevron.setContentHuggingPriority(.required, for: .horizontal)
        let row = UIStackView(arrangedSubviews: [chevron, icon, titleLabel, metaLabel])
        row.spacing = 8
        row.alignment = .center
        row.isUserInteractionEnabled = false
        row.translatesAutoresizingMaskIntoConstraints = false
        header.addSubview(row)
        let stack = ElapsedHeaderRow(header: header, elapsed: elapsed)
        stack.translatesAutoresizingMaskIntoConstraints = false
        contentView.addSubview(stack)

        header.isAccessibilityElement = true
        header.accessibilityTraits = .button
        header.accessibilityIdentifier = "groupHeader"
        header.addAction(UIAction { [weak self] _ in self?.onToggle?() }, for: .touchUpInside)
        header.addInteraction(UIContextMenuInteraction(delegate: self))
        let reading = TranscriptLayout.readingColumn(in: contentView)
        leadingEdge = stack.leadingAnchor.constraint(equalTo: reading.leadingAnchor, constant: TranscriptLayout.margin)
        NSLayoutConstraint.activate([
            leadingEdge,
            stack.trailingAnchor.constraint(equalTo: reading.trailingAnchor, constant: -TranscriptLayout.margin),
            stack.topAnchor.constraint(equalTo: contentView.topAnchor),
            stack.bottomAnchor.constraint(equalTo: contentView.bottomAnchor),
            header.heightAnchor.constraint(greaterThanOrEqualToConstant: 48),
            row.centerYAnchor.constraint(equalTo: header.centerYAnchor),
            row.topAnchor.constraint(greaterThanOrEqualTo: header.topAnchor, constant: 6),
            row.bottomAnchor.constraint(lessThanOrEqualTo: header.bottomAnchor, constant: -6),
            row.leadingAnchor.constraint(equalTo: header.leadingAnchor, constant: 8),
            row.trailingAnchor.constraint(lessThanOrEqualTo: header.trailingAnchor, constant: -8),
            icon.widthAnchor.constraint(equalToConstant: 20),
            metaLabel.widthAnchor.constraint(lessThanOrEqualTo: header.widthAnchor, multiplier: 0.45),
        ])
    }

    required init?(coder: NSCoder) { fatalError() }

    override func setEditing(_ editing: Bool, animated: Bool) {
        super.setEditing(editing, animated: animated)
        header.isUserInteractionEnabled = !editing
    }

    func configure(_ heading: Heading, open: Bool, indent: Int, clock: ElapsedClock) {
        let palette = DeviceAppearance.customPalette
        let foreground = palette?.text.color
        titleLabel.font = MobileStyle.emphasis
        titleLabel.textColor = foreground ?? .themeLabel
        metaLabel.font = MobileStyle.secondary
        elapsed.refreshFont()
        elapsed.textColor = foreground ?? .themeSecondaryLabel
        chevron.tintColor = foreground ?? .themeSecondaryLabel
        leadingEdge.constant = TranscriptLayout.margin + CGFloat(indent) * 14
        elapsed.configure(open ? nil : heading.timing, clock: clock, label: "Elapsed time")
        let symbol = switch heading.kind {
        case _ where heading.severity == .error: "exclamationmark.circle"
        case _ where heading.running: "circle.dotted"
        case .explore: "magnifyingglass"
        case .job: "person.2"
        default: "clock"
        }
        let tint: UIColor = heading.running ? (palette?.accent.color ?? .tintColor) : (foreground ?? .themeSecondaryLabel)
        icon.image = UIImage(systemName: symbol)
        icon.tintColor = tint
        titleLabel.text = [heading.label, heading.subject].filter { !$0.isEmpty }.joined(separator: " ")
        metaLabel.text = heading.facts
        metaLabel.isHidden = heading.facts.isEmpty
        metaLabel.textColor = foreground ?? tint
        chevron.image = UIImage(systemName: open ? "chevron.down" : "chevron.forward")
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

struct ComposerDraft: Equatable {
    var text = ""
    var pasted: [NSRange] = []
    // Undo or replacing part of a paste must not turn a draft into a shell command.
    var literal = false

    var trimmed: ComposerDraft {
        let source = text as NSString
        let content = source.rangeOfCharacter(from: CharacterSet.whitespacesAndNewlines.inverted)
        guard content.location != NSNotFound else { return ComposerDraft(literal: literal) }
        let newText = text.trimmingCharacters(in: .whitespacesAndNewlines)
        let keep = NSRange(location: content.location, length: newText.utf16.count)
        return ComposerDraft(text: newText, pasted: pasted.compactMap { range in
            let overlap = NSIntersectionRange(keep, range)
            return overlap.length == 0 ? nil : NSRange(location: overlap.location - keep.location, length: overlap.length)
        }, literal: literal)
    }

    var pasteBytes: [PasteRange] {
        let units = text.utf16
        var previous = 0
        var cursor = units.startIndex
        func offset(_ location: Int) -> UInt32? {
            guard location >= previous,
                  let next = units.index(cursor, offsetBy: location - previous, limitedBy: units.endIndex),
                  let byte = next.samePosition(in: text.utf8) else { return nil }
            previous = location
            cursor = next
            return UInt32(exactly: text.utf8.distance(from: text.utf8.startIndex, to: byte))
        }
        return pasted.compactMap { range in
            guard let start = offset(range.location), let end = offset(NSMaxRange(range)), start < end else { return nil }
            return PasteRange(start: start, end: end)
        }
    }

    init(text: String = "", pasted: [NSRange] = [], literal: Bool = false) {
        self.text = text
        self.pasted = pasted
        self.literal = literal
    }

    init(restored: RestoredDraft) {
        text = restored.text
        literal = true
        let bytes = text.utf8
        pasted = restored.pasted.compactMap { range in
            guard range.start < range.end,
                  let start = bytes.index(bytes.startIndex, offsetBy: Int(range.start), limitedBy: bytes.endIndex),
                  let end = bytes.index(start, offsetBy: Int(range.end - range.start), limitedBy: bytes.endIndex),
                  let lower = start.samePosition(in: text.utf16), let upper = end.samePosition(in: text.utf16) else { return nil }
            return NSRange(location: text.utf16.distance(from: text.utf16.startIndex, to: lower),
                           length: text.utf16.distance(from: lower, to: upper))
        }
    }
}

class PromptTextView: UITextView, NSTextStorageDelegate, UITextPasteDelegate {
    var onContentChange: (() -> Void)?
    var onPasteImages: (([UIImage]) -> Void)?
    private var pasted: [NSRange] = []
    private var literal = false
    private var isPasting = false
    private var restoring = false

    var draft: ComposerDraft {
        get { ComposerDraft(text: text ?? "", pasted: pasted, literal: literal) }
        set {
            restoring = true
            pasted = newValue.pasted
            literal = newValue.literal
            text = newValue.text
            restoring = false
        }
    }

    override var text: String! {
        didSet {
            if !restoring {
                pasted = []
                literal = literal || !(text ?? "").isEmpty
            }
            contentChanged()
        }
    }

    func contentChanged() { onContentChange?() }

    init() {
        super.init(frame: .zero, textContainer: nil)
        textStorage.delegate = self
        pasteDelegate = self
    }

    required init?(coder: NSCoder) { fatalError() }

    override func canPerformAction(_ action: Selector, withSender sender: Any?) -> Bool {
        if action == #selector(paste(_:)) {
            guard isEditable else { return false }
            if UIPasteboard.general.hasStrings || (onPasteImages != nil && UIPasteboard.general.hasImages) { return true }
        }
        return super.canPerformAction(action, withSender: sender)
    }

    override func paste(_ sender: Any?) {
        guard isEditable else { return }
        let board = UIPasteboard.general
        let images = onPasteImages != nil && board.hasImages ? board.images : nil
        if let images, !images.isEmpty { onPasteImages?(images) }
        guard board.hasStrings, let string = board.strings?.joined(separator: "\n"), !string.isEmpty else {
            if !board.hasImages {
                literal = true
                super.paste(sender)
            }
            return
        }
        literal = true
        isPasting = true
        insertText(string)
        isPasting = false
    }

    // UIKit can also deliver paste through an item provider rather than the responder.
    func textPasteConfigurationSupporting(_ textPasteConfigurationSupporting: any UITextPasteConfigurationSupporting,
                                           performPasteOf string: NSAttributedString, to range: UITextRange) -> UITextRange {
        guard isEditable, !string.string.isEmpty else { return range }
        let start = offset(from: beginningOfDocument, to: range.start)
        literal = true
        isPasting = true
        replace(range, withText: string.string)
        isPasting = false
        guard let lower = position(from: beginningOfDocument, offset: start),
              let upper = position(from: lower, offset: string.length) else { return range }
        return textRange(from: lower, to: upper) ?? range
    }

    func textStorage(_ textStorage: NSTextStorage, didProcessEditing editedMask: NSTextStorage.EditActions,
                     range: NSRange, changeInLength delta: Int) {
        guard !restoring, editedMask.contains(.editedCharacters) else { return }
        let oldEnd = NSMaxRange(range) - delta
        var spans: [NSRange] = []
        for span in pasted {
            let end = NSMaxRange(span)
            if span.location < range.location, end > oldEnd, range.length == 0 {
                spans.append(NSRange(location: span.location, length: span.length + delta))
                continue
            }
            if span.location < range.location {
                spans.append(NSRange(location: span.location, length: min(end, range.location) - span.location))
            }
            if end > oldEnd {
                let start = max(span.location, oldEnd) + delta
                spans.append(NSRange(location: start, length: end + delta - start))
            }
        }
        if isPasting, range.length > 0 { spans.append(range) }
        pasted = spans.sorted { $0.location < $1.location }
    }
}

final class ComposerTextView: PromptTextView {
    var onSend: (() -> Void)?
    var onHistory: ((Int) -> Void)?
    var canHistoryDown: () -> Bool = { false }
    /// Slash suggestions are on screen: Tab completes, the arrows move the highlight, and Return still sends.
    var suggestionsVisible: () -> Bool = { false }
    var onSuggestionTab: (() -> Void)?
    var onSuggestionStep: ((Int) -> Void)?

    private let placeholderLabel = UILabel.themed()
    private var placeholderTop: NSLayoutConstraint?
    private var lastWidth: CGFloat = 0

    override func contentChanged() {
        refresh()
        super.contentChanged()
    }

    override init() {
        super.init()
        font = MobileStyle.body
        adjustsFontForContentSizeCategory = true
        layer.cornerRadius = 24
        layer.cornerCurve = .continuous
        backgroundColor = .themeSurface
        textColor = .themeLabel
        // No leading inset: the paperclip button beside the view already leaves the gap.
        textContainerInset = UIEdgeInsets(top: 12, left: 0, bottom: 12, right: 12)
        returnKeyType = .default
        placeholderLabel.text = "Message"
        placeholderLabel.font = MobileStyle.body
        placeholderLabel.adjustsFontForContentSizeCategory = true
        placeholderLabel.textColor = .themePlaceholder
        placeholderLabel.translatesAutoresizingMaskIntoConstraints = false
        placeholderLabel.isUserInteractionEnabled = false
        addSubview(placeholderLabel)
        let top = placeholderLabel.topAnchor.constraint(equalTo: topAnchor, constant: textContainerInset.top)
        NSLayoutConstraint.activate([
            placeholderLabel.leadingAnchor.constraint(equalTo: leadingAnchor, constant: textContainer.lineFragmentPadding),
            top,
        ])
        placeholderTop = top
        centerFirstLine()
        registerForTraitChanges([UITraitPreferredContentSizeCategory.self]) { (view: ComposerTextView, _) in view.refresh() }
    }

    private func centerFirstLine() {
        let inset = max(12, (48 - (font?.lineHeight ?? 22)) / 2)
        guard textContainerInset.top != inset else { return }
        textContainerInset.top = inset
        textContainerInset.bottom = inset
        placeholderTop?.constant = inset
    }

    required init?(coder: NSCoder) { fatalError() }

    func refreshTypography() {
        font = MobileStyle.body
        placeholderLabel.font = MobileStyle.body
        refresh()
    }

    func refresh() {
        centerFirstLine()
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
        return CGSize(width: UIView.noIntrinsicMetric, height: min(max(h, 48), maxHeight))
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
        stack.spacing = 10
        stack.translatesAutoresizingMaskIntoConstraints = false
        addSubview(stack)
        NSLayoutConstraint.activate([
            stack.leadingAnchor.constraint(equalTo: contentLayoutGuide.leadingAnchor, constant: 16),
            stack.trailingAnchor.constraint(equalTo: contentLayoutGuide.trailingAnchor, constant: -16),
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

// MARK: approvals and requests

extension UIScrollView {
    @discardableResult
    func fitPrompt(_ content: UIStackView) -> NSLayoutConstraint {
        keyboardDismissMode = .interactive
        content.translatesAutoresizingMaskIntoConstraints = false
        addSubview(content)
        // Fit below the rows' compression resistance and the transcript's preferred reading space.
        let fit = heightAnchor.constraint(equalTo: content.heightAnchor)
        fit.priority = UILayoutPriority(749)
        let readable = heightAnchor.constraint(greaterThanOrEqualToConstant: 80)
        readable.priority = UILayoutPriority(751)
        NSLayoutConstraint.activate([
            readable,
            content.topAnchor.constraint(equalTo: contentLayoutGuide.topAnchor),
            content.bottomAnchor.constraint(equalTo: contentLayoutGuide.bottomAnchor),
            content.leadingAnchor.constraint(equalTo: contentLayoutGuide.leadingAnchor),
            content.trailingAnchor.constraint(equalTo: contentLayoutGuide.trailingAnchor),
            content.widthAnchor.constraint(equalTo: frameLayoutGuide.widthAnchor),
            fit,
        ])
        return fit
    }
}

final class RequestDock: UIView {
    private var displayed: Request?
    var requestID: UInt64? { displayed?.id }
    var onSubmit: (([ReplyChoice]) -> Void)?
    /// The user asked to look at the artifact of an option: question and option, zero-based.
    var onInspect: ((Int, Int) -> Void)?
    /// Fires when the navigation title should refresh.
    var onHeaderChange: ((String) -> Void)?

    private let stepBar = UIView()
    private let stepScroll = UIScrollView()
    private let stepStack = UIStackView()
    private let stepSeparator = UIView()
    private let scroll = UIScrollView()
    private let content = UIStackView()
    private let footer = UIView()
    private let footerSeparator = UIView()
    private let footerStack = UIStackView()
    private let missingButton = UIButton(type: .system)
    private let prevButton = UIButton(type: .system)
    private let skipButton = UIButton(type: .system)
    private let nextButton = UIButton(type: .system)
    private let submitButton = UIButton(type: .system)

    private var questions: [Question] = []
    private var questionPages: [UIView] = []
    private var skippedLabels: [UILabel] = []
    private var stepButtons: [UIButton] = []
    private var optionButtons: [[UIButton]] = []
    private var fields: [UITextField] = []
    private var skipped: Set<Int> = []
    private(set) var currentIndex = 0

    override init(frame: CGRect) {
        super.init(frame: frame)
        backgroundColor = .themeBackground
        accessibilityIdentifier = "request"
        registerForTraitChanges([UITraitUserInterfaceStyle.self, UITraitAccessibilityContrast.self, ThemeTrait.self]) { (self: Self, _) in
            self.refreshChrome()
        }

        stepScroll.showsHorizontalScrollIndicator = false
        stepScroll.alwaysBounceHorizontal = true
        stepScroll.translatesAutoresizingMaskIntoConstraints = false
        stepStack.axis = .horizontal
        stepStack.spacing = 8
        stepStack.alignment = .center
        stepStack.isLayoutMarginsRelativeArrangement = true
        stepStack.directionalLayoutMargins = NSDirectionalEdgeInsets(top: 8, leading: 16, bottom: 8, trailing: 16)
        stepStack.translatesAutoresizingMaskIntoConstraints = false
        stepScroll.addSubview(stepStack)
        stepSeparator.backgroundColor = .themeSeparator
        stepSeparator.translatesAutoresizingMaskIntoConstraints = false
        stepBar.backgroundColor = .themeBackground
        stepBar.translatesAutoresizingMaskIntoConstraints = false
        stepBar.addSubview(stepScroll)
        stepBar.addSubview(stepSeparator)
        NSLayoutConstraint.activate([
            stepScroll.topAnchor.constraint(equalTo: stepBar.topAnchor),
            stepScroll.leadingAnchor.constraint(equalTo: stepBar.leadingAnchor),
            stepScroll.trailingAnchor.constraint(equalTo: stepBar.trailingAnchor),
            stepScroll.bottomAnchor.constraint(equalTo: stepSeparator.topAnchor),
            stepStack.topAnchor.constraint(equalTo: stepScroll.contentLayoutGuide.topAnchor),
            stepStack.bottomAnchor.constraint(equalTo: stepScroll.contentLayoutGuide.bottomAnchor),
            stepStack.leadingAnchor.constraint(equalTo: stepScroll.contentLayoutGuide.leadingAnchor),
            stepStack.trailingAnchor.constraint(equalTo: stepScroll.contentLayoutGuide.trailingAnchor),
            stepStack.heightAnchor.constraint(equalTo: stepScroll.frameLayoutGuide.heightAnchor),
            stepSeparator.leadingAnchor.constraint(equalTo: stepBar.leadingAnchor),
            stepSeparator.trailingAnchor.constraint(equalTo: stepBar.trailingAnchor),
            stepSeparator.bottomAnchor.constraint(equalTo: stepBar.bottomAnchor),
            stepSeparator.heightAnchor.constraint(equalToConstant: 1 / max(1, traitCollection.displayScale)),
        ])

        content.axis = .vertical
        content.spacing = 10
        content.isLayoutMarginsRelativeArrangement = true
        content.directionalLayoutMargins = NSDirectionalEdgeInsets(top: 12, leading: 16, bottom: 16, trailing: 16)
        content.translatesAutoresizingMaskIntoConstraints = false
        scroll.keyboardDismissMode = .interactive
        scroll.contentInsetAdjustmentBehavior = .never
        scroll.translatesAutoresizingMaskIntoConstraints = false
        scroll.addSubview(content)
        NSLayoutConstraint.activate([
            content.topAnchor.constraint(equalTo: scroll.contentLayoutGuide.topAnchor),
            content.bottomAnchor.constraint(equalTo: scroll.contentLayoutGuide.bottomAnchor),
            content.leadingAnchor.constraint(equalTo: scroll.contentLayoutGuide.leadingAnchor),
            content.trailingAnchor.constraint(equalTo: scroll.contentLayoutGuide.trailingAnchor),
            content.widthAnchor.constraint(equalTo: scroll.frameLayoutGuide.widthAnchor),
        ])
        NotificationCenter.default.addObserver(self, selector: #selector(revealAnswer),
                                               name: UIResponder.keyboardDidShowNotification, object: nil)

        var missing = UIButton.Configuration.plain()
        missing.contentInsets = NSDirectionalEdgeInsets(top: 4, leading: 0, bottom: 4, trailing: 0)
        missing.titleTextAttributesTransformer = UIConfigurationTextAttributesTransformer { attrs in
            var attrs = attrs
            attrs.font = MobileStyle.secondary
            return attrs
        }
        missingButton.configuration = missing
        missingButton.contentHorizontalAlignment = .leading
        missingButton.accessibilityIdentifier = "missingQuestion"
        missingButton.isHidden = true
        missingButton.addAction(UIAction { [weak self] _ in self?.jumpToFirstIncomplete() }, for: .touchUpInside)

        var prev = UIButton.Configuration.tinted()
        prev.title = "Back"
        prev.image = UIImage(systemName: "chevron.left")
        prev.imagePadding = 4
        prev.baseBackgroundColor = .themeStrongFill
        prev.baseForegroundColor = .themeLabel
        prev.titleTextAttributesTransformer = UIConfigurationTextAttributesTransformer { attrs in
            var attrs = attrs
            attrs.font = MobileStyle.emphasis
            return attrs
        }
        prevButton.configuration = prev
        prevButton.accessibilityIdentifier = "prevQuestion"
        prevButton.heightAnchor.constraint(greaterThanOrEqualToConstant: 48).isActive = true
        prevButton.addAction(UIAction { [weak self] _ in self?.step(by: -1) }, for: .touchUpInside)

        var skip = UIButton.Configuration.plain()
        skip.title = "Skip"
        skip.baseForegroundColor = .themeSecondaryLabel
        skip.titleTextAttributesTransformer = UIConfigurationTextAttributesTransformer { attrs in
            var attrs = attrs
            attrs.font = MobileStyle.summary
            return attrs
        }
        skipButton.configuration = skip
        skipButton.accessibilityIdentifier = "skipQuestion"
        skipButton.heightAnchor.constraint(greaterThanOrEqualToConstant: 48).isActive = true
        skipButton.addAction(UIAction { [weak self] _ in self?.skipCurrent() }, for: .touchUpInside)

        var next = UIButton.Configuration.filled()
        next.title = "Next"
        next.image = UIImage(systemName: "chevron.right")
        next.imagePlacement = .trailing
        next.imagePadding = 6
        next.baseBackgroundColor = .themeLabel
        next.baseForegroundColor = .themeBackground
        next.titleTextAttributesTransformer = UIConfigurationTextAttributesTransformer { attrs in
            var attrs = attrs
            attrs.font = MobileStyle.emphasis
            return attrs
        }
        nextButton.configuration = next
        nextButton.accessibilityIdentifier = "nextQuestion"
        nextButton.heightAnchor.constraint(greaterThanOrEqualToConstant: 48).isActive = true
        nextButton.addAction(UIAction { [weak self] _ in self?.step(by: 1) }, for: .touchUpInside)

        var submit = UIButton.Configuration.filled()
        submit.title = "Submit"
        submit.baseBackgroundColor = .themeLabel
        submit.baseForegroundColor = .themeBackground
        submit.titleTextAttributesTransformer = UIConfigurationTextAttributesTransformer { attrs in
            var attrs = attrs
            attrs.font = MobileStyle.emphasis
            return attrs
        }
        submitButton.configuration = submit
        submitButton.accessibilityIdentifier = "submitRequest"
        submitButton.heightAnchor.constraint(greaterThanOrEqualToConstant: 48).isActive = true
        submitButton.addAction(UIAction { [weak self] _ in self?.submit() }, for: .touchUpInside)

        let actions = UIStackView(arrangedSubviews: [prevButton, UIView(), skipButton, nextButton, submitButton])
        actions.axis = .horizontal
        actions.spacing = 8
        actions.alignment = .center

        footerStack.axis = .vertical
        footerStack.spacing = 6
        footerStack.addArrangedSubview(missingButton)
        footerStack.addArrangedSubview(actions)
        footerStack.translatesAutoresizingMaskIntoConstraints = false

        footerSeparator.backgroundColor = .themeSeparator
        footerSeparator.translatesAutoresizingMaskIntoConstraints = false
        footer.backgroundColor = .themeBackground
        footer.translatesAutoresizingMaskIntoConstraints = false
        footer.addSubview(footerSeparator)
        footer.addSubview(footerStack)
        NSLayoutConstraint.activate([
            footerSeparator.topAnchor.constraint(equalTo: footer.topAnchor),
            footerSeparator.leadingAnchor.constraint(equalTo: footer.leadingAnchor),
            footerSeparator.trailingAnchor.constraint(equalTo: footer.trailingAnchor),
            footerSeparator.heightAnchor.constraint(equalToConstant: 1 / max(1, traitCollection.displayScale)),
            footerStack.topAnchor.constraint(equalTo: footerSeparator.bottomAnchor, constant: 10),
            footerStack.leadingAnchor.constraint(equalTo: footer.leadingAnchor, constant: 16),
            footerStack.trailingAnchor.constraint(equalTo: footer.trailingAnchor, constant: -16),
            footerStack.bottomAnchor.constraint(equalTo: footer.bottomAnchor, constant: -10),
        ])

        let root = UIStackView(arrangedSubviews: [stepBar, scroll, footer])
        root.axis = .vertical
        root.translatesAutoresizingMaskIntoConstraints = false
        addSubview(root)
        NSLayoutConstraint.activate([
            root.topAnchor.constraint(equalTo: topAnchor),
            root.leadingAnchor.constraint(equalTo: leadingAnchor),
            root.trailingAnchor.constraint(equalTo: trailingAnchor),
            root.bottomAnchor.constraint(equalTo: bottomAnchor),
        ])
    }

    required init?(coder: NSCoder) { fatalError() }

    private static func showsDocument(_ request: Request) -> Bool {
        guard request.questions.count == 1, let text = request.questions.first?.text else { return false }
        return text.count > 280 || text.hasPrefix("# ") || text.contains("\n# ")
    }

    var currentHeaderTitle: String {
        guard let displayed, questions.indices.contains(currentIndex) else { return "Question" }
        let header = questions[currentIndex].header
        if questions.count <= 1 {
            return displayed.title.isEmpty ? (header.isEmpty ? "Question" : header) : displayed.title
        }
        let position = "\(currentIndex + 1) of \(questions.count)"
        return header.isEmpty ? "Question \(position)" : "\(position) · \(header)"
    }

    var returnButtonTitle: String {
        guard questions.count > 1 else { return "Return to question" }
        let done = questions.indices.filter { isAnswered($0) }.count
        return "Return to questions (\(done)/\(questions.count))"
    }

    func configure(_ request: Request) {
        guard request != displayed else { return }
        displayed = request
        questions = request.questions
        questionPages = []
        skippedLabels = []
        stepButtons = []
        optionButtons = []
        fields = []
        skipped = []
        currentIndex = 0
        content.arrangedSubviews.forEach { $0.removeFromSuperview() }
        stepStack.arrangedSubviews.forEach { $0.removeFromSuperview() }

        let document = Self.showsDocument(request)
        stepBar.isHidden = request.questions.count <= 1
        for (q, question) in request.questions.enumerated() {
            if request.questions.count > 1 {
                let pill = UIButton(type: .system)
                pill.accessibilityIdentifier = "questionStep-\(q)"
                pill.heightAnchor.constraint(greaterThanOrEqualToConstant: 36).isActive = true
                pill.addAction(UIAction { [weak self] _ in self?.showStep(q) }, for: .touchUpInside)
                stepButtons.append(pill)
                stepStack.addArrangedSubview(pill)
            }

            let page = UIStackView()
            page.axis = .vertical
            page.spacing = 10

            if !question.context.isEmpty {
                page.addArrangedSubview(contextBody(question.context))
            }
            page.addArrangedSubview(questionBody(question.text, document: document))
            if question.multi {
                let hint = UILabel.themed()
                hint.text = "Select all that apply"
                hint.font = MobileStyle.secondary
                hint.textColor = .themeSecondaryLabel
                hint.adjustsFontForContentSizeCategory = true
                page.addArrangedSubview(hint)
            }
            let skippedLabel = UILabel.themed()
            skippedLabel.text = "Skipped — choose an option or type below to answer"
            skippedLabel.font = MobileStyle.secondary
            skippedLabel.textColor = .themeSecondaryLabel
            skippedLabel.adjustsFontForContentSizeCategory = true
            skippedLabel.numberOfLines = 0
            skippedLabel.isHidden = true
            skippedLabels.append(skippedLabel)
            page.addArrangedSubview(skippedLabel)

            var buttons: [UIButton] = []
            for (o, option) in question.options.enumerated() {
                var config = UIButton.Configuration.plain()
                let lines = option.split(separator: "\n", maxSplits: 1, omittingEmptySubsequences: false)
                let parts = String(lines.first ?? "").components(separatedBy: " — ")
                config.title = parts.first
                let details = ([parts.dropFirst().joined(separator: " — ")] + lines.dropFirst().map(String.init))
                    .filter { !$0.isEmpty }.joined(separator: "\n")
                config.subtitle = details.isEmpty ? nil : details
                config.subtitleLineBreakMode = .byWordWrapping
                config.titleTextAttributesTransformer = UIConfigurationTextAttributesTransformer { attrs in
                    var attrs = attrs
                    attrs.font = MobileStyle.emphasis
                    return attrs
                }
                config.subtitleTextAttributesTransformer = UIConfigurationTextAttributesTransformer { attrs in
                    var attrs = attrs
                    attrs.font = MobileStyle.secondary
                    attrs.foregroundColor = .themeSecondaryLabel
                    return attrs
                }
                config.titleAlignment = .leading
                config.titleLineBreakMode = .byWordWrapping
                config.image = UIImage(systemName: question.multi ? "square" : "circle")
                config.imagePadding = 10
                config.contentInsets = NSDirectionalEdgeInsets(top: 10, leading: 12, bottom: 10, trailing: 12)
                config.baseForegroundColor = .themeLabel
                config.background.cornerRadius = 12
                config.background.backgroundColor = .themeSurface
                config.background.strokeColor = .themeSeparator
                config.background.strokeWidth = 1 / max(1, traitCollection.displayScale)
                let button = UIButton(configuration: config)
                button.contentHorizontalAlignment = .leading
                button.heightAnchor.constraint(greaterThanOrEqualToConstant: 48).isActive = true
                button.accessibilityIdentifier = "option-\(q)-\(o)"
                button.addAction(UIAction { [weak self, weak button] _ in
                    guard let self, let button else { return }
                    self.toggle(q, button)
                }, for: .touchUpInside)
                buttons.append(button)
                page.addArrangedSubview(button)
                if question.artifacts.indices.contains(o), let artifact = question.artifacts[o] {
                    page.setCustomSpacing(4, after: button)
                    page.addArrangedSubview(inspectButton(q, o, artifact))
                } else if o + 1 < question.options.count {
                    page.setCustomSpacing(8, after: button)
                }
            }
            optionButtons.append(buttons)

            let field = UITextField()
            field.applyThemedBorder()
            field.heightAnchor.constraint(greaterThanOrEqualToConstant: 48).isActive = true
            field.placeholder = question.options.isEmpty ? "Answer" : "Other or note"
            field.font = MobileStyle.body
            field.adjustsFontForContentSizeCategory = true
            field.accessibilityIdentifier = "answer-\(q)"
            field.returnKeyType = .done
            field.addAction(UIAction { [weak field] _ in field?.resignFirstResponder() }, for: .primaryActionTriggered)
            field.addAction(UIAction { [weak self] _ in
                guard let self else { return }
                self.skipped.remove(q)
                self.refresh()
            }, for: .editingChanged)
            field.addTarget(self, action: #selector(revealAnswer), for: [.editingDidBegin, .editingChanged])
            fields.append(field)
            page.addArrangedSubview(field)

            questionPages.append(page)
            content.addArrangedSubview(page)
        }
        showStep(0)
    }

    private func contextBody(_ text: String) -> UIView {
        if !text.contains("\n") && !text.contains("](") {
            let label = UILabel.themed()
            label.font = MobileStyle.secondary
            label.textColor = .themeSecondaryLabel
            label.adjustsFontForContentSizeCategory = true
            label.numberOfLines = 0
            label.text = text
            return label
        }
        func richText(_ value: NSAttributedString) -> UITextView {
            let view = messageTextView()
            let styled = NSMutableAttributedString(attributedString: value)
            let range = NSRange(location: 0, length: styled.length)
            styled.addAttribute(.foregroundColor, value: UIColor.themeSecondaryLabel, range: range)
            view.attributedText = styled
            return view
        }
        func populate(_ stack: UIStackView) {
            stack.arrangedSubviews.forEach { $0.removeFromSuperview() }
            for part in Markdown.parts(text) {
                switch part {
                case .text(let value): stack.addArrangedSubview(richText(value))
                case .table(let rows): stack.addArrangedSubview(MarkdownTableBox(MarkdownGrid(rows, makeCell: richText)))
                case .diagram(let source): stack.addArrangedSubview(DiagramBlockView(source: source))
                }
            }
        }
        let stack = UIStackView()
        stack.axis = .vertical
        stack.spacing = 8
        populate(stack)
        stack.registerForTraitChanges([UITraitPreferredContentSizeCategory.self]) { (stack: UIStackView, _) in populate(stack) }
        return stack
    }

    private func questionBody(_ text: String, document: Bool) -> UIView {
        if !document && !text.contains("\n") && !text.contains("](") {
            let view = messageTextView()
            view.font = MobileStyle.heading
            view.text = text
            return view
        }
        func richText(_ value: NSAttributedString) -> UITextView {
            let view = messageTextView()
            view.attributedText = value
            return view
        }
        func populate(_ stack: UIStackView) {
            stack.arrangedSubviews.forEach { $0.removeFromSuperview() }
            for part in Markdown.parts(text) {
                switch part {
                case .text(let value):
                    stack.addArrangedSubview(richText(value))
                case .table(let rows):
                    stack.addArrangedSubview(MarkdownTableBox(MarkdownGrid(rows, makeCell: richText)))
                case .diagram(let source):
                    stack.addArrangedSubview(DiagramBlockView(source: source))
                }
            }
        }
        let card = UIStackView()
        card.spacing = 10
        populate(card)
        card.registerForTraitChanges([UITraitPreferredContentSizeCategory.self]) { (stack: UIStackView, _) in populate(stack) }
        card.axis = .vertical
        guard document else { return card }
        card.isLayoutMarginsRelativeArrangement = true
        card.directionalLayoutMargins = NSDirectionalEdgeInsets(top: 12, leading: 12, bottom: 12, trailing: 12)
        card.backgroundColor = .themeFill
        card.layer.cornerCurve = .continuous
        card.layer.cornerRadius = 10
        return card
    }

    @objc private func revealAnswer() {
        guard let active = fields.first(where: { $0.isFirstResponder }) else { return }
        layoutIfNeeded()
        let rect = active.convert(active.bounds, to: scroll)
        scroll.scrollRectToVisible(rect.insetBy(dx: 0, dy: -8), animated: false)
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
        config.titleLineBreakMode = .byWordWrapping
        config.titleTextAttributesTransformer = UIConfigurationTextAttributesTransformer { attrs in
            var attrs = attrs
            attrs.font = MobileStyle.secondary
            return attrs
        }
        let button = UIButton(configuration: config)
        button.contentHorizontalAlignment = .leading
        button.heightAnchor.constraint(greaterThanOrEqualToConstant: 48).isActive = true
        button.isEnabled = viewable
        button.accessibilityIdentifier = "artifact-\(q)-\(o)"
        button.addAction(UIAction { [weak self] _ in self?.onInspect?(q, o) }, for: .touchUpInside)
        return button
    }

    /// Looks at the artifact of option `n` of the current question: the keyboard's way in.
    func inspectOption(_ n: Int) {
        guard questions.indices.contains(currentIndex),
              questions[currentIndex].artifacts.indices.contains(n),
              let artifact = questions[currentIndex].artifacts[n],
              Self.inspectTitle(artifact).viewable else { return }
        onInspect?(currentIndex, n)
    }

    func showStep(_ index: Int) {
        guard questions.indices.contains(index) else { return }
        endEditing(true)
        currentIndex = index
        for (i, page) in questionPages.enumerated() {
            page.isHidden = i != index
        }
        scroll.setContentOffset(.zero, animated: false)
        refresh()
        if stepButtons.indices.contains(index) {
            layoutIfNeeded()
            let rect = stepButtons[index].convert(stepButtons[index].bounds, to: stepScroll)
            stepScroll.scrollRectToVisible(rect.insetBy(dx: -16, dy: 0), animated: true)
        }
    }

    func step(by delta: Int) {
        let target = currentIndex + delta
        guard questions.indices.contains(target) else { return }
        showStep(target)
    }

    private func skipCurrent() {
        guard questions.indices.contains(currentIndex), questions[currentIndex].skippable else { return }
        if questions.count == 1 {
            onSubmit?([ReplyChoice(indices: [], text: "")])
            return
        }
        let multi = questions[currentIndex].multi
        optionButtons[currentIndex].forEach { setSelected($0, false, multi: multi) }
        fields[currentIndex].text = nil
        skipped.insert(currentIndex)
        if currentIndex + 1 < questions.count {
            showStep(currentIndex + 1)
        } else {
            refresh()
        }
    }

    private func jumpToFirstIncomplete() {
        guard let index = questions.indices.first(where: { !isAnswered($0) }) else { return }
        showStep(index)
    }

    private func toggle(_ q: Int, _ button: UIButton) {
        let multi = questions[q].multi
        if !multi { optionButtons[q].filter { $0 !== button }.forEach { setSelected($0, false, multi: false) } }
        setSelected(button, !button.isSelected, multi: multi)
        skipped.remove(q)
        refresh()
    }

    private func setSelected(_ button: UIButton, _ on: Bool, multi: Bool) {
        button.isSelected = on
        var config = button.configuration
        config?.image = UIImage(systemName: on ? (multi ? "checkmark.square.fill" : "largecircle.fill.circle")
                                               : (multi ? "square" : "circle"))
        config?.background.backgroundColor = on ? .themeStrongFill : .themeSurface
        config?.background.strokeColor = on ? .themeLabel : .themeSeparator
        config?.background.strokeWidth = on ? 1.5 : 1 / max(1, traitCollection.displayScale)
        button.configuration = config
        button.accessibilityTraits = on ? [.button, .selected] : .button
    }

    private func choice(at q: Int) -> ReplyChoice {
        let picked = optionButtons[q].enumerated().filter { $0.element.isSelected }.map { UInt32($0.offset) }
        return ReplyChoice(indices: picked, text: (fields[q].text ?? "").trimmingCharacters(in: .whitespacesAndNewlines))
    }

    private func choices() -> [ReplyChoice] {
        questions.indices.map { choice(at: $0) }
    }

    private func isAnswered(_ q: Int) -> Bool {
        let c = choice(at: q)
        return !c.indices.isEmpty || !c.text.isEmpty || (questions[q].skippable && skipped.contains(q))
    }

    var isComplete: Bool { !questions.isEmpty && questions.indices.allSatisfy { isAnswered($0) } }

    private func refreshChrome() {
        backgroundColor = .themeBackground
        stepBar.backgroundColor = .themeBackground
        footer.backgroundColor = .themeBackground
        stepSeparator.backgroundColor = .themeSeparator
        footerSeparator.backgroundColor = .themeSeparator
        for (q, buttons) in optionButtons.enumerated() {
            let multi = questions[q].multi
            for button in buttons { setSelected(button, button.isSelected, multi: multi) }
        }
        refreshStepPills()
    }

    private func refreshStepPills() {
        for (q, pill) in stepButtons.enumerated() {
            let active = q == currentIndex
            let answered = isAnswered(q)
            let wasSkipped = skipped.contains(q)
            let header = questions[q].header
            var config = UIButton.Configuration.filled()
            config.cornerStyle = .capsule
            config.contentInsets = NSDirectionalEdgeInsets(top: 6, leading: 12, bottom: 6, trailing: 12)
            config.title = header.isEmpty ? "\(q + 1)" : "\(q + 1) · \(header)"
            config.imagePadding = 5
            if wasSkipped {
                config.image = UIImage(systemName: "forward.end")
            } else if answered {
                config.image = UIImage(systemName: "checkmark")
            }
            config.preferredSymbolConfigurationForImage = UIImage.SymbolConfiguration(pointSize: 11, weight: .semibold)
            config.titleTextAttributesTransformer = UIConfigurationTextAttributesTransformer { attrs in
                var attrs = attrs
                attrs.font = MobileStyle.secondary
                return attrs
            }
            if active {
                config.baseBackgroundColor = .themeLabel
                config.baseForegroundColor = .themeBackground
            } else if answered {
                config.baseBackgroundColor = .themeStrongFill
                config.baseForegroundColor = .themeLabel
            } else {
                config.baseBackgroundColor = .themeSurface
                config.baseForegroundColor = .themeSecondaryLabel
            }
            pill.configuration = config
            pill.accessibilityTraits = active ? [.button, .selected] : .button
        }
    }

    private func refresh() {
        let multiStep = questions.count > 1
        let isLast = !questions.isEmpty && currentIndex == questions.count - 1
        prevButton.isHidden = !multiStep
        prevButton.isEnabled = currentIndex > 0
        skipButton.isHidden = !questions.indices.contains(currentIndex) || !questions[currentIndex].skippable
        nextButton.isHidden = !multiStep || isLast
        submitButton.isHidden = !isLast
        submitButton.isEnabled = isComplete
        for (q, label) in skippedLabels.enumerated() {
            label.isHidden = !skipped.contains(q)
        }
        if multiStep, isLast, !isComplete,
           let missing = questions.indices.first(where: { $0 != currentIndex && !isAnswered($0) }) {
            let header = questions[missing].header
            let name = header.isEmpty ? "Question \(missing + 1)" : "Question \(missing + 1) (\(header))"
            missingButton.configuration?.title = "\(name) still needs an answer →"
            missingButton.isHidden = false
        } else {
            missingButton.isHidden = true
        }
        refreshStepPills()
        onHeaderChange?(currentHeaderTitle)
    }

    /// Selects option `n` (zero-based) of the current question.
    func selectOption(_ n: Int) {
        guard optionButtons.indices.contains(currentIndex), n < optionButtons[currentIndex].count else { return }
        toggle(currentIndex, optionButtons[currentIndex][n])
    }

    func primaryAction() {
        if currentIndex + 1 < questions.count {
            step(by: 1)
        } else {
            submit()
        }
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

final class SuggestionList: UIView {
    var onPick: ((Int) -> Void)?
    private let scroll = UIScrollView()
    private let rows = UIStackView()
    private var reveal: UIView?

    override init(frame: CGRect) {
        super.init(frame: frame)
        rows.axis = .vertical
        rows.isLayoutMarginsRelativeArrangement = true
        rows.directionalLayoutMargins = NSDirectionalEdgeInsets(top: 4, leading: 4, bottom: 4, trailing: 4)
        rows.translatesAutoresizingMaskIntoConstraints = false
        scroll.backgroundColor = .themeSurface
        scroll.layer.cornerRadius = 12
        scroll.layer.cornerCurve = .continuous
        scroll.translatesAutoresizingMaskIntoConstraints = false
        scroll.addSubview(rows)
        addSubview(scroll)
        let fit = scroll.heightAnchor.constraint(equalTo: rows.heightAnchor)
        fit.priority = UILayoutPriority(749)
        let cap = scroll.heightAnchor.constraint(lessThanOrEqualToConstant: 208)
        cap.priority = UILayoutPriority(999)
        NSLayoutConstraint.activate([
            scroll.topAnchor.constraint(equalTo: topAnchor),
            scroll.leadingAnchor.constraint(equalTo: leadingAnchor, constant: TranscriptLayout.margin),
            scroll.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -TranscriptLayout.margin),
            scroll.bottomAnchor.constraint(equalTo: bottomAnchor),
            rows.topAnchor.constraint(equalTo: scroll.contentLayoutGuide.topAnchor),
            rows.leadingAnchor.constraint(equalTo: scroll.contentLayoutGuide.leadingAnchor),
            rows.trailingAnchor.constraint(equalTo: scroll.contentLayoutGuide.trailingAnchor),
            rows.bottomAnchor.constraint(equalTo: scroll.contentLayoutGuide.bottomAnchor),
            rows.widthAnchor.constraint(equalTo: scroll.frameLayoutGuide.widthAnchor),
            fit, cap,
        ])
        accessibilityIdentifier = "suggestions"
        isHidden = true
    }

    required init?(coder: NSCoder) { fatalError() }

    override func layoutSubviews() {
        super.layoutSubviews()
        guard scroll.bounds.height > 0, let reveal else { return }
        scroll.layoutIfNeeded()
        scroll.scrollRectToVisible(reveal.convert(reveal.bounds, to: scroll), animated: false)
        self.reveal = nil
    }

    /// One row per command; one that this client cannot run is dimmed and says why.
    func show(_ items: [Suggestion], selected: Int) {
        reveal = nil
        rows.arrangedSubviews.forEach { $0.removeFromSuperview() }
        isHidden = items.isEmpty
        for (i, item) in items.enumerated() {
            var config = UIButton.Configuration.plain()
            config.title = "/\(item.name)"
            config.subtitle = item.available ? item.desc : "Unavailable: \(item.note)"
            config.titleAlignment = .leading
            config.titleLineBreakMode = .byWordWrapping
            config.subtitleLineBreakMode = .byWordWrapping
            config.baseForegroundColor = item.available ? .themeLabel : .themeSecondaryLabel
            config.titleTextAttributesTransformer = UIConfigurationTextAttributesTransformer { attrs in
                var attrs = attrs
                attrs.font = MobileStyle.emphasis
                return attrs
            }
            config.subtitleTextAttributesTransformer = UIConfigurationTextAttributesTransformer { attrs in
                var attrs = attrs
                attrs.font = MobileStyle.secondary
                attrs.foregroundColor = UIColor.themeSecondaryLabel
                return attrs
            }
            config.contentInsets = NSDirectionalEdgeInsets(top: 6, leading: 10, bottom: 6, trailing: 10)
            config.background.cornerRadius = 8
            config.background.backgroundColor = i == selected ? .themeStrongFill : .clear
            let button = UIButton(configuration: config)
            button.contentHorizontalAlignment = .leading
            button.heightAnchor.constraint(greaterThanOrEqualToConstant: 48).isActive = true
            button.isEnabled = item.available
            if i == selected { button.accessibilityTraits.insert(.selected) }
            button.accessibilityIdentifier = "suggestion-\(item.name)"
            button.accessibilityLabel = item.available ? "/\(item.name), \(item.desc)" : "/\(item.name), unavailable. \(item.note)"
            button.addAction(UIAction { [weak self] _ in self?.onPick?(i) }, for: .touchUpInside)
            rows.addArrangedSubview(button)
            if i == selected { reveal = button }
        }
        setNeedsLayout()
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
    private let shareable: Bool

    init(content: ArtifactContent, onRemove: (() -> Void)? = nil, shareable: Bool = false) {
        self.content = content
        self.onRemove = onRemove
        self.shareable = shareable
        super.init(nibName: nil, bundle: nil)
        title = content.name
    }

    required init?(coder: NSCoder) { fatalError() }

    override var canBecomeFirstResponder: Bool { true }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .themeBackground
        view.accessibilityIdentifier = "artifactViewer"
        navigationItem.rightBarButtonItem = UIBarButtonItem(
            title: "Close", primaryAction: UIAction { [weak self] _ in self?.dismiss(animated: true) })
        navigationItem.rightBarButtonItem?.accessibilityIdentifier = "closeArtifact"
        if let onRemove {
            let remove = UIBarButtonItem(title: "Remove", primaryAction: UIAction { [weak self] _ in
                self?.dismiss(animated: true) { onRemove() }
            })
            remove.tintColor = .themeRed
            remove.accessibilityIdentifier = "removeFromPreview"
            navigationItem.leftBarButtonItem = remove
        }
        if let data = content.image, let image = UIImage(data: data) {
            if shareable {
                let share = UIBarButtonItem(image: UIImage(systemName: "square.and.arrow.up"), primaryAction: UIAction { [weak self] _ in
                    self?.shareOriginal()
                })
                share.accessibilityLabel = "Share or save original"
                share.accessibilityIdentifier = "sharePresentedOriginal"
                navigationItem.leftBarButtonItem = share
            }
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
        } else if content.mimeType == "text/markdown", let source = content.text {
            scroll.accessibilityIdentifier = "artifactMarkdown"
            layoutReportReader(PresentedReportBody([.markdown(text: source)], preview: false, access: .none), in: scroll, of: view)
        } else {
            let text = UITextView.themed()
            text.isEditable = false
            text.alwaysBounceVertical = true
            text.font = MobileStyle.code
            text.adjustsFontForContentSizeCategory = true
            text.textContainerInset = UIEdgeInsets(top: 16, left: 16, bottom: 16, right: 16)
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
        var routes: [(DeviceShortcut, Selector)] = [(.closePreview, #selector(close))]
        if content.image != nil {
            routes += [(.zoomIn, #selector(zoomIn)), (.zoomOut, #selector(zoomOut)), (.actualFit, #selector(zoomReset))]
        }
        return routes.compactMap { $0.0.command(action: $0.1) }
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

    private func shareOriginal() {
        guard let data = content.image else { return }
        let ext: String = switch content.mimeType {
        case "image/jpeg": "jpg"
        case "image/gif": "gif"
        case "image/webp": "webp"
        default: "png"
        }
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString, isDirectory: true)
        let file = directory.appendingPathComponent("Image.\(ext)")
        do {
            try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: false)
            try data.write(to: file, options: [.atomic, .completeFileProtection])
        } catch {
            try? FileManager.default.removeItem(at: directory)
            presentError(error, from: self, title: "Cannot share image")
            return
        }
        let sheet = UIActivityViewController(activityItems: [file], applicationActivities: nil)
        sheet.popoverPresentationController?.sourceItem = navigationItem.leftBarButtonItem
        sheet.completionWithItemsHandler = { _, _, _, _ in try? FileManager.default.removeItem(at: directory) }
        present(sheet, animated: true)
    }

    @objc private func close() { dismiss(animated: true) }
    @objc private func zoomIn() { scroll.setZoomScale(min(scroll.zoomScale * 1.5, scroll.maximumZoomScale), animated: true) }
    @objc private func zoomOut() { scroll.setZoomScale(max(scroll.zoomScale / 1.5, scroll.minimumZoomScale), animated: true) }
    @objc private func zoomReset() { scroll.setZoomScale(1, animated: true) }
}
