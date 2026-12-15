import XCTest

final class ConnectionUITests: XCTestCase {
    func testFingerprintGuidanceAndValidation() {
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launch()
        app.buttons["fingerprintHelp"].tap()
        let alert = app.alerts["Verify the SSH server"]
        XCTAssertTrue(alert.waitForExistence(timeout: 5))
        capture("fingerprint-help")
        alert.buttons["Done"].tap()
        let host = app.textFields["host"]
        host.tap()
        host.typeText("example.invalid\n")
        app.textFields["user"].typeText("tester\n")
        app.textFields["pin"].typeText("SHA256:short\n")
        app.textFields["profile"].typeText("work\n")
        app.buttons["connect"].tap()
        XCTAssertTrue(app.staticTexts["status"].label.contains("verified SHA256"))
        XCTAssertTrue(app.keyboards.firstMatch.waitForExistence(timeout: 5))
        XCTAssertTrue(app.textFields["pin"].isHittable)
        capture("fingerprint-error")
    }

    private func capture(_ name: String) {
        let image = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        image.name = name
        image.lifetime = .keepAlways
        add(image)
    }
}
