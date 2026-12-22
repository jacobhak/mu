import XCTest

/// Sends the sample device file (`-MuUploadSample` replaces the system pickers) through the real confirmation sheet.
final class FileUploadUITests: XCTestCase {
    private var app: XCUIApplication!

    override func setUp() {
        continueAfterFailure = false
        app = XCUIApplication()
        app.launchArguments = ["-MuSampleAgent", "release-docs", "-MuUploadSample"]
        app.launch()
    }

    func testUploadedFileListsReadsBackAndDuplicateKeepsBoth() {
        let changes = app.buttons["review"]
        XCTAssertTrue(changes.waitForExistence(timeout: 20))
        changes.tap()
        app.segmentedControls["inspectionSegments"].buttons["Files"].tap()
        let files = app.tables["inspectionFiles"]
        XCTAssertTrue(files.staticTexts["README.md"].waitForExistence(timeout: 10))
        XCTAssertFalse(files.staticTexts["upload-sample.txt"].exists)
        shot("upload-1-listing")

        send()
        XCTAssertTrue(files.staticTexts["upload-sample.txt"].waitForExistence(timeout: 10))
        files.staticTexts["upload-sample.txt"].tap()
        let preview = app.textViews["inspectionFileText"]
        let loaded = NSPredicate(format: "value CONTAINS 'Uploaded from the sample device.'")
        XCTAssertEqual(XCTWaiter().wait(for: [XCTNSPredicateExpectation(predicate: loaded, object: preview)], timeout: 10), .completed)
        app.navigationBars["upload-sample.txt"].buttons.firstMatch.tap()

        app.buttons["uploadButton"].tap()
        XCTAssertTrue(app.buttons["uploadConfirm"].waitForExistence(timeout: 10))
        app.buttons["uploadConfirm"].tap()
        let result = app.staticTexts["uploadResult"]
        XCTAssertTrue(result.waitForExistence(timeout: 10))
        XCTAssertTrue(result.label.contains("already exists"), result.label)
        XCTAssertFalse(app.buttons["uploadConfirm"].isHittable)
        shot("upload-4-exists")
        app.buttons["uploadKeepBoth"].tap()
        let saved = NSPredicate(format: "label CONTAINS 'upload-sample-2.txt'")
        XCTAssertEqual(XCTWaiter().wait(for: [XCTNSPredicateExpectation(predicate: saved, object: result)], timeout: 10), .completed)
        shot("upload-5-kept-both")
        app.buttons["uploadClose"].tap()
        XCTAssertTrue(files.staticTexts["upload-sample-2.txt"].waitForExistence(timeout: 10))
        XCTAssertTrue(files.staticTexts["upload-sample.txt"].exists)
    }

    /// Upload, check the confirmation names file, folder and host, and the result.
    private func send() {
        let button = app.buttons["uploadButton"]
        XCTAssertTrue(button.waitForExistence(timeout: 10))
        button.tap()
        let confirm = app.buttons["uploadConfirm"]
        XCTAssertTrue(confirm.waitForExistence(timeout: 10))
        let target = app.staticTexts["uploadTarget"]
        XCTAssertTrue(target.label.contains("upload-sample.txt"), target.label)
        XCTAssertTrue(target.label.contains("Folder: /home/demo/code/toolbox"), target.label)
        XCTAssertTrue(target.label.contains("Host: Sample workspace"), target.label)
        shot("upload-2-confirm")
        confirm.tap()
        let result = app.staticTexts["uploadResult"]
        XCTAssertTrue(result.waitForExistence(timeout: 10))
        XCTAssertTrue(result.label.contains("Uploaded upload-sample.txt to /home/demo/code/toolbox"), result.label)
        shot("upload-3-done")
        app.buttons["uploadClose"].tap()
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
