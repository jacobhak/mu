import UIKit

/// A draft agent: choose a directory on the host (with completion) and start `mu agent --detach` there.
final class DraftAgentViewController: UIViewController, UITableViewDataSource, UITableViewDelegate, UITextFieldDelegate {
    private let recents: RecentDirectories
    private let destination: String
    private let onStarted: (Agent) -> Void
    private let field = UITextField()
    private let table = UITableView(frame: .zero, style: .plain)
    private let status = UILabel()
    private var suggestions: [String] = []
    private var generation = 0
    private var starting = false
    private var pending: DispatchWorkItem?

    init(recents: RecentDirectories, destination: String = "", onStarted: @escaping (Agent) -> Void) {
        self.recents = recents
        self.destination = destination
        self.onStarted = onStarted
        super.init(nibName: nil, bundle: nil)
        title = "New Agent"
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .systemBackground
        navigationItem.leftBarButtonItem = UIBarButtonItem(systemItem: .cancel, primaryAction: UIAction { [weak self] _ in
            self?.dismiss(animated: true)
        })
        let start = UIBarButtonItem(title: "Start", primaryAction: UIAction { [weak self] _ in self?.start() })
        start.style = .prominent
        start.accessibilityIdentifier = "startAgent"
        navigationItem.rightBarButtonItem = start

        field.placeholder = destination.isEmpty
            ? "Directory on the host, e.g. ~/code/app"
            : "Absolute directory on \(destination); empty for its default"
        field.text = destination.isEmpty ? recents.all.first ?? "~/" : recents.all.first ?? ""
        field.borderStyle = .roundedRect
        field.font = .preferredFont(forTextStyle: .body)
        field.adjustsFontForContentSizeCategory = true
        field.autocapitalizationType = .none
        field.autocorrectionType = .no
        field.keyboardType = .URL
        field.returnKeyType = .go
        field.clearButtonMode = .whileEditing
        field.delegate = self
        field.accessibilityIdentifier = "draftDirectory"
        field.addAction(UIAction { [weak self] _ in self?.textChanged() }, for: .editingChanged)

        status.font = .preferredFont(forTextStyle: .footnote)
        status.textColor = .secondaryLabel
        status.numberOfLines = 0
        status.accessibilityIdentifier = "draftStatus"

        table.dataSource = self
        table.delegate = self
        table.keyboardDismissMode = .interactive
        table.accessibilityIdentifier = "draftSuggestions"

        let top = UIStackView(arrangedSubviews: [field, status])
        top.axis = .vertical
        top.spacing = 8
        top.translatesAutoresizingMaskIntoConstraints = false
        table.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(top)
        view.addSubview(table)
        NSLayoutConstraint.activate([
            top.topAnchor.constraint(equalTo: view.safeAreaLayoutGuide.topAnchor, constant: 12),
            top.leadingAnchor.constraint(equalTo: view.layoutMarginsGuide.leadingAnchor),
            top.trailingAnchor.constraint(equalTo: view.layoutMarginsGuide.trailingAnchor),
            table.topAnchor.constraint(equalTo: top.bottomAnchor, constant: 8),
            table.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            table.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            table.bottomAnchor.constraint(equalTo: view.keyboardLayoutGuide.topAnchor),
        ])
        textChanged()
    }

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        field.becomeFirstResponder()
    }

    private var typed: String { (field.text ?? "").trimmingCharacters(in: .whitespaces) }

    private func textChanged() {
        generation += 1
        let mine = generation
        pending?.cancel()
        guard destination.isEmpty else {
            // The gateway's sources cannot list directories on a destination; never complete against the SSH host.
            suggestions = recents.all
            status.text = "Directories on \(destination) are not completed. Type the full path."
            table.reloadData()
            return
        }
        guard !typed.isEmpty else {
            suggestions = recents.all
            status.text = suggestions.isEmpty ? "" : "Recent directories"
            table.reloadData()
            return
        }
        let work = DispatchWorkItem { [weak self] in
            guard let self, mine == self.generation else { return }
            Lifecycle.complete(self.typed) { [weak self] result in
                // A slower, older answer must not replace the suggestions for what is typed now.
                guard let self, mine == self.generation else { return }
                switch result {
                case .success(let dirs):
                    self.suggestions = dirs
                    self.status.text = dirs.isEmpty ? "No matching directory" : ""
                case .failure(let error):
                    self.suggestions = []
                    self.status.text = "Cannot list directories: \(error)"
                }
                self.table.reloadData()
            }
        }
        pending = work
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.25, execute: work)
    }

    private func start() {
        guard !starting else { return }
        let dir = typed
        guard !dir.isEmpty || !destination.isEmpty else {
            status.text = "Enter a directory"
            return
        }
        starting = true
        view.endEditing(true)
        navigationItem.rightBarButtonItem?.isEnabled = false
        status.text = destination.isEmpty ? "Starting an agent in \(dir)…" : "Starting an agent on \(destination)…"
        Lifecycle.start(cwd: dir) { [weak self] result in
            guard let self else { return }
            self.starting = false
            self.navigationItem.rightBarButtonItem?.isEnabled = true
            switch result {
            case .success(let agent):
                self.recents.remember(dir)
                self.onStarted(agent)
            case .failure(let error):
                self.status.text = "Could not start: \(error)"
            }
        }
    }

    func textFieldShouldReturn(_ textField: UITextField) -> Bool {
        start()
        return false
    }

    func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int { suggestions.count }

    func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        let cell = UITableViewCell(style: .default, reuseIdentifier: nil)
        var content = cell.defaultContentConfiguration()
        content.text = suggestions[indexPath.row]
        content.image = UIImage(systemName: "folder")
        content.imageProperties.tintColor = .secondaryLabel
        cell.contentConfiguration = content
        cell.accessibilityIdentifier = "dir-\(suggestions[indexPath.row])"
        return cell
    }

    func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) {
        tableView.deselectRow(at: indexPath, animated: true)
        field.text = suggestions[indexPath.row]
        textChanged()
    }
}
