import UIKit

extension DeviceAppearance.Theme {
    var colors: ThemeColors? { self == .tokyoNight ? .tokyoNight : nil }

    @MainActor var interfaceStyle: UIUserInterfaceStyle {
        switch self {
        case .system: .unspecified
        case .light: .light
        case .dark, .tokyoNight: .dark
        case .custom: DeviceAppearance.palette.background.prefersDarkInterface ? .dark : .light
        }
    }
}

extension DeviceAppearance.RGB {
    init?(_ color: UIColor) {
        guard let sRGB = CGColorSpace(name: CGColorSpace.sRGB),
              let components = color.cgColor.converted(to: sRGB, intent: .defaultIntent, options: nil)?.components,
              components.count == 4 else { return nil }
        func byte(_ value: CGFloat) -> Int { Int((min(1, max(0, value)) * 255).rounded()) }
        self.init(byte(components[0]) << 16 | byte(components[1]) << 8 | byte(components[2]))
    }

    var color: UIColor {
        let rgb = channels.map { CGFloat($0) / 255 }
        return UIColor(red: rgb[0], green: rgb[1], blue: rgb[2], alpha: 1)
    }
}

@MainActor func makeAppearanceSettings() -> UIViewController { AppearanceSettingsViewController() }

private final class AppearanceSettingsViewController: ThemedTableViewController, UIColorPickerViewControllerDelegate {
    private var colorSlot: DeviceAppearance.ColorSlot?

    init() {
        super.init(style: .insetGrouped)
        title = "Appearance"
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewWillAppear(_ animated: Bool) {
        super.viewWillAppear(animated)
        tableView.reloadData()
    }

    private var isCustom: Bool { DeviceAppearance.theme == .custom }
    private var previewSection: Int { isCustom ? 2 : 1 }

    override func numberOfSections(in tableView: UITableView) -> Int { previewSection + 1 }

    override func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int {
        if section == 0 { return 2 }
        if section == previewSection { return 1 }
        return DeviceAppearance.ColorSlot.allCases.count
    }

    override func tableView(_ tableView: UITableView, titleForHeaderInSection section: Int) -> String? {
        if section == previewSection { return "Preview" }
        return section == 0 ? nil : "Custom palette"
    }

    override func tableView(_ tableView: UITableView, titleForFooterInSection section: Int) -> String? {
        if section == 0 { return "Text size also follows your iOS Dynamic Type setting." }
        if section != previewSection { return "Used in the transcript. Text and accent colors may be adjusted for contrast." }
        return nil
    }

    override func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        if indexPath.section == previewSection { return previewCell() }
        let cell = UITableViewCell(style: .default, reuseIdentifier: nil)
        var content = UIListContentConfiguration.valueCell().themed()
        content.textProperties.font = MobileStyle.body
        content.secondaryTextProperties.font = MobileStyle.summary
        content.textProperties.numberOfLines = 0
        cell.accessoryType = .disclosureIndicator
        cell.accessibilityTraits.insert(.button)
        if indexPath.section == 0 {
            let theme = indexPath.row == 0
            content.text = theme ? "Theme" : "Text size"
            content.secondaryText = theme ? DeviceAppearance.theme.rawValue : DeviceAppearance.textSize.rawValue
            cell.accessibilityIdentifier = theme ? "deviceTheme" : "deviceTextSize"
        } else {
            let slot = DeviceAppearance.ColorSlot.allCases[indexPath.row]
            let color = slot.value
            content.text = slot.title
            content.secondaryText = color.label
            content.image = UIImage(systemName: "circle.fill")
            content.imageProperties.tintColor = color.color
            cell.accessibilityIdentifier = "devicePalette\(slot.title)"
        }
        cell.accessibilityLabel = content.text
        cell.accessibilityValue = content.secondaryText
        cell.contentConfiguration = content
        return cell
    }

    private func previewCell() -> UITableViewCell {
        let cell = UITableViewCell(style: .default, reuseIdentifier: nil)
        let palette = DeviceAppearance.customPalette
        var content = UIListContentConfiguration.subtitleCell().themed()
        content.text = "The assistant’s reply"
        content.secondaryText = "Example link"
        content.textProperties.font = MobileStyle.body
        content.secondaryTextProperties.font = MobileStyle.summary
        content.textProperties.numberOfLines = 0
        content.textProperties.color = palette?.text.color ?? .themeLabel
        content.secondaryTextProperties.color = palette?.accent.color ?? .tintColor
        cell.contentConfiguration = content
        cell.applyThemeBackground(palette?.background.color ?? .themeBackground)
        cell.selectionStyle = .none
        cell.accessibilityIdentifier = "deviceAppearancePreview"
        return cell
    }

    override func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) {
        tableView.deselectRow(at: indexPath, animated: true)
        if indexPath.section == previewSection { return }
        if indexPath.section == 0 {
            let theme = indexPath.row == 0
            let title = theme ? "Theme" : "Text size"
            let options = theme ? DeviceAppearance.Theme.allCases.map(\.rawValue) : DeviceAppearance.TextSize.allCases.map(\.rawValue)
            let current = theme ? DeviceAppearance.theme.rawValue : DeviceAppearance.textSize.rawValue
            let picker = AppearanceChoiceViewController(title: title, options: options, current: current) { choice in
                if theme {
                    DeviceAppearance.Theme(rawValue: choice)?.store(in: DevicePreferences.defaults)
                } else {
                    DeviceAppearance.TextSize(rawValue: choice)?.store(in: DevicePreferences.defaults)
                }
            }
            navigationController?.pushViewController(picker, animated: true)
        } else {
            let slot = DeviceAppearance.ColorSlot.allCases[indexPath.row]
            colorSlot = slot
            let picker = UIColorPickerViewController()
            picker.title = slot.title
            picker.navigationItem.title = "Custom palette"
            picker.supportsAlpha = false
            picker.selectedColor = slot.value.color
            picker.overrideUserInterfaceStyle = traitCollection.userInterfaceStyle
            picker.delegate = self
            let done = UIBarButtonItem(systemItem: .done, primaryAction: UIAction { [weak self, weak picker] _ in
                guard let self, let picker else { return }
                self.saveColor(picker.selectedColor)
                self.colorSlot = nil
                self.navigationController?.popViewController(animated: true)
            })
            done.accessibilityIdentifier = "devicePaletteDone"
            picker.navigationItem.rightBarButtonItem = done
            navigationController?.pushViewController(picker, animated: true)
        }
    }

    func colorPickerViewController(_ viewController: UIColorPickerViewController, didSelect color: UIColor, continuously: Bool) {
        if !continuously { saveColor(color) }
    }

    func colorPickerViewControllerDidFinish(_ viewController: UIColorPickerViewController) {
        saveColor(viewController.selectedColor)
        colorSlot = nil
    }

    private func saveColor(_ color: UIColor) {
        guard let slot = colorSlot, let value = DeviceAppearance.RGB(color), value != slot.value else { return }
        slot.store(value, in: DevicePreferences.defaults)
        tableView.reloadData()
    }
}

private final class AppearanceChoiceViewController: ThemedTableViewController {
    private let options: [String]
    private let current: String
    private let onPick: @MainActor (String) -> Void

    init(title: String, options: [String], current: String, onPick: @escaping @MainActor (String) -> Void) {
        self.options = options
        self.current = current
        self.onPick = onPick
        super.init(style: .insetGrouped)
        self.title = title
    }

    required init?(coder: NSCoder) { fatalError() }

    override func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int { options.count }

    override func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        let option = options[indexPath.row]
        let cell = UITableViewCell(style: .default, reuseIdentifier: nil)
        var content = cell.defaultContentConfiguration().themed()
        content.text = option
        content.textProperties.font = MobileStyle.body
        cell.contentConfiguration = content
        cell.accessibilityLabel = option
        cell.accessibilityTraits.insert(.button)
        if option == current {
            cell.accessoryType = .checkmark
            cell.accessibilityTraits.insert(.selected)
        }
        return cell
    }

    override func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) {
        tableView.deselectRow(at: indexPath, animated: true)
        let option = options[indexPath.row]
        if option != current { onPick(option) }
        navigationController?.popViewController(animated: true)
    }
}
