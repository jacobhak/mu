import XCTest

extension XCTestCase {
    func shot(_ name: String, onFailure: Bool = false) {
        guard onFailure || ProcessInfo.processInfo.environment["MU_SHOTS"] == "1" else { return }
        let attachment = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
    }
}
