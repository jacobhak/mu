import XCTest

/// A command on a pty runs in the sample host's installer: its prompt, echo, resize report and exit are real wire
/// traffic, and the terminal screen sends keys through the same session.
final class TerminalUITests: XCTestCase {
    private var app: XCUIApplication!

    override func setUp() {
        continueAfterFailure = false
        app = XCUIApplication()
        app.launch()
    }

    override func tearDown() {
        XCUIDevice.shared.orientation = .portrait
    }

    func testTypedAndAccessoryKeysReachTheCommandAndItFinishes() throws {
        try startInstaller()
        let open = app.buttons["terminalOpen"]
        XCTAssertEqual(open.label, "Terminal needs input")
        shot("terminal-1-needs-input")
        open.tap()

        let screen = app.textViews["terminalView"]
        XCTAssertTrue(screen.waitForExistence(timeout: 10))
        waitFor(screen, contains: "[y/N]")
        waitFor(screen, contains: "[terminal is")
        XCTAssertTrue(app.buttons["terminalKeyEsc"].isHittable)
        shot("terminal-2-prompt")

        app.typeText("ye")
        waitFor(screen, contains: "[y/N] ye")
        // Each key echoes a token of its own; a resize may redraw the prompt line between them.
        app.buttons["terminalKeyUp"].tap()
        waitFor(screen, contains: "^[[A")
        app.buttons["terminalKeyEsc"].tap()
        waitFor(screen, occurrences: 2, of: "^[")
        app.buttons["terminalKeyTab"].tap()
        waitFor(screen, contains: "^I")
        // A sticky modifier is a toggle to VoiceOver, so it is not found among the buttons.
        app.descendants(matching: .any)["terminalKeyCtrl"].tap()
        app.typeText("x")
        waitFor(screen, contains: "^X")
        shot("terminal-3-keys")

        let size = app.staticTexts["terminalSize"]
        let before = size.label
        XCUIDevice.shared.orientation = .landscapeLeft
        let resized = NSPredicate { _, _ in size.label != before }
        let rotated = XCTWaiter.wait(for: [XCTNSPredicateExpectation(predicate: resized, object: nil)], timeout: 15)
        let seen = ((screen.value as? String) ?? "").replacingOccurrences(of: "\n", with: " | ")
        XCTAssertEqual(rotated, .completed, "size stayed \(before), now \(size.label), screen: \(seen)")
        waitFor(screen, contains: "[terminal is")
        shot("terminal-4-landscape")
        XCUIDevice.shared.orientation = .portrait

        app.typeText(XCUIKeyboardKey.delete.rawValue)
        app.typeText("\n")
        let status = app.staticTexts["terminalStatus"]
        waitFor(status, label: "The command finished")
        XCTAssertEqual(app.buttons["terminalClose"].label, "Done")
        XCTAssertFalse(app.buttons["terminalKeyEsc"].isEnabled)
        shot("terminal-5-finished")
        app.buttons["terminalClose"].tap()
        XCTAssertTrue(screen.waitForNonExistence(timeout: 10))
        XCTAssertTrue(app.buttons["terminalOpen"].waitForNonExistence(timeout: 10))
        let finished = NSPredicate(format: "label CONTAINS 'The installer finished' OR value CONTAINS 'The installer finished'")
        let done = app.descendants(matching: .any).matching(finished).firstMatch
        XCTAssertTrue(done.waitForExistence(timeout: 15))
        shot("terminal-6-conversation")
    }

    func testControlCEndsTheCommandAndClosingAsksFirst() throws {
        try startInstaller()
        app.buttons["terminalOpen"].tap()
        let screen = app.textViews["terminalView"]
        waitFor(screen, contains: "[y/N]")

        app.buttons["terminalKeyInterrupt"].tap()
        waitFor(app.staticTexts["terminalStatus"], label: "The command finished")
        waitFor(screen, contains: "^C")
        app.buttons["terminalClose"].tap()
        XCTAssertTrue(screen.waitForNonExistence(timeout: 10))

        send("run the installer again")
        let open = app.buttons["terminalOpen"]
        XCTAssertTrue(open.waitForExistence(timeout: 20))
        open.tap()
        waitFor(screen, contains: "[y/N]")
        app.buttons["terminalClose"].tap()
        let alert = app.alerts["Stop this command?"]
        XCTAssertTrue(alert.waitForExistence(timeout: 5))
        shot("terminal-7-confirm")
        alert.buttons["Keep Running"].tap()
        XCTAssertTrue(alert.waitForNonExistence(timeout: 5))
        XCTAssertTrue(app.buttons["terminalKeyEsc"].isEnabled)
        app.buttons["terminalClose"].tap()
        XCTAssertTrue(alert.waitForExistence(timeout: 5))
        alert.buttons["Stop Command"].tap()
        waitFor(app.staticTexts["terminalStatus"], label: "The command was closed")
        app.buttons["terminalClose"].tap()
        XCTAssertTrue(screen.waitForNonExistence(timeout: 10))
    }

    func testHidingKeepsTheCommandRunningAndTheBannerReopensIt() throws {
        try startInstaller()
        app.buttons["terminalOpen"].tap()
        let screen = app.textViews["terminalView"]
        waitFor(screen, contains: "[y/N]")
        app.typeText("n")
        waitFor(screen, contains: "[y/N] n")
        app.buttons["terminalHide"].tap()
        XCTAssertTrue(screen.waitForNonExistence(timeout: 10))
        let open = app.buttons["terminalOpen"]
        XCTAssertEqual(open.label, "Terminal needs input")
        open.tap()
        waitFor(app.textViews["terminalView"], contains: "[y/N] n")
        shot("terminal-8-reopened")
        app.buttons["terminalHide"].tap()
    }

    private func startInstaller() throws {
        let sample = app.buttons["sampleWorkspace"]
        XCTAssertTrue(sample.waitForExistence(timeout: 20))
        sample.tap()
        let row = app.cells["agent-release-docs"]
        XCTAssertTrue(row.waitForExistence(timeout: 20))
        row.tap()
        send("run the installer")
        XCTAssertTrue(app.buttons["terminalOpen"].waitForExistence(timeout: 20))
        let waiting = NSPredicate(format: "label == 'Terminal needs input'")
        XCTAssertEqual(XCTWaiter().wait(for: [XCTNSPredicateExpectation(predicate: waiting, object: app.buttons["terminalOpen"])],
                                        timeout: 15), .completed)
    }

    private func send(_ text: String) {
        let input = app.textViews["input"]
        XCTAssertTrue(input.waitForExistence(timeout: 20))
        input.tap()
        input.typeText(text)
        let send = app.buttons["send"]
        XCTAssertTrue(send.isEnabled)
        send.tap()
    }

    private func waitFor(_ element: XCUIElement, contains text: String, timeout: TimeInterval = 15) {
        let match = NSPredicate { _, _ in
            element.exists && ((element.value as? String) ?? element.label).contains(text)
        }
        let result = XCTWaiter.wait(for: [XCTNSPredicateExpectation(predicate: match, object: nil)], timeout: timeout)
        XCTAssertEqual(result, .completed, "\(text) not in \(element.value as? String ?? element.label)")
    }

    private func waitFor(_ element: XCUIElement, occurrences: Int, of text: String, timeout: TimeInterval = 15) {
        let match = NSPredicate { _, _ in
            element.exists && ((element.value as? String) ?? "").components(separatedBy: text).count - 1 >= occurrences
        }
        let result = XCTWaiter.wait(for: [XCTNSPredicateExpectation(predicate: match, object: nil)], timeout: timeout)
        XCTAssertEqual(result, .completed, "fewer than \(occurrences) of \(text) in \(element.value as? String ?? "")")
    }

    private func waitFor(_ element: XCUIElement, label: String, timeout: TimeInterval = 15) {
        let match = NSPredicate { _, _ in element.exists && element.label == label }
        let result = XCTWaiter.wait(for: [XCTNSPredicateExpectation(predicate: match, object: nil)], timeout: timeout)
        XCTAssertEqual(result, .completed, "\(label) != \(element.label)")
    }

    private func shot(_ name: String) {
        if ProcessInfo.processInfo.environment["MU_SKIP_SHOTS"] == "1" { return }
        let attachment = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
    }
}
