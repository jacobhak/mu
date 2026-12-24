import Foundation

enum DevicePreferences {
    static let defaults = UserDefaults.standard

    static let changed = Notification.Name("mu.device.preferences.changed")

    @MainActor static func didChange() {
        NotificationCenter.default.post(name: changed, object: nil)
    }

    @MainActor static func set(_ value: Any, forKey key: String, in defaults: UserDefaults) {
        defaults.set(value, forKey: key)
        didChange()
    }
}

@MainActor
enum TranscriptSetting: String, CaseIterable {
    case showThinking, showProject, showModel, showThinkingLevel, showMode

    var title: String {
        switch self {
        case .showThinking: "Show thinking separately"
        case .showProject: "Project in conversation header"
        case .showModel: "Model name"
        case .showThinkingLevel: "Thinking level"
        case .showMode: "Active mode"
        }
    }

    private var key: String { "mu.device.\(rawValue)" }
    var identifier: String { "device" + rawValue.prefix(1).uppercased() + rawValue.dropFirst() }

    var enabled: Bool {
        get { isEnabled(in: DevicePreferences.defaults) }
        nonmutating set { store(newValue, in: DevicePreferences.defaults) }
    }

    func isEnabled(in defaults: UserDefaults) -> Bool {
        defaults.object(forKey: key) as? Bool ?? (self != .showThinking)
    }

    func store(_ enabled: Bool, in defaults: UserDefaults) {
        DevicePreferences.set(enabled, forKey: key, in: defaults)
    }
}

@MainActor
enum NotificationSetting: String, CaseIterable {
    case waitingAlerts = "deviceWaitingAlerts"
    case finishedAlerts = "deviceFinishedAlerts"
    case waitingHaptics = "deviceWaitingHaptics"
    case finishedHaptics = "deviceFinishedHaptics"

    var title: String {
        switch self {
        case .waitingAlerts, .waitingHaptics: return "Agent needs you"
        case .finishedAlerts, .finishedHaptics: return "Agent finishes a turn"
        }
    }

    private var key: String { "mu.device.notifications.\(rawValue)" }

    var enabled: Bool {
        get { isEnabled(in: DevicePreferences.defaults) }
        nonmutating set { store(newValue, in: DevicePreferences.defaults) }
    }

    func isEnabled(in defaults: UserDefaults) -> Bool {
        defaults.object(forKey: key) as? Bool ?? (self == .waitingAlerts || self == .waitingHaptics)
    }

    func store(_ enabled: Bool, in defaults: UserDefaults) {
        DevicePreferences.set(enabled, forKey: key, in: defaults)
    }
}

@MainActor
enum AgentNotification {
    case waiting, finished

    var showsBanner: Bool { showsBanner(in: DevicePreferences.defaults) }

    func showsBanner(in defaults: UserDefaults) -> Bool {
        (self == .waiting ? NotificationSetting.waitingAlerts : .finishedAlerts).isEnabled(in: defaults)
    }

    func playsHaptic(in defaults: UserDefaults = DevicePreferences.defaults) -> Bool {
        (self == .waiting ? NotificationSetting.waitingHaptics : .finishedHaptics).isEnabled(in: defaults)
    }
}

enum DeviceAppearance {
    enum Theme: String, CaseIterable {
        case system = "System", light = "Light", dark = "Dark", tokyoNight = "Tokyo Night", custom = "Custom"

        @MainActor func store(in defaults: UserDefaults) {
            DevicePreferences.set(rawValue, forKey: DeviceAppearance.themeKey, in: defaults)
        }
    }

    enum TextSize: String, CaseIterable {
        case system = "System", smaller = "Smaller", larger = "Larger"

        var scale: CGFloat {
            switch self {
            case .system: 1
            case .smaller: 0.9
            case .larger: 1.15
            }
        }

        @MainActor func store(in defaults: UserDefaults) {
            DevicePreferences.set(rawValue, forKey: DeviceAppearance.textSizeKey, in: defaults)
        }
    }

    enum ColorSlot: String, CaseIterable {
        case background, text, accent
        var title: String { rawValue.capitalized }
        private var key: String { "mu.device.palette.\(rawValue)" }
        var value: RGB { value(in: DevicePreferences.defaults) }

        func value(in defaults: UserDefaults) -> RGB {
            if let stored = defaults.object(forKey: key) as? Int, (0...0xFFFFFF).contains(stored) {
                return RGB(stored)
            }
            switch self {
            case .background: return RGB(0xFAF5E9)
            case .text: return RGB(0x352C24)
            case .accent: return RGB(0x744B2D)
            }
        }

        @MainActor func store(_ color: RGB, in defaults: UserDefaults) {
            DevicePreferences.set(color.hex, forKey: key, in: defaults)
        }
    }

    struct RGB: Equatable {
        let hex: Int
        init(_ hex: Int) { self.hex = hex }

        var label: String { String(format: "#%06X", hex) }
        var channels: [Int] { [hex >> 16, (hex >> 8) & 255, hex & 255] }

        private var luminance: Double {
            let rgb = channels.map { component in
                let v = Double(component) / 255
                return v <= 0.04045 ? v / 12.92 : pow((v + 0.055) / 1.055, 2.4)
            }
            return 0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2]
        }

        func contrasts(with other: RGB) -> Bool {
            let a = luminance, b = other.luminance
            return (max(a, b) + 0.05) / (min(a, b) + 0.05) >= 4.5
        }

        var prefersDarkInterface: Bool { luminance < 0.179 }
        var readableForeground: RGB { RGB(prefersDarkInterface ? 0xFFFFFF : 0x000000) }

        func surface(toward foreground: RGB) -> RGB {
            let blended = zip(channels, foreground.channels).map { Int((Double($0.0) * 0.94 + Double($0.1) * 0.06).rounded()) }
            let candidate = RGB(blended[0] << 16 | blended[1] << 8 | blended[2])
            return foreground.contrasts(with: candidate) ? candidate : self
        }
    }

    struct Palette: Equatable {
        let background: RGB
        let surface: RGB
        let text: RGB
        let accent: RGB

        init(in defaults: UserDefaults) {
            let background = ColorSlot.background.value(in: defaults)
            let fallback = background.readableForeground
            let surface = background.surface(toward: fallback)
            func readable(_ color: RGB) -> RGB {
                color.contrasts(with: background) && color.contrasts(with: surface) ? color : fallback
            }
            self.background = background
            self.surface = surface
            text = readable(ColorSlot.text.value(in: defaults))
            accent = readable(ColorSlot.accent.value(in: defaults))
        }
    }

    private static let themeKey = "mu.device.theme"
    private static let textSizeKey = "mu.device.textSize"

    static func theme(in defaults: UserDefaults) -> Theme {
        defaults.string(forKey: themeKey).flatMap(Theme.init(rawValue:)) ?? .system
    }
    static func textSize(in defaults: UserDefaults) -> TextSize {
        defaults.string(forKey: textSizeKey).flatMap(TextSize.init(rawValue:)) ?? .system
    }

    static var theme: Theme { theme(in: DevicePreferences.defaults) }
    static var textSize: TextSize { textSize(in: DevicePreferences.defaults) }
    static var palette: Palette { Palette(in: DevicePreferences.defaults) }
    static var customPalette: Palette? { customPalette(in: DevicePreferences.defaults) }

    static func customPalette(in defaults: UserDefaults) -> Palette? {
        theme(in: defaults) == .custom ? Palette(in: defaults) : nil
    }
}
