import XCTest

final class PlansUITests: XCTestCase {
    private let app = XCUIApplication()

    private func launch() {
        continueAfterFailure = false
        app.launchArguments = ["-MuSampleAgent", "release-docs"]
        app.launch()
        XCTAssertTrue(transcript(containing: "RELEASING.md is written and linked").waitForExistence(timeout: 20))
    }

    private func transcript(containing text: String) -> XCUIElement {
        app.tables["transcript"].textViews.matching(NSPredicate(format: "value CONTAINS %@", text)).firstMatch
    }

    private func open(_ slash: String) {
        let input = app.textViews["input"]
        XCTAssertTrue(input.waitForExistence(timeout: 10))
        input.tap()
        input.typeText(slash)
        app.buttons["send"].tap()
        XCTAssertTrue(app.tables["parkedPlans"].waitForExistence(timeout: 15))
    }

    @discardableResult
    private func plan(_ id: String, contains text: String) -> XCUIElement {
        let row = app.tables["parkedPlans"].cells["parkedPlan-\(id)"]
        XCTAssertTrue(row.waitForExistence(timeout: 10))
        row.tap()
        let document = app.textViews["parkedPlanDocument"]
        XCTAssertTrue(document.waitForExistence(timeout: 10))
        let populated = XCTNSPredicateExpectation(predicate: NSPredicate(format: "value CONTAINS %@", text), object: document)
        XCTAssertEqual(XCTWaiter.wait(for: [populated], timeout: 10), .completed)
        return document
    }

    func testParkedPlanCanBeRefinedSavedReopenedAndApproved() {
        launch()
        open("/plans")
        shot("parked-plan-list")
        plan("release-checklist", contains: "Show what to check before tagging.")
        shot("parked-plan-preview")

        app.buttons["refineParkedPlan"].tap()
        let refine = app.alerts["Refine this plan?"]
        let field = refine.textFields["parkedPlanFeedback"]
        XCTAssertTrue(field.waitForExistence(timeout: 10))
        field.tap()
        field.typeText("Include rollback checks.")
        refine.buttons["Refine"].tap()
        let expand = app.buttons["expandQuestion"]
        XCTAssertTrue(expand.waitForExistence(timeout: 15), "The revision should return to the conversation's plan review")
        expand.tap()
        let sheet = app.otherElements["questionSheet"]
        XCTAssertTrue(sheet.waitForExistence(timeout: 10))
        let revision = sheet.staticTexts.matching(NSPredicate(format: "label CONTAINS %@", "Include rollback checks.")).firstMatch
        XCTAssertTrue(revision.waitForExistence(timeout: 10))
        shot("refined-plan-review")
        let park = sheet.buttons["option-0-0"]
        if !park.isHittable { sheet.scrollViews.firstMatch.swipeUp() }
        park.tap()
        sheet.buttons["submitRequest"].tap()
        XCTAssertTrue(sheet.waitForNonExistence(timeout: 15))
        XCTAssertTrue(transcript(containing: "Plan parked: Improve the release checklist").waitForExistence(timeout: 10))

        open("/plans")
        plan("release-checklist", contains: "Include rollback checks.")
        app.buttons["approveParkedPlan"].tap()
        let approval = app.alerts["Approve this plan?"]
        XCTAssertTrue(approval.waitForExistence(timeout: 10))
        approval.buttons["Cancel"].tap()
        XCTAssertTrue(app.textViews["parkedPlanDocument"].exists)
        app.buttons["approveParkedPlan"].tap()
        approval.buttons["Approve"].tap()
        XCTAssertTrue(transcript(containing: "Plan approved: Improve the release checklist").waitForExistence(timeout: 15))

        open("/plans")
        let table = app.tables["parkedPlans"]
        XCTAssertTrue(table.cells["parkedPlan-archive-cleanup"].waitForExistence(timeout: 10))
        XCTAssertFalse(table.cells["parkedPlan-release-checklist"].exists)
    }

    func testDeliverConfirmsThenReportsTheSampleWorktreeOutcome() {
        launch()
        open("/deliver")
        plan("archive-cleanup", contains: "Keep release history and build metadata.")
        app.buttons["deliverParkedPlan"].tap()
        let confirmation = app.alerts["Deliver in a worktree?"]
        XCTAssertTrue(confirmation.waitForExistence(timeout: 10))
        shot("delivery-worktree-confirmation")
        confirmation.buttons["Cancel"].tap()
        XCTAssertTrue(app.textViews["parkedPlanDocument"].exists)
        XCTAssertFalse(transcript(containing: "Sample delivery completed").exists)
        app.buttons["deliverParkedPlan"].tap()
        confirmation.buttons["Deliver"].tap()
        let outcome = transcript(containing: "Sample delivery completed")
        XCTAssertTrue(outcome.waitForExistence(timeout: 15))
        XCTAssertTrue((outcome.value as? String)?.contains("/home/demo/code/toolbox-archive-cleanup") ?? false)
        XCTAssertTrue((outcome.value as? String)?.contains("plan/archive-cleanup") ?? false)
        shot("delivery-worktree-outcome")
    }

    private func shot(_ name: String) {
        let evidence = XCTAttachment(screenshot: app.screenshot())
        evidence.name = name
        evidence.lifetime = .keepAlways
        add(evidence)
    }
}
