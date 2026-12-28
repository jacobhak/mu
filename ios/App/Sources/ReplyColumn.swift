import UIKit

final class ReplyColumn: UIStackView {
    private var input: ReplyInput?
    var menu: ((UIView & UITextInput, [UIMenuElement]) -> UIMenu?)?

    func selectAcrossBlocks(_ blocks: [UIView]) {
        let grids = blocks.compactMap { $0 as? MarkdownGrid }
        if let input, !grids.isEmpty {
            if input.selectedTextRange == nil {
                input.refreshBlocks(blocks)
                for grid in grids { grid.panGestureRecognizer.require(toFail: input.drag) }
                return
            }
            if input.updateSelection(in: blocks) {
                for grid in grids { grid.panGestureRecognizer.require(toFail: input.drag) }
                return
            }
        }
        if let input {
            input.resignFirstResponder()
            removeInteraction(input.display)
            removeInteraction(input.editMenu)
            removeGestureRecognizer(input.press)
            removeGestureRecognizer(input.drag)
            input.removeFromSuperview()
            self.input = nil
        }
        guard !grids.isEmpty else { return }
        let input = ReplyInput(blocks: blocks)
        insertSubview(input, at: 0)
        input.frame = bounds
        input.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        addInteraction(input.display)
        addInteraction(input.editMenu)
        addGestureRecognizer(input.press)
        addGestureRecognizer(input.drag)
        for grid in grids { grid.panGestureRecognizer.require(toFail: input.drag) }
        self.input = input
    }

    func refreshSelection() { input?.refreshSelection() }

    #if DEBUG
    var smokeSelection: UITextInput? { input }
    #endif

    override func hitTest(_ point: CGPoint, with event: UIEvent?) -> UIView? {
        let hit = super.hitTest(point, with: event)
        guard let layout = input?.layout, var child = hit else { return hit }
        while child !== self, let parent = child.superview {
            if child is UITextView {
                // Let links keep their native actions and the enclosing grid keep its pan.
                return layout.isLink(at: point, in: self) ? hit : parent
            }
            child = parent
        }
        return hit
    }
}

/// Keep UITextInput off the stack itself: iOS would expose one text field instead of the
/// individual links and cells to accessibility. Only the interaction lives on the stack.
private final class ReplyInput: UIView, UITextInput, UITextSelectionDisplayInteractionDelegate,
    UIEditMenuInteractionDelegate, UIGestureRecognizerDelegate {
    private(set) var layout: ReplyTextLayout
    private var scrolling: CADisplayLink?
    lazy var display = UITextSelectionDisplayInteraction(textInput: self, delegate: self)
    lazy var editMenu = UIEditMenuInteraction(delegate: self)
    lazy var press = UILongPressGestureRecognizer(target: self, action: #selector(selectWord))
    lazy var drag = UIPanGestureRecognizer(target: self, action: #selector(moveHandle))
    private var anchor: UITextPosition?
    private let document = UITextView.themed()

    init(blocks: [UIView]) {
        layout = ReplyTextLayout(blocks: blocks)
        super.init(frame: .zero)
        isAccessibilityElement = false
        accessibilityElementsHidden = true
        document.text = layout.string
        press.delegate = self
        drag.delegate = self
    }

    required init?(coder: NSCoder) { fatalError() }

    var textInputView: UIView { superview ?? self }

    func refreshBlocks(_ blocks: [UIView]) {
        let next = ReplyTextLayout(blocks: blocks)
        if !next.string.utf16.elementsEqual(layout.string.utf16) {
            document.text = next.string
        }
        layout = next
    }

    func updateSelection(in blocks: [UIView]) -> Bool {
        guard let selection = selectedTextRange else { return false }
        let next = ReplyTextLayout(blocks: blocks)
        let selected = range(selection)
        guard next.string.utf16.starts(with: layout.string.utf16.prefix(NSMaxRange(selected))) else { return false }
        let fixed = anchor.map(index)
        layout = next
        document.text = next.string
        document.selectedRange = selected
        selectedTextRange = document.selectedTextRange
        anchor = fixed.flatMap { position(from: beginningOfDocument, offset: $0) }
        return true
    }

    func gestureRecognizer(_ gestureRecognizer: UIGestureRecognizer, shouldReceive touch: UITouch) -> Bool {
        guard let column = superview as? ReplyColumn else { return false }
        let point = touch.location(in: column)
        if let range = selectedTextRange {
            let start = caretRect(for: range.start), end = caretRect(for: range.end)
            let first = hypot(point.x - start.midX, point.y - start.minY)
            let last = hypot(point.x - end.midX, point.y - end.maxY)
            if min(first, last) <= 24 {
                anchor = first < last ? range.end : range.start
                return gestureRecognizer === drag
            }
        }
        return gestureRecognizer === press && !layout.isLink(at: point, in: column) && column.arrangedSubviews.contains {
            guard !$0.isHidden else { return false }
            if $0 is UITextView { return $0.frame.contains(point) }
            if let box = $0 as? MarkdownTableBox {
                return box.grid.convert(box.grid.bounds, to: column).contains(point)
            }
            return false
        }
    }

    @objc private func selectWord() {
        let point = press.location(in: textInputView)
        switch press.state {
        case .began:
            guard let p = closestPosition(to: point), becomeFirstResponder() else { return }
            selectedTextRange = tokenizer.rangeEnclosingPosition(p, with: .word, inDirection: .storage(.forward))
                ?? tokenizer.rangeEnclosingPosition(p, with: .word, inDirection: .storage(.backward))
                ?? characterRange(at: point)
            anchor = selectedTextRange?.start
        case .changed:
            if let anchor, let p = closestPosition(to: point), compare(p, to: anchor) != .orderedSame { extend(to: p) }
        case .ended: showMenu(at: point)
        default: break
        }
    }

    @objc private func moveHandle() {
        let point = drag.location(in: textInputView)
        if drag.state == .began {
            editMenu.dismissMenu()
            let link = CADisplayLink(target: self, selector: #selector(scrollGrid(_:)))
            link.add(to: .main, forMode: .common)
            scrolling = link
        }
        if drag.state != .began && drag.state != .changed { stopScrolling() }
        if let p = closestPosition(to: point) { extend(to: p) }
        if drag.state == .ended { showMenu(at: point) }
    }

    private func stopScrolling() {
        scrolling?.invalidate()
        scrolling = nil
    }

    @objc private func scrollGrid(_ link: CADisplayLink) {
        guard let column = superview as? ReplyColumn, drag.state == .changed else { return }
        let point = drag.location(in: column)
        for case let box as MarkdownTableBox in column.arrangedSubviews {
            let grid = box.grid
            let frame = grid.convert(grid.bounds, to: column)
            guard frame.contains(point) else { continue }
            let edge: CGFloat = 32
            let speed = max(0, point.x - frame.maxX + edge) - max(0, frame.minX + edge - point.x)
            let limit = grid.contentSize.width - grid.bounds.width
            let x = max(0, min(limit, grid.contentOffset.x + speed * 14 * (link.targetTimestamp - link.timestamp)))
            guard x != grid.contentOffset.x else { return }
            grid.contentOffset.x = x
            if let p = closestPosition(to: point) { extend(to: p) }
        }
    }

    private func extend(to p: UITextPosition) {
        guard let anchor else { return }
        switch compare(p, to: anchor) {
        case .orderedAscending: selectedTextRange = textRange(from: p, to: anchor)
        case .orderedDescending: selectedTextRange = textRange(from: anchor, to: p)
        case .orderedSame: break
        }
    }

    private func showMenu(at point: CGPoint) {
        guard selectedTextRange != nil else { return }
        editMenu.presentEditMenu(with: UIEditMenuConfiguration(identifier: nil, sourcePoint: point))
    }

    override var canBecomeFirstResponder: Bool { true }
    @discardableResult
    override func resignFirstResponder() -> Bool {
        guard super.resignFirstResponder() else { return false }
        stopScrolling()
        editMenu.dismissMenu()
        selectedTextRange = nil
        anchor = nil
        return true
    }

    func refreshSelection() {
        guard selectedTextRange != nil else { return }
        display.setNeedsSelectionUpdate()
    }

    override func canPerformAction(_ action: Selector, withSender sender: Any?) -> Bool {
        if action == #selector(copy(_:)) { return selectedTextRange?.isEmpty == false }
        if action == #selector(selectAll(_:)) { return hasText && selectedTextRange.map { range($0).length } != layout.string.utf16.count }
        return super.canPerformAction(action, withSender: sender)
    }

    override func copy(_ sender: Any?) {
        guard let selectedTextRange else { return }
        UIPasteboard.general.string = text(in: selectedTextRange)
        resignFirstResponder()
    }

    override func selectAll(_ sender: Any?) {
        inputDelegate?.selectionWillChange(self)
        selectedTextRange = textRange(from: beginningOfDocument, to: endOfDocument)
        inputDelegate?.selectionDidChange(self)
    }

    func editMenuInteraction(_ interaction: UIEditMenuInteraction, menuFor configuration: UIEditMenuConfiguration,
                             suggestedActions: [UIMenuElement]) -> UIMenu? {
        let copy = UIAction(title: "Copy", image: UIImage(systemName: "doc.on.doc")) { [weak self] _ in self?.copy(nil) }
        return (superview as? ReplyColumn)?.menu?(self, [copy])
    }

    private func index(_ position: UITextPosition) -> Int { offset(from: beginningOfDocument, to: position) }
    private func range(_ range: UITextRange) -> NSRange {
        NSRange(location: index(range.start), length: offset(from: range.start, to: range.end))
    }

    func firstRect(for range: UITextRange) -> CGRect { layout.firstRect(for: self.range(range), in: textInputView) }
    func caretRect(for position: UITextPosition) -> CGRect { layout.caretRect(at: index(position), in: textInputView) }
    func selectionRects(for range: UITextRange) -> [UITextSelectionRect] {
        layout.selectionRects(for: self.range(range), in: textInputView)
    }
    func closestPosition(to point: CGPoint) -> UITextPosition? {
        position(from: beginningOfDocument, offset: layout.closestOffset(to: point, in: textInputView))
    }
    func closestPosition(to point: CGPoint, within range: UITextRange) -> UITextPosition? {
        guard let p = closestPosition(to: point) else { return nil }
        if compare(p, to: range.start) == .orderedAscending { return range.start }
        if compare(p, to: range.end) == .orderedDescending { return range.end }
        return p
    }
    func characterRange(at point: CGPoint) -> UITextRange? {
        guard let p = closestPosition(to: point) else { return nil }
        return tokenizer.rangeEnclosingPosition(p, with: .character, inDirection: .storage(.forward))
    }

    weak var inputDelegate: UITextInputDelegate?
    var selectedTextRange: UITextRange? {
        didSet {
            display.isActivated = selectedTextRange != nil
            display.setNeedsSelectionUpdate()
        }
    }
    var tokenizer: UITextInputTokenizer { document.tokenizer }
    var beginningOfDocument: UITextPosition { document.beginningOfDocument }
    var endOfDocument: UITextPosition { document.endOfDocument }
    func text(in range: UITextRange) -> String? { document.text(in: range) }
    func textRange(from: UITextPosition, to: UITextPosition) -> UITextRange? { document.textRange(from: from, to: to) }
    func position(from p: UITextPosition, offset: Int) -> UITextPosition? { document.position(from: p, offset: offset) }
    func position(from p: UITextPosition, in direction: UITextLayoutDirection, offset: Int) -> UITextPosition? {
        document.position(from: p, in: direction, offset: offset)
    }
    func compare(_ p: UITextPosition, to q: UITextPosition) -> ComparisonResult { document.compare(p, to: q) }
    func offset(from p: UITextPosition, to q: UITextPosition) -> Int { document.offset(from: p, to: q) }
    func position(within range: UITextRange, farthestIn direction: UITextLayoutDirection) -> UITextPosition? {
        document.position(within: range, farthestIn: direction)
    }
    func characterRange(byExtending p: UITextPosition, in direction: UITextLayoutDirection) -> UITextRange? {
        document.characterRange(byExtending: p, in: direction)
    }
    func baseWritingDirection(for position: UITextPosition, in direction: UITextStorageDirection) -> NSWritingDirection {
        document.baseWritingDirection(for: position, in: direction)
    }

    var isEditable: Bool { false }
    var hasText: Bool { !layout.string.isEmpty }
    var markedTextRange: UITextRange? { nil }
    var markedTextStyle: [NSAttributedString.Key: Any]?
    func setBaseWritingDirection(_ writingDirection: NSWritingDirection, for range: UITextRange) {}
    func setMarkedText(_ markedText: String?, selectedRange: NSRange) {}
    func unmarkText() {}
    func replace(_ range: UITextRange, withText text: String) {}
    func insertText(_ text: String) {}
    func deleteBackward() {}
}
