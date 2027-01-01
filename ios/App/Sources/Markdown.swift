import UIKit

/// Assistant text as readable rich text: headings, lists, quotes, tables, bold, links, inline code and fenced code blocks.
enum Markdown {
    enum Part: Equatable {
        case text(NSAttributedString)
        /// Rows of equally many cells; the first is the header.
        case table([[NSAttributedString]])
        /// Validated Mermaid diagram source rendered natively.
        case diagram(String)

        static func == (lhs: Part, rhs: Part) -> Bool {
            switch (lhs, rhs) {
            case (.text(let a), .text(let b)):
                return a === b || a.isEqual(to: b)
            case (.table(let a), .table(let b)):
                guard a.count == b.count else { return false }
                for (ra, rb) in zip(a, b) {
                    guard ra.count == rb.count else { return false }
                    for (ca, cb) in zip(ra, rb) where ca !== cb && !ca.isEqual(to: cb) { return false }
                }
                return true
            case (.diagram(let a), .diagram(let b)):
                return a == b
            default:
                return false
            }
        }
    }

    /// What, besides the source, decides how it renders.
    private struct Appearance: Equatable {
        let traits: UITraitCollection
        let appContentSize: UIContentSizeCategory
        let textSize: DeviceAppearance.TextSize
        let palette: DeviceAppearance.Palette?
    }

    private final class CachedParts {
        let appearance: Appearance
        let parts: [Part]

        init(_ appearance: Appearance, _ parts: [Part]) {
            self.appearance = appearance
            self.parts = parts
        }
    }

    private static let partsCache = cache(count: 64, cost: 256 << 10)
    /// Settled blocks, so that a growing message only renders its last one.
    private static let blockCache = cache(count: 2048, cost: 1 << 20)

    private static func cache(count: Int, cost: Int) -> NSCache<NSData, CachedParts> {
        let cache = NSCache<NSData, CachedParts>()
        cache.countLimit = count
        cache.totalCostLimit = cost
        return cache
    }

    /// The displayed strings in order, one per text part and one per table cell, for Find.
    static func segments(_ text: String) -> [String] {
        parts(text).flatMap { part -> [String] in
            switch part {
            case .text(let value): return [value.string]
            case .table(let rows): return rows.flatMap { row in row.map(\.string) }
            case .diagram: return []
            }
        }
    }

    static func parts(_ text: String, palette: DeviceAppearance.Palette? = nil, hostReferences: Bool = false) -> [Part] {
        let _metric = ScrollMetrics.begin("Markdown.parts")
        defer { _metric.end() }
        func render(_ lines: [String]) -> [Part] { renderLines(lines, palette: palette, hostReferences: hostReferences) }
        guard Thread.isMainThread else { return assemble([render(lines(of: text))]) }
        // Font metrics can fall back to the app setting outside a view's trait environment.
        let appearance = Appearance(
            traits: .current, appContentSize: MainActor.assumeIsolated { UIApplication.shared.preferredContentSizeCategory },
            textSize: DeviceAppearance.textSize, palette: palette)
        func incremental() -> [Part] {
            let pieces = blocks(lines(of: text))
            return assemble(pieces.enumerated().map { index, block -> [Part] in
                // The last block can still grow.
                if index == pieces.count - 1 { return render(block) }
                return cached(block.joined(separator: "\n"), in: blockCache, appearance, hostReferences: hostReferences) {
                    render(block)
                }
            })
        }
        guard text.utf8.count <= 32 << 10 else { return incremental() }
        return cached(text, in: partsCache, appearance, hostReferences: hostReferences, render: incremental)
    }

    private static func cached(_ source: String, in cache: NSCache<NSData, CachedParts>, _ appearance: Appearance,
                               hostReferences: Bool, render: () -> [Part]) -> [Part] {
        // String equality folds canonically equivalent spellings; rendered text preserves them.
        var bytes = Data([hostReferences ? 1 : 0])
        bytes.append(contentsOf: source.utf8)
        let key = bytes as NSData
        if let cached = cache.object(forKey: key), cached.appearance == appearance { return cached.parts }
        let parts = render()
        cache.setObject(CachedParts(appearance, parts), forKey: key, cost: key.length)
        return parts
    }

    private static func lines(of text: String) -> [String] {
        var lines = text.replacingOccurrences(of: "\r\n", with: "\n").components(separatedBy: "\n")
        if lines.last == "" { lines.removeLast() }
        return lines
    }

    /// Cuts before each line that follows a blank one outside a code fence: no construct spans such a cut, so every
    /// block renders the same alone as within the whole text.
    private static func blocks(_ lines: [String]) -> [[String]] {
        var blocks: [[String]] = []
        var start = 0
        var blank = false
        var open: (marker: Character, count: Int, rest: String)?
        for (index, line) in lines.enumerated() {
            let trimmed = line.trimmingCharacters(in: .whitespaces)
            if let opening = open {
                if let closing = fence(trimmed), closes(closing, opening) { open = nil }
                continue
            }
            if trimmed.isEmpty {
                blank = true
                continue
            }
            if blank, index > start {
                blocks.append(Array(lines[start..<index]))
                start = index
            }
            blank = false
            open = fence(trimmed)
        }
        if start < lines.count { blocks.append(Array(lines[start...])) }
        return blocks
    }

    /// Joins the text of neighbouring blocks, without the newline that ends each run of text.
    private static func assemble(_ blocks: [[Part]]) -> [Part] {
        var parts: [Part] = []
        var out = NSMutableAttributedString()
        func flush() {
            if out.length > 0, out.string.hasSuffix("\n") { out.deleteCharacters(in: NSRange(location: out.length - 1, length: 1)) }
            if out.length > 0 { parts.append(.text(NSAttributedString(attributedString: out))) }
            out = NSMutableAttributedString()
        }
        for part in blocks.joined() {
            switch part {
            case .text(let value):
                out.append(value)
            case .table, .diagram:
                flush()
                parts.append(part)
            }
        }
        flush()
        return parts
    }

    private struct Ink {
        let body: UIColor
        let secondary: UIColor
        let codeFill: UIColor
        let chipFill: UIColor
        let hostReferences: Bool
    }

    /// Text parts keep their final newline, for `assemble`.
    private static func renderLines(_ lines: [String], palette: DeviceAppearance.Palette?, hostReferences: Bool) -> [Part] {
        let color = palette?.text.color
        let ink = Ink(body: color ?? .themeLabel, secondary: color ?? .themeSecondaryLabel,
                      codeFill: palette?.surface.color ?? .themeFill,
                      chipFill: palette?.accent.color.withAlphaComponent(0.16) ?? .themeStrongFill,
                      hostReferences: hostReferences)
        var parts: [Part] = []
        var out = NSMutableAttributedString()
        var paragraph = ""
        var hardBreak = false
        var escapedBreak = false
        func flushParagraph() {
            guard !paragraph.isEmpty else { return }
            out.append(block(paragraph, ink: ink, last: true))
            paragraph = ""
            hardBreak = false
            escapedBreak = false
        }
        func flushText() {
            flushParagraph()
            if out.length > 0 { parts.append(.text(NSAttributedString(attributedString: out))) }
            out = NSMutableAttributedString()
        }
        var i = 0
        while i < lines.count {
            let raw = lines[i]
            let trimmed = raw.trimmingCharacters(in: .whitespaces)
            if let opening = fence(trimmed) {
                flushParagraph()
                let info = opening.rest.split(maxSplits: 1, whereSeparator: \.isWhitespace)
                let language = info.first.map(String.init)
                let diff = language?.lowercased() == "diff" || language?.lowercased() == "patch"
                i += 1
                let start = i
                while i < lines.count {
                    if let closing = fence(lines[i].trimmingCharacters(in: .whitespaces)), closes(closing, opening) { break }
                    i += 1
                }
                if language?.lowercased() == "mermaid", i < lines.count, i > start {
                    let source = lines[start..<i].joined(separator: "\n")
                    if isValidMermaidDiagram(source: source) {
                        flushText()
                        parts.append(.diagram(source))
                        i += 1
                        continue
                    }
                }
                let patch = diff ? diffStyle(lines[start..<i], ink: ink) : nil
                if let language {
                    let path = diff ? (info.dropFirst().first.map(String.init) ?? patch?.path) : nil
                    out.append(codeHeader(path.map { "\(language) · \($0)" } ?? language, color: ink.secondary))
                }
                let code = out.length
                for j in start..<i {
                    out.append(codeLine(lines[j], color: patch?.colors[j - start] ?? ink.body,
                                        edge: (j == start && language == nil, j == i - 1)))
                }
                // Highlight only closed fences to avoid recoloring partial code while it streams.
                if let language, !diff, i < lines.count, i > start {
                    out.addAttribute(.codeLanguage, value: CodeLanguage(language),
                                     range: NSRange(location: code, length: out.length - code - 1))
                }
            } else if let alert = Alert(marker: trimmed) {
                flushParagraph()
                var end = i + 1
                let start = out.length
                let style = NSMutableParagraphStyle()
                style.firstLineHeadIndent = 12
                style.headIndent = 12
                style.paragraphSpacingBefore = 4
                style.paragraphSpacing = end < lines.count && quoteBody(lines[end]) != nil ? 4 : 12
                out.append(NSAttributedString(string: alert.rawValue + "\n", attributes: [
                    .font: bold(MobileStyle.body), .foregroundColor: alert.color, .paragraphStyle: style,
                ]))
                while end < lines.count, let body = quoteBody(lines[end]), Alert(marker: lines[end]) == nil {
                    let last = end + 1 == lines.count || quoteBody(lines[end + 1]) == nil || Alert(marker: lines[end + 1]) != nil
                    out.append(block("> " + body, ink: ink, last: last, isAlert: true))
                    end += 1
                }
                out.addAttribute(.markdownBlock, value: alert.rawValue, range: NSRange(location: start, length: out.length - start))
                i = end
                continue
            } else if trimmed.isEmpty {
                flushParagraph()
            } else if heading(trimmed) != nil || listItem(trimmed) != nil || trimmed.hasPrefix(">") {
                flushParagraph()
                var line = raw
                // A list item's wrapped lines continue it until a blank line or another block starts.
                while listItem(trimmed) != nil, i + 1 < lines.count {
                    let next = lines[i + 1].trimmingCharacters(in: .whitespaces)
                    guard !next.isEmpty, listItem(next) == nil, heading(next) == nil, !next.hasPrefix(">"),
                          !next.hasPrefix("|"), fence(next) == nil else { break }
                    line += " " + next
                    i += 1
                }
                let nextBlank = i + 1 >= lines.count || lines[i + 1].trimmingCharacters(in: .whitespaces).isEmpty
                out.append(block(line, ink: ink, last: nextBlank))
            } else if let found = table(lines, at: i, ink: ink) {
                flushText()
                parts.append(.table(found.rows))
                i = found.end
                continue
            } else {
                if !paragraph.isEmpty {
                    if escapedBreak { paragraph.removeLast() }
                    paragraph += hardBreak ? "\n" : " "
                }
                escapedBreak = raw.reversed().prefix(while: { $0 == "\\" }).count % 2 == 1
                hardBreak = raw.hasSuffix("  ") || escapedBreak
                paragraph += trimmed
            }
            i += 1
        }
        flushText()
        return parts
    }

    enum Alert: String {
        case note = "Note", tip = "Tip", important = "Important", warning = "Warning", caution = "Caution"

        init?(marker: String) {
            guard let body = Markdown.quoteBody(marker), body.hasPrefix("[!"), body.hasSuffix("]") else { return nil }
            self.init(rawValue: body.dropFirst(2).dropLast().lowercased().capitalized)
        }

        var color: UIColor {
            switch self {
            case .note: .themeBlue
            case .tip: .themeGreen
            case .important: .themePurple
            case .warning: .themeOrange
            case .caution: .themeRed
            }
        }
    }

    private static func quoteBody(_ line: String) -> String? {
        let trimmed = line.trimmingCharacters(in: .whitespaces)
        guard trimmed.hasPrefix(">") else { return nil }
        return trimmed.dropFirst().trimmingCharacters(in: .whitespaces)
    }

    private static func diffStyle(_ lines: ArraySlice<String>, ink: Ink) -> (path: String?, colors: [UIColor]) {
        func headerPath(_ line: String, prefix: String) -> String? {
            let name = line.dropFirst(4).prefix(while: { $0 != "\t" })
            guard !name.isEmpty, name != "/dev/null", !name.hasPrefix("\"") else { return nil }
            return String(name.hasPrefix(prefix) ? name.dropFirst(prefix.count) : name)
        }
        var oldPath: String?
        var newPath: String?
        var remaining = (old: UInt(0), new: UInt(0))
        let colors: [UIColor] = lines.enumerated().map { index, line in
            if line.hasPrefix("@@") {
                remaining = hunkCounts(line) ?? (0, 0)
                return .themeBlue
            }
            if line.hasPrefix("diff --git ") { remaining = (0, 0) }
            if remaining.old == 0 && remaining.new == 0 {
                if line.hasPrefix("+++ ") {
                    if index < 32, newPath == nil { newPath = headerPath(line, prefix: "b/") }
                    return ink.secondary
                }
                if line.hasPrefix("--- ") {
                    if index < 32, oldPath == nil { oldPath = headerPath(line, prefix: "a/") }
                    return ink.secondary
                }
            }
            switch line.utf8.first {
            case UInt8(ascii: "+"):
                if remaining.new > 0 { remaining.new -= 1 }
                return .themeGreen
            case UInt8(ascii: "-"):
                if remaining.old > 0 { remaining.old -= 1 }
                return .themeRed
            case UInt8(ascii: " "):
                if remaining.old > 0 { remaining.old -= 1 }
                if remaining.new > 0 { remaining.new -= 1 }
            default:
                if line.hasPrefix("diff ") || line.hasPrefix("index ") { return ink.secondary }
            }
            return ink.body
        }
        return (newPath ?? oldPath, colors)
    }

    private static func hunkCounts(_ line: String) -> (old: UInt, new: UInt)? {
        guard line.hasPrefix("@@ ") else { return nil }
        let fields = line.dropFirst(3).split(whereSeparator: \.isWhitespace)
        func count(_ field: Substring, sign: Character) -> UInt? {
            guard field.first == sign else { return nil }
            let coordinate = field.dropFirst().split(separator: ",", maxSplits: 1, omittingEmptySubsequences: false)
            return coordinate.count == 2 ? UInt(coordinate[1]) : 1
        }
        guard fields.count >= 3, fields[2] == "@@",
              let old = count(fields[0], sign: "-"), let new = count(fields[1], sign: "+") else { return nil }
        return (old, new)
    }

    private static func table(_ lines: [String], at start: Int, ink: Ink) -> (rows: [[NSAttributedString]], end: Int)? {
        guard start + 1 < lines.count, let header = cells(lines[start]), let delimiter = cells(lines[start + 1]),
              header.count == delimiter.count else { return nil }
        var alignments: [NSTextAlignment] = []
        for cell in delimiter {
            let left = cell.hasPrefix(":")
            let right = cell.hasSuffix(":")
            let dashes = cell.dropFirst(left ? 1 : 0).dropLast(right ? 1 : 0)
            guard !dashes.isEmpty, dashes.allSatisfy({ $0 == "-" }) else { return nil }
            alignments.append(left && right ? .center : right ? .right : left ? .left : .natural)
        }
        let maxCells = 400
        guard alignments.count <= maxCells else { return nil }
        var rawRows = [header]
        var end = start + 2
        while end < lines.count {
            let trimmed = lines[end].trimmingCharacters(in: .whitespaces)
            guard fence(trimmed) == nil, heading(trimmed) == nil, listItem(trimmed) == nil, !trimmed.hasPrefix(">"),
                  let values = cells(trimmed) else { break }
            rawRows.append(values)
            if rawRows.count * alignments.count > maxCells { return nil }
            end += 1
        }
        let body = MobileStyle.body
        func row(_ values: [String], font: UIFont) -> [NSAttributedString] {
            alignments.indices.map { column in
                let style = NSMutableParagraphStyle()
                style.alignment = alignments[column]
                style.lineSpacing = 3
                let value = inline(column < values.count ? values[column] : "", base: font, color: ink.body, ink: ink, style: style)
                return NSAttributedString(attributedString: value)
            }
        }
        var rows = [row(rawRows[0], font: bold(body))]
        for values in rawRows.dropFirst() {
            rows.append(row(values, font: body))
        }
        return (rows, end)
    }

    private static func cells(_ line: String) -> [String]? {
        guard line.contains("|") else { return nil }
        let line = line.trimmingCharacters(in: .whitespaces)
        var cells = [""]
        var escaped = false
        for character in line {
            if escaped {
                if character != "|" { cells[cells.count - 1].append("\\") }
                cells[cells.count - 1].append(character)
                escaped = false
            } else if character == "\\" {
                escaped = true
            } else if character == "|" {
                cells.append("")
            } else {
                cells[cells.count - 1].append(character)
            }
        }
        if escaped { cells[cells.count - 1].append("\\") }
        guard cells.count > 1 else { return nil }
        cells = cells.map { $0.trimmingCharacters(in: .whitespaces) }
        if line.hasPrefix("|") { cells.removeFirst() }
        if line.hasSuffix("|"), cells.last == "" { cells.removeLast() }
        return cells.isEmpty ? nil : cells
    }

    private static func fence(_ line: String) -> (marker: Character, count: Int, rest: String)? {
        guard let marker = line.first, marker == "`" || marker == "~" else { return nil }
        let count = line.prefix(while: { $0 == marker }).count
        guard count >= 3 else { return nil }
        let rest = line.dropFirst(count).trimmingCharacters(in: .whitespaces)
        guard marker != "`" || !rest.contains("`") else { return nil }
        return (marker, count, rest)
    }

    private static func closes(_ closing: (marker: Character, count: Int, rest: String),
                               _ opening: (marker: Character, count: Int, rest: String)) -> Bool {
        closing.marker == opening.marker && closing.count >= opening.count && closing.rest.isEmpty
    }

    private static func codeHeader(_ language: String, color: UIColor) -> NSAttributedString {
        let style = NSMutableParagraphStyle()
        style.firstLineHeadIndent = 12
        style.headIndent = 12
        style.paragraphSpacingBefore = 10
        style.paragraphSpacing = 4
        return NSAttributedString(string: language + "\n", attributes: [
            .font: MobileStyle.secondary, .foregroundColor: color,
            .paragraphStyle: style, .markdownBlock: "code",
        ])
    }

    private static func codeLine(_ line: String, color: UIColor, edge: (first: Bool, last: Bool)) -> NSAttributedString {
        let style = NSMutableParagraphStyle()
        style.lineSpacing = 2
        style.firstLineHeadIndent = 12
        style.headIndent = 12
        style.tailIndent = -12
        style.paragraphSpacingBefore = edge.first ? 8 : 0
        style.paragraphSpacing = edge.last ? 10 : 0
        style.lineBreakMode = .byCharWrapping
        let shown = line.isEmpty ? " " : line
        return NSAttributedString(string: shown + "\n", attributes: [
            .font: MobileStyle.code, .foregroundColor: color,
            .paragraphStyle: style, .markdownBlock: "code",
        ])
    }

    private static func block(_ raw: String, ink: Ink, last: Bool, isAlert: Bool = false) -> NSAttributedString {
        var text = raw.trimmingCharacters(in: .whitespaces)
        let style = NSMutableParagraphStyle()
        style.lineSpacing = 4
        style.paragraphSpacing = last ? 12 : 4
        var base = MobileStyle.body
        var color = ink.body
        var marker = ""
        if let level = heading(text) {
            text = String(text.drop(while: { $0 == "#" })).trimmingCharacters(in: .whitespaces)
            base = MobileStyle.font(level == 1 ? 24 : level == 2 ? 22 : 19, weight: .bold)
            style.paragraphSpacingBefore = 8
        } else if let (bullet, rest) = listItem(text) {
            marker = bullet + "\t"
            text = rest
            let nesting = min(3, raw.prefix(while: { $0 == " " }).count / 2)
            let lead = CGFloat(nesting) * 12 + 4
            let width = (bullet as NSString).size(withAttributes: [.font: base]).width + 8
            style.firstLineHeadIndent = lead
            style.headIndent = lead + width
            style.tabStops = [NSTextTab(textAlignment: .left, location: lead + width)]
        } else if text.hasPrefix(">") {
            text = String(text.dropFirst()).trimmingCharacters(in: .whitespaces)
            color = isAlert ? ink.body : ink.secondary
            style.firstLineHeadIndent = 12
            style.headIndent = 12
        }
        let out = NSMutableAttributedString(string: marker, attributes: [.font: base, .foregroundColor: color, .paragraphStyle: style])
        out.append(inline(text, base: base, color: color, ink: ink, style: style))
        out.append(NSAttributedString(string: "\n", attributes: [.font: base, .paragraphStyle: style]))
        if !isAlert, raw.trimmingCharacters(in: .whitespaces).hasPrefix(">") {
            out.addAttribute(.markdownBlock, value: "quote", range: NSRange(location: 0, length: out.length))
        }
        return out
    }

    private static func heading(_ line: String) -> Int? {
        let hashes = line.prefix(while: { $0 == "#" }).count
        guard (1...6).contains(hashes), line.dropFirst(hashes).first == " " else { return nil }
        return hashes
    }

    private static func listItem(_ line: String) -> (String, String)? {
        if let first = line.first, "-*+•".contains(first), line.dropFirst().first == " " {
            let body = line.dropFirst(2)
            if body.hasPrefix("[ ] ") { return ("☐", String(body.dropFirst(4))) }
            if body.lowercased().hasPrefix("[x] ") { return ("☑", String(body.dropFirst(4))) }
            return ("•", String(body))
        }
        let digits = line.prefix(while: \.isNumber)
        let rest = line.dropFirst(digits.count)
        if !digits.isEmpty, digits.count <= 3, let mark = rest.first, ".)".contains(mark), rest.dropFirst().first == " " {
            return ("\(digits).", String(rest.dropFirst(2)))
        }
        return nil
    }

    private static func bold(_ font: UIFont) -> UIFont {
        font.fontDescriptor.withSymbolicTraits(.traitBold).map { UIFont(descriptor: $0, size: font.pointSize) } ?? font
    }

    private static func inline(_ text: String, base: UIFont, color: UIColor, ink: Ink, style: NSParagraphStyle) -> NSAttributedString {
        var options = AttributedString.MarkdownParsingOptions()
        options.interpretedSyntax = .inlineOnlyPreservingWhitespace
        options.failurePolicy = .returnPartiallyParsedIfPossible
        guard let parsed = try? AttributedString(markdown: text, options: options) else {
            return NSAttributedString(string: text, attributes: [.font: base, .foregroundColor: color, .paragraphStyle: style])
        }
        let out = NSMutableAttributedString()
        for run in parsed.runs {
            let piece = String(parsed[run.range].characters)
            let intent = run.inlinePresentationIntent ?? []
            var attrs: [NSAttributedString.Key: Any] = [.foregroundColor: color, .paragraphStyle: style]
            var font = base
            if intent.contains(.code) {
                font = MobileStyle.code
                attrs[.backgroundColor] = ink.codeFill
            } else {
                var traits: UIFontDescriptor.SymbolicTraits = []
                if intent.contains(.stronglyEmphasized) { traits.insert(.traitBold) }
                if intent.contains(.emphasized) { traits.insert(.traitItalic) }
                if !traits.isEmpty, let descriptor = base.fontDescriptor.withSymbolicTraits(traits.union(base.fontDescriptor.symbolicTraits)) {
                    font = UIFont(descriptor: descriptor, size: base.pointSize)
                }
            }
            if intent.contains(.strikethrough) { attrs[.strikethroughStyle] = NSUnderlineStyle.single.rawValue }
            if let link = run.link, ["http", "https", "mailto"].contains(link.scheme?.lowercased() ?? "") {
                attrs[.link] = link
            }
            attrs[.font] = font
            let rendered = NSMutableAttributedString(string: piece, attributes: attrs)
            if run.link == nil { decorateReferences(rendered, code: intent.contains(.code), ink: ink) }
            out.append(rendered)
        }
        return out
    }

    private static let filePattern = try! NSRegularExpression(
        pattern: #"(?<![\p{L}\p{N}_./:@~+-])((?:/|\.{1,2}/)?(?:[\p{L}\p{N}_.+-]+/)*[\p{L}\p{N}_][\p{L}\p{N}_.+-]*):([1-9][0-9]{0,8})(?![\p{L}\p{N}_/:])"#)
    private static let commitPattern = try! NSRegularExpression(pattern: #"(?<![\w/.:@-])(?:[a-fA-F0-9]{40}|[a-fA-F0-9]{64})(?![\w/.:@-])"#)
    private static let shortCommit = try! NSRegularExpression(pattern: #"\A[a-fA-F0-9]{7,64}\z"#)

    struct FileReference {
        let path: String
        let line: Int
        private static let scheme = "mu-file-reference"

        init(path: String, line: Int) { self.path = path; self.line = line }

        init?(_ url: URL) {
            guard url.scheme == Self.scheme,
                  let components = URLComponents(url: url, resolvingAgainstBaseURL: false),
                  let items = components.queryItems, items.count == 2,
                  let path = items.first(where: { $0.name == "path" })?.value,
                  let number = items.first(where: { $0.name == "line" })?.value,
                  let line = Int(number), line > 0 else { return nil }
            self.init(path: path, line: line)
        }

        var url: URL? {
            var components = URLComponents()
            components.scheme = Self.scheme
            components.queryItems = [URLQueryItem(name: "path", value: path), URLQueryItem(name: "line", value: String(line))]
            return components.url
        }
    }

    private static let bareURLPattern = try! NSRegularExpression(pattern: #"(?i)https?://[^\s<>\[\]`"']+"#)

    private static func decorateReferences(_ value: NSMutableAttributedString, code: Bool, ink: Ink) {
        let source = value.string as NSString
        let all = NSRange(location: 0, length: source.length)
        if !code, value.string.contains("://") {
            for match in bareURLPattern.matches(in: value.string, range: all) {
                var range = match.range
                while range.length > 0 {
                    let tail = source.character(at: range.location + range.length - 1)
                    if tail == 0x2E || tail == 0x2C || tail == 0x3B || tail == 0x3A || tail == 0x21 || tail == 0x3F {
                        range.length -= 1
                    } else if tail == 0x29 {
                        let candidate = source.substring(with: range)
                        let opens = candidate.filter { $0 == "(" }.count
                        let closes = candidate.filter { $0 == ")" }.count
                        if closes > opens { range.length -= 1 } else { break }
                    } else {
                        break
                    }
                }
                guard range.length > 0, value.attribute(.link, at: range.location, effectiveRange: nil) == nil,
                      let url = URL(string: source.substring(with: range)) else { continue }
                value.addAttribute(.link, value: url, range: range)
            }
        }
        let chip: [NSAttributedString.Key: Any] = [
            .font: UIFont.monospacedSystemFont(ofSize: MobileStyle.code.pointSize, weight: .semibold),
            .backgroundColor: ink.chipFill,
        ]
        for match in filePattern.matches(in: value.string, range: all) {
            let path = source.substring(with: match.range(at: 1))
            guard path.contains("/") || path.contains(".") || (code && match.range == all),
                  let line = Int(source.substring(with: match.range(at: 2))) else { continue }
            value.addAttributes(chip, range: match.range)
            if ink.hostReferences, let url = FileReference(path: path, line: line).url {
                value.addAttribute(.link, value: url, range: match.range)
            }
        }
        let commits = (code ? shortCommit : commitPattern).matches(in: value.string, range: all)
        for match in commits where source.substring(with: match.range).contains(where: \.isNumber) {
            value.addAttributes(chip, range: match.range)
            value.addAttribute(.foregroundColor, value: ink.secondary, range: match.range)
        }
    }

    #if DEBUG
    /// Every prefix of a streamed message renders as it would in one pass, and a settled block is not rendered again.
    static func smokeIncrementalFailure() -> String? {
        func comparable(_ value: NSAttributedString) -> NSAttributedString {
            let copy = NSMutableAttributedString(attributedString: value)
            copy.removeAttribute(.codeLanguage, range: NSRange(location: 0, length: copy.length))
            return copy
        }
        func same(_ a: [Part], _ b: [Part]) -> Bool {
            a.count == b.count && zip(a, b).allSatisfy { pair in
                switch pair {
                case (.text(let x), .text(let y)): comparable(x).isEqual(to: comparable(y))
                case (.table(let x), .table(let y)): x == y
                case (.diagram(let x), .diagram(let y)): x == y
                default: false
                }
            }
        }
        let source = "\n# Title\n\nOne\nparagraph. \n\n- a\n- b\n\n\n```swift\nlet a = 1\n\nlet b = 2\n```\nafter\n\n"
            + "| A | B |\n| --- | --- |\n| 1 | 2 |\n\n> [!NOTE]\n> noted\n\n~~~\n```\n\n~~~\n\nTail **bold**.\r\n\r\nEnd"
        var text = ""
        for scalar in source.unicodeScalars {
            text.unicodeScalars.append(scalar)
            let whole = assemble([renderLines(lines(of: text), palette: nil, hostReferences: false)])
            if !same(parts(text), whole) { return "incremental Markdown differs after \(text.debugDescription)" }
        }
        func language(_ parts: [Part]) -> AnyObject? {
            guard case .text(let value)? = parts.first else { return nil }
            var found: AnyObject?
            value.enumerateAttribute(.codeLanguage, in: NSRange(location: 0, length: value.length)) { mark, _, _ in
                if let mark { found = mark as AnyObject }
            }
            return found
        }
        let settled = "```swift\nlet cached = true\n```\n\nStreaming"
        guard let first = language(parts(settled)), first === language(parts(settled + " on")) else {
            return "settled Markdown block was rendered again"
        }
        return nil
    }
    #endif
}

extension NSAttributedString.Key {
    static let markdownBlock = NSAttributedString.Key("mu.markdownBlock")
}

/// Search matches painted into displayed text.
enum FindMark {
    static let matchColor = UIColor.themeYellow.withAlphaComponent(0.45)
    static let currentColor = UIColor.themeOrange.withAlphaComponent(0.85)
    static let currentMatch = NSAttributedString.Key("mu.currentMatch")

    static func rect(in text: UITextView, relativeTo view: UIView) -> CGRect? {
        guard !text.isHidden, let value = text.attributedText else { return nil }
        var rect: CGRect?
        value.enumerateAttribute(currentMatch, in: NSRange(location: 0, length: value.length)) { mark, range, stop in
            guard mark != nil,
                  let start = text.position(from: text.beginningOfDocument, offset: range.location),
                  let end = text.position(from: start, offset: range.length),
                  let selection = text.textRange(from: start, to: end) else { return }
            rect = text.convert(text.firstRect(for: selection), to: view)
            stop.pointee = true
        }
        return rect
    }

    /// Ranges of `query` in `text`, case and diacritic insensitive, not overlapping.
    static func ranges(of query: String, in text: String) -> [NSRange] {
        guard !query.isEmpty else { return [] }
        let ns = text as NSString
        var found: [NSRange] = []
        var from = 0
        while from < ns.length {
            let r = ns.range(
                of: query, options: [.caseInsensitive, .diacriticInsensitive], range: NSRange(location: from, length: ns.length - from))
            if r.location == NSNotFound || r.length == 0 { break }
            found.append(r)
            from = r.location + r.length
        }
        return found
    }

    /// Paints every match; `counter` runs on across a row's segments, and the match numbered `current` stands out.
    static func paint(_ text: NSMutableAttributedString, query: String, counter: inout Int, current: Int?) {
        for r in ranges(of: query, in: text.string) {
            text.addAttribute(.backgroundColor, value: counter == current ? currentColor : matchColor, range: r)
            if counter == current {
                text.addAttribute(.foregroundColor, value: UIColor.black, range: r)
                text.addAttribute(currentMatch, value: true, range: r)
            }
            counter += 1
        }
    }
}

struct FindHighlight: Equatable {
    var query: String
    /// Which match of this row is the one the find bar is on.
    var current: Int?
}
