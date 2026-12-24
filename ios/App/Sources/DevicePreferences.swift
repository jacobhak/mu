import UIKit

@MainActor
enum TranscriptDefaults {
    static var depth: FoldDepth {
        get { FoldDepth(rawValue: DevicePreferences.defaults.integer(forKey: "mu.device.foldDepth")) ?? .compact }
        set {
            DevicePreferences.defaults.set(newValue.rawValue, forKey: "mu.device.foldDepth")
            DevicePreferences.didChange()
        }
    }
}

@MainActor
func makeTranscriptSettings() -> UIViewController { TranscriptSettingsController() }

private final class TranscriptSettingsController: ThemedTableViewController {
    init() {
        super.init(style: .insetGrouped)
        title = "Transcript & Status"
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        tableView.accessibilityIdentifier = "deviceTranscript"
    }

    override func numberOfSections(in tableView: UITableView) -> Int { 2 }

    override func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int {
        section == 0 ? 2 : TranscriptSetting.allCases.count - 1
    }

    override func tableView(_ tableView: UITableView, titleForHeaderInSection section: Int) -> String? {
        section == 0 ? "Transcript defaults" : "Visible status"
    }

    override func tableView(_ tableView: UITableView, titleForFooterInSection section: Int) -> String? {
        section == 0 ? "You can still change detail and thinking from the conversation menu."
            : "Turning off a field doesn’t hide requests, connection warnings, or conversation controls."
    }

    override func tableView(_ tableView: UITableView, cellForRowAt path: IndexPath) -> UITableViewCell {
        let cell = UITableViewCell(style: .default, reuseIdentifier: nil)
        if path.section == 0 && path.row == 0 {
            var content = UIListContentConfiguration.valueCell().themed()
            content.text = "Work detail"
            content.secondaryText = TranscriptDefaults.depth.title
            content.textProperties.font = MobileStyle.body
            content.secondaryTextProperties.font = MobileStyle.summary
            cell.contentConfiguration = content
            cell.accessoryType = .disclosureIndicator
            cell.accessibilityIdentifier = "deviceFoldDepth"
            cell.accessibilityLabel = content.text
            cell.accessibilityValue = content.secondaryText
            return cell
        }
        let setting = TranscriptSetting.allCases[path.section == 0 ? 0 : path.row + 1]
        var content = cell.defaultContentConfiguration().themed()
        content.text = setting.title
        content.textProperties.font = MobileStyle.body
        content.textProperties.numberOfLines = 0
        cell.contentConfiguration = content
        cell.selectionStyle = .none
        cell.isAccessibilityElement = false
        let toggle = UISwitch()
        toggle.isOn = setting.enabled
        toggle.accessibilityIdentifier = setting.identifier
        toggle.accessibilityLabel = setting.title
        toggle.addAction(UIAction { [weak toggle] _ in
            if let toggle { setting.enabled = toggle.isOn }
        }, for: .valueChanged)
        cell.accessoryView = toggle
        cell.accessibilityElements = [toggle]
        return cell
    }

    override func tableView(_ tableView: UITableView, didSelectRowAt path: IndexPath) {
        tableView.deselectRow(at: path, animated: true)
        guard path.section == 0, path.row == 0 else { return }
        let sheet = UIAlertController(title: "Work detail", message: nil, preferredStyle: .actionSheet)
        for depth in FoldDepth.allCases {
            sheet.addAction(UIAlertAction(title: depth.title, style: .default) { [weak self] _ in
                if depth != TranscriptDefaults.depth { TranscriptDefaults.depth = depth }
                self?.tableView.reloadRows(at: [path], with: .none)
            })
        }
        sheet.addAction(UIAlertAction(title: "Cancel", style: .cancel))
        sheet.popoverPresentationController?.sourceView = tableView
        sheet.popoverPresentationController?.sourceRect = tableView.rectForRow(at: path)
        present(sheet, animated: true)
    }
}
