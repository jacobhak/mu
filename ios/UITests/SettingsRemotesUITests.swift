import XCTest

final class SettingsRemotesUITests: XCTestCase {
    private lazy var app = XCUIApplication()

    override func setUp() {
        continueAfterFailure = false
    }

    func testAddEditCheckAndRemoveARemoteWithoutChangingTheSavedConnection() {
        app.launch()
        XCTAssertTrue(app.buttons["sampleWorkspace"].waitForExistence(timeout: 20))
        app.buttons["sampleWorkspace"].tap()
        XCTAssertTrue(app.buttons["agentsSettings"].waitForExistence(timeout: 20))
        app.buttons["agentsSettings"].tap()
        assertConnectionUnchanged()

        let search = app.searchFields["settingsSearch"]
        XCTAssertTrue(search.waitForExistence(timeout: 10))
        search.tap()
        search.typeText("ssh")
        let entry = app.tables["settings"].cells["settingsRemotes"]
        XCTAssertTrue(entry.waitForExistence(timeout: 10))
        shot("settings-remotes-search")
        entry.tap()

        let list = app.tables["settingsRemotesList"]
        XCTAssertTrue(list.waitForExistence(timeout: 10))
        let devbox = list.cells["remote-devbox"]
        XCTAssertTrue(devbox.waitForExistence(timeout: 10))
        XCTAssertTrue((devbox.value as? String ?? "").contains("Host devbox"))
        XCTAssertTrue(list.cells["remote-gpu-down"].exists)
        shot("settings-remotes-list")

        check("devbox", in: list, expecting: "Reachable")
        check("gpu-down", in: list, expecting: "Not reachable: ssh: Could not resolve hostname gpu-down.example")
        shot("settings-remotes-checked")

        reveal("remoteAdd", in: list).tap()
        let form = app.tables["settingsRemoteEditor"]
        XCTAssertTrue(form.waitForExistence(timeout: 10))
        enter("remoteName", "buildbox")
        enter("remoteHost", "build-1")
        enter("remoteStateKey", "~/.ssh/build")
        shot("settings-remotes-add")
        form.cells["remoteSave"].tap()
        let added = list.cells["remote-buildbox"]
        XCTAssertTrue(added.waitForExistence(timeout: 10))
        XCTAssertEqual(added.value as? String, "Host build-1\nKey ~/.ssh/build")

        added.tap()
        XCTAssertTrue(form.waitForExistence(timeout: 10))
        XCTAssertEqual(form.cells["remoteName"].value as? String, "buildbox")
        enter("remoteHost", "build-2", replacing: "build-1")
        shot("settings-remotes-edit")
        form.cells["remoteSave"].tap()
        XCTAssertTrue(list.waitForExistence(timeout: 10))
        waitForValue("Host build-2\nKey ~/.ssh/build", on: list.cells["remote-buildbox"])
        check("buildbox", in: list, expecting: "Reachable: buildbox (build-2)")

        list.cells["remote-buildbox"].tap()
        reveal("remoteRemove", in: form).tap()
        let alert = app.alerts["Remove buildbox?"]
        XCTAssertTrue(alert.waitForExistence(timeout: 10))
        shot("settings-remotes-remove")
        alert.buttons["Remove"].tap()
        XCTAssertTrue(list.waitForExistence(timeout: 10))
        XCTAssertTrue(list.cells["remote-buildbox"].waitForNonExistence(timeout: 10))
        XCTAssertTrue(list.cells["remote-devbox"].exists)
        XCTAssertTrue(list.cells["remote-gpu-down"].exists)
        shot("settings-remotes-removed")

        app.navigationBars.buttons.firstMatch.tap()
        assertConnectionUnchanged()
    }

    func testAnInvalidRemoteIsRefusedBeforeItIsSaved() {
        app.launch()
        XCTAssertTrue(app.buttons["sampleWorkspace"].waitForExistence(timeout: 20))
        app.buttons["sampleWorkspace"].tap()
        XCTAssertTrue(app.buttons["agentsSettings"].waitForExistence(timeout: 20))
        app.buttons["agentsSettings"].tap()
        let entry = app.tables["settings"].cells["settingsRemotes"]
        XCTAssertTrue(entry.waitForExistence(timeout: 10))
        if !entry.isHittable { app.tables["settings"].swipeUp() }
        entry.tap()
        let list = app.tables["settingsRemotesList"]
        reveal("remoteAdd", in: list).tap()
        let form = app.tables["settingsRemoteEditor"]
        XCTAssertTrue(form.waitForExistence(timeout: 10))
        enter("remoteName", "local")
        enter("remoteHost", "-oProxyCommand=x")
        form.cells["remoteSave"].tap()
        let refused = app.alerts["Could not save remote"]
        XCTAssertTrue(refused.waitForExistence(timeout: 10))
        XCTAssertTrue(refused.staticTexts.matching(NSPredicate(format: "label CONTAINS %@", "reserved")).firstMatch.exists)
        shot("settings-remotes-refused")
        refused.buttons["OK"].tap()
        app.navigationBars.buttons.firstMatch.tap()
        XCTAssertTrue(list.cells["remote-local"].waitForNonExistence(timeout: 10))
    }

    private func assertConnectionUnchanged() {
        let host = app.tables["settings"].cells["settingsHost"]
        if !host.waitForExistence(timeout: 3), app.buttons["Cancel"].exists { app.buttons["Cancel"].tap() }
        XCTAssertTrue(host.waitForExistence(timeout: 10))
        host.tap()
        XCTAssertEqual(app.cells["settingsSSHHost"].value as? String, "Sample workspace")
        XCTAssertEqual(app.cells["settingsProfile"].waitForExistence(timeout: 20) ? app.cells["settingsProfile"].value as? String : nil, "demo")
        app.navigationBars.buttons.firstMatch.tap()
    }

    private func check(_ name: String, in list: XCUIElement, expecting result: String) {
        let cell = list.cells["remote-\(name)"]
        XCTAssertTrue(cell.waitForExistence(timeout: 10), name)
        let button = cell.buttons["remoteCheck"]
        XCTAssertTrue(button.waitForExistence(timeout: 10), name)
        button.tap()
        let match = XCTNSPredicateExpectation(predicate: NSPredicate(format: "value CONTAINS %@", result), object: cell)
        XCTAssertEqual(XCTWaiter.wait(for: [match], timeout: 15), .completed, name)
    }

    private func enter(_ id: String, _ text: String, replacing old: String = "") {
        let form = app.tables["settingsRemoteEditor"]
        reveal(id, in: form).tap()
        let field = app.alerts.textFields[id + "Input"]
        XCTAssertTrue(field.waitForExistence(timeout: 10), id)
        field.tap()
        field.typeText(String(repeating: XCUIKeyboardKey.delete.rawValue, count: old.count) + text)
        app.alerts.buttons["Save"].tap()
        waitForValue(text, on: form.cells[id], contains: true)
    }

    private func reveal(_ id: String, in table: XCUIElement) -> XCUIElement {
        let cell = table.cells[id]
        XCTAssertTrue(cell.waitForExistence(timeout: 10), id)
        for _ in 0..<4 where !cell.isHittable { table.swipeUp() }
        XCTAssertTrue(cell.isHittable, id)
        return cell
    }

    private func waitForValue(_ value: String, on element: XCUIElement, contains: Bool = false) {
        let match = XCTNSPredicateExpectation(predicate: NSPredicate(format: contains ? "value CONTAINS %@" : "value == %@", value), object: element)
        XCTAssertEqual(XCTWaiter.wait(for: [match], timeout: 10), .completed, value)
    }

    private func shot(_ name: String) {
        let attachment = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
    }
}
