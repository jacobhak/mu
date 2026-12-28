import XCTest

/// Transcript scroll-performance benchmark driven by `ios/scripts/measure-scroll.sh`.
/// Excluded from the default PR UI-test suite in `ios/scripts/uitest.sh`.
final class ScrollBenchmarkUITests: XCTestCase {
    private var app = XCUIApplication()

    override func setUp() {
        continueAfterFailure = false
        app = XCUIApplication()
    }

    private func outputDir() -> URL {
        let env = ProcessInfo.processInfo.environment["MU_SCROLL_BENCH_DIR"] ?? "/tmp/mu-scroll-bench"
        let url = URL(fileURLWithPath: env, isDirectory: true)
        try? FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        return url
    }

    private func launchBench(scenario: String, paceMs: Int = 0) -> (XCUIElement, URL) {
        let out = outputDir().appendingPathComponent("\(scenario).json")
        try? FileManager.default.removeItem(at: out)
        app.launchEnvironment["MU_DEMO_SCROLL_BENCH"] = "1"
        app.launchEnvironment["MU_DEMO_PACE_MS"] = String(paceMs)
        app.launchEnvironment["MU_SCROLL_METRICS"] = "1"
        app.launchEnvironment["MU_SCROLL_METRICS_SCENARIO"] = scenario
        app.launchEnvironment["MU_SCROLL_METRICS_PATH"] = out.path
        app.launchArguments = ["-MuSampleAgent", "scroll-bench"]
        app.launch()
        let table = app.tables["transcript"]
        XCTAssertTrue(table.waitForExistence(timeout: 25), "transcript table did not appear")
        XCTAssertTrue(app.textViews["input"].waitForExistence(timeout: 15), "composer input did not appear")
        XCTAssertTrue(table.cells.firstMatch.waitForExistence(timeout: 15), "transcript cells did not appear")
        return (table, out)
    }

    /// Drag endpoints stay above the floating composer dock so gestures hit the transcript table.
    private func flingUp(in table: XCUIElement, count: Int) {
        let from = table.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.25))
        let to = table.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.62))
        for _ in 0..<count {
            from.press(forDuration: 0.02, thenDragTo: to, withVelocity: .fast, thenHoldForDuration: 0)
            RunLoop.current.run(until: Date().addingTimeInterval(0.3))
        }
    }

    private func flingDown(in table: XCUIElement, count: Int) {
        let from = table.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.62))
        let to = table.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.25))
        for _ in 0..<count {
            from.press(forDuration: 0.02, thenDragTo: to, withVelocity: .fast, thenHoldForDuration: 0)
            RunLoop.current.run(until: Date().addingTimeInterval(0.3))
        }
    }

    private func assertReport(at url: URL, requireScrollingFrames: Bool = true) throws -> [String: Any] {
        let deadline = Date().addingTimeInterval(5)
        while !FileManager.default.fileExists(atPath: url.path) && Date() < deadline {
            RunLoop.current.run(until: Date().addingTimeInterval(0.1))
        }
        let data = try Data(contentsOf: url)
        let attachment = XCTAttachment(data: data, uniformTypeIdentifier: "public.json")
        attachment.name = url.lastPathComponent
        attachment.lifetime = .keepAlways
        add(attachment)
        let json = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
        let overall = try XCTUnwrap(json["overall"] as? [String: Any])
        XCTAssertGreaterThan((overall["frames"] as? Int) ?? 0, 0, "no frames recorded in overall window")
        if requireScrollingFrames {
            let scrolling = try XCTUnwrap(json["scrolling"] as? [String: Any])
            XCTAssertGreaterThan((scrolling["frames"] as? Int) ?? 0, 0, "no frames recorded in scrolling window")
        }
        return json
    }

    func test01ScrollBackThroughHistory() throws {
        let (table, out) = launchBench(scenario: "scroll_back_history", paceMs: 0)
        flingUp(in: table, count: 8)
        let json = try assertReport(at: out, requireScrollingFrames: true)
        XCTAssertGreaterThanOrEqual((json["prepends"] as? Int) ?? 0, 1, "expected at least one history page prepend")
    }

    func test02ScrollForwardThroughLoadedHistory() throws {
        let (table, out) = launchBench(scenario: "scroll_forward", paceMs: 0)
        app.buttons["more"].tap()
        let top = app.buttons["Top of Transcript"]
        if top.waitForExistence(timeout: 5) {
            top.tap()
        } else {
            let menuTop = app.menuItems["Top of Transcript"]
            XCTAssertTrue(menuTop.waitForExistence(timeout: 5))
            menuTop.tap()
        }
        flingDown(in: table, count: 6)
        _ = try assertReport(at: out, requireScrollingFrames: true)
    }

    func test03StreamingAutoFollow() throws {
        let (table, out) = launchBench(scenario: "streaming_autofollow", paceMs: 360)
        let input = app.textViews["input"]
        input.tap()
        input.typeText("stream bench")
        app.buttons["send"].tap()
        table.coordinate(withNormalizedOffset: CGVector(dx: 0.02, dy: 0.25)).tap()
        // Let the scripted stream run without accessibility-tree polling, then verify completion and flush.
        RunLoop.current.run(until: Date().addingTimeInterval(8.0))
        let done = table.textViews.matching(NSPredicate(format: "value CONTAINS 'Done streaming benchmark payload.'")).firstMatch
        XCTAssertTrue(done.waitForExistence(timeout: 15), "streaming benchmark payload did not finish")
        let json = try assertReport(at: out, requireScrollingFrames: false)
        XCTAssertGreaterThan((json["stream_ticks"] as? Int) ?? 0, 0, "expected streaming tail updates")
    }

    func test04ScrollWhileStreaming() throws {
        let (table, out) = launchBench(scenario: "scroll_while_streaming", paceMs: 600)
        let input = app.textViews["input"]
        input.tap()
        input.typeText("stream bench")
        app.buttons["send"].tap()
        table.coordinate(withNormalizedOffset: CGVector(dx: 0.02, dy: 0.25)).tap()
        let started = table.textViews.matching(NSPredicate(format: "value CONTAINS 'Streaming scroll benchmark'")).firstMatch
        XCTAssertTrue(started.waitForExistence(timeout: 15), "streaming did not start")
        flingUp(in: table, count: 3)
        flingDown(in: table, count: 3)
        flingUp(in: table, count: 2)
        flingDown(in: table, count: 2)
        let done = table.textViews.matching(NSPredicate(format: "value CONTAINS 'Done streaming benchmark payload.'")).firstMatch
        XCTAssertTrue(done.waitForExistence(timeout: 25), "streaming benchmark payload did not finish")
        let json = try assertReport(at: out, requireScrollingFrames: true)
        XCTAssertGreaterThan((json["stream_ticks"] as? Int) ?? 0, 0, "expected streaming tail updates")
    }
}
