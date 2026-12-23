import UIKit

/// Sends a message to the session's agent, the way the composer does.
typealias PrAsk = (String, @escaping (Error?) -> Void) -> Void

/// Merging, the stack, the lifecycle of a pull request, and its comments and reviews.
extension PullRequestDetailController {
    /// The rows for what usually comes next; the rest is in the menu.
    func manageRows(_ found: PullRequestDetail) -> [AccountsFormRow] {
        let actions = found.actions
        let status = found.summary.status
        var rows: [AccountsFormRow] = []
        if status == .draft, actions.canEdit {
            rows.append(AccountsFormRow(title: "Mark ready for review", identifier: "prMarkReady", kind: .action) { [weak self] in
                self?.write(.markReady, title: "Mark ready for review?", action: "Mark Ready")
            })
        }
        if status == .open || status == .draft {
            var state = actions.mergeBlocked ?? ""
            if actions.autoMerge != nil { state = ["Auto-merge is on", state].filter { !$0.isEmpty }.joined(separator: " · ") }
            if actions.inQueue { state = "In the merge queue" }
            rows.append(AccountsFormRow(title: "Merge…", value: state, identifier: "prMerge", kind: .disclosure) { [weak self] in
                guard let self else { return }
                navigationController?.pushViewController(PullRequestMergeForm(host: host, detail: found), animated: true)
            })
        }
        return rows
    }

    func updateMenu(_ found: PullRequestDetail, canManage: Bool) {
        guard canManage else {
            navigationItem.rightBarButtonItem = nil
            return
        }
        let actions = found.actions
        var items: [UIMenuElement] = []
        if actions.canEdit {
            items.append(UIAction(title: "Edit title and description", image: UIImage(systemName: "pencil")) { [weak self] _ in
                self?.edit(found)
            })
            if found.summary.status == .open {
                items.append(UIAction(title: "Convert to draft", image: UIImage(systemName: "circle.dashed")) { [weak self] _ in
                    self?.write(.convertToDraft, title: "Convert to draft?", action: "Convert")
                })
            }
        }
        if actions.canClose {
            items.append(UIAction(title: "Close pull request", image: UIImage(systemName: "xmark.circle")) { [weak self] _ in
                self?.write(.close, title: "Close pull request?", action: "Close")
            })
        }
        if actions.canReopen {
            items.append(UIAction(title: "Reopen pull request", image: UIImage(systemName: "arrow.triangle.pull")) { [weak self] _ in
                self?.write(.reopen, title: "Reopen pull request?", action: "Reopen")
            })
        }
        if actions.canUpdateBranch {
            items.append(UIAction(title: "Update branch", image: UIImage(systemName: "arrow.clockwise")) { [weak self] _ in
                self?.write(.updateBranch, title: "Update branch?", action: "Update")
            })
        }
        if actions.canDeleteBranch {
            items.append(UIAction(title: "Delete branch", image: UIImage(systemName: "trash"), attributes: .destructive) { [weak self] _ in
                self?.write(.deleteBranch, title: "Delete \(found.summary.headRef)?", action: "Delete", destructive: true)
            })
        }
        guard !items.isEmpty else {
            navigationItem.rightBarButtonItem = nil
            return
        }
        let more = UIBarButtonItem(image: UIImage(systemName: "ellipsis"), menu: UIMenu(children: items))
        more.accessibilityLabel = "More actions"
        more.accessibilityIdentifier = "prMore"
        navigationItem.rightBarButtonItem = more
    }

    private func edit(_ found: PullRequestDetail) {
        let form = PullRequestTextForm(host: host, title: "Edit #\(found.summary.number)", heading: found.summary.title,
                                       bodyLabel: "Description", text: found.body, action: "Save") { form, title, body in
            form.submit(.edit(title: title, body: body), detail: found, headSha: nil, title: "Save changes?", action: "Save")
        }
        navigationController?.pushViewController(form, animated: true)
    }

    /// Bottom first, as it merges.
    func stackSection(_ found: PullRequestDetail, _ stack: PrStack, decorations: inout [String: PrDecor]) -> AccountsFormSection? {
        guard !stack.members.isEmpty else { return nil }
        var rows = stack.members.map { member -> AccountsFormRow in
            let row = member.row
            let id = "prStack-\(row.number)"
            let current = row.number == found.summary.number
            var lines = [[prStatusPart(row.status), prChecksPart(row.checks)]]
            if current { lines.append([PrPart("This pull request", symbol: "location.fill", color: .tintColor)]) }
            decorations[id] = PrDecor(lines: lines)
            return AccountsFormRow(title: "#\(row.number) \(row.title)", value: prPlain(lines), identifier: id,
                                   kind: current ? .info : .disclosure, select: current ? nil : { [weak self] in
                self?.open(repo: row.repo, number: row.number)
            })
        }
        let live = stack.members.map(\.row).filter { $0.status == .open || $0.status == .draft }
        if !live.isEmpty {
            rows.append(AccountsFormRow(title: "Merge stack…", value: stack.mergeBlocked ?? "", identifier: "prMergeStack",
                                        kind: stack.mergeBlocked == nil ? .action : .info,
                                        select: stack.mergeBlocked == nil ? { [weak self] in self?.mergeStack(stack, live) } : nil))
        }
        if let prompt = stack.rebasePrompt, ask != nil {
            rows.append(AccountsFormRow(title: "Rebase stack…", identifier: "prRebaseStack", kind: .action) { [weak self] in
                self?.rebaseStack(prompt)
            })
        }
        return AccountsFormSection(title: "Stack on \(stack.base)", rows: rows)
    }

    private func mergeStack(_ stack: PrStack, _ live: [PullRequestRow]) {
        let steps = live.map { PrStackStep(number: $0.number, headSha: $0.headSha) }
        let merge = { [weak self] (method: PrMergeMethod) -> Void in
            self?.write(.mergeStack(method: method, base: stack.base, steps: steps), title: "Merge stack?", action: "Merge Stack")
        }
        guard stack.methods.count > 1 else {
            if let method = stack.methods.first { merge(method) }
            return
        }
        let alert = UIAlertController(title: "Merge stack",
                                      message: live.map { "#\($0.number) \($0.title)" }.joined(separator: "\n"),
                                      preferredStyle: .alert)
        alert.view.accessibilityIdentifier = "prStackMethods"
        for method in stack.methods {
            let action = UIAlertAction(title: prMethodName(method), style: .default) { _ in merge(method) }
            alert.addAction(action)
            if method == stack.defaultMethod { alert.preferredAction = action }
        }
        alert.addAction(UIAlertAction(title: "Cancel", style: .cancel))
        present(alert, animated: true)
    }

    private func rebaseStack(_ prompt: String) {
        let alert = UIAlertController(title: "Ask the agent to rebase?", message: prompt, preferredStyle: .alert)
        alert.view.accessibilityIdentifier = "prRebaseConfirm"
        alert.addAction(UIAlertAction(title: "Cancel", style: .cancel))
        alert.addAction(UIAlertAction(title: "Send to Agent", style: .default) { [weak self] _ in
            self?.ask?(prompt) { [weak self] error in
                guard let self else { return }
                if let error { presentFailure(error, title: "Send failed") }
                else { navigationController?.dismiss(animated: true) }
            }
        })
        present(alert, animated: true)
    }

    private func actionAlert(_ title: String, identifier: String, _ actions: [UIAlertAction]) {
        let alert = UIAlertController(title: title, message: nil, preferredStyle: .alert)
        alert.view.accessibilityIdentifier = identifier
        actions.forEach(alert.addAction)
        alert.addAction(UIAlertAction(title: "Cancel", style: .cancel))
        present(alert, animated: true)
    }

    /// What tapping a conversation comment offers; nil when the viewer may do nothing with it.
    func commentSelect(_ found: PullRequestDetail, _ comment: PrCommentRow) -> (() -> Void)? {
        guard let id = comment.databaseId, comment.editable || comment.deletable else { return nil }
        return { [weak self] in
            var actions: [UIAlertAction] = []
            if comment.editable {
                actions.append(UIAlertAction(title: "Edit", style: .default) { _ in
                    self?.editText(found, comment.body) { .editComment(id: id, body: $0) }
                })
            }
            if comment.deletable {
                actions.append(UIAlertAction(title: "Delete", style: .destructive) { _ in
                    self?.write(.deleteComment(id: id), title: "Delete comment?", action: "Delete", destructive: true)
                })
            }
            self?.actionAlert("Comment", identifier: "prCommentActions", actions)
        }
    }

    func pendingActions(_ found: PullRequestDetail, _ comment: PrPendingComment) {
        let id = comment.id
        actionAlert("Pending comment", identifier: "prCommentActions", [
            UIAlertAction(title: "Edit", style: .default) { [weak self] _ in
                self?.editText(found, comment.body) { .editPendingComment(id: id, body: $0) }
            },
            UIAlertAction(title: "Delete", style: .destructive) { [weak self] _ in
                self?.write(.deletePendingComment(id: id), title: "Delete comment?", action: "Delete", destructive: true)
            },
        ])
    }

    private func editText(_ found: PullRequestDetail, _ body: String, _ write: @escaping (String) -> GithubWrite) {
        let form = PullRequestTextForm(host: host, title: "Edit comment", bodyLabel: "Comment", text: body,
                                       action: "Save") { form, _, text in
            form.submit(write(text), detail: found, headSha: nil, title: "Save comment?", action: "Save")
        }
        navigationController?.pushViewController(form, animated: true)
    }

    func dismissReview(_ found: PullRequestDetail, _ review: PrReviewRow) {
        guard let id = review.id else { return }
        let form = PullRequestTextForm(host: host, title: "Dismiss \(review.author)’s review", bodyLabel: "Why it is dismissed",
                                       text: "", action: "Dismiss review") { form, _, message in
            form.submit(.dismissReview(review: id, message: message), detail: found, headSha: nil,
                        title: "Dismiss review?", action: "Dismiss")
        }
        navigationController?.pushViewController(form, animated: true)
    }
}
