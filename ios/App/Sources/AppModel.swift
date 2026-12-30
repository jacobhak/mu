import UIKit

struct ConnectionParams {
    var host: String
    var port: UInt16
    var user: String
    var pin: String
    var profile: String
}

final class AppModel {
    static let shared = AppModel()

    let queue = DispatchQueue(label: "mu.client", qos: .userInitiated)
    /// Host calls that wait on the network (history pages, model lists, artifacts): they never hold up polling.
    private let slow = DispatchQueue(label: "mu.client.slow", qos: .userInitiated, attributes: .concurrent)
    private(set) var client: MobileClient?
    private(set) var isDemo = false
    private var clientWaiters: [(Result<MobileClient, Error>) -> Void] = []

    func startSample(_ completion: @escaping (Result<Overview, Error>) -> Void) {
        queue.async {
            let result = Result { () throws -> (MobileClient, Overview) in
                let sample = try MobileClient.sampleWorkspace()
                return (sample, try sample.agentOverview())
            }
            DispatchQueue.main.async {
                completion(result.map { sample, agents in
                    self.client = sample
                    self.isDemo = true
                    return agents
                })
            }
        }
    }

    /// A second client for a move's destination; the app's own connection stays as it is until `adopt`.
    func destinationClient(for saved: SavedConnection?) throws -> MobileClient {
        guard let saved else { return try MobileClient.sampleStagingWorkspace() }
        guard var stored = try IdentityStore.load() else {
            throw MobileError.Failed(message: "This device has no SSH key yet")
        }
        defer { stored.wipe() }
        let client = try MobileClient.fromKey(data: stored, passphrase: nil)
        _ = try client.connect(host: saved.host, port: saved.port, user: saved.user, pin: saved.pin, profile: saved.profile)
        return client
    }

    /// Makes a client the app's connection, after a move, and lets go of the one it replaces.
    func adopt(_ replacement: MobileClient, sample: Bool) {
        let previous = client
        client = replacement
        isDemo = sample
        queue.async { previous?.disconnect() }
    }

    func leaveSample() {
        guard isDemo else { return }
        client = nil
        isDemo = false
    }

    /// Smoke runs use an ephemeral key and never touch the Keychain.
    var isEphemeral: Bool {
        #if DEBUG
        #if targetEnvironment(simulator)
        if ProcessInfo.processInfo.environment["MU_SIM_IDENTITY"] != nil { return true }
        #endif
        return ProcessInfo.processInfo.arguments.contains("-MuSmoke")
        #else
        return false
        #endif
    }

    func makeClient() throws -> MobileClient {
        if let client { return client }
        guard clientWaiters.isEmpty else { throw MobileError.Failed(message: "The device key is still loading") }
        let created = try loadClient()
        client = created
        return created
    }

    /// A client with the device key for work that must not disturb the open connection, such as push enrollment.
    /// Call it off the main thread; it reads the Keychain.
    func makeAuxiliaryClient() throws -> MobileClient {
        if isEphemeral { return try MobileClient() }
        guard var stored = try IdentityStore.load() else {
            throw MobileError.Failed(message: "There is no device key yet. Connect once first.")
        }
        defer { stored.wipe() }
        return try MobileClient.fromKey(data: stored, passphrase: nil)
    }

    private func prepareClient(_ completion: @escaping (Result<MobileClient, Error>) -> Void) {
        if let client {
            completion(.success(client))
            return
        }
        clientWaiters.append(completion)
        guard clientWaiters.count == 1 else { return }
        queue.async {
            let result = Result { try self.loadClient() }
            DispatchQueue.main.async {
                let prepared: Result<MobileClient, Error> = self.client.map(Result.success) ?? result
                if case .success(let client) = prepared { self.client = client }
                let waiters = self.clientWaiters
                self.clientWaiters.removeAll()
                for waiter in waiters { waiter(prepared) }
            }
        }
    }

    // Generates only when the Keychain has no identity; an unreadable one is an error, never regenerated.
    private func loadClient() throws -> MobileClient {
        #if DEBUG && targetEnvironment(simulator)
        if let key = ProcessInfo.processInfo.environment["MU_SIM_IDENTITY"], var data = Data(base64Encoded: key) {
            defer { data.wipe() }
            return try MobileClient.fromKey(data: data, passphrase: nil)
        }
        #endif
        if isEphemeral { return try MobileClient() }
        if var stored = try IdentityStore.load() {
            defer { stored.wipe() }
            return try MobileClient.fromKey(data: stored, passphrase: nil)
        }
        let created = try MobileClient()
        var raw = try created.privateKey()
        defer { raw.wipe() }
        try IdentityStore.add(raw)
        return created
    }

    /// Replaces the stored identity with an imported OpenSSH Ed25519 key. Callers must confirm first.
    func importIdentity(_ data: Data, passphrase: String?, completion: @escaping (Result<String, Error>) -> Void) {
        precondition(!isEphemeral)
        queue.async {
            let result = Result { () throws -> (MobileClient, String) in
                let imported = try MobileClient.fromKey(data: data, passphrase: passphrase)
                let publicKey = try imported.publicKey()
                var raw = try imported.privateKey()
                defer { raw.wipe() }
                try IdentityStore.replace(raw)
                return (imported, publicKey)
            }
            DispatchQueue.main.async {
                completion(result.map { client, publicKey in
                    self.detach()
                    self.client = client
                    return publicKey
                })
            }
        }
    }

    func saveConnection(_ params: ConnectionParams, name: String) {
        guard !isEphemeral, !SavedConnection.isLoopback(params.host) else { return }
        ConnectionStore.save(SavedConnection(
            name: name, host: params.host, port: params.port, user: params.user,
            pin: params.pin, profile: params.profile))
    }

    #if DEBUG
    func publicKey() throws -> String { try makeClient().publicKey() }
    #endif

    func publicKey(completion: @escaping (Result<String, Error>) -> Void) {
        prepareClient { result in completion(result.flatMap { client in Result { try client.publicKey() } }) }
    }

    func connect(_ params: ConnectionParams, started: @escaping () -> Void,
                 completion: @escaping (Result<Overview, Error>) -> Void) {
        prepareClient { prepared in
            switch prepared {
            case .success(let client):
                self.queue.async {
                    let result = Result {
                        try client.connect(
                            host: params.host, port: params.port, user: params.user,
                            pin: params.pin, profile: params.profile)
                    }
                    DispatchQueue.main.async { completion(result) }
                }
                started()
            case .failure(let error):
                completion(.failure(error))
            }
        }
    }

    func run(_ work: @escaping (MobileClient) throws -> Void, completion: @escaping (Error?) -> Void) {
        guard let client else {
            completion(NSError(domain: "mu", code: 1, userInfo: [NSLocalizedDescriptionKey: "Not connected"]))
            return
        }
        queue.async {
            let err: Error?
            do { try work(client); err = nil } catch { err = error }
            DispatchQueue.main.async { completion(err) }
        }
    }

    func call<T>(_ work: @escaping (MobileClient) throws -> T, completion: @escaping (Result<T, Error>) -> Void) {
        guard let client else {
            completion(.failure(NSError(domain: "mu", code: 1, userInfo: [NSLocalizedDescriptionKey: "Not connected"])))
            return
        }
        slow.async {
            let result = Result { try work(client) }
            DispatchQueue.main.async { completion(result) }
        }
    }

    func changedSnapshot(_ completion: @escaping (Snapshot?) -> Void) {
        guard let client else { return }
        queue.async {
            let s = client.changedSnapshot()
            DispatchQueue.main.async { completion(s) }
        }
    }

    func detach() {
        guard let client else { return }
        queue.async { client.detach() }
    }
}

func presentError(_ error: Error, from vc: UIViewController, title: String = "Error") {
    let alert = UIAlertController(title: title, message: String(describing: error), preferredStyle: .alert)
    alert.addAction(UIAlertAction(title: "OK", style: .default))
    vc.present(alert, animated: true)
}
