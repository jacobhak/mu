import XCTest

final class TabletWorkspaceUITests: XCTestCase {
    private func openBeside(_ app: XCUIApplication) {
        let title = app.navigationBars.buttons.matching(NSPredicate(format: "label ENDSWITH 'Actions Menu'")).firstMatch
        XCTAssertTrue(title.waitForExistence(timeout: 10))
        title.tap()
        let beside = app.descendants(matching: .any).matching(identifier: "beside-notes-sync").firstMatch
        XCTAssertTrue(beside.waitForExistence(timeout: 5))
        beside.tap()
    }

    func testSidebarRefreshUpdatesOpenTranscriptBadge() throws {
        try XCTSkipUnless(UIDevice.current.userInterfaceIdiom == .pad, "Requires a sidebar")
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launchEnvironment["MU_DEMO_PACE_MS"] = "0"
        app.launchEnvironment["MU_DISABLE_ANIMATIONS"] = "1"
        app.launchArguments = ["-MuSamplePendingChecks", "YES"]
        app.launch()
        app.buttons["sampleWorkspace"].tap()
        let docs = app.cells["agent-release-docs"]
        let chip = app.buttons["sessionPrChip"]
        func expectStatus(_ status: String) {
            let label = "Pull request 305, checks \(status)"
            let row = XCTNSPredicateExpectation(predicate: NSPredicate(format: "label ENDSWITH %@", label), object: docs)
            XCTAssertEqual(XCTWaiter().wait(for: [row], timeout: 10), .completed, "Expected \(label), got \(docs.label), chip \(chip.label)")
            XCTAssertTrue(chip.wait(for: \.label, toEqual: label, timeout: 5), chip.label)
        }
        XCTAssertTrue(docs.waitForExistence(timeout: 10))
        shot("agents")
        docs.tap()
        expectStatus("running")
        let olderChip = app.buttons["sessionPrChip-318"]
        XCTAssertTrue(olderChip.wait(for: \.isHittable, toEqual: true, timeout: 5))
        shot("conversation")
        XCUIDevice.shared.press(.home)
        XCTAssertTrue(app.wait(for: .runningBackground, timeout: 5))
        app.activate()
        expectStatus("passing")
        XCTAssertEqual(olderChip.label, "Pull request 318, checks failing")
        shot("conversation-updated")

        olderChip.tap()
        let detail = app.tables["pullRequestDetail"]
        let body = detail.cells["prBody"].textViews.firstMatch
        XCTAssertTrue(body.waitForExistence(timeout: 10), detail.debugDescription)
        XCTAssertTrue((body.value as? String)?.contains("Cursor paging") == true, body.debugDescription)
        shot("conversation-pr-detail")
        app.buttons["prDone"].tap()

        let input = app.textViews["input"]
        XCTAssertTrue(input.wait(for: \.isHittable, toEqual: true, timeout: 5))
        input.tap()
        XCTAssertTrue(app.keyboards.firstMatch.waitForExistence(timeout: 5))
        shot("conversation-keyboard")
    }

    func testAccessibleTextExpandsRows() throws {
        try XCTSkipUnless(UIDevice.current.userInterfaceIdiom == .pad, "Requires a sidebar")
        continueAfterFailure = false
        let app = XCUIApplication()
        let notes = app.cells["agent-notes-sync"]
        func launch(textSize: String) {
            app.launchArguments = ["-UIPreferredContentSizeCategoryName", textSize]
            app.launch()
            app.buttons["sampleWorkspace"].tap()
            XCTAssertTrue(notes.waitForExistence(timeout: 10))
        }
        launch(textSize: "UICTContentSizeCategoryL")
        let defaultHeight = notes.frame.height
        app.terminate()
        launch(textSize: "UICTContentSizeCategoryAccessibilityL")
        XCTAssertGreaterThan(notes.frame.height, defaultHeight)
        XCTAssertTrue(notes.isHittable)
        shot("sidebar-large-text")
    }

    func testSwitchTypingBetweenTwoVisibleSessions() throws {
        try XCTSkipUnless(UIDevice.current.userInterfaceIdiom == .pad, "Requires two visible panes")
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launchEnvironment["MU_DEMO_PACE_MS"] = "0"
        app.launchEnvironment["MU_DISABLE_ANIMATIONS"] = "1"
        app.launchArguments = ["-MuSampleAgent", "release-docs"]
        app.launch()
        openBeside(app)
        let minimize = app.buttons["minimizeQuestion"]
        XCTAssertTrue(minimize.waitForExistence(timeout: 10))
        minimize.tap()
        let fields = app.textViews.matching(identifier: "input")
        let left = fields.element(boundBy: 0)
        let right = fields.element(boundBy: 1)
        XCTAssertTrue(right.waitForExistence(timeout: 10))
        XCTAssertLessThan(left.frame.maxX, right.frame.minX)
        left.tap()
        left.typeText("release draft")
        right.tap()
        right.typeText("unrelated draft")
        XCTAssertEqual(left.value as? String, "release draft")
        XCTAssertEqual(right.value as? String, "unrelated draft")
        let keyboard = app.keyboards.firstMatch
        XCTAssertTrue(keyboard.waitForExistence(timeout: 5))
        XCTAssertLessThanOrEqual(right.frame.maxY, keyboard.frame.minY + 1)
        shot("tablet-switch")
        left.tap()
        app.buttons.matching(identifier: "send").element(boundBy: 0).tap()
        let empty = XCTNSPredicateExpectation(
            predicate: NSPredicate(format: "value == nil OR value == '' OR value == 'Message'"), object: left)
        XCTAssertEqual(XCTWaiter().wait(for: [empty], timeout: 5), .completed)
        XCTAssertEqual(right.value as? String, "unrelated draft")
    }

    func testTokyoNightSidebarIsVisuallyDistinct() throws {
        try XCTSkipUnless(UIDevice.current.userInterfaceIdiom == .pad, "Requires a sidebar")
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launchEnvironment["MU_DEMO_PACE_MS"] = "0"
        app.launchEnvironment["MU_DISABLE_ANIMATIONS"] = "1"
        app.launchArguments = ["-mu.device.theme", "Tokyo Night", "-MuSampleAgent", "release-docs"]
        app.launch()
        let input = app.textViews["input"]
        XCTAssertTrue(input.waitForExistence(timeout: 10))
        shot("tokyo-night-conversation")

        let divider = app.otherElements["sidebarDivider"]
        XCTAssertTrue(divider.exists)
        let image = XCUIScreen.main.screenshot().image
        guard let cg = image.cgImage else { return XCTFail("Missing screenshot image") }
        let scale = CGFloat(cg.width) / image.size.width
        func pixel(at point: CGPoint) -> (r: Int, g: Int, b: Int) {
            var rgba = [UInt8](repeating: 0, count: 4)
            let space = CGColorSpaceCreateDeviceRGB()
            let ctx = CGContext(
                data: &rgba, width: 1, height: 1, bitsPerComponent: 8, bytesPerRow: 4, space: space,
                bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
            ctx.draw(cg, in: CGRect(x: -floor(point.x * scale), y: -(CGFloat(cg.height) - floor(point.y * scale) - 1),
                                    width: CGFloat(cg.width), height: CGFloat(cg.height)))
            return (Int(rgba[0]), Int(rgba[1]), Int(rgba[2]))
        }
        func distance(_ a: (r: Int, g: Int, b: Int), _ b: (r: Int, g: Int, b: Int)) -> Int {
            abs(a.r - b.r) + abs(a.g - b.g) + abs(a.b - b.b)
        }
        let sampleY = divider.frame.midY
        let sidebarColor = pixel(at: CGPoint(x: divider.frame.minX - 6, y: sampleY))
        let dividerColor = pixel(at: CGPoint(x: divider.frame.minX, y: sampleY))
        let detailColor = pixel(at: CGPoint(x: divider.frame.maxX + 6, y: sampleY))
        XCTAssertGreaterThan(distance(sidebarColor, detailColor), 12,
                             "Sidebar \(sidebarColor) should contrast with detail \(detailColor)")
        XCTAssertGreaterThan(distance(dividerColor, detailColor), 20,
                             "Divider \(dividerColor) should contrast with detail \(detailColor)")
        XCTAssertGreaterThan(distance(dividerColor, sidebarColor), 20,
                             "Divider \(dividerColor) should contrast with sidebar \(sidebarColor)")

        input.tap()
        XCTAssertTrue(app.keyboards.firstMatch.waitForExistence(timeout: 5))
        shot("tokyo-night-keyboard")
    }
}

final class ComposerPullRequestOverflowUITests: XCTestCase {
    func testOldestPullRequestAppearsInOverflow() throws {
        try XCTSkipUnless(UIDevice.current.userInterfaceIdiom == .phone, "Requires a phone-width composer")
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launchEnvironment["MU_DEMO_PACE_MS"] = "0"
        app.launchEnvironment["MU_DISABLE_ANIMATIONS"] = "1"
        app.launchArguments = ["-MuSampleAgent", "release-docs", "-MuSampleExtraPRs", "YES"]
        app.launch()

        let newest = app.buttons["sessionPrChip"]
        let overflow = app.buttons["sessionPrOverflow"]
        XCTAssertTrue(newest.wait(for: \.isHittable, toEqual: true, timeout: 10), app.debugDescription)
        XCTAssertTrue(overflow.wait(for: \.isHittable, toEqual: true, timeout: 5), app.debugDescription)
        shot("conversation-pr-overflow")

        app.textViews["input"].tap()
        XCTAssertTrue(app.keyboards.firstMatch.waitForExistence(timeout: 5))
        shot("conversation-pr-overflow-keyboard")
        overflow.tap()
        let oldest = app.descendants(matching: .any).matching(NSPredicate(format: "label == %@", "acme/orders#318")).firstMatch
        XCTAssertTrue(oldest.waitForExistence(timeout: 5), app.debugDescription)
        shot("conversation-pr-overflow-menu")
        oldest.tap()
        let body = app.tables["pullRequestDetail"].cells["prBody"].textViews.firstMatch
        XCTAssertTrue(body.waitForExistence(timeout: 10), app.debugDescription)
        XCTAssertTrue((body.value as? String)?.contains("Cursor paging") == true, body.debugDescription)
        shot("conversation-pr-overflow-detail")
    }
}
