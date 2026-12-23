import UIKit

/// A row of a picker sheet.
struct PickerItem {
    let id: String
    let title: String
    var subtitle = ""
    var symbol: String?
    var selected = false
    var enabled = true
}

/// A searchable list in a native sheet: models, commands and queued messages. It shows what the host listed, all of
/// it; typing narrows it, and Return in the search field picks the first match.
final class PickerViewController: UITableViewController, UISearchBarDelegate, UISearchResultsUpdating {
    private var all: [PickerItem]
    private var shown: [PickerItem]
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
        self.shown = items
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
        tableView.separatorColor = .separator
        navigationItem.largeTitleDisplayMode = .never
        navigationItem.leftBarButtonItem = UIBarButtonItem(
            title: "Close", primaryAction: UIAction { [weak self] _ in self?.close() })
        navigationItem.leftBarButtonItem?.accessibilityIdentifier = "closePicker"
        refreshBackdrop()
    }

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        becomeFirstResponder()
        scrollToSelection()
    }

    private func scrollToSelection() {
        guard view.window != nil, !scrolledToSelection, query.isEmpty,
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
        shown = words.isEmpty ? all : all.filter { item in
            let hay = (item.title + " " + item.subtitle).lowercased()
            return words.allSatisfy { hay.contains($0) }
        }.sorted { a, b in
            let lead = words.first ?? ""
            let ap = a.title.lowercased().hasPrefix(lead) || a.title.lowercased().hasPrefix("/" + lead)
            let bp = b.title.lowercased().hasPrefix(lead) || b.title.lowercased().hasPrefix("/" + lead)
            return ap != bp ? ap : false
        }
        if isViewLoaded {
            tableView.reloadData()
            refreshBackdrop()
            scrollToSelection()
        }
    }

    private func refreshBackdrop() {
        if loading && shown.isEmpty {
            let spinner = UIActivityIndicatorView(style: .medium)
            spinner.accessibilityLabel = "Loading \(noun)"
            spinner.startAnimating()
            tableView.backgroundView = spinner
            return
        }
        let label = UILabel()
        label.text = message ?? (shown.isEmpty ? (query.isEmpty ? emptyText : "No \(noun) match “\(query)”") : nil)
        label.numberOfLines = 0
        label.textAlignment = .natural
        label.textColor = .secondaryLabel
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
        guard selectable, let first = shown.first(where: \.enabled) else { return }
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
        return shown.count == all.count ? "\(all.count) \(noun)" : "\(shown.count) of \(all.count) \(noun)"
    }

    override func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        let item = shown[indexPath.row]
        let cell = tableView.dequeueReusableCell(withIdentifier: "item", for: indexPath)
        var content = cell.defaultContentConfiguration()
        content.text = item.title
        content.secondaryText = item.subtitle.isEmpty ? nil : item.subtitle
        content.textProperties.font = MobileStyle.body
        content.textProperties.adjustsFontForContentSizeCategory = true
        content.textProperties.numberOfLines = 0
        content.secondaryTextProperties.font = MobileStyle.secondary
        content.secondaryTextProperties.adjustsFontForContentSizeCategory = true
        content.secondaryTextProperties.numberOfLines = 0
        content.secondaryTextProperties.color = .secondaryLabel
        content.textProperties.color = item.enabled ? .label : .secondaryLabel
        content.directionalLayoutMargins = .init(top: 15, leading: 18, bottom: 15, trailing: 18)
        content.textToSecondaryTextVerticalPadding = 4
        content.imageProperties.tintColor = .secondaryLabel
        if let symbol = item.symbol { content.image = UIImage(systemName: symbol) }
        let canPick = selectable && item.enabled
        var background = UIBackgroundConfiguration.listCell()
        background.backgroundColor = item.selected ? .tertiarySystemFill : .clear
        cell.contentConfiguration = content
        cell.backgroundConfiguration = background
        cell.accessoryType = item.selected ? .checkmark : .none
        cell.tintColor = .secondaryLabel
        cell.selectionStyle = canPick ? .default : .none
        cell.accessibilityIdentifier = "pick-\(item.id)"
        cell.accessibilityTraits = canPick ? .button : (selectable ? [.button, .notEnabled] : .staticText)
        if item.selected { cell.accessibilityTraits.insert(.selected) }
        return cell
    }

    override func tableView(_ tableView: UITableView, willSelectRowAt indexPath: IndexPath) -> IndexPath? {
        selectable && shown[indexPath.row].enabled ? indexPath : nil
    }

    override func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) {
        tableView.deselectRow(at: indexPath, animated: true)
        if selectable { choose(shown[indexPath.row]) }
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
        view.backgroundColor = .systemBackground
        view.directionalLayoutMargins = .init(top: 0, leading: 18, bottom: 0, trailing: 18)
        let body = UITextView()
        body.isEditable = false
        body.alwaysBounceVertical = true
        body.backgroundColor = .secondarySystemBackground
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
            if action.destructive { item.tintColor = .systemRed }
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
        view.backgroundColor = .systemBackground
        view.directionalLayoutMargins = .init(top: 0, leading: 18, bottom: 0, trailing: 18)
        editor.backgroundColor = .secondarySystemBackground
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

/// A request with several questions, or a long plan, answered with room to read and type. It hosts the very dock the
/// conversation shows, so choices and typed notes carry over both ways, and gives it back when it goes.
final class QuestionSheetViewController: UIViewController {
    let dock: RequestDock
    private let onReturn: (RequestDock) -> Void

    init(dock: RequestDock, onReturn: @escaping (RequestDock) -> Void) {
        self.dock = dock
        self.onReturn = onReturn
        super.init(nibName: nil, bundle: nil)
        title = "Review and respond"
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .systemBackground
        view.accessibilityIdentifier = "questionSheet"
        dock.removeFromSuperview()
        dock.setExpanded(true)
        dock.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(dock)
        NSLayoutConstraint.activate([
            dock.topAnchor.constraint(equalTo: view.safeAreaLayoutGuide.topAnchor),
            dock.leadingAnchor.constraint(equalTo: view.safeAreaLayoutGuide.leadingAnchor),
            dock.trailingAnchor.constraint(equalTo: view.safeAreaLayoutGuide.trailingAnchor),
            dock.bottomAnchor.constraint(equalTo: view.keyboardLayoutGuide.topAnchor),
        ])
        navigationItem.leftBarButtonItem = UIBarButtonItem(
            title: "Done", primaryAction: UIAction { [weak self] _ in self?.dismiss(animated: true) })
        navigationItem.leftBarButtonItem?.accessibilityIdentifier = "closeQuestion"
    }

    override func viewDidDisappear(_ animated: Bool) {
        super.viewDidDisappear(animated)
        guard dock.superview === view else { return }
        dock.setExpanded(false)
        dock.removeFromSuperview()
        onReturn(dock)
    }

    override var keyCommands: [UIKeyCommand]? {
        let list = [
            UIKeyCommand(title: "Submit", action: #selector(submitKey), input: "\r", modifierFlags: .command),
            UIKeyCommand(title: "Close", action: #selector(closeKey), input: UIKeyCommand.inputEscape, modifierFlags: []),
        ]
        list.forEach { $0.wantsPriorityOverSystemBehavior = true }
        return list
    }

    @objc private func submitKey() { dock.submit() }
    @objc private func closeKey() { dismiss(animated: true) }
}
