import UIKit

@MainActor
private enum NotificationSetting: String {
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
        get {
            DevicePreferences.defaults.object(forKey: key) as? Bool ?? (self == .waitingAlerts || self == .waitingHaptics)
        }
        nonmutating set {
            DevicePreferences.defaults.set(newValue, forKey: key)
            DevicePreferences.didChange()
        }
    }
}

@MainActor
func makeNotificationSettings() -> UIViewController { NotificationSettingsController() }

private final class NotificationSettingsController: ThemedTableViewController {
    private let sections: [[NotificationSetting]] = [[.waitingAlerts, .finishedAlerts], [.waitingHaptics, .finishedHaptics]]

    init() {
        super.init(style: .insetGrouped)
        title = "Notifications"
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        tableView.accessibilityIdentifier = "deviceNotifications"
        NotificationCenter.default.addObserver(self, selector: #selector(preferencesChanged), name: DevicePreferences.changed, object: nil)
    }

    @objc private func preferencesChanged() {
        for path in tableView.indexPathsForVisibleRows ?? [] {
            let toggle = tableView.cellForRow(at: path)?.accessoryView as? UISwitch
            toggle?.setOn(sections[path.section][path.row].enabled, animated: true)
        }
    }

    override func numberOfSections(in tableView: UITableView) -> Int { sections.count }

    override func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int { sections[section].count }

    override func tableView(_ tableView: UITableView, titleForHeaderInSection section: Int) -> String? {
        section == 0 ? "In-app alerts" : "Haptics"
    }

    override func tableView(_ tableView: UITableView, titleForFooterInSection section: Int) -> String? {
        section == 0 ? "Banners appear only while you’re using mu. Questions and approvals stay in the conversation even if alerts are off." : nil
    }

    override func tableView(_ tableView: UITableView, cellForRowAt path: IndexPath) -> UITableViewCell {
        let setting = sections[path.section][path.row]
        let cell = UITableViewCell(style: .default, reuseIdentifier: nil)
        var content = UIListContentConfiguration.cell().themed()
        content.text = setting.title
        content.textProperties.font = MobileStyle.body
        content.textProperties.numberOfLines = 0
        cell.contentConfiguration = content
        cell.selectionStyle = .none
        cell.isAccessibilityElement = false
        let toggle = UISwitch()
        toggle.isOn = setting.enabled
        toggle.accessibilityIdentifier = setting.rawValue
        toggle.accessibilityLabel = "\(setting.title), \(path.section == 0 ? "in-app alert" : "haptics")"
        toggle.addAction(UIAction { [weak toggle] _ in
            if let toggle { setting.enabled = toggle.isOn }
        }, for: .valueChanged)
        cell.accessoryView = toggle
        cell.accessibilityElements = [toggle]
        return cell
    }
}

@MainActor
enum AgentNotification {
    case waiting, finished

    var showsBanner: Bool { (self == .waiting ? NotificationSetting.waitingAlerts : .finishedAlerts).enabled }

    func playHaptic() {
        guard (self == .waiting ? NotificationSetting.waitingHaptics : .finishedHaptics).enabled else { return }
        if self == .waiting {
            UINotificationFeedbackGenerator().notificationOccurred(.warning)
        } else {
            UIImpactFeedbackGenerator(style: .light).impactOccurred()
        }
    }
}

final class AgentAlertBanner: UIView {
    private let button = UIButton(type: .system)
    private var waitingAgent: Agent?
    var onOpen: ((Agent) -> Void)?
    var onDismiss: (() -> Void)?
    var text: String? { isHidden ? nil : button.configuration?.title }

    init() {
        super.init(frame: .zero)
        isHidden = true
        var config = UIButton.Configuration.themedGray()
        config.baseForegroundColor = .themeLabel
        config.cornerStyle = .medium
        config.imagePadding = 8
        config.titleLineBreakMode = .byWordWrapping
        config.contentInsets = NSDirectionalEdgeInsets(top: 8, leading: 12, bottom: 8, trailing: 12)
        button.configuration = config
        button.addAction(UIAction { [weak self] _ in self?.activate() }, for: .touchUpInside)
        button.translatesAutoresizingMaskIntoConstraints = false
        addSubview(button)
        let height = button.heightAnchor.constraint(greaterThanOrEqualToConstant: 48)
        height.priority = .defaultHigh
        NSLayoutConstraint.activate([
            button.topAnchor.constraint(equalTo: topAnchor),
            button.bottomAnchor.constraint(equalTo: bottomAnchor),
            height,
            button.centerXAnchor.constraint(equalTo: centerXAnchor),
            button.leadingAnchor.constraint(greaterThanOrEqualTo: layoutMarginsGuide.leadingAnchor),
            button.trailingAnchor.constraint(lessThanOrEqualTo: layoutMarginsGuide.trailingAnchor),
        ])
    }

    required init?(coder: NSCoder) { fatalError() }

    func show(waiting: [AgentStatus], finished: String?) {
        waitingAgent = waiting.first?.agent
        let title: String
        let kind: AgentNotification
        if let status = waiting.first {
            title = waiting.count > 1 ? "\(waiting.count) agents waiting · Open next" : "\(status.listTitle) is waiting"
            kind = .waiting
        } else if let finished {
            title = "\(finished) finished a turn · Dismiss"
            kind = .finished
        } else {
            isHidden = true
            return
        }
        if button.configuration?.title != title {
            button.configuration?.title = title
            button.configuration?.image = UIImage(systemName: kind == .waiting ? "flag.fill" : "checkmark.circle",
                                                   withConfiguration: UIImage.SymbolConfiguration(textStyle: .footnote))
            button.configuration?.imageColorTransformer = UIConfigurationColorTransformer { _ in
                kind == .waiting ? .themeOrange : .themeSecondaryLabel
            }
            button.accessibilityIdentifier = kind == .waiting ? "waitingBanner" : "finishedBanner"
            button.accessibilityLabel = title
            button.accessibilityHint = kind == .waiting ? "Opens the agent that needs you" : "Dismisses this alert"
        }
        isHidden = false
    }

    func activate() {
        guard !isHidden else { return }
        if let waitingAgent { onOpen?(waitingAgent) } else { onDismiss?() }
    }
}
