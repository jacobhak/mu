import UIKit

/// The end of one Actions job's log, searchable and copyable.
final class PullRequestLogController: UIViewController {
    private let host: SettingsHost
    private let repo: String
    private let job: UInt64
    private let link: String?
    private let notice = UILabel.themed()
    private let text = UITextView.themed()
    private let spinner = UIActivityIndicatorView(style: .medium)
    private let retry = UIButton(type: .system)
    private var scrollPending = false

    init(host: SettingsHost, repo: String, job: UInt64, name: String, link: String?) {
        self.host = host
        self.repo = repo
        self.job = job
        self.link = link
        super.init(nibName: nil, bundle: nil)
        title = name
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .themeBackground
        notice.font = MobileStyle.summary
        notice.adjustsFontForContentSizeCategory = true
        notice.textColor = .themeSecondaryLabel
        notice.numberOfLines = 0
        notice.isHidden = true
        text.isEditable = false
        text.font = MobileStyle.code
        text.adjustsFontForContentSizeCategory = true
        text.isFindInteractionEnabled = true
        text.alwaysBounceVertical = true
        text.accessibilityIdentifier = "prLog"
        retry.setTitle("Retry", for: .normal)
        retry.accessibilityIdentifier = "prLogRetry"
        retry.isHidden = true
        retry.addAction(UIAction { [weak self] _ in self?.load() }, for: .touchUpInside)
        let column = UIStackView(arrangedSubviews: [notice, retry, text])
        column.axis = .vertical
        column.spacing = 8
        for subview in [column, spinner] {
            subview.translatesAutoresizingMaskIntoConstraints = false
            view.addSubview(subview)
        }
        NSLayoutConstraint.activate([
            column.topAnchor.constraint(equalTo: view.safeAreaLayoutGuide.topAnchor, constant: 8),
            column.leadingAnchor.constraint(equalTo: view.layoutMarginsGuide.leadingAnchor),
            column.trailingAnchor.constraint(equalTo: view.layoutMarginsGuide.trailingAnchor),
            column.bottomAnchor.constraint(equalTo: view.bottomAnchor),
            spinner.centerXAnchor.constraint(equalTo: view.centerXAnchor),
            spinner.centerYAnchor.constraint(equalTo: view.centerYAnchor),
        ])
        let find = UIBarButtonItem(image: UIImage(systemName: "magnifyingglass"), primaryAction: UIAction { [weak self] _ in
            self?.text.findInteraction?.presentFindNavigator(showingReplace: false)
        })
        find.accessibilityLabel = "Search log"
        find.accessibilityIdentifier = "prLogSearch"
        var actions = [UIAction(title: "Copy log", image: UIImage(systemName: "doc.on.doc")) { [weak self] _ in
            UIPasteboard.general.string = self?.text.text
        }]
        if let link {
            actions.append(UIAction(title: "Copy link", image: UIImage(systemName: "link")) { _ in
                UIPasteboard.general.string = link
            })
        }
        let copy = UIBarButtonItem(image: UIImage(systemName: "doc.on.doc"), menu: UIMenu(children: actions))
        copy.accessibilityLabel = "Copy"
        copy.accessibilityIdentifier = "prLogCopy"
        navigationItem.rightBarButtonItems = [copy, find]
        load()
    }

    private func load() {
        notice.isHidden = true
        retry.isHidden = true
        spinner.startAnimating()
        let (repo, job) = (repo, job)
        host.load({ try $0.githubCheckLog(repo: repo, jobId: job) }) { [weak self] result in
            guard let self else { return }
            spinner.stopAnimating()
            switch result {
            case .success(let found):
                text.text = found.log
                notice.text = "The log was truncated: only its end is shown."
                notice.accessibilityIdentifier = "prLogTruncated"
                notice.isHidden = !found.truncated
                scrollPending = true
                view.setNeedsLayout()
            case .failure(let error):
                notice.text = accountsMessage(error)
                notice.accessibilityIdentifier = "prLogProblem"
                notice.isHidden = false
                retry.isHidden = false
            }
        }
    }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        guard scrollPending, text.bounds.height > 0, !text.text.isEmpty else { return }
        scrollPending = false
        text.layoutIfNeeded()
        text.scrollRangeToVisible(NSRange(location: (text.text as NSString).length - 1, length: 1))
    }
}
