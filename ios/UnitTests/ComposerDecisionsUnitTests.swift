import UIKit
import XCTest
@testable import MuSpike

@MainActor
final class ComposerDecisionsUnitTests: SampleUnitTestCase {
    func testBusyComposerKeepsSelectorsBelowDraft() throws {
        let (_, pane) = try openSampleAgent("notes-sync")
        XCTAssertTrue(waitUntil(timeout: 10) { self.findBarButtonItem(id: "minimizeQuestion") != nil })
        triggerBarButton(id: "minimizeQuestion")
        XCTAssertTrue(waitUntil(timeout: 5) { self.findView(id: "input", in: pane.view) != nil })

        pane.smokeCompose("Keep both copies, then tell the person which edit was made on which device")
        window.layoutIfNeeded()
        pump(0.05)

        let input = try XCTUnwrap(findView(id: "input", in: pane.view))
        let transcript = try XCTUnwrap(findView(id: "transcript", in: pane.view))
        let attach = try XCTUnwrap(findButton(id: "attach", in: pane.view))
        let send = try XCTUnwrap(findButton(id: "send", in: pane.view))
        let stop = try XCTUnwrap(findButton(id: "interrupt", in: pane.view))
        XCTAssertTrue(isVisibleAndEnabled(attach) && isVisibleAndEnabled(send) && isVisibleAndEnabled(stop))
        let sendFrame = frameInWindow(send)
        XCTAssertEqual(sendFrame.width, sendFrame.height, accuracy: 1, "Send is not round: \(sendFrame)")
        XCTAssertGreaterThanOrEqual(frameInWindow(stop).minY, frameInWindow(input).maxY - 1, "Stop crowds the draft")
        XCTAssertGreaterThan(frameInWindow(input).width, frameInWindow(transcript).width * 0.6, "controls crowd the draft: \(frameInWindow(input))")
        for id in ["queueAfterTurn", "mode"] {
            XCTAssertNil(findButton(id: id, in: pane.view), "\(id) is still outside the menu")
        }
        let model = try XCTUnwrap(findButton(id: "model", in: pane.view))
        let thinking = try XCTUnwrap(findButton(id: "thinking", in: pane.view))
        XCTAssertTrue(isVisibleAndEnabled(model) && isVisibleAndEnabled(thinking))
        let review = try XCTUnwrap(pane.navigationItem.rightBarButtonItem?.customView?.findButton("review"))
        XCTAssertTrue(isVisibleAndEnabled(review))

        XCTAssertNotNil(attach.menu, "Attach button has no menu")
        let titles = pane.smokeComposerMenu().flatMap(flattenMenuTitles)
        XCTAssertTrue(titles.contains { $0.hasPrefix("Queue after this turn") }, "Attach menu missing Queue after this turn: \(titles)")
    }

    func testDraftLaunchStartsCleanlyWithoutRedundantControls() throws {
        _ = try openSampleWorkspace()
        XCTAssertTrue(waitUntil(timeout: 10) { self.findBarButtonItem(id: "newAgent") != nil })
        triggerBarButton(id: "newAgent")
        XCTAssertTrue(waitUntil(timeout: 10) { self.findView(id: "draftDirectory") != nil })
        XCTAssertNil(findView(id: "draftModel"))
        XCTAssertNil(findView(id: "draftThinking"))
        XCTAssertNil(findView(id: "draftPermissions"))
        XCTAssertTrue(waitUntil(timeout: 5) { self.findBarButtonItem(id: "startAgent") != nil })
        triggerBarButton(id: "startAgent")
        XCTAssertTrue(waitUntil(timeout: 15) {
            self.findControl(id: "model") != nil && self.findControl(id: "thinking") != nil
        }, "Started draft agent did not show model and thinking controls")
    }

    func testMultiQuestionSheetStepsThroughQuestionsAndSkips() throws {
        let (_, pane) = try openSampleAgent("release-docs")
        XCTAssertTrue(waitUntil(timeout: 10) { self.findView(id: "input", in: pane.view) != nil })
        pane.smokeCompose("release questions")
        window.layoutIfNeeded()
        pump(0.05)
        let send = try XCTUnwrap(findControl(id: "send", in: pane.view))
        tap(send)

        XCTAssertTrue(waitUntil(timeout: 15) { self.findControl(id: "questionStep-0") != nil }, "multi-question sheet did not open")
        let opt00 = try XCTUnwrap(findControl(id: "option-0-0"))
        XCTAssertTrue(isVisibleAndEnabled(opt00))
        let prev0 = try XCTUnwrap(findControl(id: "prevQuestion"))
        XCTAssertFalse(prev0.isEnabled)
        let next0 = try XCTUnwrap(findControl(id: "nextQuestion"))
        XCTAssertTrue(isVisibleAndEnabled(next0))
        XCTAssertNil(findControl(id: "submitRequest"))

        tap(opt00)
        tap(next0)

        XCTAssertTrue(waitUntil(timeout: 5) { self.findControl(id: "option-1-0") != nil })
        XCTAssertTrue(try XCTUnwrap(findControl(id: "prevQuestion")).isEnabled)
        tap(try XCTUnwrap(findControl(id: "option-1-0")))
        tap(try XCTUnwrap(findControl(id: "option-1-2")))

        tap(try XCTUnwrap(findControl(id: "nextQuestion")))
        XCTAssertTrue(waitUntil(timeout: 5) { self.findControl(id: "submitRequest") != nil })
        let submit = try XCTUnwrap(findControl(id: "submitRequest"))
        XCTAssertFalse(submit.isEnabled, "Submit enabled before final skippable question is answered or skipped")
        let skip = try XCTUnwrap(findControl(id: "skipQuestion"))
        XCTAssertTrue(isVisibleAndEnabled(skip))

        tap(skip)
        XCTAssertTrue(waitUntil(timeout: 5) { self.findControl(id: "submitRequest")?.isEnabled == true }, "Skip did not mark final skippable question complete")

        tap(try XCTUnwrap(findControl(id: "submitRequest")))
        XCTAssertTrue(waitUntil(timeout: 10) { self.findControl(id: "submitRequest") == nil })
        let expected = "Release checklist recorded: Stable; Unit tests + Docs build; skipped."
        XCTAssertTrue(waitUntil(timeout: 10) {
            self.findTextView(containing: expected, in: pane.view) != nil
                || self.findLabel(containing: expected, in: pane.view) != nil
        }, "Multi-question answer summary did not appear")
    }

    func testContextLimitGoesToTheAgentAndBareContextStaysNative() throws {
        XCTAssertEqual(SessionNativeAlias(line: "/context"), .context)
        XCTAssertEqual(SessionNativeAlias(line: "/context trust /tmp"), .context)
        XCTAssertNil(SessionNativeAlias(line: "/context limit max"))
        XCTAssertNil(SessionNativeAlias(line: "/context  limit reset"))

        let (_, pane) = try openSampleAgent("release-docs")
        let send = try XCTUnwrap(findButton(id: "send", in: pane.view))
        for (command, notice) in [
            ("/context limit max", "Context limit for demo/mini: max"),
            ("/context limit reset", "Context limit for demo/mini: reset"),
        ] {
            pane.smokeCompose(command)
            XCTAssertTrue(waitUntil(timeout: 10) { self.isVisibleAndEnabled(send) }, "Send button did not become enabled")
            tap(send)
            XCTAssertTrue(waitUntil(timeout: 10) {
                self.findTextView(containing: notice, in: pane.view) != nil
                    || self.findLabel(containing: notice, in: pane.view) != nil
            }, "\(command) did not reach the agent")
            XCTAssertNil(topPresentedViewController, "\(command) opened the context sheet")
        }
    }

    private func flattenMenuTitles(_ element: UIMenuElement) -> [String] {
        if let menu = element as? UIMenu {
            return menu.children.flatMap(flattenMenuTitles)
        }
        return [element.title]
    }
}
