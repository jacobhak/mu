import XCTest

final class SettingsDeviceUITests: XCTestCase {
    private lazy var app = XCUIApplication()
    private let suite = "mu.device.uitest.\(UUID().uuidString)"

    override func setUp() {
        continueAfterFailure = false
    }

    func testNotificationPreferencesPersistWithoutHidingDecisions() {
        launch(opening: "notes-sync")
        minimizeQuestion()
        let banner = app.buttons["waitingBanner"]
        XCTAssertTrue(banner.waitForExistence(timeout: 20), "Waiting alerts are on by default")
        openConversationSettings()
        openSetting("settingsNotifications", searching: "Notifications")

        let table = app.tables["deviceNotifications"]
        let changes = [("deviceWaitingAlerts", "0"), ("deviceFinishedAlerts", "1"),
                       ("deviceWaitingHaptics", "0"), ("deviceFinishedHaptics", "1")]
        for (id, next) in changes { toggle(id, to: next, in: table) }
        shot("device-notifications")
        closeSettings(page: "Notifications")
        XCTAssertTrue(banner.waitForNonExistence(timeout: 10), "Waiting alerts should disappear from the open conversation")

        app.terminate()
        launch(opening: "notes-sync")
        minimizeQuestion()
        XCTAssertFalse(banner.exists)
        app.buttons["showPending"].tap()
        let choice = app.buttons["option-0-0"]
        XCTAssertTrue(choice.waitForExistence(timeout: 20), "The sample's decision should still be there")
        choice.tap()
        let submit = app.buttons["submitRequest"]
        XCTAssertTrue(submit.wait(for: \.isEnabled, toEqual: true, timeout: 10), "The decision is still answerable")
        XCTAssertTrue(submit.isHittable)
        shot("device-notifications-decision-without-banner")
        submit.tap()
        let finished = app.buttons["finishedBanner"]
        XCTAssertTrue(finished.waitForExistence(timeout: 20), "Answering the decision should finish the sample turn")
        shot("device-notifications-finished-banner")
        finished.tap()
        XCTAssertTrue(finished.waitForNonExistence(timeout: 10))
        XCTAssertFalse(banner.exists)

        openConversationSettings()
        openSetting("settingsNotifications")
        for (id, next) in changes { expectValue(table.switches[id], next) }
    }

    func testTranscriptDefaultsUpdateAnOpenConversationAndSurviveRelaunch() {
        launch(opening: "notes-sync")
        showStartOfNotes()
        let table = app.tables["transcript"]
        let work = table.buttons.matching(NSPredicate(format: "identifier == 'groupHeader' AND label CONTAINS '1 of 4 failed'")).firstMatch
        let tool = table.buttons.matching(NSPredicate(format: "identifier == 'toolHeader' AND label CONTAINS 'swift test'")).firstMatch
        let thought = table.textViews.matching(NSPredicate(format: "value CONTAINS 'Weighing a resolver hook'")).firstMatch
        reveal(work, in: table)
        expectValue(work, "collapsed")
        XCTAssertFalse(thought.exists, "Compact detail hides thinking inside collapsed work")

        openConversationSettings()
        openSetting("settingsTranscript", searching: "Transcript")
        selectFoldDepth("Outline")
        toggle("deviceShowThinking", to: "1", in: transcriptSettings)
        shot("device-transcript-preferences")
        closeSettings(page: "Transcript & Status")

        chooseConversationAction("Top of Transcript")
        XCTAssertTrue(thought.waitForExistence(timeout: 10), "Thinking did not unfold in the already-open transcript")
        XCTAssertFalse(table.buttons["thoughtToggle"].exists)
        expectValue(work, "expanded")
        revealTranscript(tool, in: table)
        expectValue(tool, "collapsed")
        shot("device-transcript-outline-live")

        openConversationSettings()
        openSetting("settingsTranscript")
        selectFoldDepth("Expanded")
        closeSettings(page: "Transcript & Status")
        app.terminate()
        launch(opening: "notes-sync")
        showStartOfNotes()
        XCTAssertTrue(thought.waitForExistence(timeout: 10), "Show Thinking was not restored")
        revealTranscript(tool, in: table)
        expectValue(tool, "expanded")
        shot("device-transcript-expanded-after-relaunch")
    }

    func testStatusPreferencesUpdateAnOpenConversation() {
        launch(opening: "notes-sync")
        showStartOfNotes()
        let composerModel = app.buttons["model"]
        let composerThinking = app.buttons["thinking"]
        for element in [composerModel, composerThinking] {
            XCTAssertTrue(element.waitForExistence(timeout: 10))
        }
        shot("device-status-default")

        openConversationSettings()
        openSetting("settingsTranscript")
        let table = transcriptSettings
        for id in ["deviceShowProject", "deviceShowModel", "deviceShowThinkingLevel", "deviceShowMode"] {
            toggle(id, to: "0", in: table)
        }
        closeSettings(page: "Transcript & Status")

        XCTAssertTrue(composerModel.isHittable)
        XCTAssertTrue(composerThinking.isHittable)
        XCTAssertTrue(app.buttons["attach"].isHittable)
        XCTAssertTrue(app.buttons["interrupt"].isHittable)
        XCTAssertTrue(app.textViews["input"].isHittable)
        XCTAssertTrue(app.buttons["showPending"].isHittable)
        shot("device-status-reduced-live")
    }

    func testAppearanceChoicesAreAccessibleAndPersist() throws {
        launch(opening: "release-docs")
        openConversationSettings()
        openSetting("settingsAppearance", searching: "Appearance")
        expectValue(preference("deviceTheme"), "System")
        expectValue(preference("deviceTextSize"), "System")

        selectAppearance("Light", on: "deviceTheme", picker: "Theme")
        shot("device-appearance-light")
        selectAppearance("Dark", on: "deviceTheme", picker: "Theme")
        selectAppearance("Smaller", on: "deviceTextSize", picker: "Text size")
        shot("device-appearance-dark-smaller")

        selectAppearance("Custom", on: "deviceTheme", picker: "Theme")
        selectAppearance("Larger", on: "deviceTextSize", picker: "Text size")
        let palette = app.cells["devicePaletteBackground"]
        XCTAssertTrue(palette.waitForExistence(timeout: 10), "Custom should open up the palette controls")
        let originalColor = try XCTUnwrap(palette.value as? String)
        palette.tap()
        let sliders = app.buttons["Sliders"]
        XCTAssertTrue(sliders.waitForExistence(timeout: 10), app.debugDescription)
        sliders.tap()
        let component = app.sliders.firstMatch
        XCTAssertTrue(component.waitForExistence(timeout: 10), app.debugDescription)
        component.adjust(toNormalizedSliderPosition: 0.2)
        shot("device-palette-picker")
        let done = app.buttons["devicePaletteDone"]
        XCTAssertTrue(done.wait(for: \.isHittable, toEqual: true, timeout: 10), app.debugDescription)
        done.tap()
        XCTAssertTrue(palette.wait(for: \.isHittable, toEqual: true, timeout: 10))
        let newColor = try XCTUnwrap(palette.value as? String)
        XCTAssertNotEqual(newColor, originalColor)
        shot("device-appearance-custom-larger")
        closeSettings(page: "Appearance")
        shot("device-appearance-custom-conversation")

        app.terminate()
        launch(opening: "release-docs")
        openConversationSettings()
        openSetting("settingsAppearance")
        expectValue(preference("deviceTheme"), "Custom")
        expectValue(preference("deviceTextSize"), "Larger")
        expectValue(palette, newColor)
        selectAppearance("System", on: "deviceTheme", picker: "Theme")
        selectAppearance("System", on: "deviceTextSize", picker: "Text size")
        XCTAssertTrue(palette.waitForNonExistence(timeout: 10))
    }

    func testTokyoNightAppliesAtOnceAndAfterRelaunch() throws {
        launch(opening: "release-docs")
        openConversationSettings()
        openSetting("settingsAppearance", searching: "Appearance")
        selectAppearance("Tokyo Night", on: "deviceTheme", picker: "Theme")
        let row = preference("deviceTheme")
        try expectColor(0x24283B, of: row, "The settings row is drawn before the theme changed")
        shot("device-appearance-tokyo-night")
        closeSettings(page: "Appearance")
        try expectColor(0x1A1B26, of: app.tables["transcript"], "The conversation was open while the theme changed")
        shot("device-appearance-tokyo-night-conversation")

        app.terminate()
        launch(opening: "release-docs")
        XCTAssertTrue(app.tables["transcript"].waitForExistence(timeout: 20))
        try expectColor(0x1A1B26, of: app.tables["transcript"], "The saved theme did not return")

        app.buttons["review"].tap()
        app.segmentedControls["inspectionSegments"].buttons["Files"].tap()
        let readme = app.tables["inspectionFiles"].staticTexts["README.md"]
        XCTAssertTrue(readme.waitForExistence(timeout: 10))
        shot("device-appearance-tokyo-night-files")
        readme.tap()
        let preview = app.textViews["inspectionFileText"]
        XCTAssertTrue(preview.waitForExistence(timeout: 10))
        try expectColor(0x1A1B26, of: preview, "The file preview kept the system background")
        shot("device-appearance-tokyo-night-file")
    }

    /// Reads the pixel just inside the element's leading edge, where no text is drawn.
    private func expectColor(_ hex: Int, of element: XCUIElement, _ message: String) throws {
        var seen = -1
        let ready = NSPredicate { _, _ in
            let shot = XCUIScreen.main.screenshot().image
            guard let image = shot.cgImage, let space = CGColorSpace(name: CGColorSpace.sRGB) else { return false }
            let scale = CGFloat(image.width) / self.app.frame.width
            let point = CGPoint(x: (element.frame.minX + 4) * scale, y: element.frame.midY * scale)
            guard let pixel = image.cropping(to: CGRect(origin: point, size: CGSize(width: 1, height: 1))) else { return false }
            var bytes = [UInt8](repeating: 0, count: 4)
            CGContext(data: &bytes, width: 1, height: 1, bitsPerComponent: 8, bytesPerRow: 4, space: space,
                      bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)?
                .draw(pixel, in: CGRect(x: 0, y: 0, width: 1, height: 1))
            seen = Int(bytes[0]) << 16 | Int(bytes[1]) << 8 | Int(bytes[2])
            return [16, 8, 0].allSatisfy { abs((seen >> $0) & 255 - (hex >> $0) & 255) <= 3 }
        }
        let result = XCTWaiter.wait(for: [XCTNSPredicateExpectation(predicate: ready, object: nil)], timeout: 10)
        XCTAssertEqual(result, .completed, "\(message): \(String(format: "#%06X, not #%06X", seen, hex))")
    }

    func testHardwareShortcutCanBeReassignedAndUsedAfterRelaunch() {
        launch(opening: "release-docs")
        openConversationSettings()
        openSetting("settingsShortcuts", searching: "Hardware Shortcuts")
        let list = app.tables["settingsShortcutsList"]
        let find = list.cells["shortcut-find"]
        reveal(find, in: list)
        expectValue(find, "Command + F")
        find.tap()

        let editor = app.tables["shortcut-editor"]
        toggle("shortcut-modifier-shift", to: "1", in: editor)
        shot("device-shortcuts-editor")
        app.buttons["shortcut-save"].tap()
        XCTAssertTrue(list.waitForExistence(timeout: 10))
        expectValue(find, "Command + Shift + F")

        app.terminate()
        launch(opening: "release-docs")
        XCTAssertTrue(app.buttons["attach"].wait(for: \.isEnabled, toEqual: true, timeout: 20))
        app.typeKey("f", modifierFlags: [.command, .shift])
        XCTAssertTrue(app.textFields["findField"].waitForExistence(timeout: 10), "The saved shortcut did not open Find")
        shot("device-shortcuts-find-after-relaunch")
    }

    private func minimizeQuestion() {
        let minimize = app.buttons["minimizeQuestion"]
        XCTAssertTrue(minimize.waitForExistence(timeout: 20))
        minimize.tap()
    }

    private func showStartOfNotes() {
        minimizeQuestion()
        chooseConversationAction("Top of Transcript")
    }

    private func launch(opening agent: String) {
        app.launchArguments = ["-mu-device-test-suite", suite, "-MuSampleAgent", agent]
        app.launch()
    }

    private func openConversationSettings() {
        chooseConversationAction("Settings")
        XCTAssertTrue(app.tables["settings"].waitForExistence(timeout: 10))
    }

    private func chooseConversationAction(_ title: String) {
        let more = app.buttons["more"]
        XCTAssertTrue(more.wait(for: \.isHittable, toEqual: true, timeout: 20))
        more.tap()
        action(title).tap()
    }

    private func openSetting(_ id: String, searching query: String? = nil) {
        let table = app.tables["settings"]
        XCTAssertTrue(table.waitForExistence(timeout: 10))
        if let query {
            let search = app.searchFields["settingsSearch"]
            XCTAssertTrue(search.waitForExistence(timeout: 10))
            search.tap()
            search.typeText(query)
        }
        let row = table.cells[id]
        if query == nil { reveal(row, in: table) }
        XCTAssertTrue(row.wait(for: \.isHittable, toEqual: true, timeout: 10), id)
        if query != nil { XCTAssertFalse(table.cells["settingsDevice"].exists, "Search left an unrelated setting") }
        row.tap()
    }

    private func closeSettings(page: String) {
        let back = app.navigationBars[page].buttons.firstMatch
        XCTAssertTrue(back.waitForExistence(timeout: 10))
        back.tap()
        let done = app.buttons["settingsDone"]
        XCTAssertTrue(done.wait(for: \.isHittable, toEqual: true, timeout: 10))
        done.tap()
        XCTAssertTrue(app.tables["settings"].waitForNonExistence(timeout: 10))
    }

    private func toggle(_ id: String, to value: String, in table: XCUIElement) {
        let control = table.switches[id]
        reveal(control, in: table)
        expectValue(control, value == "1" ? "0" : "1")
        control.tap()
        expectValue(control, value)
    }

    private func preference(_ id: String) -> XCUIElement {
        app.descendants(matching: .any).matching(identifier: id).firstMatch
    }

    private func selectAppearance(_ title: String, on id: String, picker: String) {
        let control = preference(id)
        XCTAssertTrue(control.wait(for: \.isHittable, toEqual: true, timeout: 10), id)
        control.tap()
        XCTAssertTrue(app.navigationBars[picker].waitForExistence(timeout: 10))
        let choice = app.cells.matching(NSPredicate(format: "label == %@", title)).firstMatch
        XCTAssertTrue(choice.wait(for: \.isHittable, toEqual: true, timeout: 10), title)
        choice.tap()
        XCTAssertTrue(app.navigationBars["Appearance"].waitForExistence(timeout: 10))
        expectValue(control, title)
    }

    private var transcriptSettings: XCUIElement {
        app.tables.containing(.any, identifier: "deviceFoldDepth").firstMatch
    }

    private func selectFoldDepth(_ title: String) {
        let control = preference("deviceFoldDepth")
        XCTAssertTrue(control.wait(for: \.isHittable, toEqual: true, timeout: 10))
        let segment = app.segmentedControls["deviceFoldDepth"].buttons[title]
        if segment.exists {
            segment.tap()
        } else {
            control.tap()
            action(title, includingCells: true).tap()
        }
    }

    private func action(_ title: String, includingCells: Bool = false) -> XCUIElement {
        let label = NSPredicate(format: "label == %@ AND identifier != 'agentsSettings'", title)
        let choices = [app.menuItems[title].firstMatch, app.buttons.matching(label).firstMatch]
            + (includingCells ? [app.cells.matching(label).firstMatch] : [])
        let ready = NSPredicate { _, _ in choices.contains { $0.exists } }
        XCTAssertEqual(XCTWaiter.wait(for: [XCTNSPredicateExpectation(predicate: ready, object: nil)], timeout: 10), .completed, title)
        return choices.first(where: { $0.exists }) ?? choices[0]
    }

    private func revealTranscript(_ element: XCUIElement, in table: XCUIElement) {
        let dock = app.otherElements["sessionDock"]
        let height = dock.exists ? min(dock.frame.minY, table.frame.maxY) - table.frame.minY : table.frame.height
        let fraction = height / table.frame.height
        let from = table.coordinate(withNormalizedOffset: CGVector(dx: 0.97, dy: fraction * 0.65))
        let to = table.coordinate(withNormalizedOffset: CGVector(dx: 0.97, dy: fraction * 0.25))
        for _ in 0..<8 {
            if element.isHittable, element.frame.midY < table.frame.minY + height { return }
            from.press(forDuration: 0.01, thenDragTo: to, withVelocity: .slow, thenHoldForDuration: 0.3)
        }
        shot("device-transcript-tool-not-found")
        XCTFail("Could not reveal \(element)")
    }

    private func reveal(_ element: XCUIElement, in table: XCUIElement) {
        XCTAssertTrue(table.waitForExistence(timeout: 10))
        for _ in 0..<4 {
            if element.isHittable { return }
            table.swipeUp()
        }
        XCTAssertTrue(element.isHittable, "Could not reveal \(element)")
    }

    private func expectValue(_ element: XCUIElement, _ value: String, file: StaticString = #filePath, line: UInt = #line) {
        let predicate = NSPredicate(format: "exists == true AND value == %@", value)
        let expected = XCTNSPredicateExpectation(predicate: predicate, object: element)
        XCTAssertEqual(XCTWaiter.wait(for: [expected], timeout: 10), .completed, "Expected \(value) on \(element)", file: file, line: line)
    }

    private func shot(_ name: String) {
        if ProcessInfo.processInfo.environment["MU_SKIP_SHOTS"] == "1" { return }
        let attachment = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
    }
}
