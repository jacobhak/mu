import UIKit

/// A draft agent: choose a directory on the host (with completion) and start `mu agent --detach` there.
final class DraftAgentViewController: UIViewController, UITableViewDataSource, UITableViewDelegate, UITextFieldDelegate {
    private struct Start: Hashable {
        let scope: String
        let directory: String
    }
    private static var pendingStarts: Set<Start> = []
    private var offeredKeyboard = false

    private let recents: RecentDirectories
    private let onStarted: (Agent) -> Void
    private let field = UITextField()
    private let table = UITableView(frame: .zero, style: .plain)
    private let status = UILabel.themed()
    private let progress = UIActivityIndicatorView(style: .medium)
    private let matches = UILabel.themed()
    private var suggestions: [String] = []
    private var generation = 0
    private var starting = false
    private var closing = false
    private var pending: DispatchWorkItem?
    /// Replaces starting a new agent, to continue a stored session in the chosen folder.
    var launch: ((String, @escaping (Result<Agent, Error>) -> Void) -> Void)?
    var startTitle = "Start"
    var notice: String?

    init(recents: RecentDirectories, onStarted: @escaping (Agent) -> Void) {
        self.recents = recents
        self.onStarted = onStarted
        super.init(nibName: nil, bundle: nil)
        title = "New Agent"
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .themeBackground
        view.directionalLayoutMargins = .init(top: 0, leading: 18, bottom: 0, trailing: 18)
        // Closing the sheet does not cancel a start already sent to the host.
        navigationItem.leftBarButtonItem = UIBarButtonItem(title: "Close", primaryAction: UIAction { [weak self] _ in
            self?.closing = true
            self?.dismiss(animated: true)
        })
        let start = UIBarButtonItem(title: startTitle, primaryAction: UIAction { [weak self] _ in self?.start() })
        start.style = .prominent
        start.accessibilityIdentifier = "startAgent"
        navigationItem.rightBarButtonItem = start

        let folder = UILabel.themed()
        folder.text = "Folder"
        folder.font = MobileStyle.heading
        folder.adjustsFontForContentSizeCategory = true
        folder.accessibilityTraits.insert(.header)
        let host = UILabel.themed()
        host.text = AppModel.shared.isDemo ? "Sample workspace" : "Connected host"
        host.font = MobileStyle.summary
        host.adjustsFontForContentSizeCategory = true
        host.textColor = .themeSecondaryLabel
        host.numberOfLines = 0
        folder.setContentHuggingPriority(.required, for: .horizontal)
        let place = UIStackView(arrangedSubviews: [folder, progress, host])
        place.spacing = 12
        place.alignment = .firstBaseline
        host.textAlignment = .right

        field.placeholder = "/path/to/folder"
        field.text = recents.all.first ?? "~/"
        field.applyThemedBorder()
        field.heightAnchor.constraint(greaterThanOrEqualToConstant: 48).isActive = true
        field.accessibilityLabel = "Folder on this host"
        field.font = MobileStyle.body
        field.adjustsFontForContentSizeCategory = true
        field.autocapitalizationType = .none
        field.autocorrectionType = .no
        field.keyboardType = .URL
        field.returnKeyType = .go
        field.clearButtonMode = .whileEditing
        field.delegate = self
        field.accessibilityIdentifier = "draftDirectory"
        field.addAction(UIAction { [weak self] _ in self?.textChanged() }, for: .editingChanged)

        status.font = MobileStyle.secondary
        matches.font = MobileStyle.emphasis
        for label in [status, matches] {
            label.adjustsFontForContentSizeCategory = true
            label.textColor = .themeSecondaryLabel
            label.numberOfLines = 0
        }
        status.accessibilityIdentifier = "draftStatus"
        status.isHidden = true
        progress.accessibilityIdentifier = "draftProgress"
        progress.setContentHuggingPriority(.required, for: .horizontal)
        progress.hidesWhenStopped = false
        progress.isHidden = false
        progress.alpha = 0
        matches.accessibilityTraits.insert(.header)

        table.backgroundColor = .themeBackground
        table.separatorColor = .themeSeparator
        table.dataSource = self
        table.delegate = self
        table.keyboardDismissMode = .interactive
        table.accessibilityIdentifier = "draftSuggestions"
        table.rowHeight = UITableView.automaticDimension
        table.estimatedRowHeight = 52
        table.register(UITableViewCell.self, forCellReuseIdentifier: "folder")

        let top = UIStackView(arrangedSubviews: [place, field, status, matches])

        top.axis = .vertical
        top.spacing = 10
        top.translatesAutoresizingMaskIntoConstraints = false
        table.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(top)
        view.addSubview(table)
        NSLayoutConstraint.activate([
            top.topAnchor.constraint(equalTo: view.safeAreaLayoutGuide.topAnchor, constant: 16),
            top.leadingAnchor.constraint(equalTo: view.layoutMarginsGuide.leadingAnchor),
            top.trailingAnchor.constraint(equalTo: view.layoutMarginsGuide.trailingAnchor),
            table.topAnchor.constraint(equalTo: top.bottomAnchor, constant: 8),
            table.leadingAnchor.constraint(equalTo: top.leadingAnchor),
            table.trailingAnchor.constraint(equalTo: top.trailingAnchor),
            table.bottomAnchor.constraint(equalTo: view.keyboardLayoutGuide.topAnchor),
        ])
        if recents.all.isEmpty {
            textChanged()
        } else {
            showRecents()
        }
        if let notice { setStatus(notice) }
    }

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        if !offeredKeyboard, recents.all.isEmpty { field.becomeFirstResponder() }
        offeredKeyboard = true
    }

    private var typed: String { (field.text ?? "").trimmingCharacters(in: .whitespaces) }


    private func setStatus(_ text: String?) {
        status.text = text
        status.isHidden = text == nil
        setProgress(nil)
    }

    private func setProgress(_ label: String?) {
        progress.accessibilityLabel = label
        progress.isAccessibilityElement = label != nil
        progress.alpha = label == nil ? 0 : 1
        if label == nil { progress.stopAnimating() } else { progress.startAnimating() }
    }

    private func showRecents() {
        generation += 1
        pending?.cancel()
        setStatus(nil)
        showSuggestions(recents.all, title: "Recent folders")
    }

    private func showSuggestions(_ dirs: [String], title: String) {
        suggestions = dirs
        matches.text = title
        matches.isHidden = dirs.isEmpty
        table.reloadData()
    }

    private func textChanged() {
        guard !starting else { return }
        guard !typed.isEmpty else {
            showRecents()
            return
        }
        generation += 1
        let mine = generation
        let partial = typed
        pending?.cancel()
        setProgress("Loading folders")
        let work = DispatchWorkItem { [weak self] in
            guard let self, mine == self.generation else { return }
            AppModel.shared.call({ try $0.completeDirectories(partial: partial) }) { [weak self] result in
                // A slower, older answer must not replace the suggestions for what is typed now.
                guard let self, mine == self.generation else { return }
                switch result {
                case .success(let dirs):
                    self.setStatus(dirs.isEmpty ? "No matching folder" : nil)
                    self.showSuggestions(dirs, title: "Matching folders")
                case .failure(let error):
                    self.setStatus("Cannot list folders: \(error)")
                    self.showSuggestions([], title: "Matching folders")
                }
            }
        }
        pending = work
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.25, execute: work)
    }

    private func start() {
        guard !starting, !closing else { return }
        let dir = typed
        guard !dir.isEmpty else {
            setStatus("Enter a folder")
            return
        }
        generation += 1
        pending?.cancel()
        let request = Start(scope: recents.scope, directory: dir)
        guard Self.pendingStarts.insert(request).inserted else {
            setStatus("An agent is already starting for this folder.")
            return
        }
        starting = true
        field.isEnabled = false
        table.isUserInteractionEnabled = false
        view.endEditing(true)
        navigationItem.rightBarButtonItem?.isEnabled = false
        let announcement = "Starting an agent in \(dir)"
        setProgress(announcement)
        UIAccessibility.post(notification: .announcement, argument: announcement)
        let complete: (Result<Agent, Error>) -> Void = { [weak self, recents] result in
            Self.pendingStarts.remove(request)
            if case .success = result { recents.remember(dir) }
            guard let self, !self.closing else { return }
            self.starting = false
            self.field.isEnabled = true
            self.table.isUserInteractionEnabled = true
            self.navigationItem.rightBarButtonItem?.isEnabled = true
            switch result {
            case .success(let agent):
                self.setStatus(nil)
                if self.view.window != nil, self.navigationController?.isBeingDismissed == false { self.onStarted(agent) }
            case .failure(let error):
                self.setStatus("Could not start: \(inspectionMessage(error))")
            }
        }
        if let launch { launch(dir, complete) } else { Lifecycle.start(cwd: dir, complete) }

    }

    func textFieldShouldReturn(_ textField: UITextField) -> Bool {
        start()
        return false
    }

    func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int { suggestions.count }

    func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        let cell = tableView.dequeueReusableCell(withIdentifier: "folder", for: indexPath)
        let folder = suggestions[indexPath.row]
        var content = cell.defaultContentConfiguration().themed()
        content.text = folder
        content.textProperties.font = MobileStyle.body
        content.textProperties.adjustsFontForContentSizeCategory = true
        content.textProperties.lineBreakMode = .byTruncatingMiddle
        content.textProperties.numberOfLines = 1
        content.image = UIImage(systemName: "folder")
        content.imageProperties.tintColor = .themeSecondaryLabel
        content.directionalLayoutMargins = .init(top: 15, leading: 0, bottom: 15, trailing: 8)
        cell.contentConfiguration = content
        cell.applyThemeBackground()
        cell.tintColor = .themeSecondaryLabel
        cell.accessoryType = folder == typed ? .checkmark : .none
        if folder == typed {
            cell.accessibilityTraits.insert(.selected)
        } else {
            cell.accessibilityTraits.remove(.selected)
        }
        cell.accessibilityIdentifier = "dir-\(folder)"
        return cell
    }

    func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) {
        tableView.deselectRow(at: indexPath, animated: true)
        generation += 1
        pending?.cancel()
        field.text = suggestions[indexPath.row]
        field.resignFirstResponder()
        setStatus(nil)
        tableView.reloadData()
    }
}
