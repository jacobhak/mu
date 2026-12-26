import XCTest
@testable import MuSpike

@MainActor
final class OnboardingUnitTests: XCTestCase {
    func testConnectionFailuresSayWhatToDoWithoutSuggestingANewFingerprint() throws {
        let missing = try XCTUnwrap(HostGuide.recovery(for: "mu exited with status 127: bash: mu: command not found"))
        XCTAssertTrue(missing.contains("PATH"))
        let refused = try XCTUnwrap(HostGuide.recovery(for: "connect to h:22: the server refused the key for user u"))
        XCTAssertTrue(refused.contains("authorized_keys"))
        let changed = try XCTUnwrap(HostGuide.recovery(for: "host key mismatch: expected a, the server presented b"))
        XCTAssertTrue(changed.contains("Do not replace the fingerprint"))
        XCTAssertNil(HostGuide.recovery(for: "something else"))
    }

    func testOnlyANewProfileGetsTheSetupChecklist() throws {
        let host = SettingsHost(client: try MobileClient.sampleWorkspace(), scope: "sample")
        let offer = ModelsImportOffer(source: "pi", lines: [], modelsPath: "", preview: nil)
        func rows(newProfile: Bool) -> [String?] {
            let setup = HostSetupViewController(host: host, scope: "sample")
            let table: UITableView = setup.tableView
            setup.show(OnboardingState(newProfile: newProfile, permissionRequired: false, savedPermission: "ask",
                                       permissionsFlag: nil, defaultModel: nil, readyModel: nil,
                                       problem: "Sign in", canSend: false), offers: [offer])
            return (0..<setup.numberOfSections(in: table)).flatMap { section in
                (0..<setup.tableView(table, numberOfRowsInSection: section)).map {
                    setup.tableView(table, cellForRowAt: IndexPath(row: $0, section: section)).accessibilityIdentifier
                }
            }
        }
        XCTAssertEqual(rows(newProfile: false), ["setupStatus", "setupModel", "setupAccounts", "setupCheck"])
        XCTAssertTrue(rows(newProfile: true).contains("setupPermissions"))
        XCTAssertTrue(rows(newProfile: true).contains("setupImport-pi"))
    }

    func testFirstModelOffersRolesAndLeavesOutHiddenModels() {
        let choices = [ModelChoice(id: "@fast", detail: "", hidden: nil),
                       ModelChoice(id: "p/shown", detail: "", hidden: false),
                       ModelChoice(id: "p/hidden", detail: "", hidden: true)]
        XCTAssertEqual(HostModelPicker.offered(choices).map(\.id), ["@fast", "p/shown"])
    }

    func testGuideCopiesThisDevicesKeyIntoAuthorizedKeys() throws {
        let row = try XCTUnwrap(HostGuide.sections(publicKey: "ssh-ed25519 AAAA phone\n")
            .flatMap(\.rows).first { $0.identifier == "guideAuthorize" })
        XCTAssertEqual(row.copy, "mkdir -p ~/.ssh && chmod 700 ~/.ssh && echo 'ssh-ed25519 AAAA phone' >> ~/.ssh/authorized_keys")
    }
}
