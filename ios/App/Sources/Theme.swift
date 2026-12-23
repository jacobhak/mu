import SwiftUI
import UIKit

/// The palette a window draws with; `nil` is the system's own colours. Changing it re-resolves every themed colour.
struct ThemeTrait: UITraitDefinition {
    static let defaultValue: ThemeColors? = nil
    static let affectsColorAppearance = true
    static let name = "Theme"
    static let identifier = "mu.theme"
}

extension ThemeColors {
    static let tokyoNight = tokyoNightColors()

    fileprivate func color(_ key: KeyPath<ThemeColors, UInt32>, _ alpha: CGFloat = 1) -> UIColor {
        DeviceAppearance.RGB(Int(self[keyPath: key])).color.withAlphaComponent(alpha)
    }
}

/// The app's colour roles: the system colour, or its counterpart in the window's palette. Views use these instead of
/// the system colours, which would ignore the palette.
extension UIColor {
    fileprivate static func themed(_ system: UIColor, _ palette: @escaping (ThemeColors) -> UIColor) -> UIColor {
        UIColor { traits in
            traits[ThemeTrait.self].map(palette) ?? system.resolvedColor(with: traits)
        }
    }

    static let themeLabel = themed(.label) { $0.color(\.ink) }
    static let themeSecondaryLabel = themed(.secondaryLabel) { $0.color(\.ink, 0.68) }
    static let themeTertiaryLabel = themed(.tertiaryLabel) { $0.color(\.ink, 0.5) }
    static let themePlaceholder = themed(.placeholderText) { $0.color(\.ink, 0.5) }
    static let themeSeparator = themed(.separator) { $0.color(\.ink, 0.14) }

    static let themeBackground = themed(.systemBackground) { $0.color(\.background) }
    static let themeSurface = themed(.secondarySystemBackground) { $0.color(\.raised) }
    static let themeInset = themed(.tertiarySystemBackground) { $0.color(\.background) }
    static let themeGroupedBackground = themed(.systemGroupedBackground) { $0.color(\.background) }
    static let themeGroupedSurface = themed(.secondarySystemGroupedBackground) { $0.color(\.raised) }

    static let themeStrongFill = themed(.secondarySystemFill) { $0.color(\.ink, 0.16) }
    static let themeFill = themed(.tertiarySystemFill) { $0.color(\.ink, 0.098) }
    static let themeFaintFill = themed(.quaternarySystemFill) { $0.color(\.ink, 0.075) }

    static let themeBlue = themed(.systemBlue) { $0.color(\.accent) }
    static let themeRed = themed(.systemRed) { $0.color(\.red) }
    static let themeOrange = themed(.systemOrange) { $0.color(\.yellow) }
    static let themeYellow = themed(.systemYellow) { $0.color(\.yellow) }
    static let themeGreen = themed(.systemGreen) { $0.color(\.green) }
    static let themePurple = themed(.systemPurple) { $0.color(\.magenta) }
    static let themeIndigo = themed(.systemIndigo) { $0.color(\.magenta) }
    static let themeTeal = themed(.systemTeal) { $0.color(\.cyan) }
    /// Text on a control filled with the accent.
    static let themeOnAccent = themed(.white) { $0.color(\.background) }

    static let themeTerminal = themed(UIColor(white: 0.07, alpha: 1)) { $0.color(\.sunk) }
    static let themeTerminalBar = themed(UIColor(white: 0.13, alpha: 1)) { $0.color(\.raised) }
    static let themeTerminalText = themed(UIColor(white: 0.9, alpha: 1)) { $0.color(\.ink) }

    static func themeSyntax(_ role: SyntaxRole, system: UIColor) -> UIColor {
        themed(system) { colors in
            switch role {
            case .comment: colors.color(\.ink, 0.68)
            case .keyword: colors.color(\.magenta)
            case .stringLiteral, .added: colors.color(\.green)
            case .number: colors.color(\.orange)
            case .removed: colors.color(\.red)
            }
        }
    }

    /// The themed counterpart of a colour UIKit chose for a list's text.
    fileprivate static func themedListText(_ base: UIColor) -> UIColor {
        switch base {
        case .label: .themeLabel
        case .secondaryLabel: .themeSecondaryLabel
        case .tertiaryLabel: .themeTertiaryLabel
        default: base
        }
    }

    /// The themed counterpart of the background UIKit chose for a list cell in its current state.
    fileprivate static func themedListBackground(_ base: UIColor) -> UIColor {
        UIColor { traits in
            let resolved = base.resolvedColor(with: traits)
            guard let colors = traits[ThemeTrait.self], resolved.cgColor.alpha > 0 else { return resolved }
            if resolved == UIColor.secondarySystemGroupedBackground.resolvedColor(with: traits) { return colors.color(\.raised) }
            if resolved == UIColor.systemBackground.resolvedColor(with: traits) { return colors.color(\.background) }
            return colors.color(\.ink, 0.16)
        }
    }
}

extension UIListContentConfiguration {
    func themed() -> Self {
        var content = self
        content.textProperties.color = .themedListText(textProperties.color)
        content.secondaryTextProperties.color = .themedListText(secondaryTextProperties.color)
        return content
    }
}

extension UIButton.Configuration {
    static func themedGray() -> Self {
        var configuration = gray()
        configuration.background.backgroundColorTransformer = UIConfigurationColorTransformer { base in
            .themed(base) { $0.color(\.ink, 0.12) }
        }
        return configuration
    }
    static func themedFilled() -> Self {
        var configuration = filled()
        configuration.baseForegroundColor = .themeOnAccent
        return configuration
    }
}

extension UITextField {
    func applyThemedBorder() {
        borderStyle = .roundedRect
        backgroundColor = .themed(.systemBackground) { $0.color(\.sunk) }
    }
}

extension UILabel {
    static func themed() -> UILabel {
        let label = UILabel()
        label.textColor = .themeLabel
        return label
    }
}

extension UITextView {
    static func themed() -> UITextView {
        let view = UITextView()
        view.textColor = .themeLabel
        view.backgroundColor = .themeBackground
        return view
    }
}

extension View {
    /// Makes `.primary`, `.secondary` and `.tertiary` the themed text steps.
    func themed() -> some View {
        foregroundStyle(Color(uiColor: .themeLabel), Color(uiColor: .themeSecondaryLabel), Color(uiColor: .themeTertiaryLabel))
    }
}

/// A table screen whose surfaces, headers and default cells follow the theme.
class ThemedTableViewController: UITableViewController {
    override func viewDidLoad() {
        super.viewDidLoad()
        tableView.backgroundColor = tableView.style == .plain ? .themeBackground : .themeGroupedBackground
        tableView.separatorColor = .themeSeparator
    }

    override func tableView(_ tableView: UITableView, willDisplay cell: UITableViewCell, forRowAt indexPath: IndexPath) {
        cell.themeBackground()
    }

    override func tableView(_ tableView: UITableView, willDisplayHeaderView view: UIView, forSection section: Int) {
        themeText(of: view)
    }

    override func tableView(_ tableView: UITableView, willDisplayFooterView view: UIView, forSection section: Int) {
        themeText(of: view)
    }

    private func themeText(of view: UIView) {
        guard let view = view as? UITableViewHeaderFooterView, let label = view.textLabel, label.text != nil else { return }
        label.textColor = .themeSecondaryLabel
    }
}

extension UITableViewCell {
    /// Themes a background that `applyThemeBackground` has not set yet.
    fileprivate func themeBackground() {
        guard backgroundConfiguration?.backgroundColorTransformer == nil, backgroundColor != .clear else { return }
        applyThemeBackground()
    }

    /// Draws `color` in every state, or the themed counterpart of UIKit's own background for the current state.
    func applyThemeBackground(_ color: UIColor? = nil) {
        var background = defaultBackgroundConfiguration()
        background.backgroundColorTransformer = UIConfigurationColorTransformer { color ?? .themedListBackground($0) }
        backgroundConfiguration = background
    }
}

enum ThemeAppearance {
    /// Bars and controls that UIKit colours itself.
    @MainActor static func install() {
        let title: [NSAttributedString.Key: Any] = [.foregroundColor: UIColor.themeLabel]
        UINavigationBar.appearance().titleTextAttributes = title
        UINavigationBar.appearance().largeTitleTextAttributes = title
        UITextField.appearance().textColor = .themeLabel
        UISwitch.appearance().onTintColor = .themed(.systemGreen) { $0.color(\.accent) }
    }

    @MainActor static func apply(to window: UIWindow) {
        let style = DeviceAppearance.theme.interfaceStyle
        if window.overrideUserInterfaceStyle != style { window.overrideUserInterfaceStyle = style }
        let colors = DeviceAppearance.theme.colors
        guard window.traitCollection[ThemeTrait.self] != colors else { return }
        window.traitOverrides[ThemeTrait.self] = colors
        window.tintColor = colors == nil ? nil : .themeBlue
    }
}
