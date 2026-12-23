import UIKit

extension NSAttributedString.Key {
    /// On the code of one closed, fenced block: its `CodeLanguage`.
    static let codeLanguage = NSAttributedString.Key("mu.codeLanguage")
}

/// One object per block, so that neighbouring blocks stay separate ranges.
final class CodeLanguage: NSObject {
    let name: String
    init(_ name: String) { self.name = name }
}

enum SyntaxSource {
    case fence(String)
    case file(String)
}

/// Colours code in place, after it is laid out: only foreground colours change, so no row changes height.
@MainActor enum SyntaxHighlighter {
    private final class Spans {
        let list: [SyntaxSpan]
        init(_ list: [SyntaxSpan]) { self.list = list }
    }

    private static let cache: NSCache<NSData, Spans> = {
        let cache = NSCache<NSData, Spans>()
        cache.totalCostLimit = 2 * 1024 * 1024
        return cache
    }()
    private static var waiting: [Data: [([SyntaxSpan]) -> Void]] = [:]
    private static let queue = DispatchQueue(label: "mu.syntax", qos: .userInitiated)

    static func highlightCodeBlocks(in view: UITextView) {
        let text = view.textStorage
        text.enumerateAttribute(.codeLanguage, in: NSRange(location: 0, length: text.length)) { value, range, _ in
            if let language = value as? CodeLanguage { highlight(view, range: range, source: .fence(language.name)) }
        }
    }

    static func highlight(_ view: UITextView, range: NSRange, source: SyntaxSource) {
        let code = (view.textStorage.string as NSString).substring(with: range)
        guard code.utf8.count <= 64 * 1024 else { return }
        // Canonically equivalent strings can have different UTF-16 offsets.
        let key = switch source {
        case .fence(let language): Data("f\u{0}\(language)\u{0}\(code)".utf8)
        case .file(let path): Data("p\u{0}\((path as NSString).pathExtension)\u{0}\(code)".utf8)
        }
        if let cached = cache.object(forKey: key as NSData) {
            paint(cached.list, on: view, at: range, code: code)
            return
        }
        let apply: ([SyntaxSpan]) -> Void = { [weak view] spans in
            if let view { paint(spans, on: view, at: range, code: code) }
        }
        if waiting[key] != nil {
            waiting[key]?.append(apply)
            return
        }
        waiting[key] = [apply]
        queue.async {
            let spans = switch source {
            case .fence(let language): highlightCode(code: code, language: language)
            case .file(let path): highlightFile(text: code, path: path)
            }
            DispatchQueue.main.async {
                cache.setObject(Spans(spans), forKey: key as NSData, cost: key.count + spans.count * 12)
                waiting.removeValue(forKey: key)?.forEach { $0(spans) }
            }
        }
    }

    /// The view can show something else by the time the colours arrive.
    private static func paint(_ spans: [SyntaxSpan], on view: UITextView, at range: NSRange, code: String) {
        let text = view.textStorage
        guard !spans.isEmpty, NSMaxRange(range) <= text.length,
              (text.string as NSString).substring(with: range).utf8.elementsEqual(code.utf8) else { return }
        let colors = SyntaxTheme()
        text.beginEditing()
        for span in spans {
            let painted = NSRange(location: range.location + Int(span.start), length: Int(span.length))
            guard NSMaxRange(painted) <= NSMaxRange(range) else { continue }
            // The current find match keeps its own ink even when it starts mid-token.
            text.enumerateAttribute(FindMark.currentMatch, in: painted) { value, part, _ in
                if value == nil { text.addAttribute(.foregroundColor, value: colors.color(span.role), range: part) }
            }
        }
        text.endEditing()
    }
}

/// Role colours that keep their contrast in light and dark, and fall back to the text colour of a custom
/// appearance whose background they would not show on.
struct SyntaxTheme {
    private let palette = DeviceAppearance.customPalette

    func color(_ role: SyntaxRole) -> UIColor {
        let (light, dark) = switch role {
        case .comment: (0x5D6470, 0x9AA1AC)
        case .keyword: (0x9B1F8A, 0xFF85C0)
        case .stringLiteral, .added: (0x1B6B2C, 0x86D48E)
        case .number: (0x8A4B00, 0xF0B35E)
        case .removed: (0xB3261E, 0xFF8A80)
        }
        let lightColor = DeviceAppearance.RGB(light), darkColor = DeviceAppearance.RGB(dark)
        guard let palette else {
            return .themeSyntax(role, system: UIColor { $0.userInterfaceStyle == .dark ? darkColor.color : lightColor.color })
        }
        let value = palette.background.prefersDarkInterface ? darkColor : lightColor
        return value.contrasts(with: palette.background) && value.contrasts(with: palette.surface)
            ? value.color : palette.text.color
    }
}

/// A tool's text, with full-width backgrounds behind its added and removed lines.
final class ToolTextView: UITextView {
    var lineFills: [(range: NSRange, color: UIColor)] = [] {
        didSet { setNeedsLayout() }
    }
    private var fillViews: [UIView] = []

    override func layoutSubviews() {
        super.layoutSubviews()
        var used = 0
        for fill in lineFills where NSMaxRange(fill.range) <= textStorage.length {
            guard let start = position(from: beginningOfDocument, offset: fill.range.location),
                  let end = position(from: start, offset: fill.range.length - 1) else { continue }
            let top = caretRect(for: start).minY
            let bottom = caretRect(for: end).maxY
            if used == fillViews.count {
                let view = UIView()
                view.isUserInteractionEnabled = false
                insertSubview(view, at: 0)
                fillViews.append(view)
            }
            let frame = CGRect(x: 0, y: top, width: bounds.width, height: bottom - top)
            if fillViews[used].frame != frame { fillViews[used].frame = frame }
            fillViews[used].backgroundColor = fill.color
            used += 1
        }
        while fillViews.count > used { fillViews.removeLast().removeFromSuperview() }
    }
}

/// The added and removed lines of an edit or write diff: `+12|code`, or a unified diff's `+code`.
enum DiffText {
    static func paint(_ text: NSMutableAttributedString) -> [(range: NSRange, color: UIColor)] {
        let theme = SyntaxTheme()
        let addedFill = UIColor.themeGreen.withAlphaComponent(0.18), removedFill = UIColor.themeRed.withAlphaComponent(0.18)
        let string = text.string as NSString
        var fills: [(range: NSRange, color: UIColor)] = []
        var at = 0
        while at < string.length {
            let line = string.lineRange(for: NSRange(location: at, length: 0))
            at = NSMaxRange(line)
            let value = string.substring(with: line).trimmingCharacters(in: .newlines)
            let added = value.hasPrefix("+") && !value.hasPrefix("+++ ")
            guard added || (value.hasPrefix("-") && !value.hasPrefix("--- ")) else { continue }
            let range = NSRange(location: line.location, length: (value as NSString).length)
            text.addAttribute(.foregroundColor, value: theme.color(added ? .added : .removed),
                              range: NSRange(location: line.location, length: 1))
            let fill = added ? addedFill : removedFill
            // A run of lines is one block, without seams between them.
            if let last = fills.last, last.color == fill, NSMaxRange(last.range) + 1 == line.location {
                fills[fills.count - 1].range.length = NSMaxRange(range) - last.range.location
            } else {
                fills.append((range, fill))
            }
        }
        return fills
    }
}
