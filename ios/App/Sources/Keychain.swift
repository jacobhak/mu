import Foundation
import Security

struct KeychainError: Error, CustomStringConvertible {
    let status: OSStatus
    var description: String { "Keychain error \(status)" }
}

/// The SSH identity: one OpenSSH private key in the device-only Keychain.
/// `add` never overwrites; `replace` is for an explicit user-confirmed import.
enum IdentityStore {
    private static let base: [String: Any] = [
        kSecClass as String: kSecClassGenericPassword,
        kSecAttrService as String: "mu.ssh.identity",
        kSecAttrAccount as String: "default",
    ]

    static func load() throws -> Data? {
        var query = base
        query[kSecReturnData as String] = true
        query[kSecMatchLimit as String] = kSecMatchLimitOne
        var out: CFTypeRef?
        let status = SecItemCopyMatching(query as CFDictionary, &out)
        if status == errSecItemNotFound { return nil }
        guard status == errSecSuccess, let data = out as? Data else { throw KeychainError(status: status) }
        return data
    }

    static func add(_ key: Data) throws {
        var item = base
        item[kSecValueData as String] = key
        item[kSecAttrAccessible as String] = kSecAttrAccessibleWhenUnlockedThisDeviceOnly
        item[kSecAttrSynchronizable as String] = false
        let status = SecItemAdd(item as CFDictionary, nil)
        guard status == errSecSuccess else { throw KeychainError(status: status) }
    }

    static func replace(_ key: Data) throws {
        let status = SecItemUpdate(base as CFDictionary, [kSecValueData as String: key] as CFDictionary)
        if status == errSecItemNotFound { return try add(key) }
        guard status == errSecSuccess else { throw KeychainError(status: status) }
    }
}

extension Data {
    mutating func wipe() { resetBytes(in: 0..<count) }
}

/// Named connections. Holds no secrets: the pin is a public host-key fingerprint.
struct SavedConnection: Codable, Equatable {
    var name: String
    var host: String
    var port: UInt16
    var user: String
    var pin: String
    var profile: String

    static func isLoopback(_ host: String) -> Bool {
        ["127.0.0.1", "localhost", "::1"].contains(host.lowercased())
    }
}

enum ConnectionStore {
    private static let key = "mu.savedConnections"

    static func all() -> [SavedConnection] {
        guard let data = UserDefaults.standard.data(forKey: key),
              let list = try? JSONDecoder().decode([SavedConnection].self, from: data) else { return [] }
        return list
    }

    /// Upserts by name.
    static func save(_ c: SavedConnection) {
        var list = all().filter { $0.name != c.name }
        list.append(c)
        write(list)
    }

    static func delete(name: String) { write(all().filter { $0.name != name }) }

    private static func write(_ list: [SavedConnection]) {
        if let data = try? JSONEncoder().encode(list) { UserDefaults.standard.set(data, forKey: key) }
    }
}
