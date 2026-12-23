import UIKit

@MainActor
func makeShortcutSettings() -> UIViewController {
    ShortcutSettingsController()
}

@MainActor
struct DeviceShortcut {
    let id: String
    let title: String
    fileprivate let original: ShortcutChord
    private let optionIndex: Int?
    private let scope: Scope
    private let takesPriority: Bool

    private enum Scope { case workspace, preview, inspector, diff }

    private init(_ id: String, _ title: String, _ input: String, _ modifiers: UIKeyModifierFlags,
                 optionIndex: Int? = nil, scope: Scope = .workspace, takesPriority: Bool = true) {
        self.id = id
        self.title = title
        original = ShortcutChord(input: input, modifiers: modifiers)
        self.optionIndex = optionIndex
        self.scope = scope
        self.takesPriority = takesPriority
    }

    static let interrupt = Self("interrupt", "Interrupt", UIKeyCommand.inputEscape, [])
    static let primary = Self("primary", "Steer, Allow or Submit", "\r", .command)
    static let deny = Self("deny", "Deny", ".", .command)
    static let review = Self("review", "Changes", "r", [.command, .shift])
    static let clearQueue = Self("clear-queue", "Clear Queue", "k", [.command, .shift])
    static let rename = Self("rename", "Rename", "r", [.command, .alternate])
    static let focus = Self("focus", "Focus Message", "l", .command)
    static let find = Self("find", "Find in Conversation", "f", .command)
    static let select = Self("select", "Select Messages", "s", [.command, .shift])
    static let nextMatch = Self("next-match", "Next Match", "g", .command)
    static let previousMatch = Self("previous-match", "Previous Match", "g", [.command, .shift])
    static let model = Self("model", "Choose Model", "m", [.command, .shift])
    static let palette = Self("palette", "Commands", "p", .command)
    static let editor = Self("editor", "Full-Screen Editor", "e", [.command, .alternate])
    static let queue = Self("queue", "Queued Messages", "q", [.command, .alternate])
    static let expand = Self("expand", "Expand Question", "\r", [.command, .shift])
    static let thinking = Self("thinking", "Cycle Thinking", "t", [.command, .shift])
    static let depth = Self("depth", "Cycle Transcript Detail", "o", .control)
    static let showThinking = Self("show-thinking", "Show Thinking", "t", [.command, .alternate])
    static let retry = Self("retry", "Retry", "y", [.command, .shift])
    static let earlier = Self("earlier", "Load Earlier History", "e", [.command, .shift])
    static let previousPrompt = Self("previous-prompt", "Previous Prompt", UIKeyCommand.inputUpArrow, [.command, .alternate])
    static let nextPrompt = Self("next-prompt", "Next Prompt", UIKeyCommand.inputDownArrow, [.command, .alternate])
    static let top = Self("top", "Top of Transcript", UIKeyCommand.inputUpArrow, [.command, .control])
    static let bottom = Self("bottom", "Latest", UIKeyCommand.inputDownArrow, [.command, .control])

    static let diffPreviousFile = Self("diff-previous-file", "Previous File", "[", .command, scope: .diff)
    static let diffNextFile = Self("diff-next-file", "Next File", "]", .command, scope: .diff)
    static let diffPreviousThread = Self("diff-previous-thread", "Previous Review Thread", "[", [.command, .alternate], scope: .diff)
    static let diffNextThread = Self("diff-next-thread", "Next Review Thread", "]", [.command, .alternate], scope: .diff)
    static let diffViewed = Self("diff-viewed", "Mark File Viewed", "v", [.command, .shift], scope: .diff)

    static let chooseOptions = (1...9).map { number in
        DeviceShortcut("choose-option-\(number)", "Choose Option \(number)", "\(number)", .command, optionIndex: number - 1)
    }
    static let inspectOptions = (1...9).map { number in
        DeviceShortcut("inspect-option-\(number)", "Inspect Option \(number)", "\(number)", .alternate, optionIndex: number - 1)
    }

    static let nextAgent = Self("next-agent", "Next Agent", "\t", .control)
    static let previousAgent = Self("previous-agent", "Previous Agent", "\t", [.control, .shift])
    static let waiting = Self("waiting", "Go to Waiting Agent", "j", .command)
    static let closePane = Self("close-pane", "Close Pane", "w", .command)
    static let beside = Self("beside", "Open Beside", "b", [.command, .shift])
    static let jobs = Self("jobs", "Jobs", "j", [.command, .shift])
    static let usage = Self("usage", "Usage", "u", [.command, .shift])
    static let nextPane = Self("next-pane", "Next Pane", UIKeyCommand.inputRightArrow, [.command, .alternate])
    static let previousPane = Self("previous-pane", "Previous Pane", UIKeyCommand.inputLeftArrow, [.command, .alternate])

    static let refreshAgents = Self("refresh-agents", "Refresh", "r", .command, takesPriority: false)
    static let newAgent = Self("new-agent", "New Agent", "n", .command, takesPriority: false)

    static let closePreview = Self("close-preview", "Close", UIKeyCommand.inputEscape, [], scope: .preview)
    static let zoomIn = Self("zoom-in", "Zoom In", "+", .command, scope: .preview)
    static let zoomOut = Self("zoom-out", "Zoom Out", "-", .command, scope: .preview)
    static let actualFit = Self("actual-fit", "Actual Fit", "0", .command, scope: .preview)

    static let inspectorTabs = ["Changes", "Files", "Jobs"].enumerated().map { index, name in

        Self("inspector-\(index + 1)", name, "\(index + 1)", .command, optionIndex: index, scope: .inspector, takesPriority: false)
    }

    fileprivate static let groups: [(title: String, shortcuts: [DeviceShortcut])] = [
        ("Conversation", [interrupt, primary, deny, review, clearQueue, rename, focus, find, select, nextMatch, previousMatch,
                          model, palette, editor, queue, expand, thinking, depth, showThinking, retry, earlier,
                          previousPrompt, nextPrompt, top, bottom]),
        ("Options", zip(chooseOptions, inspectOptions).flatMap { [$0.0, $0.1] }),
        ("Workspace", [nextAgent, previousAgent, waiting, closePane, beside, jobs, usage, nextPane, previousPane]),
        ("Agents", [refreshAgents, newAgent]),
        ("Pull Request Diff", [diffPreviousFile, diffNextFile, diffPreviousThread, diffNextThread, diffViewed]),
        ("Preview", [closePreview, zoomIn, zoomOut, actualFit]),
        ("Inspector", inspectorTabs),
    ]

    func command(action: Selector) -> UIKeyCommand? {
        let saved = assignment
        guard saved.enabled else { return nil }
        let command = UIKeyCommand(title: title, action: action, input: saved.chord.input,
                                   modifierFlags: saved.chord.modifiers, propertyList: optionIndex)
        command.wantsPriorityOverSystemBehavior = takesPriority
        return command
    }

    static func optionIndex(for command: UIKeyCommand) -> Int? {
        command.propertyList as? Int
    }

    private static let defaultsKey = "mu.device.shortcuts"

    fileprivate var assignment: (chord: ShortcutChord, enabled: Bool) {
        let saved = DevicePreferences.defaults.dictionary(forKey: Self.defaultsKey)?[id] as? [String: Any]
        if let input = saved?["input"] as? String, let flags = saved?["modifiers"] as? Int {
            let chord = ShortcutChord(input: input, modifiers: UIKeyModifierFlags(rawValue: flags))
            if chord == original || chord.isSafeCustom {
                return (chord, saved?["enabled"] as? Bool ?? true)
            }
        }
        return (original, true)
    }

    fileprivate func conflict(for chord: ShortcutChord) -> DeviceShortcut? {
        Self.groups.lazy.flatMap { $0.shortcuts }.first { other in
            guard other.id != id, other.scope == scope else { return false }
            let saved = other.assignment
            return saved.enabled && saved.chord == chord
        }
    }

    fileprivate func store(_ chord: ShortcutChord, enabled: Bool) {
        var overrides = DevicePreferences.defaults.dictionary(forKey: Self.defaultsKey) ?? [:]
        if enabled, chord == original {
            overrides.removeValue(forKey: id)
        } else {
            overrides[id] = ["input": chord.input, "modifiers": chord.modifiers.rawValue, "enabled": enabled]
        }
        if overrides.isEmpty {
            Self.resetAll()
        } else {
            DevicePreferences.defaults.set(overrides, forKey: Self.defaultsKey)
            DevicePreferences.didChange()
        }
    }

    fileprivate static func resetAll() {
        DevicePreferences.defaults.removeObject(forKey: defaultsKey)
        DevicePreferences.didChange()
    }
}

fileprivate struct ShortcutKey {
    let input: String
    let title: String
    let id: String

    init(_ input: String, _ title: String? = nil, id: String? = nil) {
        self.input = input
        self.title = title ?? input.uppercased()
        self.id = id ?? input
    }

    @MainActor static let arrows = [
        Self(UIKeyCommand.inputUpArrow, "Up Arrow", id: "up"),
        Self(UIKeyCommand.inputDownArrow, "Down Arrow", id: "down"),
        Self(UIKeyCommand.inputLeftArrow, "Left Arrow", id: "left"),
        Self(UIKeyCommand.inputRightArrow, "Right Arrow", id: "right"),
    ]
    @MainActor static let all = "abcdefghijklmnopqrstuvwxyz0123456789".map { Self(String($0)) } + [
        Self(".", "Period (.)", id: "period"),
        Self(",", "Comma (,)", id: "comma"),
        Self("/", "Slash (/)", id: "slash"),
        Self(";", "Semicolon (;)", id: "semicolon"),
        Self("-", "Hyphen (-)", id: "hyphen"),
        Self("+", "Plus (+)", id: "plus"),
        Self("=", "Equal Sign (=)", id: "equals"),
        Self("\r", "Return", id: "return"),
        Self("\t", "Tab", id: "tab"),
        Self(UIKeyCommand.inputEscape, "Escape", id: "escape"),
    ] + arrows
}

fileprivate struct ShortcutChord: Equatable {
    static let choices: [(name: String, flag: UIKeyModifierFlags)] = [
        ("Command", .command), ("Shift", .shift), ("Option", .alternate), ("Control", .control),
    ]
    var input: String
    var modifiers: UIKeyModifierFlags

    @MainActor var label: String {
        let names = Self.choices.filter { modifiers.contains($0.flag) }.map(\.name)
        return (names + [keyTitle]).joined(separator: " + ")
    }

    @MainActor var keyTitle: String {
        ShortcutKey.all.first { $0.input == input }?.title ?? input
    }

    @MainActor var isSafeCustom: Bool {
        let supported = Self.choices.reduce(into: UIKeyModifierFlags()) { $0.insert($1.flag) }
        guard modifiers.contains(.command), supported.isSuperset(of: modifiers),
              ShortcutKey.all.contains(where: { $0.input == input }) else { return false }
        // Tab, plain typing, and the editor's cursor and standard editing chords must keep working.
        if input == "\t" || input == UIKeyCommand.inputEscape { return false }
        if ShortcutKey.arrows.contains(where: { $0.input == input }) {
            return !modifiers.contains(.shift) && (modifiers.contains(.alternate) || modifiers.contains(.control))
        }
        if ["a", "c", "v", "x", "z"].contains(input) { return false }
        if modifiers == .command, [".", "b", "h", "i", "m", "q", "u"].contains(input) { return false }
        return true
    }
}

@MainActor
private func shortcutCell(_ title: String, value: String? = nil, id: String) -> UITableViewCell {
    let cell = UITableViewCell(style: .default, reuseIdentifier: nil)
    var content = UIListContentConfiguration.subtitleCell().themed()
    content.text = title
    content.textProperties.font = MobileStyle.body
    content.textProperties.adjustsFontForContentSizeCategory = true
    content.textProperties.numberOfLines = 0
    content.secondaryText = value
    content.secondaryTextProperties.font = MobileStyle.summary
    content.secondaryTextProperties.adjustsFontForContentSizeCategory = true
    content.secondaryTextProperties.color = .themeSecondaryLabel
    content.secondaryTextProperties.numberOfLines = 0
    cell.contentConfiguration = content
    cell.accessibilityIdentifier = id
    cell.accessibilityLabel = title
    cell.accessibilityValue = value
    cell.accessibilityTraits.insert(.button)
    return cell
}

private final class ShortcutSettingsController: ThemedTableViewController {
    init() {
        super.init(style: .insetGrouped)
        title = "Hardware Shortcuts"
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        tableView.accessibilityIdentifier = "settingsShortcutsList"
        let reset = UIBarButtonItem(title: "Reset All", primaryAction: UIAction { [weak self] _ in self?.confirmReset() })
        reset.accessibilityIdentifier = "shortcut-reset-all"
        navigationItem.rightBarButtonItem = reset
    }

    override func viewWillAppear(_ animated: Bool) {
        super.viewWillAppear(animated)
        tableView.reloadData()
    }

    override func numberOfSections(in tableView: UITableView) -> Int { DeviceShortcut.groups.count }

    override func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int {
        DeviceShortcut.groups[section].shortcuts.count
    }

    override func tableView(_ tableView: UITableView, titleForHeaderInSection section: Int) -> String? {
        DeviceShortcut.groups[section].title
    }

    override func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        let shortcut = DeviceShortcut.groups[indexPath.section].shortcuts[indexPath.row]
        let saved = shortcut.assignment
        let cell = shortcutCell(shortcut.title, value: saved.enabled ? saved.chord.label : "Disabled", id: "shortcut-\(shortcut.id)")
        cell.accessoryType = .disclosureIndicator
        return cell
    }

    override func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) {
        tableView.deselectRow(at: indexPath, animated: true)
        let shortcut = DeviceShortcut.groups[indexPath.section].shortcuts[indexPath.row]
        navigationController?.pushViewController(ShortcutEditorController(shortcut), animated: true)
    }

    private func confirmReset() {
        let alert = UIAlertController(title: "Reset all shortcuts?", message: "This restores the original keys and re-enables all shortcuts.",
                                      preferredStyle: .alert)
        alert.addAction(UIAlertAction(title: "Cancel", style: .cancel))
        alert.addAction(UIAlertAction(title: "Reset All", style: .destructive) { [weak self] _ in
            DeviceShortcut.resetAll()
            self?.tableView.reloadData()
        })
        present(alert, animated: true)
    }
}

private final class ShortcutEditorController: ThemedTableViewController {
    private let shortcut: DeviceShortcut
    private var draft: ShortcutChord

    init(_ shortcut: DeviceShortcut) {
        self.shortcut = shortcut
        draft = shortcut.assignment.chord
        super.init(style: .insetGrouped)
        title = shortcut.title
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        tableView.accessibilityIdentifier = "shortcut-editor"
        let saveButton = UIBarButtonItem(title: shortcut.assignment.enabled ? "Save" : "Save and Enable",
                                         primaryAction: UIAction { [weak self] _ in
            guard let self else { return }
            save(draft)
        })
        saveButton.style = .prominent
        saveButton.accessibilityIdentifier = "shortcut-save"
        navigationItem.rightBarButtonItem = saveButton
    }

    override func numberOfSections(in tableView: UITableView) -> Int { 3 }

    override func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int {
        switch section {
        case 0: return 1
        case 1: return ShortcutChord.choices.count
        default: return shortcut.assignment.enabled ? 2 : 1
        }
    }

    override func tableView(_ tableView: UITableView, titleForHeaderInSection section: Int) -> String? {
        section == 1 ? "Modifiers" : nil
    }

    override func tableView(_ tableView: UITableView, titleForFooterInSection section: Int) -> String? {
        section == 1 ? "New shortcuts use Command so they don't interfere with typing or moving focus." : nil
    }

    override func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        if indexPath.section == 0 {
            let cell = shortcutCell("Key", value: draft.keyTitle, id: "shortcut-key")
            cell.accessoryType = .disclosureIndicator
            return cell
        }
        if indexPath.section == 1 {
            let (name, flag) = ShortcutChord.choices[indexPath.row]
            let cell = shortcutCell(name, id: "shortcut-modifier-row-\(name.lowercased())")
            let toggle = UISwitch()
            toggle.isOn = draft.modifiers.contains(flag)
            toggle.accessibilityLabel = name
            toggle.accessibilityIdentifier = "shortcut-modifier-\(name.lowercased())"
            toggle.addAction(UIAction { [weak self, weak toggle] _ in
                guard let self, let toggle else { return }
                if toggle.isOn { draft.modifiers.insert(flag) } else { draft.modifiers.remove(flag) }
            }, for: .valueChanged)
            cell.accessoryView = toggle
            cell.selectionStyle = .none
            cell.isAccessibilityElement = false
            cell.accessibilityElements = [toggle]
            return cell
        }
        return indexPath.row == 0
            ? shortcutCell("Restore Default", value: shortcut.original.label, id: "shortcut-reset")
            : shortcutCell("Disable Shortcut", id: "shortcut-disable")
    }

    override func tableView(_ tableView: UITableView, willSelectRowAt indexPath: IndexPath) -> IndexPath? {
        indexPath.section == 1 ? nil : indexPath
    }

    override func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) {
        tableView.deselectRow(at: indexPath, animated: true)
        if indexPath.section == 0 {
            chooseKey()
        } else if indexPath.section == 2, indexPath.row == 0 {
            save(shortcut.original)
        } else if indexPath.section == 2 {
            shortcut.store(shortcut.assignment.chord, enabled: false)
            navigationController?.popViewController(animated: true)
        }
    }

    private func chooseKey() {
        let keys = ShortcutKey.all.filter {
            $0.input == shortcut.original.input || !["\t", UIKeyCommand.inputEscape].contains($0.input)
        }
        let picker = PickerViewController(title: "Shortcut Key", noun: "keys", items: keys.map {
            PickerItem(id: $0.id, title: $0.title, selected: $0.input == draft.input)
        }) { [weak self] item in
            guard let self, let key = keys.first(where: { $0.id == item.id }) else { return }
            draft.input = key.input
            tableView.reloadRows(at: [IndexPath(row: 0, section: 0)], with: .none)
        }
        presentSheet(picker, from: self)
    }

    private func save(_ chord: ShortcutChord) {
        if let other = shortcut.conflict(for: chord) {
            notice("Shortcut already assigned", "\(chord.label) is used by \(other.title). Change or disable that shortcut first.")
        } else if chord != shortcut.original, !chord.isSafeCustom {
            notice("Reserved shortcut", "Choose a Command combination that isn't used for typing, text editing, or navigation.")
        } else {
            shortcut.store(chord, enabled: true)
            navigationController?.popViewController(animated: true)
        }
    }

    private func notice(_ title: String, _ message: String) {
        let alert = UIAlertController(title: title, message: message, preferredStyle: .alert)
        alert.addAction(UIAlertAction(title: "OK", style: .default))
        present(alert, animated: true)
    }
}
