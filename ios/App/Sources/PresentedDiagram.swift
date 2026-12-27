import SwiftUI
import UIKit

final class PresentedDiagramCell: UITableViewCell {
    static let reuse = "PresentedDiagramCell"

    override init(style: UITableViewCell.CellStyle, reuseIdentifier: String?) {
        super.init(style: style, reuseIdentifier: reuseIdentifier)
        backgroundColor = .clear
        separatorInset = UIEdgeInsets(top: 0, left: 10000, bottom: 0, right: 0)
    }

    required init?(coder: NSCoder) { fatalError() }

    func configure(_ diagram: NativeDiagram, timing: WorkTiming?) {
        contentConfiguration = UIHostingConfiguration {
            PresentedDiagramView(diagram: diagram, timing: timing)
                .frame(maxWidth: .infinity)
        }.margins(.horizontal, TranscriptLayout.margin).margins(.vertical, 6)
    }
}

private struct PresentedDiagramView: View {
    let diagram: NativeDiagram
    let timing: WorkTiming?
    @Environment(\.colorScheme) private var colorScheme

    var body: some View {
        let dark = colorScheme == .dark
        let scene = DiagramRenderCache.scene(for: diagram.source, dark: dark)
        VStack(alignment: .leading, spacing: 10) {
            Text(diagram.title.isEmpty ? diagram.kind.capitalized : diagram.title)
                .font(.headline)
                .accessibilityAddTraits(.isHeader)
                .accessibilityIdentifier("presentedDiagram-\(diagram.kind.lowercased())")
            if let scene {
                DiagramCanvasView(scene: scene)
                    .frame(height: min(360, max(120, CGFloat(scene.height) + 24)))
                    .background(Color(uiColor: .themeFill), in: RoundedRectangle(cornerRadius: 10))
            } else {
                Text(diagram.source)
                    .font(.system(.caption, design: .monospaced))
                    .foregroundStyle(.secondary)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(10)
                    .background(Color(uiColor: .themeFill), in: RoundedRectangle(cornerRadius: 10))
            }
            if let time = timing?.display(at: Date(), estimated: false) {
                Text(time.short).font(.footnote).foregroundStyle(.secondary).accessibilityLabel(time.spoken)
            }
        }
        .padding(12)
        .background(Color(uiColor: .themeSurface), in: RoundedRectangle(cornerRadius: 14))
        .themed()
    }
}

private struct DiagramCanvasView: View {
    let scene: NativeDiagramScene

    var body: some View {
        Canvas { context, size in
            let pad: CGFloat = 12
            let availW = max(1, size.width - pad * 2)
            let availH = max(1, size.height - pad * 2)
            let scale = min(availW / max(1, CGFloat(scene.width)), availH / max(1, CGFloat(scene.height)), 1.25)
            let ox = (size.width - CGFloat(scene.width) * scale) * 0.5
            let oy = (size.height - CGFloat(scene.height) * scale) * 0.5
            let map: (Float, Float) -> CGPoint = { CGPoint(x: ox + CGFloat($0) * scale, y: oy + CGFloat($1) * scale) }

            for item in scene.items {
                switch item {
                case .path(let commands, let fillColor, let stroke):
                    var path = Path()
                    for cmd in commands {
                        switch cmd {
                        case .moveTo(let x, let y): path.move(to: map(x, y))
                        case .lineTo(let x, let y): path.addLine(to: map(x, y))
                        case .quadTo(let cx, let cy, let x, let y):
                            path.addQuadCurve(to: map(x, y), control: map(cx, cy))
                        case .cubicTo(let c1x, let c1y, let c2x, let c2y, let x, let y):
                            path.addCurve(to: map(x, y), control1: map(c1x, c1y), control2: map(c2x, c2y))
                        case .close: path.closeSubpath()
                        }
                    }
                    if let fillColor {
                        context.fill(path, with: .color(fillColor.swiftColor))
                    }
                    if let stroke {
                        let style = StrokeStyle(
                            lineWidth: max(1, CGFloat(stroke.width) * scale),
                            dash: stroke.dash.map { CGFloat($0) * scale }
                        )
                        context.stroke(path, with: .color(stroke.color.swiftColor), style: style)
                    }
                case .text(let x, let y, let text, let fontSize, let bold, let italic, let monospace, let anchor, let baseline, let color):
                    let pt = map(x, y)
                    let sizePt = max(1, CGFloat(fontSize) * scale)
                    var font = Font.system(size: sizePt, weight: bold ? .semibold : .regular, design: monospace ? .monospaced : .default)
                    if italic { font = font.italic() }
                    let resolved = context.resolve(Text(text).font(font).foregroundStyle(color.swiftColor))
                    let uiFont: UIFont = monospace
                        ? .monospacedSystemFont(ofSize: sizePt, weight: bold ? .semibold : .regular)
                        : .systemFont(ofSize: sizePt, weight: bold ? .semibold : .regular)
                    let drawPoint: CGPoint
                    let unitAnchor: UnitPoint
                    switch baseline {
                    case .alphabetic:
                        drawPoint = CGPoint(x: pt.x, y: pt.y - uiFont.ascender)
                        unitAnchor = switch anchor {
                        case .start: .topLeading
                        case .middle: .top
                        case .end: .topTrailing
                        }
                    case .central, .middle:
                        drawPoint = pt
                        unitAnchor = switch anchor {
                        case .start: .leading
                        case .middle: .center
                        case .end: .trailing
                        }
                    }
                    context.draw(resolved, at: drawPoint, anchor: unitAnchor)
                }
            }
        }
    }
}

/// Inline UIKit view for fenced ` ```mermaid ` blocks inside Markdown stack views.
final class DiagramBlockView: UIView {
    private let source: String
    private var scene: NativeDiagramScene?
    private var heightConstraint: NSLayoutConstraint?

    init(source: String) {
        self.source = source
        super.init(frame: .zero)
        isOpaque = false
        backgroundColor = .themeFill
        layer.cornerRadius = 10
        clipsToBounds = true
        accessibilityIdentifier = "markdownDiagram"
        refreshScene()
        registerForTraitChanges([UITraitUserInterfaceStyle.self]) { (view: DiagramBlockView, _) in
            view.refreshScene()
        }
    }

    required init?(coder: NSCoder) { fatalError() }

    private func refreshScene() {
        let dark = traitCollection.userInterfaceStyle == .dark
        scene = DiagramRenderCache.scene(for: source, dark: dark)
        let h = min(360, max(120, CGFloat(scene?.height ?? 120) + 24))
        if let heightConstraint {
            heightConstraint.constant = h
        } else {
            let c = heightAnchor.constraint(equalToConstant: h)
            c.priority = .defaultHigh
            c.isActive = true
            heightConstraint = c
        }
        setNeedsDisplay()
    }

    override func draw(_ rect: CGRect) {
        guard let ctx = UIGraphicsGetCurrentContext(), let scene else { return }
        let pad: CGFloat = 12
        let availW = max(1, rect.width - pad * 2)
        let availH = max(1, rect.height - pad * 2)
        let scale = min(availW / max(1, CGFloat(scene.width)), availH / max(1, CGFloat(scene.height)), 1.25)
        let ox = (rect.width - CGFloat(scene.width) * scale) * 0.5
        let oy = (rect.height - CGFloat(scene.height) * scale) * 0.5
        let map: (Float, Float) -> CGPoint = { CGPoint(x: ox + CGFloat($0) * scale, y: oy + CGFloat($1) * scale) }

        for item in scene.items {
            switch item {
            case .path(let commands, let fillColor, let stroke):
                let cgPath = CGMutablePath()
                for cmd in commands {
                    switch cmd {
                    case .moveTo(let x, let y): cgPath.move(to: map(x, y))
                    case .lineTo(let x, let y): cgPath.addLine(to: map(x, y))
                    case .quadTo(let cx, let cy, let x, let y):
                        cgPath.addQuadCurve(to: map(x, y), control: map(cx, cy))
                    case .cubicTo(let c1x, let c1y, let c2x, let c2y, let x, let y):
                        cgPath.addCurve(to: map(x, y), control1: map(c1x, c1y), control2: map(c2x, c2y))
                    case .close: cgPath.closeSubpath()
                    }
                }
                if let fillColor {
                    ctx.saveGState()
                    ctx.addPath(cgPath)
                    ctx.setFillColor(fillColor.uiColor.cgColor)
                    ctx.fillPath()
                    ctx.restoreGState()
                }
                if let stroke {
                    ctx.saveGState()
                    ctx.addPath(cgPath)
                    ctx.setStrokeColor(stroke.color.uiColor.cgColor)
                    ctx.setLineWidth(max(1, CGFloat(stroke.width) * scale))
                    if !stroke.dash.isEmpty {
                        ctx.setLineDash(phase: 0, lengths: stroke.dash.map { CGFloat($0) * scale })
                    }
                    ctx.strokePath()
                    ctx.restoreGState()
                }
            case .text(let x, let y, let text, let fontSize, let bold, let italic, let monospace, let anchor, let baseline, let color):
                let pt = map(x, y)
                let sizePt = max(1, CGFloat(fontSize) * scale)
                let baseFont: UIFont = monospace
                    ? .monospacedSystemFont(ofSize: sizePt, weight: bold ? .semibold : .regular)
                    : .systemFont(ofSize: sizePt, weight: bold ? .semibold : .regular)
                let font: UIFont = if italic, let desc = baseFont.fontDescriptor.withSymbolicTraits(.traitItalic) {
                    UIFont(descriptor: desc, size: sizePt)
                } else {
                    baseFont
                }
                let attrs: [NSAttributedString.Key: Any] = [.font: font, .foregroundColor: color.uiColor]
                let ns = text as NSString
                let sz = ns.size(withAttributes: attrs)
                let dx: CGFloat = switch anchor {
                case .start: 0
                case .middle: -sz.width * 0.5
                case .end: -sz.width
                }
                let dy: CGFloat = switch baseline {
                case .alphabetic: -font.ascender
                case .central, .middle: -sz.height * 0.5
                }
                ns.draw(at: CGPoint(x: pt.x + dx, y: pt.y + dy), withAttributes: attrs)
            }
        }
    }
}

private enum DiagramRenderCache {
    private final class Box {
        let scene: NativeDiagramScene?
        init(_ scene: NativeDiagramScene?) { self.scene = scene }
    }
    private static let cache: NSCache<NSString, Box> = {
        let c = NSCache<NSString, Box>()
        c.countLimit = 32
        return c
    }()

    static func scene(for source: String, dark: Bool) -> NativeDiagramScene? {
        let key = "\(dark ? 1 : 0):\(source)" as NSString
        if let hit = cache.object(forKey: key) { return hit.scene }
        let built = renderMermaidDiagram(source: source, dark: dark)
        cache.setObject(Box(built), forKey: key)
        return built
    }
}

private extension DiagramColor {
    var swiftColor: Color {
        Color(.sRGB, red: Double(r) / 255.0, green: Double(g) / 255.0, blue: Double(b) / 255.0, opacity: Double(a))
    }

    var uiColor: UIColor {
        UIColor(red: CGFloat(r) / 255.0, green: CGFloat(g) / 255.0, blue: CGFloat(b) / 255.0, alpha: CGFloat(a))
    }
}
