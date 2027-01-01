import UIKit
import XCTest
@testable import MuSpike

@MainActor
final class DraftArchiveUnitTests: XCTestCase {
    private var directory: URL!
    private let key = SessionKey(scope: "me@host:22/default", id: "01abc")

    override func setUp() {
        super.setUp()
        directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString, isDirectory: true)
    }

    override func tearDown() {
        try? FileManager.default.removeItem(at: directory)
        super.tearDown()
    }

    private func image() throws -> Attachment {
        let picture = UIGraphicsImageRenderer(size: CGSize(width: 8, height: 8)).image { context in
            UIColor.red.setFill()
            context.fill(CGRect(x: 0, y: 0, width: 8, height: 8))
        }
        return try XCTUnwrap(Attachment.make(picture))
    }

    /// A new store over the same directory stands in for the app after a relaunch.
    private func relaunched() -> DraftStore { DraftStore(archive: DraftArchive(directory: directory)) }

    func testUnsentTextAndImagesSurviveARelaunch() throws {
        let store = relaunched()
        let draft = ComposerDraft(text: "half written\npasted", pasted: [NSRange(location: 13, length: 6)], literal: true)
        let attachment = try image()
        store.save(key, text: draft, attachments: [attachment])
        store.flush()

        let after = relaunched()
        XCTAssertEqual(after.text(key), draft)
        XCTAssertEqual(after.attachments(key).map(\.data), [attachment.data])
        XCTAssertEqual(after.text(SessionKey(scope: "other@host:22/default", id: "01abc")), ComposerDraft())

        let names = try FileManager.default.contentsOfDirectory(atPath: directory.path)
        XCTAssertEqual(Set(names).count, 2, "index and one image: \(names)")
        let values = try directory.resourceValues(forKeys: [.isExcludedFromBackupKey])
        XCTAssertEqual(values.isExcludedFromBackup, true)
    }

    func testSentDraftIsGoneAfterARelaunch() throws {
        let store = relaunched()
        store.save(key, text: ComposerDraft(text: "send me"), attachments: [try image()])
        store.save(key, text: ComposerDraft(), attachments: [])
        store.flush()

        let after = relaunched()
        XCTAssertEqual(after.text(key), ComposerDraft())
        XCTAssertTrue(after.attachments(key).isEmpty)
        let names = try FileManager.default.contentsOfDirectory(atPath: directory.path)
        XCTAssertEqual(names, ["index.json"], "the sent image is deleted")
    }

    func testSampleSessionsStayInMemory() {
        let sample = SessionKey(scope: "sample", id: "notes-sync")
        let store = relaunched()
        store.save(sample, text: ComposerDraft(text: "demo"), attachments: [])
        store.flush()
        XCTAssertEqual(store.text(sample).text, "demo")
        XCTAssertEqual(relaunched().text(sample), ComposerDraft())
    }
}
