import XCTest

final class ConnectionUITests: XCTestCase {
    func testOpenFromHomeScreen() {
        let app = XCUIApplication()
        app.launch()
        XCUIDevice.shared.press(.home)
        let home = XCUIApplication(bundleIdentifier: "com.apple.springboard")
        XCTAssertTrue(home.wait(for: .runningForeground, timeout: 10))
        let icon = home.icons["mu"].firstMatch
        guard icon.wait(for: \.isHittable, toEqual: true, timeout: 10) else {
            capture("00-home-failure")
            XCTFail("The installed mu icon did not become tappable after returning Home")
            return
        }
        capture("00-home")
        icon.tap()
        XCTAssertTrue(app.buttons["sampleWorkspace"].waitForExistence(timeout: 10))
    }

    func testFingerprintGuidanceAndValidation() {
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launch()
        let help = app.buttons["fingerprintHelp"]
        let fingerprint = app.textFields["pin"]
        XCTAssertTrue(help.waitForExistence(timeout: 5))
        XCTAssertGreaterThanOrEqual(help.frame.width, 44)
        XCTAssertGreaterThanOrEqual(help.frame.height, 44)
        XCTAssertEqual(help.frame.midY, fingerprint.frame.midY, accuracy: 1)
        help.tap()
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
        let status = app.staticTexts["status"]
        XCTAssertTrue(status.label.contains("verified SHA256"))
        XCTAssertTrue(app.keyboards.firstMatch.waitForExistence(timeout: 5))
        XCTAssertTrue(fingerprint.isHittable)
        XCTAssertTrue(status.isHittable, "The validation guidance should remain visible while editing the fingerprint")
        capture("fingerprint-error")
    }

    private func capture(_ name: String) {
        let image = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        image.name = name
        image.lifetime = .keepAlways
        add(image)
    }
}
