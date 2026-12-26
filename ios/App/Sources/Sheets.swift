import UIKit

/// A row of a picker sheet.
struct PickerItem {
    let id: String
    let title: String
    var subtitle = ""
    var symbol: String?
    var selected = false
    var enabled = true
    /// Whether the user took the row out of the list; nil for a row that cannot be hidden.
    var hidden: Bool?
}

/// A searchable list in a native sheet: models, commands and queued messages.
final class PickerViewController: ThemedTableViewController, UISearchBarDelegate, UISearchResultsUpdating {
    private var all: [PickerItem]
    private var shown: [PickerItem]
    private var editingVisibility = false
    var onSetHidden: ((PickerItem, Bool) -> Void)?
    private var query = ""
    private let noun: String
    private let emptyText: String
    private let search = UISearchController(searchResultsController: nil)
    private let searchable: Bool
    private let onPick: (PickerItem) -> Void
    private var message: String?
    private var loading = false
    private var scrolledToSelection = false
    private let selectable: Bool

    init(
        title: String, noun: String, items: [PickerItem], searchable: Bool = true, selectable: Bool = true,
        emptyText: String = "Nothing to show", onPick: @escaping (PickerItem) -> Void
    ) {
        self.selectable = selectable
        self.all = items
        self.shown = items.filter { $0.hidden != true }
        self.noun = noun
        self.emptyText = emptyText
        self.searchable = searchable
        self.onPick = onPick
        super.init(style: .plain)
        self.title = title
        if searchable {
            search.searchResultsUpdater = self
            search.obscuresBackgroundDuringPresentation = false
            search.searchBar.placeholder = "Search \(noun)"
            search.searchBar.autocapitalizationType = .none
            search.searchBar.autocorrectionType = .no
            search.searchBar.delegate = self
            search.searchBar.searchTextField.font = MobileStyle.body
            search.searchBar.searchTextField.adjustsFontForContentSizeCategory = true
            search.searchBar.searchTextField.accessibilityIdentifier = "pickerSearch"
            navigationItem.searchController = search
            navigationItem.hidesSearchBarWhenScrolling = false
            definesPresentationContext = true
        }
    }

    required init?(coder: NSCoder) { fatalError() }

    override var canBecomeFirstResponder: Bool { true }

    override func viewDidLoad() {
        super.viewDidLoad()
        tableView.accessibilityIdentifier = "picker"
        tableView.keyboardDismissMode = .onDrag
        tableView.register(UITableViewCell.self, forCellReuseIdentifier: "item")
        tableView.cellLayoutMarginsFollowReadableWidth = true
        tableView.rowHeight = UITableView.automaticDimension
        tableView.estimatedRowHeight = 52
        navigationItem.largeTitleDisplayMode = .never
        navigationItem.leftBarButtonItem = UIBarButtonItem(
            title: "Close", primaryAction: UIAction { [weak self] _ in self?.close() })
        navigationItem.leftBarButtonItem?.accessibilityIdentifier = "closePicker"
        filter()
    }

    @objc func toggleVisibilityEditor() {
        editingVisibility.toggle()
        search.isActive = false
        filter()
        tableView.setContentOffset(CGPoint(x: 0, y: -tableView.adjustedContentInset.top), animated: false)
    }

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        becomeFirstResponder()
        scrollToSelection()
    }

    private func scrollToSelection() {
        guard onSetHidden == nil, view.window != nil, !scrolledToSelection, query.isEmpty,
              let at = shown.firstIndex(where: \.selected) else { return }
        scrolledToSelection = true
        tableView.scrollToRow(at: IndexPath(row: at, section: 0), at: .middle, animated: false)
    }

    /// Replaces the list, for a sheet that opened before its host call answered.
    func setItems(_ items: [PickerItem], refreshing: Bool = false) {
        all = items
        message = nil
        loading = refreshing
        filter()
    }

    func showLoading() {
        loading = true
        if isViewLoaded { refreshBackdrop() }
    }

    func setMessage(_ text: String) {
        loading = false
        all = []
        message = text
        filter()
    }

    private func filter() {
        let words = query.lowercased().split(whereSeparator: \.isWhitespace).map(String.init)
        let matched = words.isEmpty ? all : all.filter { item in
            let hay = (item.title + " " + item.subtitle).lowercased()
            return words.allSatisfy { hay.contains($0) }
        }.sorted { a, b in
            let lead = words.first ?? ""
            let ap = a.title.lowercased().hasPrefix(lead) || a.title.lowercased().hasPrefix("/" + lead)
            let bp = b.title.lowercased().hasPrefix(lead) || b.title.lowercased().hasPrefix("/" + lead)
            return ap != bp ? ap : false
        }
        shown = matched.filter { editingVisibility ? $0.hidden != nil : $0.hidden != true }
        if isViewLoaded {
            if onSetHidden != nil {
                title = editingVisibility ? "Visible models" : "Model"
                navigationItem.rightBarButtonItem = all.contains { $0.hidden != nil } ? UIBarButtonItem(
                    barButtonSystemItem: editingVisibility ? .done : .edit, target: self, action: #selector(toggleVisibilityEditor)) : nil
                navigationItem.rightBarButtonItem?.accessibilityIdentifier = "editVisibleModels"
            }
            tableView.reloadData()
            refreshBackdrop()
            scrollToSelection()
        }
    }

    private func refreshBackdrop() {
        let empty = shown.isEmpty
        if loading && empty {
            let spinner = UIActivityIndicatorView(style: .medium)
            spinner.accessibilityLabel = "Loading \(noun)"
            spinner.startAnimating()
            tableView.backgroundView = spinner
            return
        }
        let label = UILabel.themed()
        let emptyMessage = !all.isEmpty && onSetHidden != nil ? "All models are hidden. Tap Edit to show them." : emptyText
        label.text = message ?? (empty ? (query.isEmpty ? emptyMessage : "No \(noun) match “\(query)”") : nil)
        label.numberOfLines = 0
        label.textAlignment = .natural
        label.textColor = .themeSecondaryLabel
        label.font = MobileStyle.body
        label.adjustsFontForContentSizeCategory = true
        label.accessibilityIdentifier = "pickerEmpty"
        let box = UIView()
        box.directionalLayoutMargins = .init(top: 0, leading: 18, bottom: 0, trailing: 18)
        label.translatesAutoresizingMaskIntoConstraints = false
        box.addSubview(label)
        NSLayoutConstraint.activate([
            label.topAnchor.constraint(equalTo: box.safeAreaLayoutGuide.topAnchor, constant: 20),
            label.leadingAnchor.constraint(equalTo: box.readableContentGuide.leadingAnchor),
            label.trailingAnchor.constraint(equalTo: box.readableContentGuide.trailingAnchor),
        ])

        tableView.backgroundView = label.text == nil ? nil : box
    }

    func updateSearchResults(for searchController: UISearchController) {
        query = (searchController.searchBar.text ?? "").trimmingCharacters(in: .whitespaces)
        filter()
    }

    func searchBarSearchButtonClicked(_ searchBar: UISearchBar) {
        guard !editingVisibility, selectable, let first = shown.first(where: \.enabled) else { return }
        choose(first)
    }

    private func choose(_ item: PickerItem) {
        guard item.enabled else { return }
        // The active search controller is also presented. Dismiss the whole sheet, not just search.
        navigationController?.presentingViewController?.dismiss(animated: true) { [onPick] in onPick(item) }
    }

    override func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int { shown.count }

    override func tableView(_ tableView: UITableView, titleForFooterInSection section: Int) -> String? {
        guard !all.isEmpty else { return nil }
        let total = all.filter { editingVisibility ? $0.hidden != nil : $0.hidden != true }.count
        return shown.count == total ? "\(total) \(noun)" : "\(shown.count) of \(total) \(noun)"
    }

    override func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        let cell = tableView.dequeueReusableCell(withIdentifier: "item", for: indexPath)
        let item = shown[indexPath.row]
        var content = cell.defaultContentConfiguration().themed()
        content.text = item.title
        content.secondaryText = item.subtitle.isEmpty ? nil : item.subtitle
        content.textProperties.font = MobileStyle.body
        content.textProperties.adjustsFontForContentSizeCategory = true
        content.textProperties.numberOfLines = 0
        content.secondaryTextProperties.font = MobileStyle.secondary
        content.secondaryTextProperties.adjustsFontForContentSizeCategory = true
        content.secondaryTextProperties.numberOfLines = 0
        content.secondaryTextProperties.color = .themeSecondaryLabel
        content.textProperties.color = item.enabled ? .themeLabel : .themeSecondaryLabel
        content.directionalLayoutMargins = .init(top: 15, leading: 18, bottom: 15, trailing: 18)
        content.textToSecondaryTextVerticalPadding = 4
        content.imageProperties.tintColor = .themeSecondaryLabel
        if editingVisibility {
            content.image = UIImage(systemName: item.hidden == true ? "square" : "checkmark.square.fill")
        } else if let symbol = item.symbol { content.image = UIImage(systemName: symbol) }
        let canPick = selectable && item.enabled
        cell.contentConfiguration = content
        let current = !editingVisibility && item.selected
        cell.applyThemeBackground(current ? .themeFill : .clear)
        cell.accessoryType = current ? .checkmark : .none
        cell.tintColor = .themeSecondaryLabel
        cell.selectionStyle = canPick ? .default : .none
        cell.accessibilityIdentifier = "pick-\(item.id)"
        cell.accessibilityTraits = canPick ? .button : (selectable ? [.button, .notEnabled] : .staticText)
        if editingVisibility ? item.hidden == false : current { cell.accessibilityTraits.insert(.selected) }
        return cell
    }

    override func tableView(_ tableView: UITableView, willSelectRowAt indexPath: IndexPath) -> IndexPath? {
        selectable && shown[indexPath.row].enabled ? indexPath : nil
    }

    override func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) {
        tableView.deselectRow(at: indexPath, animated: true)
        let item = shown[indexPath.row]
        if editingVisibility {
            onSetHidden?(item, item.hidden == false)
        } else if selectable { choose(item) }
    }

    override var keyCommands: [UIKeyCommand]? {
        var list = [UIKeyCommand(title: "Close", action: #selector(close), input: UIKeyCommand.inputEscape, modifierFlags: [])]
        if searchable {
            list.append(UIKeyCommand(title: "Search", action: #selector(focusSearch), input: "f", modifierFlags: .command))
        }
        list.forEach { $0.wantsPriorityOverSystemBehavior = true }
        return list
    }

    @objc private func close() { navigationController?.presentingViewController?.dismiss(animated: true) }
    @objc private func focusSearch() { search.searchBar.becomeFirstResponder() }
}

/// Wraps `root` in a native sheet: large on a phone, a form on an iPad.
func presentSheet(_ root: UIViewController, from host: UIViewController, medium: Bool = false) {
    let nav = UINavigationController(rootViewController: root)
    let regular = host.view.window?.traitCollection.horizontalSizeClass == .regular
    nav.modalPresentationStyle = regular ? .formSheet : .pageSheet
    if regular {
        nav.preferredContentSize = CGSize(width: 580, height: 720)
    } else if let sheet = nav.sheetPresentationController {
        sheet.detents = medium ? [.medium(), .large()] : [.large()]
        sheet.prefersGrabberVisible = true
        sheet.prefersScrollingExpandsWhenScrolledToEdge = true
    }
    host.present(nav, animated: true)
}

/// A long text, such as an approval's whole command, read in full and selectable, with the decision beside it.
final class TextSheetViewController: UIViewController {
    struct Action {
        let title: String
        let identifier: String
        var destructive = false
        var enabled = true
        let run: () -> Void
    }

    private let text: String
    private let actions: [Action]

    init(title: String, text: String, actions: [Action]) {
        self.text = text
        self.actions = actions
        super.init(nibName: nil, bundle: nil)
        self.title = title
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .themeBackground
        view.directionalLayoutMargins = .init(top: 0, leading: 18, bottom: 0, trailing: 18)
        let body = UITextView.themed()
        body.isEditable = false
        body.alwaysBounceVertical = true
        body.backgroundColor = .themeSurface
        body.layer.cornerRadius = 12
        body.layer.cornerCurve = .continuous
        body.font = MobileStyle.code
        body.adjustsFontForContentSizeCategory = true
        body.textContainerInset = UIEdgeInsets(top: 14, left: 12, bottom: 14, right: 12)
        body.text = text
        body.accessibilityIdentifier = "detailText"
        body.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(body)
        NSLayoutConstraint.activate([
            body.topAnchor.constraint(equalTo: view.safeAreaLayoutGuide.topAnchor, constant: 12),
            body.leadingAnchor.constraint(equalTo: view.readableContentGuide.leadingAnchor),
            body.trailingAnchor.constraint(equalTo: view.readableContentGuide.trailingAnchor),
            body.bottomAnchor.constraint(equalTo: view.safeAreaLayoutGuide.bottomAnchor, constant: -12),
        ])
        navigationItem.leftBarButtonItem = UIBarButtonItem(
            title: "Close", primaryAction: UIAction { [weak self] _ in self?.dismiss(animated: true) })
        navigationItem.leftBarButtonItem?.accessibilityIdentifier = "closeDetail"
        let items = actions.map { action -> UIBarButtonItem in
            let item = UIBarButtonItem(title: action.title, primaryAction: UIAction { [weak self] _ in
                self?.dismiss(animated: true) { action.run() }
            })
            item.isEnabled = action.enabled
            item.accessibilityIdentifier = action.identifier
            if action.destructive { item.tintColor = .themeRed }
            return item
        }
        if let primary = items.first {
            primary.style = .prominent
            navigationItem.rightBarButtonItems = items
        }
    }
}

/// The whole message in a full-height editor, for text that outgrows the composer's few lines.
final class ComposerEditorViewController: UIViewController {
    private let editor = PromptTextView()
    private let initial: ComposerDraft
    private let onDone: (ComposerDraft) -> Void

    init(draft: ComposerDraft, onDone: @escaping (ComposerDraft) -> Void) {
        initial = draft
        self.onDone = onDone
        super.init(nibName: nil, bundle: nil)
        title = "Message"
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .themeBackground
        view.directionalLayoutMargins = .init(top: 0, leading: 18, bottom: 0, trailing: 18)
        editor.backgroundColor = .themeSurface
        editor.textColor = .themeLabel
        editor.layer.cornerRadius = 12
        editor.layer.cornerCurve = .continuous
        editor.font = MobileStyle.body
        editor.adjustsFontForContentSizeCategory = true
        editor.textContainerInset = UIEdgeInsets(top: 14, left: 12, bottom: 14, right: 12)
        editor.draft = initial
        editor.alwaysBounceVertical = true
        editor.keyboardDismissMode = .interactive
        editor.accessibilityIdentifier = "editorText"
        editor.accessibilityLabel = "Message"
        editor.accessibilityHint = "Return inserts a new line"
        editor.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(editor)
        NSLayoutConstraint.activate([
            editor.topAnchor.constraint(equalTo: view.safeAreaLayoutGuide.topAnchor, constant: 12),
            editor.leadingAnchor.constraint(equalTo: view.readableContentGuide.leadingAnchor),
            editor.trailingAnchor.constraint(equalTo: view.readableContentGuide.trailingAnchor),
            editor.bottomAnchor.constraint(equalTo: view.keyboardLayoutGuide.topAnchor, constant: -12),
        ])
        navigationItem.leftBarButtonItem = UIBarButtonItem(
            title: "Cancel", primaryAction: UIAction { [weak self] _ in self?.cancelKey() })
        navigationItem.leftBarButtonItem?.accessibilityIdentifier = "cancelEditor"
        let done = UIBarButtonItem(title: "Done", primaryAction: UIAction { [weak self] _ in self?.finish() })
        done.style = .prominent
        done.accessibilityIdentifier = "doneEditor"
        navigationItem.rightBarButtonItem = done
    }

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        editor.becomeFirstResponder()
        editor.selectedRange = NSRange(location: (editor.text as NSString).length, length: 0)
    }

    override func viewDidDisappear(_ animated: Bool) {
        super.viewDidDisappear(animated)
        if isBeingDismissed || navigationController?.isBeingDismissed == true { commit() }
    }

    private var committed = false
    private var cancelled = false

    /// Done, and a swipe down, keep what was typed; only Cancel drops it.
    private func commit() {
        guard !committed, !cancelled else { return }
        committed = true
        onDone(editor.draft)
    }

    private func finish() { dismiss(animated: true) }

    override var keyCommands: [UIKeyCommand]? {
        let done = UIKeyCommand(title: "Done", action: #selector(doneKey), input: "\r", modifierFlags: .command)
        let cancel = UIKeyCommand(title: "Cancel", action: #selector(cancelKey), input: UIKeyCommand.inputEscape, modifierFlags: [])
        done.wantsPriorityOverSystemBehavior = true
        cancel.wantsPriorityOverSystemBehavior = true
        return [done, cancel]
    }

    @objc private func doneKey() { finish() }
    @objc private func cancelKey() {
        cancelled = true
        dismiss(animated: true)
    }
}

/// Hosts the session's `RequestDock` in a full sheet so questions have room to read and type,
/// while preserving selections and typed notes when dismissed to peek at the transcript.
final class QuestionSheetViewController: UIViewController {
    let dock: RequestDock
    private let onReturn: (RequestDock) -> Void

    init(dock: RequestDock, onReturn: @escaping (RequestDock) -> Void) {
        self.dock = dock
        self.onReturn = onReturn
        super.init(nibName: nil, bundle: nil)
        title = dock.currentHeaderTitle
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .themeBackground
        view.accessibilityIdentifier = "questionSheet"
        dock.removeFromSuperview()
        dock.translatesAutoresizingMaskIntoConstraints = false
        dock.onHeaderChange = { [weak self] header in self?.title = header }
        title = dock.currentHeaderTitle
        view.addSubview(dock)
        NSLayoutConstraint.activate([
            dock.topAnchor.constraint(equalTo: view.safeAreaLayoutGuide.topAnchor),
            dock.leadingAnchor.constraint(equalTo: view.safeAreaLayoutGuide.leadingAnchor),
            dock.trailingAnchor.constraint(equalTo: view.safeAreaLayoutGuide.trailingAnchor),
            dock.bottomAnchor.constraint(equalTo: view.keyboardLayoutGuide.topAnchor),
        ])
        let appearance = UINavigationBarAppearance()
        appearance.configureWithOpaqueBackground()
        appearance.backgroundColor = .themeBackground
        appearance.shadowColor = .themeSeparator
        navigationItem.standardAppearance = appearance
        navigationItem.scrollEdgeAppearance = appearance
        navigationItem.compactAppearance = appearance
        let minimize = UIBarButtonItem(
            image: UIImage(systemName: "chevron.down"),
            primaryAction: UIAction { [weak self] _ in self?.dismiss(animated: true) }
        )
        minimize.accessibilityLabel = "Minimize question"
        minimize.accessibilityIdentifier = "minimizeQuestion"
        navigationItem.leftBarButtonItem = minimize
    }

    override func viewDidDisappear(_ animated: Bool) {
        super.viewDidDisappear(animated)
        guard isBeingDismissed || navigationController?.isBeingDismissed == true else { return }
        guard dock.superview === view else { return }
        dock.onHeaderChange = nil
        dock.removeFromSuperview()
        onReturn(dock)
    }

    override var keyCommands: [UIKeyCommand]? {
        var list: [UIKeyCommand] = [
            DeviceShortcut.primary.command(action: #selector(primaryKey)),
        ].compactMap { $0 }
        let nav = [
            UIKeyCommand(title: "Previous Question", action: #selector(prevKey), input: "[", modifierFlags: .command),
            UIKeyCommand(title: "Next Question", action: #selector(nextKey), input: "]", modifierFlags: .command),
            UIKeyCommand(title: "Close", action: #selector(closeKey), input: UIKeyCommand.inputEscape, modifierFlags: []),
        ]
        nav.forEach { $0.wantsPriorityOverSystemBehavior = true }
        list.append(contentsOf: nav)
        list.append(contentsOf: DeviceShortcut.chooseOptions.compactMap { $0.command(action: #selector(optionKey(_:))) })
        list.append(contentsOf: DeviceShortcut.inspectOptions.compactMap { $0.command(action: #selector(inspectKey(_:))) })
        return list
    }

    @objc private func primaryKey() { dock.primaryAction() }
    @objc private func prevKey() { dock.step(by: -1) }
    @objc private func nextKey() { dock.step(by: 1) }
    @objc private func closeKey() { dismiss(animated: true) }
    @objc private func optionKey(_ command: UIKeyCommand) {
        guard let index = DeviceShortcut.optionIndex(for: command) else { return }
        dock.selectOption(index)
    }
    @objc private func inspectKey(_ command: UIKeyCommand) {
        guard let index = DeviceShortcut.optionIndex(for: command) else { return }
        dock.inspectOption(index)
    }
}
