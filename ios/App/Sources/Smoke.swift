#if DEBUG
import Foundation
import UIKit

// Debug-only: `-MuSmoke <port> <pin>` drives a loopback SSH server and reports on stdout.
struct SmokeConfig {
    let port: UInt16
    let pin: String

    static func fromArguments() -> SmokeConfig? {
        let args = ProcessInfo.processInfo.arguments
        guard let i = args.firstIndex(of: "-MuSmoke"), i + 2 < args.count, let port = UInt16(args[i + 1]) else {
            return nil
        }
        let config = SmokeConfig(port: port, pin: args[i + 2])
        config.armTimeout()
        return config
    }

    private func armTimeout() {
        DispatchQueue.main.asyncAfter(deadline: .now() + 45) { Self.fail("timeout") }
    }

    static func checkIdentity() {
        do {
            let original = try AppModel.shared.publicKey()
            guard try AppModel().publicKey() == original else {
                fail("Keychain returned a different identity")
                return
            }
            ok("identity restored from Keychain")
        } catch {
            fail("Keychain: \(error)")
        }
    }

    private static var started = ProcessInfo.processInfo.systemUptime

    static func beginTiming() { started = ProcessInfo.processInfo.systemUptime }

    static func elapsed(_ phase: String) {
        let ms = Int((ProcessInfo.processInfo.systemUptime - started) * 1000)
        FileHandle.standardOutput.write(Data("MU_TIMING \(phase): \(ms) ms\n".utf8))
    }

    private static var done = false

    static func ok(_ detail: String) { report("OK", detail) }
    static func fail(_ detail: String) { report("FAIL", detail) }

    private static func report(_ verdict: String, _ detail: String) {
        guard !done else { return }
        done = true
        let line = "MU_SMOKE \(verdict) \(detail)\n"
        FileHandle.standardOutput.write(Data(line.utf8))
        fflush(stdout)
    }
}
#endif

#if DEBUG
extension UIView {
    func smokeFind(_ identifier: String) -> UIView? {
        if accessibilityIdentifier == identifier { return self }
        return subviews.lazy.compactMap { $0.smokeFind(identifier) }.first
    }
}

/// Two agents that echo their own name: typing into one pane must never reach the other agent or its composer.
final class SplitSmoke {
    private struct Step {
        let name: String
        let act: () -> Void
        let ready: () -> Bool
    }

    private static var running: SplitSmoke?
    private let workspace: WorkspaceViewController
    private var steps: [Step] = []
    private var index = 0
    private var entered = false
    private var timer: Timer?
    private var started = Date()
    private var usage: Result<UsageSummary, Error>?

    private let alpha = Agent(id: "echo-a", title: "Alpha", cwd: "/home/smoke/alpha")
    private let beta = Agent(id: "echo-b", title: "Beta", cwd: "/home/smoke/beta")

    static func run(_ workspace: WorkspaceViewController) {
        let smoke = SplitSmoke(workspace)
        running = smoke
        smoke.start()
    }

    private init(_ workspace: WorkspaceViewController) { self.workspace = workspace }

    private var a: SessionViewController? { workspace.smokePane("echo-a") }
    private var b: SessionViewController? { workspace.smokePane("echo-b") }

    private func heard(_ pane: SessionViewController?, _ text: String) -> Bool {
        pane?.smokeRows.contains { $0.text == text } == true
    }

    private func mentions(_ pane: SessionViewController?, _ word: String) -> Bool {
        pane?.smokeRows.contains { $0.text.contains(word) } == true
    }

    private func check(_ ok: Bool, _ what: String) {
        if !ok { SmokeConfig.fail(what) }
    }

    private func start() {
        let args = ProcessInfo.processInfo.arguments
        let wide = workspace.smokeSideBySide
        steps = [
            Step(name: "echo-a attached and echo-b seen waiting", act: {}, ready: { [self] in
                a?.smokeControlling == true && workspace.smokeBanner?.contains("Beta is waiting") == true
            }),
        ]
        if wide {
            steps += [
                Step(name: "open echo-b beside", act: { [self] in workspace.smokeCompare() }, ready: { [self] in
                    workspace.smokeLayout.ids == ["echo-a", "echo-b"] && workspace.smokeLayout.focused == 1
                        && a?.smokeControlling == true && b?.smokeControlling == true
                }),
                Step(name: "compose in both", act: { [self] in
                    a?.smokeCompose("alpha one")
                    b?.smokeCompose("beta unsent")
                }, ready: { [self] in a?.smokeInput == "alpha one" && b?.smokeInput == "beta unsent" }),
                Step(name: "send alpha", act: { [self] in a?.smokeSubmit() }, ready: { [self] in
                    heard(a, "echo-a heard alpha one")
                }),
                Step(name: "alpha stayed in its pane", act: { [self] in
                    check(!mentions(b, "alpha") && b?.smokeInput == "beta unsent", "alpha reached the other pane")
                    b?.smokeSubmit()
                }, ready: { [self] in heard(b, "echo-b heard beta unsent") }),
                Step(name: "beta stayed in its pane", act: { [self] in
                    check(!mentions(a, "beta"), "beta reached the other pane")
                    check(!mentions(b, "alpha"), "alpha reached the other pane")
                    check(a?.smokeInput == "" && b?.smokeInput == "", "a composer kept sent text")
                    a?.smokeCompose("alpha jobs")
                    a?.smokeSubmit()
                }, ready: { [self] in a?.model.latest?.jobDetails.map(\.name) == ["build"] }),
                Step(name: "jobs are the session's own", act: { [self] in
                    check(b?.model.latest?.jobDetails.isEmpty == true, "a job leaked into the other session")
                    b?.model.call({ try $0.usage() }) { [self] in usage = $0 }
                }, ready: { [self] in usage != nil }),
            ]
            let tab = args.contains("-MuJobs") ? 2 : args.contains("-MuUsage") ? 3 : 0
            steps.append(Step(name: "supervision details", act: { [self] in
                switch usage {
                case .success(let found): check(found.host == "smoke" && found.replies == 3, "usage \(found)")
                default: SmokeConfig.fail("usage failed: \(String(describing: usage))")
                }
                guard tab != 0 else { return }
                workspace.smokeFocus(tab == 2 ? "echo-a" : "echo-b")
                workspace.smokeInspect(tab: tab)
            }, ready: { [self] in
                switch tab {
                case 2: return (workspace.navigationController?.view.smokeFind("inspectionJobs") as? UITableView)?.numberOfRows(inSection: 0) == 1
                case 3:
                    let sheet = workspace.navigationController?.presentedViewController
                    return ((sheet?.view.smokeFind("inspectionUsage") as? UITableView)?.numberOfSections ?? 0) > 0
                default: return true
                }
            }))
        } else {
            steps += [
                Step(name: "unsent text and switch", act: { [self] in
                    a?.smokeCompose("alpha draft")
                    workspace.smokeTapBanner()
                }, ready: { [self] in workspace.smokeLayout.ids == ["echo-b"] && b?.smokeControlling == true }),
                Step(name: "send beta", act: { [self] in
                    b?.smokeCompose("beta one")
                    b?.smokeSubmit()
                }, ready: { [self] in heard(b, "echo-b heard beta one") }),
                Step(name: "switch back", act: { [self] in workspace.smokeOpen(alpha, beside: false) }, ready: { [self] in
                    workspace.smokeLayout.ids == ["echo-a"] && a?.smokeControlling == true
                }),
                Step(name: "draft kept and nothing crossed", act: { [self] in
                    check(a?.smokeInput == "alpha draft", "draft lost: \(a?.smokeInput ?? "nil")")
                    check(!mentions(a, "beta"), "beta reached alpha")
                }, ready: { true }),
            ]
        }
        if args.contains("-MuBanner") { steps = Array(steps.prefix(1)) }
        timer = Timer.scheduledTimer(withTimeInterval: 0.1, repeats: true) { [weak self] _ in self?.poll() }
    }

    private func poll() {
        guard index < steps.count else { return }
        let step = steps[index]
        if !entered {
            entered = true
            started = Date()
            step.act()
        }
        if step.ready() {
            index += 1
            entered = false
            if index == steps.count {
                timer?.invalidate()
                workspace.view.layoutIfNeeded()
                SmokeConfig.ok("split journey: \(steps.map(\.name).joined(separator: ", "))")
            }
        } else if Date().timeIntervalSince(started) > 20 {
            SmokeConfig.fail("split: stuck at \(step.name)")
        }
    }
}
#endif

#if DEBUG
/// A dropped SSH link and a command secret, against a scripted agent that keeps one process and one receipt ledger.
/// `keep-1`: two messages are enqueued without a receipt and the link drops; the app must keep its transcript and
/// draft, reconnect without taking control and resend exactly those two messages in order. `keep-2` (`-MuSecret`):
/// a masked secret field, one answer over the wire, and an unobstructed preview. `keep-3` (`-MuLegacy`): a host that
/// refuses a second controller shows the live conversation read-only with one restart explanation, no takeover
/// control, and nothing sent.
final class ResumeSmoke {
    private struct Step {
        let name: String
        let act: () -> Void
        let ready: () -> Bool
    }

    private static var running: ResumeSmoke?
    private static let secret = "synthetic-smoke-secret-0042"
    private let workspace: WorkspaceViewController
    private let agent: String
    private var steps: [Step] = []
    private var index = 0
    private var entered = false
    private var timer: Timer?
    private var started = Date()

    static func run(_ workspace: WorkspaceViewController, agent: String, secret: Bool, legacy: Bool = false) {
        let smoke = ResumeSmoke(workspace, agent: agent)
        running = smoke
        smoke.start(secret: secret, legacy: legacy)
    }

    private init(_ workspace: WorkspaceViewController, agent: String) {
        self.workspace = workspace
        self.agent = agent
    }

    private var pane: SessionViewController? { workspace.smokePane(agent) }

    private func userRows() -> [String] { pane?.smokeRows.filter { $0.role == "user" }.map(\.text) ?? [] }
    private func hasText(_ text: String) -> Bool { pane?.smokeRows.contains { $0.text.contains(text) } == true }

    private func check(_ ok: Bool, _ what: String) {
        if !ok { SmokeConfig.fail(what) }
    }

    private func start(secret: Bool, legacy: Bool) {
        steps = legacy ? legacySteps() : secret ? secretSteps() : resumeSteps()
        timer = Timer.scheduledTimer(withTimeInterval: 0.1, repeats: true) { [weak self] _ in self?.poll() }
    }

    private func resumeSteps() -> [Step] {
        [
            Step(name: "attached", act: {}, ready: { [self] in pane?.smokeControlling == true }),
            Step(name: "first is receipted", act: { [self] in
                pane?.smokeCompose("first")
                pane?.smokeSubmit()
            }, ready: { [self] in userRows() == ["first"] }),
            Step(name: "the transcript survives the dropped link", act: { [self] in
                SmokeConfig.beginTiming()
                pane?.smokeCompose("second")
                pane?.smokeSubmit()
                pane?.smokeCompose("third")
                pane?.smokeSubmit()
                pane?.smokeCompose("draft survives")
            }, ready: { [self] in
                guard let pane, let snapshot = pane.smokeSnapshot else { return false }
                // A fast reconnect can finish between two ticks of the smoke driver.
                if !snapshot.reconnecting { return pane.smokeControlling && hasText("Resent in order") }
                let shown = userRows()
                check(shown == ["first"], "transcript changed while reconnecting: \(shown)")
                check(!snapshot.ready && !snapshot.control, "still claiming control while disconnected")
                check(pane.smokeActivityVisible, "no progress while reconnecting")
                check(pane.smokeActivityName.hasPrefix("Reconnecting"), "missing reconnect status: \(pane.smokeActivityName)")
                return false
            }),
            Step(name: "each message exactly once, in order, nothing uncertain", act: { [self] in
                check(userRows() == ["first", "second", "third"], "unexpected user rows \(userRows())")
                check(pane?.smokeActivityVisible == false, "progress stayed active after delivery")
                check(!hasText("Delivery not confirmed"), "delivery was reported uncertain for the same process")
                check(pane?.smokeInput == "draft survives", "the draft was lost: \(pane?.smokeInput ?? "nil")")
            }, ready: { true }),
            Step(name: "background and return", act: { [self] in
                pane?.smokeBackground()
                SmokeConfig.beginTiming()
                pane?.smokeForeground()
                check(pane?.smokeActivityVisible == true, "no progress on foregrounding")
                check(pane?.smokeActivityName == "Reconnecting", "no reconnect status on foregrounding")
                check(pane?.smokeControlling == false, "stale control on foregrounding")
            }, ready: { [self] in
                pane?.smokeControlling == true && hasText("Back in the foreground")
            }),
            Step(name: "fresh snapshot and draft after resume", act: { [self] in
                check(userRows() == ["first", "second", "third"], "lost the conversation on resume")
                check(pane?.smokeInput == "draft survives", "lost the draft on resume")
            }, ready: { true }),
        ]
    }

    private func legacySteps() -> [Step] {
        [
            Step(name: "opened read-only with the live conversation", act: {}, ready: { [self] in
                pane?.smokeSnapshot?.ready == true && hasText("Answered at the desk")
            }),
            Step(name: "one restart explanation, no takeover", act: { [self] in
                let status = pane?.smokeStatusText ?? ""
                check(pane?.smokeSnapshot?.control == false, "an older host's second client claims control")
                check(status.contains("restart the agent to send"), "no restart explanation: \(status)")
                check(!status.localizedCaseInsensitiveContains("take") && !status.contains("read-only"), "labels: \(status)")
                check(workspace.view.window?.smokeFind("takeControl") == nil, "a takeover control is shown")
                check(pane?.smokeRows.filter { $0.role == "notice" }.isEmpty == true, "a second banner: \(String(describing: pane?.smokeRows))")
                pane?.smokeCompose("never delivered")
                pane?.smokeSubmit()
            }, ready: { [self] in pane?.smokeStatusText.contains("restart the agent to send") == true }),
            Step(name: "nothing was sent", act: { [self] in
                check(userRows() == ["typed at the desk"], "unexpected user rows \(userRows())")
            }, ready: { true }),
        ]
    }

    private func secretSteps() -> [Step] {
        let value = Self.secret
        return [
            Step(name: "secret requested and masked", act: {}, ready: { [self] in
                pane?.smokeSnapshot?.approval?.secret != nil && pane?.smokeSecretIsMasked == true
            }),
            Step(name: "masked field visible while editing", act: { [self] in
                pane?.smokeFocusSecret()
            }, ready: { [self] in
                guard let pane, pane.smokeKeyboardShown else { return false }
                check(pane.smokeRevealSecret(), "secret note or field clipped above the keyboard")
                return true
            }),
            Step(name: "secret sent over the wire", act: { [self] in
                check(pane?.smokeSnapshot?.approval?.secret?.env == "SMOKE_TOKEN", "secret request not shown")
                pane?.smokeEnterSecret(value)
                pane?.smokeAllow()
            }, ready: { [self] in hasText("Secret received") }),
            Step(name: "secret not kept anywhere", act: { [self] in
                check(pane?.smokeSecretText.isEmpty == true, "the secret field kept its text")
                check(pane?.smokeRows.contains { $0.text.contains(value) } == false, "the secret reached the transcript")
                check(!String(describing: pane?.smokeSnapshot as Any).contains(value), "the secret reached the snapshot")
            }, ready: { true }),
            Step(name: "session stays visible when inactive", act: { [self] in
                guard let view = pane?.view, let window = view.window else {
                    check(false, "session is not on screen")
                    return
                }
                NotificationCenter.default.post(name: UIScene.willDeactivateNotification, object: window.windowScene)
                let center = view.convert(CGPoint(x: view.bounds.midX, y: view.bounds.midY), to: window)
                check(window.hitTest(center, with: nil)?.isDescendant(of: view) == true, "session preview is covered")
            }, ready: { true }),
        ]
    }

    private func poll() {
        guard index < steps.count else { return }
        let step = steps[index]
        if !entered {
            entered = true
            started = Date()
            step.act()
        }
        if step.ready() {
            index += 1
            entered = false
            if index == steps.count {
                timer?.invalidate()
                SmokeConfig.ok("resilience journey: \(steps.map(\.name).joined(separator: ", "))")
            }
        } else if Date().timeIntervalSince(started) > 20 {
            SmokeConfig.fail("resilience: stuck at \(step.name)")
        }
    }
}
#endif
