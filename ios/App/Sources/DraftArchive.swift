import CryptoKit
import UIKit

/// Unsent composer text and images per session, kept in a protected, non-backed-up directory so they survive the
/// app being terminated. Only the main thread reads and changes it; files are written on a background queue.
final class DraftArchive {
    static let shared = DraftArchive(directory: defaultDirectory)

    private static var defaultDirectory: URL? {
        #if DEBUG
        // UI tests against a real host share one simulator container and must not inherit each other's drafts.
        if ProcessInfo.processInfo.environment["MU_REAL_HOST"] != nil,
           !ProcessInfo.processInfo.arguments.contains("-MuPersistDrafts") { return nil }
        #endif
        return FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first?
            .appendingPathComponent("Drafts", isDirectory: true)
    }

    private struct Entry: Codable {
        var scope: String
        var id: String
        var text: String
        var pasted: [[Int]]
        var literal: Bool
        var images: [String]
    }

    private struct Images {
        let attachments: [Attachment]
        let names: [String]
    }

    private let directory: URL?
    private var texts: [SessionKey: ComposerDraft] = [:]
    private var images: [SessionKey: Images] = [:]
    /// False until the index has been read; nothing is written before then, so a read that failed (the device was
    /// locked) cannot be overwritten with nothing.
    private var loaded = false
    private let io = DispatchQueue(label: "mu.drafts", qos: .utility)
    private let lock = NSLock()
    private var pending: (entries: [Entry], files: [String: Data])?

    init(directory: URL?) { self.directory = directory }

    /// The demo's sessions and a disabled archive keep drafts only in the owning `DraftStore`.
    func persists(_ key: SessionKey) -> Bool { directory != nil && key.scope != "sample" }

    func text(_ key: SessionKey) -> ComposerDraft? {
        load()
        return texts[key]
    }

    func attachments(_ key: SessionKey) -> [Attachment]? {
        load()
        return images[key]?.attachments
    }

    func set(text: ComposerDraft?, attachments: [Attachment]?, for key: SessionKey) {
        load()
        let text = text?.text.isEmpty == false ? text : nil
        let attachments = attachments?.isEmpty == false ? attachments : nil
        let old = images[key]
        let sameImages = old?.attachments.map(\.data) == attachments?.map(\.data)
        guard texts[key] != text || !sameImages else { return }
        texts[key] = text
        if !sameImages {
            images[key] = attachments.map { list in
                Images(attachments: list, names: list.map { SHA256.hash(data: $0.data).map { String(format: "%02x", $0) }.joined() + ".jpg" })
            }
        }
        save()
    }

    /// Blocks until every change so far is on disk.
    func flush() { io.sync {} }

    private func load() {
        guard !loaded, let directory else { return }
        let index = directory.appendingPathComponent("index.json")
        let entries: [Entry]
        if FileManager.default.fileExists(atPath: index.path) {
            guard let data = try? Data(contentsOf: index), let decoded = try? JSONDecoder().decode([Entry].self, from: data) else {
                return
            }
            entries = decoded
        } else {
            entries = []
        }
        loaded = true
        for entry in entries {
            let key = SessionKey(scope: entry.scope, id: entry.id)
            if !entry.text.isEmpty, texts[key] == nil {
                texts[key] = ComposerDraft(
                    text: entry.text, pasted: entry.pasted.compactMap { $0.count == 2 ? NSRange(location: $0[0], length: $0[1]) : nil },
                    literal: entry.literal)
            }
            let list = entry.images.compactMap { name -> (Attachment, String)? in
                guard let data = try? Data(contentsOf: directory.appendingPathComponent(name)),
                      let thumbnail = UIImage(data: data) else { return nil }
                return (Attachment(thumbnail: thumbnail, data: data), name)
            }
            if !list.isEmpty, images[key] == nil { images[key] = Images(attachments: list.map(\.0), names: list.map(\.1)) }
        }
    }

    private func save() {
        guard loaded, directory != nil else { return }
        var entries: [Entry] = []
        var files: [String: Data] = [:]
        for key in Set(texts.keys).union(images.keys) where persists(key) {
            let text = texts[key] ?? ComposerDraft()
            let stored = images[key]
            for (name, attachment) in zip(stored?.names ?? [], stored?.attachments ?? []) { files[name] = attachment.data }
            entries.append(Entry(
                scope: key.scope, id: key.id, text: text.text, pasted: text.pasted.map { [$0.location, $0.length] },
                literal: text.literal, images: stored?.names ?? []))
        }
        lock.lock()
        let scheduled = pending != nil
        pending = (entries, files)
        lock.unlock()
        if !scheduled { io.async { [weak self] in self?.write() } }
    }

    private func write() {
        lock.lock()
        let next = pending
        pending = nil
        lock.unlock()
        guard let next, var directory else { return }
        let manager = FileManager.default
        do {
            if !manager.fileExists(atPath: directory.path) {
                try manager.createDirectory(at: directory, withIntermediateDirectories: true)
                var values = URLResourceValues()
                values.isExcludedFromBackup = true
                try directory.setResourceValues(values)
            }
            for (name, data) in next.files where !manager.fileExists(atPath: directory.appendingPathComponent(name).path) {
                try data.write(to: directory.appendingPathComponent(name), options: [.atomic, .completeFileProtection])
            }
            try JSONEncoder().encode(next.entries)
                .write(to: directory.appendingPathComponent("index.json"), options: [.atomic, .completeFileProtection])
            for name in try manager.contentsOfDirectory(atPath: directory.path)
            where name.hasSuffix(".jpg") && next.files[name] == nil {
                try? manager.removeItem(at: directory.appendingPathComponent(name))
            }
        } catch {
            NSLog("mu: saving drafts failed: %@", String(describing: error))
        }
    }
}
