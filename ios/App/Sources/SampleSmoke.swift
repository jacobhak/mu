#if DEBUG && targetEnvironment(simulator)
import UIKit

/// Enter through the same button as a tester, with no SSH parameters or smoke host.
enum SampleSmoke {
    static func run(from root: ConnectViewController, stage: String) {
        guard let nav = root.navigationController, let explore = root.view.findButton("sampleWorkspace"),
              AppModel.shared.client == nil else {
            SmokeConfig.fail("sample entry unavailable or device key loaded on launch")
            return
        }
        explore.sendActions(for: .touchUpInside)
        var selected: String?
        var submitted = false
        var sent = false
        var reviewing = false
        var expanded = false
        let prompt = "What tests should I run?"
        let deadline = Date().addingTimeInterval(30)
        Timer.scheduledTimer(withTimeInterval: 0.1, repeats: true) { timer in
            func finish(_ message: String) {
                timer.invalidate()
                SmokeConfig.ok("sample: \(message)")
            }
            guard Date() < deadline else {
                timer.invalidate()
                SmokeConfig.fail("sample \(stage) stalled at \(selected ?? "entry"); submitted=\(submitted) sent=\(sent)")
                return
            }
            guard nav.transitionCoordinator == nil else { return }
            let tablet = nav.topViewController as? TabletWorkspace
            if selected == nil, let list = tablet?.agents ?? nav.topViewController as? AgentsViewController {
                guard AppModel.shared.isDemo, list.smokeListed.count >= 2,
                      list.smokeFooter?.contains("Simulated") == true else { return }
                if stage == "list" { finish("offline agents and guidance"); return }
                let id = stage == "refresh" ? "release-docs" : "notes-sync"
                guard list.smokeListed.contains(id) else { return }
                selected = id
                list.smokeSelect(id: id)
                return
            }
            guard let workspace = tablet?.detail ?? nav.viewControllers.compactMap({ $0 as? WorkspaceViewController }).last, let selected,
                  let pane = workspace.smokePane(selected), let snap = pane.smokeSnapshot,
                  snap.ready, !snap.rows.isEmpty else { return }
            if stage == "refresh" {
                if !submitted {
                    if let problem = diffFenceFailure() ?? pane.smokeRefresh() {
                        timer.invalidate()
                        SmokeConfig.fail(problem)
                        return
                    }
                    pane.smokeAttachImage()
                    submitted = true
                } else if let kept = pane.smokeImageRefresh() {
                    guard kept else {
                        timer.invalidate()
                        SmokeConfig.fail("new message restarted a visible attachment")
                        return
                    }
                    if let tablet {
                        pane.smokeCompose("keep through resize")
                        let original = tablet.view.bounds
                        tablet.view.bounds.size.width = 480
                        tablet.view.layoutIfNeeded()
                        let stacked = tablet.agents.navigationController?.topViewController === workspace.parent
                        tablet.view.bounds = original
                        tablet.view.layoutIfNeeded()
                        guard stacked, tablet.agents.navigationController?.topViewController === tablet.agents,
                              pane.view.window != nil, pane.smokeInput == "keep through resize" else {
                            timer.invalidate()
                            SmokeConfig.fail("window resize lost the conversation or its draft")
                            return
                        }
                    }
                    finish("live updates keep job cells and loaded attachments")
                }
                return
            }
            if reviewing {
                guard pane.navigationController?.transitionCoordinator == nil,
                      let table = nav.view.smokeFind("inspectionReview") as? UITableView else { return }
                if !expanded {
                    guard let file = table.findButton("reviewFile.Sources/Sync/ConflictResolver.swift") else { return }
                    expanded = true
                    file.sendActions(for: .touchUpInside)
                } else if table.visibleCells.contains(where: { $0.accessibilityLabel?.contains("LastWriterWins") == true }) {
                    finish("choice visible in expanded Swift diff")
                }
                return
            }
            if !submitted {
                let surface = pane.presentedViewController?.view ?? pane.view
                guard let choice = surface?.findButton("option-0-0"), let submit = surface?.findButton("submitRequest") else { return }
                if stage == "ask" { finish("decision in \(selected)"); return }
                choice.sendActions(for: .touchUpInside)
                guard submit.isEnabled else { timer.invalidate(); SmokeConfig.fail("choice did not enable Submit"); return }
                submitted = true
                submit.sendActions(for: .touchUpInside)
                return
            }
            guard snap.request == nil, snap.control else { return }
            if !sent {
                guard !snap.running else { return }
                if stage == "diff" {
                    reviewing = true
                    guard let review = pane.navigationItem.rightBarButtonItem?.customView?.findButton("review"), review.isEnabled else {
                        timer.invalidate()
                        SmokeConfig.fail("Review is not offered")
                        return
                    }
                    review.sendActions(for: .touchUpInside)
                    return
                }
                pane.smokeCompose(prompt)
                pane.view.findButton("send")?.sendActions(for: .touchUpInside)
                sent = true
                return
            }
            guard snap.approval != nil, let index = snap.rows.lastIndex(where: { $0.role == "user" && $0.text.contains(prompt) }),
                  snap.rows.dropFirst(index + 1).contains(where: { $0.role == "assistant" }) else { return }
            finish("choice submitted and follow-up answered")
        }
    }

    private static func diffFenceFailure() -> String? {
        let source = """
        ```diff
        @@ -5 +5 @@
        --- fake-old.txt
        +++ fake-new.txt
        ```
        ```patch
        --- a/config.txt
        +++ b/config.txt
        @@ -7,2 +7,2 @@ settings
         current
        --- old setting
        +++ new setting
        --- a/next.txt
        +++ b/next.txt
        @@ -0,0 +1 @@
        +next setting
        ```
        """
        guard case .text(let text)? = Markdown.parts(source).first else { return "missing rendered diff fences" }
        guard text.string.hasPrefix("diff\n"), text.string.contains("\npatch · config.txt\n") else {
            return "unexpected diff fence labels: \(text.string)"
        }
        let expected: [(String, UIColor)] = [
            ("--- fake-old.txt", .themeRed), ("+++ fake-new.txt", .themeGreen),
            ("--- old setting", .themeRed), ("+++ new setting", .themeGreen),
            ("--- a/next.txt", .themeSecondaryLabel), ("+++ b/next.txt", .themeSecondaryLabel),
        ]
        for (line, color) in expected {
            let range = (text.string as NSString).range(of: line)
            guard range.location != NSNotFound,
                  text.attribute(.foregroundColor, at: range.location, effectiveRange: nil) as? UIColor == color else {
                return "unexpected diff fence color for \(line)"
            }
        }
        return nil
    }
}
#endif
