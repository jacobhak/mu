import UIKit

/// Assistant text as readable rich text: headings, lists, quotes, tables, bold, links, inline code and fenced code blocks.
enum Markdown {
    enum Part {
        case text(NSAttributedString)
        /// Rows of equally many cells; the first is the header.
        case table([[NSAttributedString]])
    }

    private final class CachedParts {
        let traits: UITraitCollection
        let appContentSize: UIContentSizeCategory
        let textSize: DeviceAppearance.TextSize
        let palette: DeviceAppearance.Palette?
        let parts: [Part]

        init(traits: UITraitCollection, appContentSize: UIContentSizeCategory, textSize: DeviceAppearance.TextSize,
             palette: DeviceAppearance.Palette?, parts: [Part]) {
            self.traits = traits
            self.appContentSize = appContentSize
            self.textSize = textSize
            self.palette = palette
            self.parts = parts
        }
    }

    private static let partsCache: NSCache<NSData, CachedParts> = {
        let cache = NSCache<NSData, CachedParts>()
        cache.countLimit = 64
        cache.totalCostLimit = 256 << 10
        return cache
    }()

    /// The displayed strings in order, one per text part and one per table cell, for Find.
    static func segments(_ text: String) -> [String] {
        parts(text).flatMap { part -> [String] in
            switch part {
            case .text(let value): return [value.string]
            case .table(let rows): return rows.flatMap { row in row.map(\.string) }
            }
        }
    }

    static func parts(_ text: String, palette: DeviceAppearance.Palette? = nil) -> [Part] {
        guard Thread.isMainThread, text.utf8.count <= 32 << 10 else {
            return renderParts(text, palette: palette)
        }
        // String equality folds canonically equivalent spellings; rendered text preserves them.
        let key = Data(text.utf8) as NSData
        let traits = UITraitCollection.current
        // Font metrics can fall back to the app setting outside a view's trait environment.
        let appContentSize = MainActor.assumeIsolated { UIApplication.shared.preferredContentSizeCategory }
        let textSize = DeviceAppearance.textSize
        if let cached = partsCache.object(forKey: key), cached.traits == traits, cached.appContentSize == appContentSize,
           cached.textSize == textSize, cached.palette == palette {
            return cached.parts
        }
        let parts = renderParts(text, palette: palette)
        let cached = CachedParts(traits: traits, appContentSize: appContentSize, textSize: textSize, palette: palette, parts: parts)
        partsCache.setObject(cached, forKey: key, cost: key.length)
        return parts
    }

    private struct Ink {
        let body: UIColor
        let secondary: UIColor
        let codeFill: UIColor
    }

    private static func renderParts(_ text: String, palette: DeviceAppearance.Palette?) -> [Part] {
        let color = palette?.text.color
        let ink = Ink(body: color ?? .label, secondary: color ?? .secondaryLabel, codeFill: palette?.surface.color ?? .tertiarySystemFill)
        var parts: [Part] = []
        var out = NSMutableAttributedString()
        var lines = text.replacingOccurrences(of: "\r\n", with: "\n").components(separatedBy: "\n")
        if lines.last == "" { lines.removeLast() }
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
            if out.length > 0, out.string.hasSuffix("\n") { out.deleteCharacters(in: NSRange(location: out.length - 1, length: 1)) }
            if out.length > 0 { parts.append(.text(NSAttributedString(attributedString: out))) }
            out = NSMutableAttributedString()
        }
        var i = 0
        while i < lines.count {
            let raw = lines[i]
            let trimmed = raw.trimmingCharacters(in: .whitespaces)
            if let opening = fence(trimmed) {
                flushParagraph()
                let language = opening.rest.split(whereSeparator: \.isWhitespace).first.map(String.init)
                if let language { out.append(codeHeader(language, color: ink.secondary)) }
                i += 1
                let start = i
                while i < lines.count {
                    if let closing = fence(lines[i].trimmingCharacters(in: .whitespaces)),
                       closing.marker == opening.marker, closing.count >= opening.count, closing.rest.isEmpty { break }
                    i += 1
                }
                let code = out.length
                for j in start..<i {
                    out.append(codeLine(lines[j], color: ink.body, edge: (j == start && language == nil, j == i - 1)))
                }
                // An unclosed fence is still streaming: it stays plain until it is whole.
                if let language, i < lines.count, i > start {
                    out.addAttribute(.codeLanguage, value: CodeLanguage(language),
                                     range: NSRange(location: code, length: out.length - code - 1))
                }
            } else if trimmed.isEmpty {
                flushParagraph()
            } else if heading(trimmed) != nil || listItem(trimmed) != nil || trimmed.hasPrefix(">") {
                flushParagraph()
                let nextBlank = i + 1 >= lines.count || lines[i + 1].trimmingCharacters(in: .whitespaces).isEmpty
                out.append(block(raw, ink: ink, last: nextBlank))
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
        let body = MobileStyle.body
        func row(_ values: [String], font: UIFont) -> [NSAttributedString] {
            alignments.indices.map { column in
                let style = NSMutableParagraphStyle()
                style.alignment = alignments[column]
                style.lineSpacing = 3
                let value = inline(column < values.count ? values[column] : "", base: font, color: ink.body, codeFill: ink.codeFill, style: style)
                return NSAttributedString(attributedString: value)
            }
        }
        var rows = [row(header, font: bold(body))]
        var end = start + 2
        while end < lines.count {
            let trimmed = lines[end].trimmingCharacters(in: .whitespaces)
            guard fence(trimmed) == nil, heading(trimmed) == nil, listItem(trimmed) == nil, !trimmed.hasPrefix(">"),
                  let values = cells(trimmed) else { break }
            rows.append(row(values, font: body))
            end += 1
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

    private static func block(_ raw: String, ink: Ink, last: Bool) -> NSAttributedString {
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
            color = ink.secondary
            style.firstLineHeadIndent = 12
            style.headIndent = 12
        }
        let out = NSMutableAttributedString(string: marker, attributes: [.font: base, .foregroundColor: color, .paragraphStyle: style])
        out.append(inline(text, base: base, color: color, codeFill: ink.codeFill, style: style))
        out.append(NSAttributedString(string: "\n", attributes: [.font: base, .paragraphStyle: style]))
        if raw.trimmingCharacters(in: .whitespaces).hasPrefix(">") {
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

    private static func inline(_ text: String, base: UIFont, color: UIColor, codeFill: UIColor, style: NSParagraphStyle) -> NSAttributedString {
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
                attrs[.backgroundColor] = codeFill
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
            out.append(NSAttributedString(string: piece, attributes: attrs))
        }
        return out
    }
}

extension NSAttributedString.Key {
    static let markdownBlock = NSAttributedString.Key("mu.markdownBlock")
}

/// Search matches painted into displayed text.
enum FindMark {
    static let matchColor = UIColor.systemYellow.withAlphaComponent(0.45)
    static let currentColor = UIColor.systemOrange.withAlphaComponent(0.85)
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
