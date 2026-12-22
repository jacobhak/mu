import XCTest

/// Real touches: a host file from Changes > Files is shared, previewed and offered to Save to Files.
final class FileDownloadUITests: XCTestCase {
    private var app: XCUIApplication!

    override func setUp() {
        continueAfterFailure = false
        app = XCUIApplication()
        app.launch()
        app.buttons["sampleWorkspace"].tap()
        let agent = app.cells["agent-release-docs"]
        XCTAssertTrue(agent.waitForExistence(timeout: 20))
        agent.tap()
        let changes = app.buttons["review"]
        XCTAssertTrue(changes.waitForExistence(timeout: 15))
        changes.tap()
        app.segmentedControls["inspectionSegments"].buttons["Files"].tap()
        let readme = app.tables["inspectionFiles"].staticTexts["README.md"]
        XCTAssertTrue(readme.waitForExistence(timeout: 10))
        readme.tap()
        let preview = app.textViews["inspectionFileText"]
        let loaded = NSPredicate(format: "value CONTAINS 'RELEASING.md'")
        XCTAssertEqual(XCTWaiter().wait(for: [XCTNSPredicateExpectation(predicate: loaded, object: preview)], timeout: 10), .completed)
        shot("file-download-viewer")
    }

    func testShareOpensTheSystemShareSheet() {
        app.buttons["fileShareButton"].tap()
        let sheet = app.descendants(matching: .any)["ActivityListView"]
        XCTAssertTrue(sheet.waitForExistence(timeout: 15), "share sheet did not appear")
        XCTAssertFalse(app.descendants(matching: .any)["fileDownloading"].exists)
        shot("file-download-share")
        dismissSystemSheet()
        XCTAssertTrue(sheet.waitForNonExistence(timeout: 10))
        XCTAssertTrue(app.buttons["fileShareButton"].isHittable)
    }

    func testQuickLookOpensAndCloses() {
        app.buttons["fileOpenButton"].tap()
        XCTAssertTrue(app.otherElements["filePreview"].waitForExistence(timeout: 15), "Quick Look did not appear")
        let done = app.buttons["QLOverlayDoneButtonAccessibilityIdentifier"]
        XCTAssertTrue(done.exists)
        shot("file-download-quicklook")
        done.tap()
        XCTAssertTrue(done.waitForNonExistence(timeout: 10))
        XCTAssertTrue(app.textViews["inspectionFileText"].exists)
    }

    func testSaveToFilesOffersTheDocumentPicker() {
        app.buttons["fileSaveButton"].tap()
        let cancel = app.buttons["Cancel"]
        XCTAssertTrue(cancel.waitForExistence(timeout: 15), "document picker did not appear")
        shot("file-download-save")
        cancel.tap()
        XCTAssertTrue(cancel.waitForNonExistence(timeout: 10))
        XCTAssertTrue(app.buttons["fileSaveButton"].isHittable)
    }

    private func dismissSystemSheet() {
        let close = app.buttons["Close"]
        if close.exists && close.isHittable {
            close.tap()
        } else {
            app.otherElements["PopoverDismissRegion"].tap()
        }
    }

    private func shot(_ name: String) {
        let attachment = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
    }
}
