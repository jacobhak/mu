import UIKit

struct PRDiffLine {
    /// Index into the file's shown rows.
    let position: Int
    let kind: DiffRowKind
    let oldLine: UInt32?
    let newLine: UInt32?
    let gutter: String
    let sign: String
    let text: String
    let identifier: String

    var commentable: Bool { kind == .added || kind == .removed || kind == .context }
}

struct PRDiffBlock {
    let identifier: String
    let text: NSAttributedString
    let plain: String
    let pending: Bool
    var thread: String?
}

/// A find highlight of one row: what to paint and which occurrence, if any, the find bar is on.
struct PRDiffMarks {
    let ranges: [NSRange]
    let current: Int?
}

private func paintLine(_ code: UILabel, _ line: PRDiffLine, font: UIFont, color: UIColor, marks: PRDiffMarks?) {
    let text = NSMutableAttributedString(string: line.text.isEmpty ? " " : line.text,
                                         attributes: [.font: font, .foregroundColor: color])
    if let marks {
        for (index, range) in marks.ranges.enumerated() {
            let current = index == marks.current
            text.addAttribute(.backgroundColor, value: current ? FindMark.currentColor : FindMark.matchColor, range: range)
            if current { text.addAttribute(.foregroundColor, value: UIColor.black, range: range) }
        }
    }
    code.attributedText = text
    code.accessibilityValue = marks?.current == nil ? nil : "Current match"
}

private struct PRDiffTone {
    let background: UIColor?
    let sign: UIColor
    let text: UIColor
    let font: UIFont

    init(_ kind: DiffRowKind) {
        let plain = MobileStyle.font(14, monospaced: true)
        switch kind {
        case .added:
            self.init(UIColor.themeGreen.withAlphaComponent(0.18), .themeGreen, .themeLabel, plain)
        case .removed:
            self.init(UIColor.themeRed.withAlphaComponent(0.18), .themeRed, .themeLabel, plain)
        case .hunk, .note:
            self.init(.themeSurface, .themeSecondaryLabel, .themeSecondaryLabel,
                      MobileStyle.font(13, weight: .semibold, monospaced: true))
        case .context:
            self.init(nil, .themeSecondaryLabel, .themeLabel, plain)
        }
    }

    private init(_ background: UIColor?, _ sign: UIColor, _ text: UIColor, _ font: UIFont) {
        self.background = background
        self.sign = sign
        self.text = text
        self.font = font
    }
}

private func gutterButton() -> UIButton {
    let button = UIButton(type: .system)
    var configuration = UIButton.Configuration.plain()
    configuration.contentInsets = NSDirectionalEdgeInsets(top: 4, leading: 6, bottom: 4, trailing: 6)
    configuration.baseForegroundColor = .themeSecondaryLabel
    configuration.titleLineBreakMode = .byClipping
    configuration.titleTextAttributesTransformer = UIConfigurationTextAttributesTransformer { attributes in
        var attributes = attributes
        attributes.font = MobileStyle.font(12, monospaced: true)
        return attributes
    }
    button.configuration = configuration
    return button
}

private func signLabel() -> UILabel {
    let sign = UILabel.themed()
    sign.font = MobileStyle.font(14, weight: .semibold, monospaced: true)
    sign.adjustsFontForContentSizeCategory = true
    sign.setContentHuggingPriority(.required, for: .horizontal)
    sign.setContentCompressionResistancePriority(.required, for: .horizontal)
    return sign
}

private func codeLabel(wrap: Bool) -> UILabel {
    let code = UILabel.themed()
    code.adjustsFontForContentSizeCategory = true
    code.numberOfLines = wrap ? 0 : 1
    code.lineBreakMode = wrap ? .byCharWrapping : .byClipping
    return code
}

final class PRDiffLineCell: UITableViewCell, UIScrollViewDelegate {
    var onComment: (() -> Void)?
    var onScroll: ((CGFloat) -> Void)?
    private let gutter = gutterButton()
    private let sign = signLabel()
    private let code: UILabel
    private let scroll = UIScrollView()
    private let wrap: Bool
    private var gutterWidth: NSLayoutConstraint!
    private var offset: CGFloat = 0
    private var applying = false

    init(wrap: Bool, reuseIdentifier: String?) {
        self.wrap = wrap
        code = codeLabel(wrap: wrap)
        super.init(style: .default, reuseIdentifier: reuseIdentifier)
        selectionStyle = .none
        backgroundColor = .clear
        gutter.addAction(UIAction { [weak self] _ in self?.onComment?() }, for: .touchUpInside)
        for view in [gutter, sign, code] { view.translatesAutoresizingMaskIntoConstraints = false }
        contentView.addSubview(gutter)
        contentView.addSubview(sign)
        gutterWidth = gutter.widthAnchor.constraint(equalToConstant: 60)
        var constraints = [
            gutter.leadingAnchor.constraint(equalTo: contentView.leadingAnchor),
            gutter.topAnchor.constraint(equalTo: contentView.topAnchor),
            gutter.bottomAnchor.constraint(equalTo: contentView.bottomAnchor),
            gutterWidth!,
            sign.leadingAnchor.constraint(equalTo: gutter.trailingAnchor, constant: 2),
            sign.topAnchor.constraint(equalTo: contentView.topAnchor, constant: 4),
        ]
        if wrap {
            contentView.addSubview(code)
            let bottom = code.bottomAnchor.constraint(equalTo: contentView.bottomAnchor, constant: -4)
            bottom.priority = .init(999)
            constraints += [
                code.leadingAnchor.constraint(equalTo: sign.trailingAnchor, constant: 2),
                code.trailingAnchor.constraint(equalTo: contentView.trailingAnchor, constant: -8),
                code.topAnchor.constraint(equalTo: contentView.topAnchor, constant: 4),
                bottom,
            ]
        } else {
            scroll.translatesAutoresizingMaskIntoConstraints = false
            scroll.showsHorizontalScrollIndicator = false
            scroll.bounces = false
            scroll.isDirectionalLockEnabled = true
            scroll.delegate = self
            contentView.addSubview(scroll)
            scroll.addSubview(code)
            constraints += [
                scroll.leadingAnchor.constraint(equalTo: sign.trailingAnchor, constant: 2),
                scroll.trailingAnchor.constraint(equalTo: contentView.trailingAnchor),
                scroll.topAnchor.constraint(equalTo: contentView.topAnchor, constant: 4),
                scroll.bottomAnchor.constraint(equalTo: contentView.bottomAnchor, constant: -4),
                scroll.heightAnchor.constraint(equalTo: code.heightAnchor),
                code.leadingAnchor.constraint(equalTo: scroll.contentLayoutGuide.leadingAnchor),
                code.trailingAnchor.constraint(equalTo: scroll.contentLayoutGuide.trailingAnchor, constant: -8),
                code.topAnchor.constraint(equalTo: scroll.contentLayoutGuide.topAnchor),
                code.bottomAnchor.constraint(equalTo: scroll.contentLayoutGuide.bottomAnchor),
            ]
        }
        NSLayoutConstraint.activate(constraints)
    }

    required init?(coder: NSCoder) { fatalError() }

    func configure(_ line: PRDiffLine, gutterWidth width: CGFloat, offset: CGFloat, marks: PRDiffMarks?, refusal: String?) {
        gutterWidth.constant = width
        self.offset = offset
        accessibilityIdentifier = line.identifier
        let hunk = line.kind == .hunk || line.kind == .note
        gutter.configuration?.title = line.gutter
        gutter.isHidden = hunk
        gutter.isEnabled = line.commentable && refusal == nil
        gutter.accessibilityIdentifier = line.commentable ? "prDiffComment-" + String(line.identifier.dropFirst("prDiffRow-".count)) : nil
        gutter.accessibilityLabel = line.commentable ? "Comment on line \(line.newLine ?? line.oldLine ?? 0)" : nil
        gutter.accessibilityHint = refusal
        let tone = PRDiffTone(line.kind)
        contentView.backgroundColor = tone.background
        sign.text = hunk ? "" : line.sign
        sign.textColor = tone.sign
        paintLine(code, line, font: tone.font, color: tone.text, marks: marks)
        setNeedsLayout()
    }

    func apply(offset x: CGFloat) {
        offset = x
        guard !wrap else { return }
        let limit = max(0, scroll.contentSize.width - scroll.bounds.width)
        let target = min(x, limit)
        guard abs(scroll.contentOffset.x - target) > 0.5 else { return }
        applying = true
        scroll.contentOffset.x = target
        applying = false
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        apply(offset: offset)
    }

    func scrollViewDidScroll(_ scrollView: UIScrollView) {
        if !applying { onScroll?(scrollView.contentOffset.x) }
    }

    override func prepareForReuse() {
        super.prepareForReuse()
        onComment = nil
        onScroll = nil
    }
}

private final class PRDiffHalf: UIView {
    var onComment: (() -> Void)?
    private let gutter = gutterButton()
    private let sign = signLabel()
    private let code = codeLabel(wrap: true)
    private var gutterWidth: NSLayoutConstraint!

    init() {
        super.init(frame: .zero)
        gutter.addAction(UIAction { [weak self] _ in self?.onComment?() }, for: .touchUpInside)
        for view in [gutter, sign, code] {
            view.translatesAutoresizingMaskIntoConstraints = false
            addSubview(view)
        }
        gutterWidth = gutter.widthAnchor.constraint(equalToConstant: 44)
        let fit = code.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -4)
        fit.priority = .defaultLow
        NSLayoutConstraint.activate([
            gutter.leadingAnchor.constraint(equalTo: leadingAnchor),
            gutter.topAnchor.constraint(equalTo: topAnchor),
            gutter.bottomAnchor.constraint(equalTo: bottomAnchor),
            gutterWidth,
            sign.leadingAnchor.constraint(equalTo: gutter.trailingAnchor, constant: 2),
            sign.topAnchor.constraint(equalTo: topAnchor, constant: 4),
            code.leadingAnchor.constraint(equalTo: sign.trailingAnchor, constant: 2),
            code.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -6),
            code.topAnchor.constraint(equalTo: topAnchor, constant: 4),
            code.bottomAnchor.constraint(lessThanOrEqualTo: bottomAnchor, constant: -4),
            fit,
        ])
    }

    required init?(coder: NSCoder) { fatalError() }

    /// `comment` is the line number this side comments on, when it does.
    func configure(_ line: PRDiffLine?, number: UInt32?, comment: String?, gutterWidth width: CGFloat,
                   marks: PRDiffMarks?, refusal: String?) {
        gutterWidth.constant = width
        gutter.isHidden = line == nil
        gutter.configuration?.title = number.map { String($0) } ?? ""
        gutter.isEnabled = comment != nil && refusal == nil
        gutter.accessibilityIdentifier = comment
        gutter.accessibilityLabel = comment == nil ? number.map { "Line \($0)" } : "Comment on line \(number ?? 0)"
        gutter.accessibilityHint = refusal
        code.isHidden = line == nil
        sign.isHidden = line == nil
        guard let line else {
            code.attributedText = nil
            sign.text = nil
            backgroundColor = .themeSurface
            return
        }
        let tone = PRDiffTone(line.kind)
        backgroundColor = tone.background
        sign.text = line.sign
        sign.textColor = tone.sign
        paintLine(code, line, font: tone.font, color: tone.text, marks: marks)
    }
}

/// The old side and the new side of one row.
final class PRDiffSplitCell: UITableViewCell {
    var onComment: ((PRDiffLine) -> Void)?
    private let left = PRDiffHalf()
    private let right = PRDiffHalf()

    override init(style: UITableViewCell.CellStyle, reuseIdentifier: String?) {
        super.init(style: style, reuseIdentifier: reuseIdentifier)
        selectionStyle = .none
        backgroundColor = .clear
        let divider = UIView()
        divider.backgroundColor = .themeSeparator
        for view in [left, divider, right] {
            view.translatesAutoresizingMaskIntoConstraints = false
            contentView.addSubview(view)
        }
        NSLayoutConstraint.activate([
            left.leadingAnchor.constraint(equalTo: contentView.leadingAnchor),
            divider.leadingAnchor.constraint(equalTo: left.trailingAnchor),
            divider.widthAnchor.constraint(equalToConstant: 1),
            right.leadingAnchor.constraint(equalTo: divider.trailingAnchor),
            right.trailingAnchor.constraint(equalTo: contentView.trailingAnchor),
            left.widthAnchor.constraint(equalTo: right.widthAnchor),
        ] + [left, divider, right].flatMap {
            [$0.topAnchor.constraint(equalTo: contentView.topAnchor), $0.bottomAnchor.constraint(equalTo: contentView.bottomAnchor)]
        })
    }

    required init?(coder: NSCoder) { fatalError() }

    func configure(_ old: PRDiffLine?, _ new: PRDiffLine?, gutterWidth: CGFloat, refusal: String?,
                   marks: (PRDiffLine) -> PRDiffMarks?) {
        accessibilityIdentifier = "prDiffSplit-\(old?.oldLine.map { String($0) } ?? "-")-\(new?.newLine.map { String($0) } ?? "-")"
        // An unchanged line is commented on the new side, so its old half has no button of its own.
        let removed = old.flatMap { $0.kind == .removed ? $0 : nil }
        left.configure(old, number: old?.oldLine, comment: removed?.oldLine.map { "prDiffComment-\($0)--" },
                       gutterWidth: gutterWidth, marks: old.flatMap(marks), refusal: refusal)
        right.configure(new, number: new?.newLine,
                        comment: new?.newLine.map { "prDiffComment-\(new?.kind == .context ? new?.oldLine.map { String($0) } ?? "-" : "-")-\($0)" },
                        gutterWidth: gutterWidth, marks: new.flatMap(marks), refusal: refusal)
        left.onComment = { [weak self] in if let old { self?.onComment?(old) } }
        right.onComment = { [weak self] in if let new { self?.onComment?(new) } }
    }

    override func prepareForReuse() {
        super.prepareForReuse()
        onComment = nil
    }
}

final class PRDiffBlockCell: UITableViewCell {
    private let box = UIView()
    private let label = UILabel.themed()
    private var pending = false
    private var current = false

    override init(style: UITableViewCell.CellStyle, reuseIdentifier: String?) {
        super.init(style: style, reuseIdentifier: reuseIdentifier)
        selectionStyle = .none
        backgroundColor = .clear
        box.layer.cornerRadius = 10
        label.numberOfLines = 0
        label.adjustsFontForContentSizeCategory = true
        box.translatesAutoresizingMaskIntoConstraints = false
        label.translatesAutoresizingMaskIntoConstraints = false
        contentView.addSubview(box)
        box.addSubview(label)
        NSLayoutConstraint.activate([
            box.leadingAnchor.constraint(equalTo: contentView.layoutMarginsGuide.leadingAnchor, constant: 24),
            box.trailingAnchor.constraint(equalTo: contentView.layoutMarginsGuide.trailingAnchor),
            box.topAnchor.constraint(equalTo: contentView.topAnchor, constant: 6),
            box.bottomAnchor.constraint(equalTo: contentView.bottomAnchor, constant: -6),
            label.leadingAnchor.constraint(equalTo: box.leadingAnchor, constant: 10),
            label.trailingAnchor.constraint(equalTo: box.trailingAnchor, constant: -10),
            label.topAnchor.constraint(equalTo: box.topAnchor, constant: 8),
            label.bottomAnchor.constraint(equalTo: box.bottomAnchor, constant: -8),
        ])
        isAccessibilityElement = true
    }

    required init?(coder: NSCoder) { fatalError() }

    func configure(_ block: PRDiffBlock, current: Bool) {
        label.attributedText = block.text
        accessibilityIdentifier = block.identifier
        accessibilityLabel = block.plain
        accessibilityValue = current ? "Current thread" : nil
        pending = block.pending
        self.current = current
        applyColors()
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        applyColors()
    }

    private func applyColors() {
        box.backgroundColor = pending ? UIColor.themeYellow.withAlphaComponent(0.16) : .themeInset
        let border: UIColor = current ? tintColor : pending ? .themeOrange : .themeSeparator
        box.layer.borderWidth = current ? 3 : 1
        box.layer.borderColor = border.resolvedColor(with: traitCollection).cgColor
    }
}
