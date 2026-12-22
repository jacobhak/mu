import XCTest

/// Settings → Models on the sample workspace: the host's role table, sets and import, edited and read back.
final class SettingsModelsUITests: XCTestCase {
    private lazy var app = XCUIApplication()

    override func setUp() {
        continueAfterFailure = false
    }

    func testAssignAndClearRoleModels() {
        openModels()
        let list = app.tables["settingsModelsList"]
        let defaultRole = reveal("settingsRole-default", in: list)
        XCTAssertTrue((defaultRole.value as? String ?? "").contains("demo/standard:medium"))
        XCTAssertTrue(reveal("settingsRole-triage", in: list).exists, "the sample's custom role is listed")
        XCTAssertEqual(reveal("settingsThreshold", in: list).value as? String, "30s")
        shot("settings-models-1-roles")

        // Assign a model from the catalogue and a thinking level.
        reveal("settingsRole-scout", in: list).tap()
        let editor = app.tables["settingsRoleEditor"]
        XCTAssertTrue(editor.waitForExistence(timeout: 10))
        shot("settings-models-2-role")
        app.cells["settingsRoleModel"].tap()
        pick("model-05", option: "lab/model-05")
        XCTAssertTrue(waitValue(app.cells["settingsRoleModel"], contains: "lab/model-05"))
        app.cells["settingsRoleThinking"].tap()
        app.alerts.buttons["high"].tap()
        XCTAssertTrue(waitValue(app.cells["settingsRoleThinking"], contains: "high"))
        app.buttons["settingsRoleSave"].tap()
        XCTAssertTrue(waitValue(reveal("settingsRole-scout", in: list), contains: "lab/model-05:high"))

        // Clear an assignment: the host reads it back as unset.
        reveal("settingsRole-smol", in: list).tap()
        XCTAssertTrue(editor.waitForExistence(timeout: 10))
        app.cells["settingsRoleClear"].tap()
        app.buttons["settingsRoleSave"].tap()
        let smol = reveal("settingsRole-smol", in: list)
        XCTAssertTrue(waitValue(smol, contains: "(unset"))
        XCTAssertFalse((smol.value as? String ?? "").contains("demo/mini"))

    }

    func testReorderAndAddFailoverModels() {
        openModels()
        let list = app.tables["settingsModelsList"]
        let editor = app.tables["settingsRoleEditor"]
        let role = reveal("settingsRole-default", in: list)
        shot("settings-models-3-roles")
        role.tap()
        XCTAssertTrue(editor.waitForExistence(timeout: 10))
        let first = app.cells["settingsRoleChain-0"]
        let second = app.cells["settingsRoleChain-1"]
        func showChain() {
            let add = reveal("settingsRoleChainAdd", in: editor)
            XCTAssertLessThanOrEqual(add.frame.maxY, editor.frame.maxY)
            XCTAssertTrue(first.isHittable && second.isHittable)
        }
        showChain()
        XCTAssertEqual(first.label, "1. demo/mini")
        XCTAssertEqual(second.label, "2. lab/model-02")
        shot("settings-models-3-failover-before")

        second.swipeLeft()
        shot("settings-models-3-swipe")
        app.buttons["Delete"].tap()
        XCTAssertTrue(second.waitForNonExistence(timeout: 10))
        XCTAssertEqual(first.label, "1. demo/mini")
        reveal("settingsRoleChainAdd", in: editor).tap()
        pick("model-09", option: "lab/model-09")
        showChain()
        XCTAssertEqual(second.label, "2. lab/model-09")

        let inset = CGVector(dx: -30, dy: 0)
        let handle = first.coordinate(withNormalizedOffset: CGVector(dx: 1, dy: 0.5)).withOffset(inset)
        let target = second.coordinate(withNormalizedOffset: CGVector(dx: 1, dy: 0.9)).withOffset(inset)
        handle.press(forDuration: 0.8, thenDragTo: target, withVelocity: .slow, thenHoldForDuration: 0.5)
        XCTAssertTrue(first.wait(for: \.label, toEqual: "1. lab/model-09", timeout: 10))
        XCTAssertEqual(second.label, "2. demo/mini")
        shot("settings-models-3-failover")
        app.buttons["settingsRoleSave"].tap()
        reveal("settingsRole-default", in: list).tap()
        XCTAssertTrue(editor.waitForExistence(timeout: 10))
        showChain()
        XCTAssertEqual(first.label, "1. lab/model-09")
        XCTAssertEqual(second.label, "2. demo/mini")
        XCTAssertFalse(app.cells["settingsRoleChain-2"].exists)
        shot("settings-models-3-failover-reopened")
        app.navigationBars.buttons.firstMatch.tap()

    }

    func testChangeFailoverThreshold() {
        openModels()
        let list = app.tables["settingsModelsList"]
        reveal("settingsThreshold", in: list).tap()
        replaceText(app.alerts.textFields["settingsThresholdField"], with: "soon")
        app.alerts.buttons["Save"].tap()
        let reason = NSPredicate(format: "label CONTAINS %@", "invalid wait threshold; use a duration such as 30s")
        XCTAssertTrue(app.alerts.staticTexts.matching(reason).firstMatch.waitForExistence(timeout: 10))
        app.alerts.buttons["OK"].tap()
        reveal("settingsThreshold", in: list).tap()
        replaceText(app.alerts.textFields["settingsThresholdField"], with: "2m")
        app.alerts.buttons["Save"].tap()
        XCTAssertTrue(waitValue(reveal("settingsThreshold", in: list), contains: "2m"))

    }

    func testCreateInspectAndDeleteCustomRole() {
        openModels()
        let list = app.tables["settingsModelsList"]
        let editor = app.tables["settingsRoleEditor"]
        reveal("settingsRoleNew", in: list).tap()
        app.alerts.textFields["settingsRoleNameField"].typeText("9lives")
        app.alerts.buttons["Create"].tap()
        XCTAssertTrue(app.alerts.staticTexts["Role names are a letter, then letters, digits, - or _"].waitForExistence(timeout: 10))
        app.alerts.buttons["OK"].tap()
        reveal("settingsRoleNew", in: list).tap()
        app.alerts.textFields["settingsRoleNameField"].typeText("notes")
        app.alerts.buttons["Create"].tap()
        XCTAssertTrue(editor.waitForExistence(timeout: 10))
        app.cells["settingsRoleModel"].tap()
        pick("mini", option: "demo/mini")
        reveal("settingsRoleDescription", in: editor).tap()
        app.alerts.textFields["settingsRoleDescriptionField"].typeText("Keeps meeting notes")
        app.alerts.buttons["Done"].tap()
        _ = reveal("settingsRoleDelegate", in: editor)
        app.switches["settingsRoleDelegateSwitch"].tap()
        shot("settings-models-4-custom-role")
        app.buttons["settingsRoleSave"].tap()
        let notes = reveal("settingsRole-notes", in: list)
        XCTAssertTrue(waitValue(notes, contains: "demo/mini"))
        notes.tap()
        XCTAssertTrue(editor.waitForExistence(timeout: 10))
        _ = reveal("settingsRoleDelegate", in: editor)
        XCTAssertEqual(app.switches["settingsRoleDelegateSwitch"].value as? String, "1")
        reveal("settingsRoleDelete", in: editor).tap()
        app.alerts.buttons["Delete"].tap()
        XCTAssertTrue(list.waitForExistence(timeout: 10))
        XCTAssertTrue(app.cells["settingsRole-notes"].waitForNonExistence(timeout: 10))
    }

    func testSetsSwitchRenameAndDeleteShowTheHostsAnswers() {
        openModels()
        let list = app.tables["settingsModelsList"]
        XCTAssertTrue((reveal("settingsSet-main", in: list).value as? String ?? "").contains("active"))
        reveal("settingsSet-travel", in: list).tap()
        let screen = app.tables["settingsSetScreen"]
        XCTAssertTrue(app.cells["settingsSetStatus"].waitForExistence(timeout: 10))
        XCTAssertEqual(app.cells["settingsSetStatus"].value as? String, "Not active")
        shot("settings-models-5-set")
        app.cells["settingsSetSwitch"].tap()
        XCTAssertTrue(app.alerts["Model set travel is active"].waitForExistence(timeout: 10))
        XCTAssertTrue(app.alerts.staticTexts["Default model: demo/mini."].exists)
        app.alerts.buttons["OK"].tap()
        XCTAssertTrue(waitValue(app.cells["settingsSetStatus"], contains: "Active"))
        XCTAssertTrue(reveal("settingsSetEditDefault", in: screen).isHittable)

        XCTAssertFalse(screen.cells["settingsSetDelete"].exists, "The active set cannot be deleted")
        app.navigationBars.buttons.firstMatch.tap()

        // A new set copies the active one and becomes active.
        reveal("settingsSetNew", in: list).tap()
        app.alerts.textFields["settingsSetNameField"].typeText("trip")
        app.alerts.buttons["Create"].tap()
        XCTAssertTrue(app.alerts["Model set trip created"].waitForExistence(timeout: 10))
        app.alerts.buttons["OK"].tap()
        let trip = reveal("settingsSet-trip", in: list)
        XCTAssertTrue(waitValue(trip, contains: "Default: demo/mini · active"))
        trip.tap()
        XCTAssertTrue(screen.waitForExistence(timeout: 10))
        app.cells["settingsSetRename"].tap()
        replaceText(app.alerts.textFields["settingsSetRenameField"], with: "holiday")
        app.alerts.buttons["Rename"].tap()
        XCTAssertTrue(reveal("settingsSet-holiday", in: list).waitForExistence(timeout: 10))

        // Switch back, then deleting the other set is confirmed first.
        reveal("settingsSet-main", in: list).tap()
        XCTAssertTrue(screen.waitForExistence(timeout: 10))
        app.cells["settingsSetSwitch"].tap()
        app.alerts.buttons["OK"].tap()
        app.navigationBars.buttons.firstMatch.tap()
        reveal("settingsSet-holiday", in: list).tap()
        XCTAssertTrue(screen.waitForExistence(timeout: 10))
        app.cells["settingsSetDelete"].tap()
        XCTAssertTrue(app.alerts["Delete model set holiday?"].waitForExistence(timeout: 10))
        app.alerts.buttons["Delete"].tap()
        XCTAssertTrue(list.waitForExistence(timeout: 10))
        XCTAssertTrue(app.cells["settingsSet-holiday"].waitForNonExistence(timeout: 10))
        shot("settings-models-6-sets")
    }

    func testImportShowsWhatItCopiesAndRefreshReportsBack() {
        openModels()
        let list = app.tables["settingsModelsList"]
        reveal("settingsImportOffer-pi", in: list).tap()
        let screen = app.tables["settingsImportScreen"]
        XCTAssertTrue(screen.waitForExistence(timeout: 10))
        XCTAssertTrue(app.cells["settingsImportLine-0"].waitForExistence(timeout: 10))
        shot("settings-models-7-import")
        app.cells["settingsImportRun"].tap()
        XCTAssertTrue(app.alerts["Import from pi?"].waitForExistence(timeout: 10))
        app.alerts.buttons["Cancel"].tap()
        XCTAssertTrue(app.cells["settingsImportRun"].exists, "cancelling imports nothing")
        app.cells["settingsImportRun"].tap()
        app.alerts.buttons["Import"].tap()
        XCTAssertTrue(app.alerts["Imported from pi"].waitForExistence(timeout: 10))
        app.alerts.buttons["OK"].tap()
        XCTAssertTrue(list.waitForExistence(timeout: 10))
        XCTAssertTrue(reveal("settingsImportNone", in: list).waitForExistence(timeout: 10))
        XCTAssertTrue(waitValue(reveal("settingsRole-default", in: list), contains: "demo/standard:medium"))

        reveal("settingsRefresh", in: list).tap()
        XCTAssertTrue(app.alerts["Model lists refreshed"].waitForExistence(timeout: 10))
        app.alerts.buttons["OK"].tap()
        shot("settings-models-8-refreshed")
    }

    private func openModels() {
        app.launch()
        XCTAssertTrue(app.buttons["sampleWorkspace"].waitForExistence(timeout: 20))
        app.buttons["sampleWorkspace"].tap()
        let gear = app.buttons["agentsSettings"]
        XCTAssertTrue(gear.waitForExistence(timeout: 20))
        gear.tap()
        XCTAssertTrue(app.tables["settings"].waitForExistence(timeout: 10))
        app.cells["settingsModels"].tap()
        XCTAssertTrue(app.cells["settingsRole-default"].waitForExistence(timeout: 20), "the host's role table never loaded")
    }

    /// The cell, scrolled into view in `table`: down first, then back up.
    private func reveal(_ identifier: String, in table: XCUIElement) -> XCUIElement {
        XCTAssertTrue(table.waitForExistence(timeout: 10))
        let cell = table.cells[identifier]
        for attempt in 0..<8 {
            if cell.exists {
                let frame = cell.frame
                let visible = table.frame.intersection(app.frame)
                if frame.midY < visible.minY + 68 { table.swipeDown(); continue }
                if frame.midY > visible.maxY - 44 { table.swipeUp(); continue }
                if cell.isHittable { return cell }
            }
            if attempt < 4 { table.swipeUp() } else { table.swipeDown() }
        }
        XCTAssertTrue(cell.isHittable, identifier)
        return cell
    }

    /// Searches the model picker, taps the option and waits for the picker to close.
    private func pick(_ query: String, option: String) {
        let picker = app.tables["settingsModelPicker"]
        XCTAssertTrue(picker.waitForExistence(timeout: 10))
        let search = app.searchFields["settingsModelSearch"]
        XCTAssertTrue(search.waitForExistence(timeout: 10))
        search.tap()
        search.typeText(query)
        let choice = app.cells["settingsModelOption-\(option)"]
        XCTAssertTrue(choice.waitForExistence(timeout: 10))
        choice.tap()
        XCTAssertTrue(picker.waitForNonExistence(timeout: 10))
    }

    private func waitValue(_ element: XCUIElement, contains part: String) -> Bool {
        let predicate = NSPredicate(format: "value CONTAINS %@", part)
        return XCTWaiter().wait(for: [expectation(for: predicate, evaluatedWith: element)], timeout: 10) == .completed
    }

    private func replaceText(_ field: XCUIElement, with text: String) {
        XCTAssertTrue(field.waitForExistence(timeout: 10))
        field.tap()
        let current = field.value as? String ?? ""
        field.typeText(String(repeating: XCUIKeyboardKey.delete.rawValue, count: current.count) + text)
    }

    private func shot(_ name: String) {
        let screenshot = XCUIScreen.main.screenshot()
        let dir = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("build/uitest/screenshots")
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        try? screenshot.pngRepresentation.write(to: dir.appendingPathComponent("\(name).png"))
        let attachment = XCTAttachment(screenshot: screenshot)
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
    }
}
