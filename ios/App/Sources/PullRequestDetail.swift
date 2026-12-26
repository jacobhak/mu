import UIKit

/// One pull request: its conversation, checks, reviews and threads, and the writes a person confirms.
final class PullRequestDetailController: PullRequestFormController {
    private let repo: String
    private let number: UInt64
    private var detail: PullRequestDetail?
    private var stack: PrStack?
    private var stackProblem: String?
    private var canManage = false
    private var loadID = 0
    let ask: PrAsk?

    /// `ask` is set when the screen was opened from a session.
    init(host: SettingsHost, repo: String, number: UInt64, ask: PrAsk? = nil) {
        self.repo = repo
        self.number = number
        self.ask = ask
        super.init(host: host, title: "#\(number)", identifier: "pullRequestDetail")
    }

    required init?(coder: NSCoder) { fatalError() }

    override func load(done: @escaping (Result<[AccountsFormSection], Error>) -> Void) {
        let (repo, number) = (repo, number)
        loadID += 1
        let requested = loadID
        host.load({ channel in
            (try channel.githubPullRequest(repo: repo, number: number), channel.facts().wire >= prManagementWire)
        }, done: { [weak self] result in
            guard let self else { return }
            done(result.map { found, canManage in
                self.detail = found
                self.canManage = canManage
                self.stackProblem = nil
                if canManage { self.loadStack(requested) }
                else { self.stack = nil }
                self.updateMenu(found, canManage: canManage)
                return self.contents(found)
            })
        })
    }

    private func loadStack(_ requested: Int) {
        let (repo, number) = (repo, number)
        host.load({ try $0.githubStack(repo: repo, number: number) }) { [weak self] result in
            guard let self, loadID == requested, let detail else { return }
            stack = try? result.get()
            if case .failure(let error) = result { stackProblem = accountsMessage(error) }
            render(contents(detail))
        }
    }

    func open(repo: String, number: UInt64) {
        navigationController?.pushViewController(PullRequestDetailController(host: host, repo: repo, number: number, ask: ask), animated: true)
    }

    private func contents(_ found: PullRequestDetail) -> [AccountsFormSection] {
        var decorations: [String: PrDecor] = [:]
        let summary = found.summary
        var sections: [AccountsFormSection] = []

        var overview: [[PrPart]] = [
            [prStatusPart(summary.status), PrPart("\(summary.repo)#\(summary.number)")],
            [PrPart("\(summary.headRef) → \(summary.baseRef)")],
            [PrPart("By \(found.author) · opened \(prRelative(found.createdAt))")],
            [PrPart("+\(found.additions) −\(found.deletions) in \(found.changedFiles) files")],
            [prChecksPart(summary.checks), prReviewPart(summary.review)],
        ]
        if !found.labels.isEmpty { overview.append([PrPart("Labels: " + found.labels.joined(separator: ", "))]) }
        if !found.assignees.isEmpty { overview.append([PrPart("Assigned: " + found.assignees.joined(separator: ", "))]) }
        if (!canManage || found.actions.mergeBlocked == nil), let merge = Self.mergeText(summary.mergeable) {
            overview.append([PrPart(merge, symbol: "exclamationmark.triangle", color: .themeOrange)])
        }
        decorations["prTitle"] = PrDecor(lines: overview)
        var top = [AccountsFormRow(title: summary.title, value: prPlain(overview), identifier: "prTitle")]
        if !found.requestedReviewers.isEmpty {
            top.append(AccountsFormRow(title: "Requested reviewers", value: found.requestedReviewers.joined(separator: ", "), identifier: "prReviewers"))
        }
        if !found.body.isEmpty { decorations["prBody"] = PrDecor(markdown: found.body) }
        top.append(AccountsFormRow(title: "Description", value: found.body.isEmpty ? "No description" : found.body, identifier: "prBody"))
        if let omitted = found.omitted {
            top.append(AccountsFormRow(title: omitted, identifier: "prOmitted", warning: true))
        }
        sections.append(AccountsFormSection(title: "", rows: top))

        sections.append(AccountsFormSection(title: "", rows: [
            AccountsFormRow(title: "Files changed (\(found.changedFiles))", identifier: "prFiles", kind: .disclosure) { [weak self] in
                self?.openFiles()
            },
        ] + (canManage ? manageRows(found) : []) + [
            AccountsFormRow(title: "Add comment", identifier: "prAddComment", kind: .action) { [weak self] in
                self?.addComment()
            },
            AccountsFormRow(title: "Submit review", identifier: "prSubmitReview", kind: .action) { [weak self] in
                self?.submitReview()
            },
        ]))
        if let stack, let section = stackSection(found, stack, decorations: &decorations) {
            sections.append(section)
        } else if let stackProblem {
            sections.append(AccountsFormSection(title: "Stack", rows: [
                AccountsFormRow(title: "Stack not available", value: stackProblem, identifier: "prStackProblem", warning: true),
            ]))
        }

        if !found.checks.isEmpty {
            let ordered = found.checks.enumerated().sorted { left, right in
                let (a, b) = (Self.rank(left.element), Self.rank(right.element))
                return a == b ? left.offset < right.offset : a < b
            }.map(\.element)
            var checkRows = ordered.map { check in
                let id = "prCheck-\(check.name)"
                var head = [Self.checkPart(check.state)]
                if check.required { head.append(PrPart("Required")) }
                if let workflow = check.workflow { head.append(PrPart(workflow)) }
                var lines = [head]
                if !check.summary.isEmpty { lines.append([PrPart(check.summary)]) }
                decorations[id] = PrDecor(lines: lines)
                if canManage, check.state == .failure || check.state == .cancelled, let job = check.jobId {
                    return AccountsFormRow(title: check.name, value: prPlain(lines), identifier: id, kind: .disclosure) { [weak self] in
                        guard let self else { return }
                        navigationController?.pushViewController(PullRequestLogController(
                            host: host, repo: found.summary.repo, job: job, name: check.name, link: check.url), animated: true)
                    }
                }
                var copy: (() -> Void)?
                if let link = check.url {
                    copy = { [weak self] in
                        self?.confirm(title: "Copy link?", message: link, action: "Copy", destructive: false) { UIPasteboard.general.string = link }
                    }
                }
                return AccountsFormRow(title: check.name, value: prPlain(lines), identifier: id, kind: .info, select: copy)
            }
            // Re-running takes write access, as merging does.
            if canManage, found.actions.canMerge, found.checks.contains(where: {
                $0.jobId != nil && ($0.state == .failure || $0.state == .cancelled)
            }) {
                checkRows.append(AccountsFormRow(title: "Re-run failed checks", identifier: "prRerun", kind: .action) { [weak self] in
                    self?.write(.rerunFailedChecks, title: "Re-run failed checks?", action: "Re-run")
                })
            }
            sections.append(AccountsFormSection(title: "Checks", rows: checkRows))
        }

        if !found.threads.isEmpty {
            sections.append(AccountsFormSection(title: "Review threads", rows: found.threads.map { thread in
                let id = "prThread-\(thread.id)"
                var state = [thread.resolved ? "Resolved" : "Open"]
                if thread.outdated { state.append("Outdated") }
                var lines = [state.joined(separator: " · ")]
                if thread.line == nil { lines.append("Line no longer in the diff") }
                if thread.omittedComments > 0 { lines.append("\(thread.omittedComments) more comments not shown") }
                lines += thread.comments.map { "\($0.author): \($0.body)" }
                decorations[id] = thread.resolved
                    ? PrDecor(symbol: "checkmark.circle", color: .themeGreen)
                    : PrDecor(symbol: "bubble.left.and.bubble.right", color: .themeOrange)
                let title = thread.line.map { "\(thread.path):\($0)" } ?? thread.path
                return AccountsFormRow(title: title, value: lines.joined(separator: "\n"), identifier: id, kind: .disclosure) { [weak self] in
                    self?.threadActions(thread)
                }
            }, footer: "Tap a thread to reply, resolve or reopen it."))
        }

        if !found.reviews.isEmpty {
            var seen: [String: Int] = [:]
            sections.append(AccountsFormSection(title: "Reviews", rows: found.reviews.map { review in
                let count = seen[review.author, default: 0]
                seen[review.author] = count + 1
                let id = count == 0 ? "prReview-\(review.author)" : "prReview-\(review.author)-\(count)"
                let header = [[Self.verdictPart(review.verdict), PrPart(prRelative(review.submittedAt))]]
                var plain = header
                if !review.body.isEmpty { plain.append([PrPart(review.body)]) }
                decorations[id] = PrDecor(lines: header, markdown: review.body.isEmpty ? nil : review.body)
                var dismiss: (() -> Void)?
                if canManage, review.dismissible { dismiss = { [weak self] in self?.dismissReview(found, review) } }
                return AccountsFormRow(title: review.author, value: prPlain(plain), identifier: id,
                                       kind: dismiss == nil ? .info : .disclosure, select: dismiss)
            }, footer: canManage && found.reviews.contains(where: \.dismissible) ? "Tap a review to dismiss it." : nil))
        }

        if !found.pending.isEmpty {
            var rows = found.pending.map { comment in
                let id = "prPending-\(comment.id)"
                if !comment.body.isEmpty { decorations[id] = PrDecor(markdown: comment.body) }
                return AccountsFormRow(title: "\(comment.path):\(comment.line)", value: comment.body, identifier: id,
                                       kind: canManage ? .disclosure : .info, select: canManage ? { [weak self] in
                    self?.pendingActions(found, comment)
                } : nil)
            }
            rows.append(AccountsFormRow(title: "Discard pending review", identifier: "prDiscardPending", kind: .destructive) { [weak self] in
                self?.discardPending()
            })
            sections.append(AccountsFormSection(title: "Your pending comments", rows: rows,
                                                footer: "Nobody sees these until you submit a review."))
        }

        if !found.comments.isEmpty {
            sections.append(AccountsFormSection(title: "Conversation", rows: found.comments.map { comment in
                let id = "prComment-\(comment.id)"
                if !comment.body.isEmpty { decorations[id] = PrDecor(markdown: comment.body) }
                let select = canManage ? commentSelect(found, comment) : nil
                return AccountsFormRow(title: "\(comment.author) · \(prRelative(comment.createdAt))", value: comment.body,
                                       identifier: id, kind: select == nil ? .info : .disclosure, select: select)
            }))
        }

        if !found.commits.isEmpty {
            sections.append(AccountsFormSection(title: "Commits", rows: found.commits.map { commit in
                let id = "prCommit-\(commit.sha.prefix(7))"
                let lines = [[PrPart(String(commit.sha.prefix(7))), PrPart(commit.author), PrPart(prRelative(commit.committedAt)), prChecksPart(commit.checks)]]
                decorations[id] = PrDecor(lines: lines)
                return AccountsFormRow(title: commit.headline, value: prPlain(lines), identifier: id)
            }))
        }

        decor = decorations
        return sections
    }

    private static func rank(_ check: PrCheckRow) -> Int {
        let state: Int
        switch check.state {
        case .failure: state = 0
        case .cancelled: state = 1
        case .pending: state = 2
        case .success: state = 3
        case .neutral: state = 4
        case .skipped: state = 5
        }
        return state * 2 + (check.required ? 0 : 1)
    }

    private static func checkPart(_ state: PrCheckState) -> PrPart {
        switch state {
        case .failure: PrPart("Failed", symbol: "xmark.circle.fill", color: .themeRed)
        case .cancelled: PrPart("Cancelled", symbol: "slash.circle", color: .themeOrange)
        case .pending: PrPart("Running", symbol: "clock", color: .themeOrange)
        case .success: PrPart("Passed", symbol: "checkmark.circle.fill", color: .themeGreen)
        case .neutral: PrPart("Neutral", symbol: "minus.circle")
        case .skipped: PrPart("Skipped", symbol: "arrowshape.turn.up.right.circle")
        }
    }

    private static func verdictPart(_ verdict: PrVerdict) -> PrPart {
        switch verdict {
        case .approved: PrPart("Approved", symbol: "checkmark.seal.fill", color: .themeGreen)
        case .changesRequested: PrPart("Changes requested", symbol: "exclamationmark.bubble.fill", color: .themeRed)
        case .commented: PrPart("Commented", symbol: "text.bubble")
        case .dismissed: PrPart("Dismissed", symbol: "xmark.circle")
        }
    }

    private static func mergeText(_ state: PrMergeState) -> String? {
        switch state {
        case .conflicts: "Has merge conflicts"
        case .behind: "Behind the base branch"
        case .blocked: "Merging is blocked"
        case .unstable: "Merging with failing checks"
        case .clean, .unknown: nil
        }
    }

    private func openFiles() {
        guard let detail else { return }
        navigationController?.pushViewController(PullRequestDiffViewController(host: host, detail: detail, filename: nil), animated: true)
    }

    func write(_ write: GithubWrite, title: String, action: String, destructive: Bool = false) {
        guard let detail else { return }
        confirmGithubWrite(host: host, repo: detail.summary.repo, number: detail.summary.number, headSha: detail.summary.headSha,
                           write: write, confirmTitle: title, action: action, destructive: destructive) { [weak self] _ in
            self?.reload()
        }
    }

    private func addComment() {
        prompt(title: "Add comment", message: "Nothing is posted until you confirm.", placeholder: "Comment",
               identifier: "prCommentInput", action: "Continue") { [weak self] text in
            let body = text.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !body.isEmpty else {
                self?.presentNotice(title: "Comment is empty", message: "Write something to post.")
                return
            }
            self?.write(.comment(body: body), title: "Post comment?", action: "Post")
        }
    }

    private func threadActions(_ thread: PrThreadRow) {
        let alert = UIAlertController(title: thread.path, message: thread.line.map { "Line \($0)" }, preferredStyle: .alert)
        alert.view.accessibilityIdentifier = "prThreadActions"
        let id = thread.id
        let resolved = thread.resolved
        alert.addAction(UIAlertAction(title: "Reply", style: .default) { [weak self] _ in
            self?.prompt(title: "Reply", message: "Nothing is posted until you confirm.", placeholder: "Reply",
                         identifier: "prReplyInput", action: "Continue") { [weak self] text in
                let body = text.trimmingCharacters(in: .whitespacesAndNewlines)
                guard !body.isEmpty else {
                    self?.presentNotice(title: "Reply is empty", message: "Write something to post.")
                    return
                }
                self?.write(.replyThread(thread: id, body: body), title: "Send reply?", action: "Send")
            }
        })
        alert.addAction(UIAlertAction(title: resolved ? "Reopen" : "Resolve", style: .default) { [weak self] _ in
            self?.write(.resolveThread(thread: id, resolved: !resolved), title: resolved ? "Reopen thread?" : "Resolve thread?",
                        action: resolved ? "Reopen" : "Resolve")
        })
        alert.addAction(UIAlertAction(title: "Cancel", style: .cancel))
        present(alert, animated: true)
    }

    private func discardPending() {
        write(.discardPending, title: "Discard pending review?", action: "Discard", destructive: true)
    }

    private func submitReview() {
        guard let detail else { return }
        navigationController?.pushViewController(PullRequestReviewController(host: host, detail: detail), animated: true)
    }
}

/// Chooses how to submit the review: the verdict, a note, and the pending comments that go with it.
final class PullRequestReviewController: UIViewController {
    private let host: SettingsHost
    private let detail: PullRequestDetail
    private let note = UITextView.themed()
    private let problem = UILabel.themed()

    init(host: SettingsHost, detail: PullRequestDetail) {
        self.host = host
        self.detail = detail
        super.init(nibName: nil, bundle: nil)
        title = "Submit review"
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .themeGroupedBackground

        let explanation = label(MobileStyle.body, color: .themeLabel)
        explanation.accessibilityIdentifier = "prReviewExplanation"
        var text = detail.viewerIsAuthor
            ? "You cannot approve or request changes on your own pull request. You can still submit a comment review."
            : "Choose how to review \(detail.summary.repo)#\(detail.summary.number)."
        text += detail.pending.isEmpty
            ? " You have no pending comments."
            : " Your \(detail.pending.count) pending comment\(detail.pending.count == 1 ? "" : "s") will be submitted with it."
        explanation.text = text

        let noteTitle = label(MobileStyle.emphasis, color: .themeSecondaryLabel)
        noteTitle.text = "Note"
        noteTitle.accessibilityTraits.insert(.header)

        note.font = MobileStyle.body
        note.adjustsFontForContentSizeCategory = true
        note.isScrollEnabled = false
        note.textContainerInset = UIEdgeInsets(top: 12, left: 8, bottom: 12, right: 8)
        note.backgroundColor = .themeGroupedSurface
        note.layer.cornerRadius = 10
        note.accessibilityIdentifier = "prReviewNote"
        note.accessibilityLabel = "Review note"
        note.heightAnchor.constraint(greaterThanOrEqualToConstant: 120).isActive = true

        problem.font = MobileStyle.summary
        problem.adjustsFontForContentSizeCategory = true
        problem.textColor = .themeRed
        problem.numberOfLines = 0
        problem.isHidden = true
        problem.accessibilityIdentifier = "prReviewProblem"

        let approve = button("Approve", "checkmark.seal", "prReviewApprove", enabled: !detail.viewerIsAuthor) { [weak self] in self?.submit(.approve) }
        let changes = button("Request changes", "exclamationmark.bubble", "prReviewRequestChanges", enabled: !detail.viewerIsAuthor) { [weak self] in
            self?.submit(.requestChanges)
        }
        let comment = button("Comment", "text.bubble", "prReviewComment", enabled: true) { [weak self] in self?.submit(.comment) }

        let stack = UIStackView(arrangedSubviews: [explanation, noteTitle, note, problem, approve, changes, comment])
        stack.axis = .vertical
        stack.spacing = 12
        stack.setCustomSpacing(4, after: noteTitle)
        stack.translatesAutoresizingMaskIntoConstraints = false

        let content = UIView()
        content.translatesAutoresizingMaskIntoConstraints = false
        content.addSubview(stack)
        let scroll = UIScrollView()
        scroll.keyboardDismissMode = .interactive
        scroll.alwaysBounceVertical = true
        scroll.translatesAutoresizingMaskIntoConstraints = false
        scroll.addSubview(content)
        view.addSubview(scroll)
        NSLayoutConstraint.activate([
            scroll.topAnchor.constraint(equalTo: view.safeAreaLayoutGuide.topAnchor),
            scroll.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            scroll.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            scroll.bottomAnchor.constraint(equalTo: view.keyboardLayoutGuide.topAnchor),
            content.topAnchor.constraint(equalTo: scroll.contentLayoutGuide.topAnchor),
            content.bottomAnchor.constraint(equalTo: scroll.contentLayoutGuide.bottomAnchor),
            content.leadingAnchor.constraint(equalTo: scroll.contentLayoutGuide.leadingAnchor),
            content.trailingAnchor.constraint(equalTo: scroll.contentLayoutGuide.trailingAnchor),
            content.widthAnchor.constraint(equalTo: scroll.frameLayoutGuide.widthAnchor),
            stack.topAnchor.constraint(equalTo: content.topAnchor, constant: 16),
            stack.bottomAnchor.constraint(equalTo: content.bottomAnchor, constant: -16),
            stack.leadingAnchor.constraint(equalTo: content.readableContentGuide.leadingAnchor),
            stack.trailingAnchor.constraint(equalTo: content.readableContentGuide.trailingAnchor),
        ])

        let dismiss = UITapGestureRecognizer(target: view, action: #selector(UIView.endEditing(_:)))
        dismiss.cancelsTouchesInView = false
        view.addGestureRecognizer(dismiss)
    }

    private func label(_ font: UIFont, color: UIColor) -> UILabel {
        let label = UILabel.themed()
        label.font = font
        label.textColor = color
        label.adjustsFontForContentSizeCategory = true
        label.numberOfLines = 0
        return label
    }

    private func button(_ title: String, _ symbol: String, _ id: String, enabled: Bool, _ go: @escaping () -> Void) -> UIButton {
        var configuration = UIButton.Configuration.themedFilled()
        configuration.title = title
        configuration.image = UIImage(systemName: symbol)
        configuration.imagePadding = 8
        configuration.buttonSize = .large
        configuration.titleLineBreakMode = .byWordWrapping
        let button = UIButton(configuration: configuration, primaryAction: UIAction { _ in go() })
        button.isEnabled = enabled
        button.accessibilityIdentifier = id
        return button
    }

    private func show(_ message: String?) {
        problem.text = message
        problem.isHidden = message == nil
        if let message { UIAccessibility.post(notification: .announcement, argument: message) }
    }

    private func submit(_ event: PrReviewEvent) {
        let body = note.text.trimmingCharacters(in: .whitespacesAndNewlines)
        if event == .requestChanges, body.isEmpty {
            show("Requesting changes needs a note saying what to change.")
            return
        }
        if event == .comment, body.isEmpty, detail.pending.isEmpty {
            show("A comment review needs a note or pending comments.")
            return
        }
        show(nil)
        let title: String
        switch event {
        case .approve: title = "Approve?"
        case .requestChanges: title = "Request changes?"
        case .comment: title = "Submit comments?"
        }
        confirmGithubWrite(host: host, repo: detail.summary.repo, number: detail.summary.number, headSha: detail.summary.headSha,
                           write: .submitReview(event: event, body: body), confirmTitle: title, action: "Submit") { [weak self] _ in
            self?.navigationController?.popViewController(animated: true)
        }
    }
}
