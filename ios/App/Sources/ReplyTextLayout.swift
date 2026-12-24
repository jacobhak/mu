import UIKit

/// The text and geometry of a reply's blocks as one document for a `UITextInput`. Offsets are
/// UTF-16 units into `string`. The text is read once; geometry is read from the views on each call.
@MainActor
final class ReplyTextLayout {
    @MainActor
    private struct Segment {
        let text: UITextView
        let grid: MarkdownGrid?
        let start: Int
        let length: Int
        var end: Int { start + length }

        func offset(of position: UITextPosition) -> Int {
            start + min(length, max(0, text.offset(from: text.beginningOfDocument, to: position)))
        }

        func position(at offset: Int) -> UITextPosition? {
            text.position(from: text.beginningOfDocument, offset: min(length, max(0, offset - start)))
        }

        func clip(in view: UIView) -> CGRect? {
            grid.map { $0.convert($0.bounds, to: view) }
        }
    }

    let string: String
    private let segments: [Segment]

    init(blocks: [UIView]) {
        var string = ""
        var length = 0
        var segments: [Segment] = []
        func append(_ text: UITextView, _ grid: MarkdownGrid?, separator: String) {
            if !segments.isEmpty {
                string += separator
                length += separator.utf16.count
            }
            let value = text.text ?? ""
            segments.append(Segment(text: text, grid: grid, start: length, length: value.utf16.count))
            string += value
            length += value.utf16.count
        }
        for block in blocks where !block.isHidden {
            if let text = block as? UITextView {
                append(text, nil, separator: "\n")
            } else if let grid = block as? MarkdownGrid {
                for (index, cell) in grid.cells.enumerated() {
                    append(cell, grid, separator: index % grid.columnCount == 0 ? "\n" : "\t")
                }
            }
        }
        self.string = string
        self.segments = segments
    }

    func closestOffset(to point: CGPoint, in view: UIView) -> Int {
        var best: (segment: Segment, point: CGPoint, dy: CGFloat, dx: CGFloat)?
        for segment in segments {
            var target = point
            // A point beside a table means its visible edge, not a column scrolled out of sight.
            if let clip = segment.clip(in: view) {
                target.x = min(max(target.x, clip.minX + 1), clip.maxX - 1)
            }
            let frame = segment.text.convert(segment.text.bounds, to: view)
            let dy = max(frame.minY - target.y, target.y - frame.maxY, 0)
            let dx = max(frame.minX - target.x, target.x - frame.maxX, 0)
            if best.map({ (dy, dx) < ($0.dy, $0.dx) }) ?? true { best = (segment, target, dy, dx) }
        }
        guard let best, let position = best.segment.text.closestPosition(
            to: view.convert(best.point, to: best.segment.text)) else { return 0 }
        return best.segment.offset(of: position)
    }

    /// A caret scrolled out of its table is held at the table's edge.
    func caretRect(at offset: Int, in view: UIView) -> CGRect {
        guard let segment = segments.last(where: { $0.start <= offset }),
              let position = segment.position(at: offset) else { return .zero }
        var rect = segment.text.convert(segment.text.caretRect(for: position), to: view)
        if let clip = segment.clip(in: view) {
            rect.origin.x = min(max(rect.minX, clip.minX), clip.maxX - rect.width)
        }
        return rect
    }

    /// The visible highlights, between two zero-width rects that place the selection handles.
    func selectionRects(for range: NSRange, in view: UIView) -> [UITextSelectionRect] {
        guard range.length > 0 else { return [] }
        func endpoint(_ offset: Int, start: Bool) -> SelectionRect {
            var rect = caretRect(at: offset, in: view)
            rect.size.width = 0
            return SelectionRect(rect, containsStart: start, containsEnd: !start)
        }
        return [endpoint(range.location, start: true)] + highlights(for: range, in: view)
            + [endpoint(NSMaxRange(range), start: false)]
    }

    func firstRect(for range: NSRange, in view: UIView) -> CGRect {
        highlights(for: range, in: view).first?.rect ?? caretRect(at: range.location, in: view)
    }

    private static let detector = try? NSDataDetector(types: NSTextCheckingResult.CheckingType.link.rawValue)

    func isLink(at point: CGPoint, in view: UIView) -> Bool {
        for segment in segments {
            let text = segment.text
            let local = view.convert(point, to: text)
            guard text.bounds.contains(local), segment.clip(in: view)?.contains(point) ?? true,
                  let character = text.characterRange(at: local),
                  text.firstRect(for: character).insetBy(dx: -4, dy: -4).contains(local) else { continue }
            let index = text.offset(from: text.beginningOfDocument, to: character.start)
            guard index >= 0, index < segment.length else { continue }
            if text.textStorage.attribute(.link, at: index, effectiveRange: nil) != nil { return true }
            // Detected links are not attributes of the text storage.
            guard text.dataDetectorTypes.contains(.link), let detector = Self.detector else { return false }
            return detector.matches(in: text.text, range: NSRange(location: 0, length: segment.length))
                .contains { NSLocationInRange(index, $0.range) }
        }
        return false
    }

    private func highlights(for range: NSRange, in view: UIView) -> [SelectionRect] {
        segments.flatMap { segment -> [SelectionRect] in
            let lower = max(range.location, segment.start)
            let upper = min(NSMaxRange(range), segment.end)
            guard lower < upper, let start = segment.position(at: lower), let end = segment.position(at: upper),
                  let selected = segment.text.textRange(from: start, to: end) else { return [] }
            let clip = segment.clip(in: view)
            return segment.text.selectionRects(for: selected).compactMap { native in
                var rect = segment.text.convert(native.rect, to: view)
                if let clip { rect = rect.intersection(clip) }
                guard !rect.isNull, rect.width > 0, rect.height > 0 else { return nil }
                return SelectionRect(rect, writingDirection: native.writingDirection)
            }
        }
    }
}

private final class SelectionRect: UITextSelectionRect {
    private let frame: CGRect
    private let direction: NSWritingDirection
    private let first: Bool
    private let last: Bool

    init(_ frame: CGRect, writingDirection: NSWritingDirection = .natural,
         containsStart: Bool = false, containsEnd: Bool = false) {
        self.frame = frame
        direction = writingDirection
        first = containsStart
        last = containsEnd
        super.init()
    }

    override var rect: CGRect { frame }
    override var writingDirection: NSWritingDirection { direction }
    override var containsStart: Bool { first }
    override var containsEnd: Bool { last }
    override var isVertical: Bool { false }
}
