import UIKit

/// A GitHub write goes out in two calls: the host first says what it would do, and only the person's agreement
/// sends the second, with `confirm` set. A refusal, such as a pull request that has new commits, is shown as the
/// host worded it.
extension UIViewController {
    /// Previews `write`, asks `confirmTitle` with the host's sentence, then performs it. `finished` runs on the
    /// main queue with the host's reply after a confirmed write, and not at all when the person cancels.
    func confirmGithubWrite(host: SettingsHost, repo: String, number: UInt64, headSha: String?, write: GithubWrite,
                            confirmTitle: String, action: String, destructive: Bool = false,
                            finished: @escaping (GithubWriteResult) -> Void) {
        host.load({ try $0.githubWrite(repo: repo, number: number, headSha: headSha, write: write, confirm: false) }) { [weak self] preview in
            guard let self else { return }
            switch preview {
            case .failure(let error): showGithubFailure(error)
            case .success(let said):
                let alert = UIAlertController(title: confirmTitle, message: said.summary, preferredStyle: .alert)
                alert.view.accessibilityIdentifier = "githubConfirm"
                alert.addAction(UIAlertAction(title: "Cancel", style: .cancel))
                alert.addAction(UIAlertAction(title: action, style: destructive ? .destructive : .default) { [weak self] _ in
                    host.load({ try $0.githubWrite(repo: repo, number: number, headSha: headSha, write: write, confirm: true) }) { [weak self] sent in
                        switch sent {
                        case .success(let result) where result.partial:
                            self?.showGithubPartial(result.summary) { finished(result) }
                        case .success(let result): finished(result)
                        case .failure(let error): self?.showGithubFailure(error)
                        }
                    }
                })
                present(alert, animated: true)
            }
        }
    }

    private func showGithubPartial(_ summary: String, then: @escaping () -> Void) {
        let alert = UIAlertController(title: "Partly done", message: summary, preferredStyle: .alert)
        alert.view.accessibilityIdentifier = "githubPartial"
        alert.addAction(UIAlertAction(title: "OK", style: .default) { _ in then() })
        present(alert, animated: true)
    }

    func showGithubFailure(_ error: Error, title: String = "GitHub") {
        let alert = UIAlertController(title: title, message: accountsMessage(error), preferredStyle: .alert)
        alert.view.accessibilityIdentifier = "githubFailure"
        alert.addAction(UIAlertAction(title: "OK", style: .default))
        present(alert, animated: true)
    }
}
