import UIKit

/// Assistant text as readable rich text: headings, lists, quotes, bold, links, inline code and fenced code blocks.
enum Markdown {
    static func render(_ text: String, color: UIColor = .label) -> NSAttributedString {
        let out = NSMutableAttributedString()
        var fenced = false
        var lines = text.components(separatedBy: "\n")
        while lines.last?.isEmpty == true, lines.count > 1 { lines.removeLast() }
        for (i, raw) in lines.enumerated() {
            let trimmed = raw.trimmingCharacters(in: .whitespaces)
            if trimmed.hasPrefix("```") {
                fenced.toggle()
                continue
            }
            let nextBlank = i + 1 >= lines.count || lines[i + 1].trimmingCharacters(in: .whitespaces).isEmpty
            if fenced {
                out.append(codeLine(raw, color: color, edge: edge(lines, i)))
            } else if trimmed.isEmpty {
                continue
            } else {
                out.append(block(raw, color: color, last: nextBlank))
            }
        }
        if out.length > 0, out.string.hasSuffix("\n") { out.deleteCharacters(in: NSRange(location: out.length - 1, length: 1)) }
        return out
    }

    /// Whether a code line opens and closes its block, for the space around the block.
    private static func edge(_ lines: [String], _ i: Int) -> (first: Bool, last: Bool) {
        let isFence: (Int) -> Bool = { $0 < 0 || $0 >= lines.count || lines[$0].trimmingCharacters(in: .whitespaces).hasPrefix("```") }
        return (isFence(i - 1), isFence(i + 1))
    }

    static var codeFont: UIFont {
        UIFontMetrics(forTextStyle: .callout).scaledFont(for: .monospacedSystemFont(ofSize: 13, weight: .regular))
    }

    private static func codeLine(_ line: String, color: UIColor, edge: (first: Bool, last: Bool)) -> NSAttributedString {
        let style = NSMutableParagraphStyle()
        style.lineSpacing = 1
        style.firstLineHeadIndent = 0
        style.paragraphSpacingBefore = edge.first ? 6 : 0
        style.paragraphSpacing = edge.last ? 8 : 0
        style.lineBreakMode = .byCharWrapping
        let shown = line.isEmpty ? " " : line
        return NSAttributedString(string: shown + "\n", attributes: [
            .font: codeFont, .foregroundColor: color, .backgroundColor: UIColor.tertiarySystemFill,
            .paragraphStyle: style, .markdownBlock: "code",
        ])
    }

    private static func block(_ raw: String, color: UIColor, last: Bool) -> NSAttributedString {
        var text = raw.trimmingCharacters(in: .whitespaces)
        let style = NSMutableParagraphStyle()
        style.lineSpacing = 3
        style.paragraphSpacing = last ? 8 : 3
        var base = UIFont.preferredFont(forTextStyle: .body)
        var color = color
        var marker = ""
        if let level = heading(text) {
            text = String(text.drop(while: { $0 == "#" })).trimmingCharacters(in: .whitespaces)
            base = bold(UIFont.preferredFont(forTextStyle: level == 1 ? .title3 : .headline))
            style.paragraphSpacingBefore = 4
        } else if let (bullet, rest) = listItem(text) {
            marker = bullet + "\t"
            text = rest
            let indent: CGFloat = bullet.count > 1 ? 26 : 18
            style.firstLineHeadIndent = 4
            style.headIndent = indent
            style.tabStops = [NSTextTab(textAlignment: .left, location: indent)]
        } else if text.hasPrefix(">") {
            text = String(text.dropFirst()).trimmingCharacters(in: .whitespaces)
            color = .secondaryLabel
            style.firstLineHeadIndent = 12
            style.headIndent = 12
        }
        let out = NSMutableAttributedString(string: marker, attributes: [.font: base, .foregroundColor: color, .paragraphStyle: style])
        out.append(inline(text, base: base, color: color, style: style))
        out.append(NSAttributedString(string: "\n", attributes: [.font: base, .paragraphStyle: style]))
        return out
    }

    private static func heading(_ line: String) -> Int? {
        let hashes = line.prefix(while: { $0 == "#" }).count
        guard (1...6).contains(hashes), line.dropFirst(hashes).first == " " else { return nil }
        return hashes
    }

    private static func listItem(_ line: String) -> (String, String)? {
        if let first = line.first, "-*+•".contains(first), line.dropFirst().first == " " {
            return ("•", String(line.dropFirst(2)))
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

    static func inline(_ text: String, base: UIFont, color: UIColor, style: NSParagraphStyle) -> NSAttributedString {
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
                font = UIFontMetrics(forTextStyle: .callout).scaledFont(
                    for: .monospacedSystemFont(ofSize: base.pointSize * 0.88, weight: .regular))
                attrs[.backgroundColor] = UIColor.tertiarySystemFill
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
    private static let currentMatch = NSAttributedString.Key("mu.currentMatch")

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
            if counter == current { text.addAttribute(currentMatch, value: true, range: r) }
            counter += 1
        }
    }
}

struct FindHighlight: Equatable {
    var query: String
    /// Which match of this row is the one the find bar is on.
    var current: Int?
}
