import UIKit

enum DevicePreferences {
    static let defaults: UserDefaults = {
        #if DEBUG
        let args = ProcessInfo.processInfo.arguments
        if let flag = args.firstIndex(of: "-mu-device-test-suite"), flag + 1 < args.count,
           let suite = UserDefaults(suiteName: args[flag + 1]) {
            return suite
        }
        #endif
        return .standard
    }()

    static let changed = Notification.Name("mu.device.preferences.changed")

    @MainActor static func didChange() {
        NotificationCenter.default.post(name: changed, object: nil)
    }
}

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
enum TranscriptSetting: String, CaseIterable {
    case showThinking, showProject, showModel, showThinkingLevel, showMode, showTurnTime

    var title: String {
        switch self {
        case .showThinking: "Show thinking separately"
        case .showProject: "Project in conversation header"
        case .showModel: "Model name"
        case .showThinkingLevel: "Thinking level"
        case .showMode: "Active mode"
        case .showTurnTime: "Live turn time"
        }
    }

    private var key: String { "mu.device.\(rawValue)" }
    var identifier: String { "device" + rawValue.prefix(1).uppercased() + rawValue.dropFirst() }

    var enabled: Bool {
        get { DevicePreferences.defaults.object(forKey: key) as? Bool ?? (self != .showThinking) }
        nonmutating set {
            DevicePreferences.defaults.set(newValue, forKey: key)
            DevicePreferences.didChange()
        }
    }
}

@MainActor
func makeTranscriptSettings() -> UIViewController { TranscriptSettingsController() }

private final class TranscriptSettingsController: UITableViewController {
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
            var content = UIListContentConfiguration.valueCell()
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
        var content = cell.defaultContentConfiguration()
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
