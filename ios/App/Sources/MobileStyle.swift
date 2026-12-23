import UIKit

enum MobileStyle {
    static var heading: UIFont { font(19, weight: .semibold) }
    static var body: UIFont { font(18) }
    static var emphasis: UIFont { font(18, weight: .semibold) }
    static var summary: UIFont { font(16) }
    static var secondary: UIFont { font(15) }
    static var code: UIFont { font(16, monospaced: true) }

    static var transcriptBackground: UIColor { DeviceAppearance.customPalette?.background.color ?? .themeBackground }

    static func sectionLabel(_ text: String, footer: Bool = false) -> UITableViewHeaderFooterView {
        let view = UITableViewHeaderFooterView(reuseIdentifier: nil)
        let label = UILabel.themed()
        label.text = text
        label.font = footer ? secondary : emphasis
        label.textColor = .themeSecondaryLabel
        label.adjustsFontForContentSizeCategory = true
        label.numberOfLines = 0
        if !footer { label.accessibilityTraits.insert(.header) }
        label.translatesAutoresizingMaskIntoConstraints = false
        view.contentView.addSubview(label)
        let margins = view.contentView.layoutMarginsGuide
        NSLayoutConstraint.activate([
            label.leadingAnchor.constraint(equalTo: margins.leadingAnchor),
            label.trailingAnchor.constraint(equalTo: margins.trailingAnchor),
            label.topAnchor.constraint(equalTo: view.contentView.topAnchor, constant: 12),
            label.bottomAnchor.constraint(equalTo: view.contentView.bottomAnchor, constant: -8),
        ])
        return view
    }

    static func font(_ size: CGFloat, weight: UIFont.Weight = .regular, monospaced: Bool = false) -> UIFont {
        let size = size * DeviceAppearance.textSize.scale
        let base = monospaced ? UIFont.monospacedSystemFont(ofSize: size, weight: weight) : .systemFont(ofSize: size, weight: weight)
        return UIFontMetrics(forTextStyle: .body).scaledFont(for: base)
    }
}

struct WorkTiming: Equatable {
    enum State: Equatable {
        case running(Int64)
        case finished(UInt64)
    }

    let state: State

    init?(started: Int64?, duration: UInt64?) {
        if let duration { state = .finished(duration) }
        else if let started { state = .running(started) }
        else { return nil }
    }

    var isRunning: Bool {
        if case .running = state { return true }
        return false
    }

    func display(at now: Date, estimated: Bool) -> (short: String, spoken: String) {
        let seconds: UInt64
        let tenth: UInt64
        switch state {
        case .running(let started):
            seconds = UInt64(max(0, now.timeIntervalSince1970 - Double(started) / 1000))
            tenth = 0
        case .finished(let milliseconds):
            seconds = milliseconds / 1000
            tenth = milliseconds / 100 % 10
            if milliseconds > 0, milliseconds < 100 { return ("<0.1s", "Less than 0.1 seconds") }
        }
        var units: [(String, String)] = []
        let hours = seconds / 3600
        let minutes = seconds / 60 % 60
        let remainder = seconds % 60
        if hours > 0 { units.append(("\(hours)h", "\(hours) hour\(hours == 1 ? "" : "s")")) }
        if minutes > 0 { units.append(("\(minutes)m", "\(minutes) minute\(minutes == 1 ? "" : "s")")) }
        if tenth > 0 {
            units.append(("\(remainder).\(tenth)s", "\(remainder).\(tenth) seconds"))
        } else if remainder > 0 || units.isEmpty {
            units.append(("\(remainder)s", "\(remainder) second\(remainder == 1 ? "" : "s")"))
        }
        let offline = isRunning && estimated
        return ((offline ? "~" : "") + units.map { $0.0 }.joined(separator: " "),
                (offline ? "Estimated: " : "") + units.map { $0.1 }.joined(separator: ", "))
    }
}

/// One ticker per session, including its inspectors. Only attached, running labels tick.
@MainActor final class ElapsedClock {
    private let labels = NSHashTable<ElapsedLabel>.weakObjects()
    private var timer: Timer?
    var estimated = true {
        didSet { if estimated != oldValue { tick() } }
    }

    func setActive(_ label: ElapsedLabel, _ active: Bool) {
        if active { labels.add(label) } else { labels.remove(label) }
        if labels.count == 0 {
            stop()
        } else if timer == nil {
            let next = Timer(timeInterval: 1, repeats: true) { [weak self] _ in
                MainActor.assumeIsolated { self?.tick() }
            }
            timer = next
            RunLoop.main.add(next, forMode: .common)
        }
    }

    private func tick() {
        let active = labels.allObjects
        if active.isEmpty { stop(); return }
        let now = Date()
        for label in active { label.render(at: now) }
    }

    private func stop() {
        timer?.invalidate()
        timer = nil
    }

    deinit { timer?.invalidate() }
}

final class ElapsedHeaderRow: UIStackView {
    init(header: UIView, elapsed: ElapsedLabel) {
        super.init(frame: .zero)
        elapsed.setContentHuggingPriority(.required, for: .horizontal)
        elapsed.setContentCompressionResistancePriority(.required, for: .horizontal)
        addArrangedSubview(header)
        addArrangedSubview(elapsed)
        axis = .horizontal
        spacing = 8
        alignment = .center
    }

    required init(coder: NSCoder) { fatalError() }
}

func formatCost(_ cost: Double) -> String {
    String(format: "$%.2f", cost)
}

final class ElapsedLabel: UILabel {
    private var timing: WorkTiming?
    private weak var clock: ElapsedClock?
    private var title: String?
    private var detail: String?
    var onValue: ((String?) -> Void)?

    override init(frame: CGRect) {
        super.init(frame: frame)
        refreshFont()
        adjustsFontForContentSizeCategory = true
        textColor = .themeSecondaryLabel
        numberOfLines = 0
        isAccessibilityElement = true
        isHidden = true
    }

    required init?(coder: NSCoder) { fatalError() }

    func refreshFont() {
        let size = 15 * DeviceAppearance.textSize.scale
        font = UIFontMetrics(forTextStyle: .body).scaledFont(for: .monospacedDigitSystemFont(ofSize: size, weight: .regular))
    }

    func configure(_ timing: WorkTiming?, clock: ElapsedClock, label: String, title: String? = nil, detail: String? = nil) {
        if self.clock !== clock { self.clock?.setActive(self, false) }
        self.clock = clock
        self.timing = timing
        self.title = title
        self.detail = detail
        accessibilityLabel = label
        isHidden = timing == nil && (detail?.isEmpty ?? true)
        updateRegistration()
        render(at: Date())
    }

    override func didMoveToWindow() {
        super.didMoveToWindow()
        updateRegistration()
        if window != nil { render(at: Date()) }
    }

    private func updateRegistration() {
        clock?.setActive(self, window != nil && timing?.isRunning == true)
    }

    fileprivate func render(at now: Date) {
        let display = timing?.display(at: now, estimated: clock?.estimated ?? true)
        let parts = [title, display?.short, detail].compactMap { $0 }.filter { !$0.isEmpty }
        let text = parts.isEmpty ? nil : parts.joined(separator: " · ")
        if self.text != text { self.text = text }
        let spokenParts = [display?.spoken, detail].compactMap { $0 }.filter { !$0.isEmpty }
        let spoken = spokenParts.isEmpty ? nil : spokenParts.joined(separator: ", ")
        if accessibilityValue != spoken {
            accessibilityValue = spoken
            onValue?(spoken)
        }
    }
}
