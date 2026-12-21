import UIKit
import UserNotifications

/// What a notification carries: two opaque IDs, nothing about the session.
struct PushTap: Equatable {
    let registration: String
    let event: String

    init(registration: String, event: String) {
        self.registration = registration
        self.event = event
    }

    /// The top-level `registration` and `event` strings of the notification, each a UUID; anything else is not ours.
    init?(userInfo: [AnyHashable: Any]) {
        guard let registration = userInfo["registration"] as? String, let event = userInfo["event"] as? String,
              Self.isUUID(registration), Self.isUUID(event) else { return nil }
        self.init(registration: registration, event: event)
    }

    /// Deep link from the Web Push PWA: `mu://push?registration=<uuid>&event=<uuid>`.
    init?(url: URL) {
        guard url.scheme?.lowercased() == "mu",
              url.host?.lowercased() == "push",
              let items = URLComponents(url: url, resolvingAgainstBaseURL: false)?.queryItems,
              let registration = items.first(where: { $0.name == "registration" })?.value,
              let event = items.first(where: { $0.name == "event" })?.value,
              Self.isUUID(registration), Self.isUUID(event) else { return nil }
        self.init(registration: registration.lowercased(), event: event.lowercased())
    }

    private static func isUUID(_ text: String) -> Bool {
        text.count == 36 && UUID(uuidString: text) != nil
    }
}

enum PushKind: String, Codable, Equatable {
    case apns
    case web
}

/// One saved connection's notification registration. The ID is generated when the person enables notifications and
/// never reused after they are disabled.
struct PushRegistration: Codable, Equatable {
    /// Lowercase, as the broker routes it.
    var registration: String
    /// Where it was enrolled. A saved connection with the same name but another address, account, profile or host
    /// key is not trusted with it: no token or event goes there until the person removes the registration.
    var destination: String
    /// Why the last refresh failed. Nothing enrolls again on its own: the person disables and enables.
    var attention: String?
    /// Delivery channel; `nil` means `.apns`.
    var kind: PushKind?

    var effectiveKind: PushKind { kind ?? .apns }
}

extension SavedConnection {
    var pushDestination: String { "\(user)@\(host):\(port)/\(profile)#\(pin)" }
}

/// Registrations by saved connection name. Holds no tokens and no secrets.
struct PushStore {
    private let defaults: UserDefaults
    private let key = "mu.push.registrations"

    init(defaults: UserDefaults = .standard) { self.defaults = defaults }

    static let standard = PushStore()

    func all() -> [String: PushRegistration] {
        guard let data = defaults.data(forKey: key),
              let list = try? JSONDecoder().decode([String: PushRegistration].self, from: data) else { return [:] }
        return list
    }

    func registration(for connection: String) -> PushRegistration? { all()[connection] }

    func connection(forRegistration registration: String) -> String? {
        all().first { $0.value.registration.caseInsensitiveCompare(registration) == .orderedSame }?.key
    }

    func set(_ entry: PushRegistration, for connection: String) {
        var list = all()
        list[connection] = entry
        write(list)
    }

    func remove(for connection: String) {
        var list = all()
        list[connection] = nil
        write(list)
    }

    private func write(_ list: [String: PushRegistration]) {
        if let data = try? JSONEncoder().encode(list) { defaults.set(data, forKey: key) }
    }
}

enum PushError: Error, CustomStringConvertible {
    case unavailable, denied, noToken, unknownRegistration, moved, busy

    var description: String {
        switch self {
        case .unavailable: return "This build has no push entitlement. See ios/README.md to build one."
        case .denied: return "Notifications are off for mu. Allow them in Settings."
        case .noToken: return "Apple did not return a device token. Check the network and the app's push entitlement."
        case .unknownRegistration: return "This device no longer has the registration this notification names."
        case .busy: return "Another notification change for this connection is still running."
        case .moved:
            return "This connection now points to a different host or host key than the one this device registered with. Remove the registration here, then enable notifications again."
        }
    }
}

enum PushCapability {
    /// Whether this build is signed with the native APNs entitlement (`MU_PUSH_ENABLED = YES`).
    static var isAvailable: Bool {
        #if DEBUG
        if PushFixture.active { return true }
        #endif
        return (Bundle.main.object(forInfoDictionaryKey: "MUPushEnabled") as? String) == "YES"
    }
}

/// Where a tapped notification is opened; the Connect screen.
protocol PushRouting: AnyObject {
    func openPush(_ tap: PushTap)
}

/// Enrollment, refresh and tap routing. Holds the APNs token in memory only, and never logs it.
final class PushCoordinator: NSObject, UNUserNotificationCenterDelegate {
    static let shared = PushCoordinator()

    private let store = PushStore.standard
    private(set) var token: String?
    private var waiters: [(Result<String, Error>) -> Void] = []
    private var waitGeneration = 0
    /// Connections with an enroll, remove or refresh under way; one at a time, so a late refresh never follows a remove.
    private var inFlight: Set<String> = []

    /// A tapped notification not yet opened. It stays until it opens or the person dismisses it.
    private(set) var pendingTap: PushTap?
    weak var router: PushRouting? {
        didSet { deliverPending() }
    }

    // MARK: registration state

    func registration(for connection: SavedConnection) -> PushRegistration? {
        store.registration(for: connection.name)
    }

    var hasApnsRegistrations: Bool {
        store.all().values.contains { $0.effectiveKind == .apns }
    }

    func connection(forRegistration registration: String) -> SavedConnection? {
        guard let name = store.connection(forRegistration: registration) else { return nil }
        #if DEBUG
        if PushFixture.active, name == PushFixture.connection.name { return PushFixture.connection }
        #endif
        return ConnectionStore.all().first { $0.name == name }
    }

    // MARK: device token

    /// Asks for permission and a token; the answer comes through `didRegister`.
    private func requestToken(_ done: @escaping (Result<String, Error>) -> Void) {
        if let token {
            done(.success(token))
            return
        }
        guard PushCapability.isAvailable else {
            done(.failure(PushError.unavailable))
            return
        }
        #if DEBUG
        if PushFixture.active {
            token = PushFixture.token
            done(.success(PushFixture.token))
            return
        }
        #endif
        UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound]) { granted, error in
            DispatchQueue.main.async {
                if let error {
                    done(.failure(error))
                } else if !granted {
                    done(.failure(PushError.denied))
                } else {
                    self.waiters.append(done)
                    guard self.waiters.count == 1 else { return }
                    self.waitGeneration += 1
                    let generation = self.waitGeneration
                    UIApplication.shared.registerForRemoteNotifications()
                    DispatchQueue.main.asyncAfter(deadline: .now() + 20) {
                        guard generation == self.waitGeneration else { return }
                        self.finishWaiters(.failure(PushError.noToken))
                    }
                }
            }
        }
    }

    private func finishWaiters(_ result: Result<String, Error>) {
        let pending = waiters
        waiters = []
        waitGeneration += 1
        for waiter in pending { waiter(result) }
    }

    func didRegister(deviceToken data: Data) {
        let hex = data.map { String(format: "%02x", $0) }.joined()
        let changed = token != nil && token != hex
        token = hex
        finishWaiters(.success(hex))
        if changed { for connection in ConnectionStore.all() { refresh(connection) } }
    }

    func didFailToRegister(_ error: Error) {
        finishWaiters(.failure(error))
    }

    /// On launch, a device that has registrations asks for its token again: Apple may have changed it.
    func launched(_ application: UIApplication) {
        guard PushCapability.isAvailable, hasApnsRegistrations else { return }
        #if DEBUG
        if PushFixture.active { return }
        #endif
        application.registerForRemoteNotifications()
    }

    // MARK: enable, disable, refresh

    /// Works on a connection of its own, so the open one is never disturbed.
    private func onSeparateConnection<T>(
        _ connection: SavedConnection, _ work: @escaping (MobileClient) throws -> T,
        done: @escaping (Result<T, Error>) -> Void
    ) {
        #if DEBUG
        if PushFixture.active {
            AppModel.shared.call(work, completion: done)
            return
        }
        #endif
        DispatchQueue.global(qos: .userInitiated).async {
            let result = Result { () throws -> T in
                let client = try AppModel.shared.makeAuxiliaryClient()
                defer { client.disconnect() }
                _ = try client.connect(
                    host: connection.host, port: connection.port, user: connection.user,
                    pin: connection.pin, profile: connection.profile)
                return try work(client)
            }
            DispatchQueue.main.async { done(result) }
        }
    }

    /// Registers this device with the connection's broker under a fresh ID.
    func enable(_ connection: SavedConnection, completion: @escaping (Result<Void, Error>) -> Void) {
        if let entry = registration(for: connection) {
            completion(entry.destination == connection.pushDestination ? .success(()) : .failure(PushError.moved))
            return
        }
        guard inFlight.insert(connection.name).inserted else {
            completion(.failure(PushError.busy))
            return
        }
        requestToken { [self] result in
            switch result {
            case .failure(let error):
                inFlight.remove(connection.name)
                completion(.failure(error))
            case .success(let token):
                #if DEBUG
                let id = PushFixture.active ? PushFixture.registration : UUID().uuidString.lowercased()
                #else
                let id = UUID().uuidString.lowercased()
                #endif
                onSeparateConnection(connection, { try $0.pushEnroll(registration: id, token: token) }) { [self] result in
                    inFlight.remove(connection.name)
                    if case .success = result {
                        store.set(
                            PushRegistration(
                                registration: id, destination: connection.pushDestination, attention: nil, kind: .apns),
                            for: connection.name)
                    }
                    completion(result)
                }
            }
        }
    }

    /// Mints a short-lived Web Push pairing code over SSH for `connection`.
    func pairWebPush(_ connection: SavedConnection, completion: @escaping (Result<PushPairing, Error>) -> Void) {
        let id: String
        if let entry = registration(for: connection) {
            guard entry.destination == connection.pushDestination else {
                completion(.failure(PushError.moved))
                return
            }
            id = entry.registration
        } else {
            id = UUID().uuidString.lowercased()
        }
        guard inFlight.insert(connection.name).inserted else {
            completion(.failure(PushError.busy))
            return
        }
        onSeparateConnection(connection, { try $0.pushPair(registration: id) }) { [self] result in
            inFlight.remove(connection.name)
            if case .success = result {
                store.set(
                    PushRegistration(
                        registration: id, destination: connection.pushDestination, attention: nil, kind: .web),
                    for: connection.name)
            }
            completion(result)
        }
    }

    /// Revokes this device's registration at the broker; it stays registered locally unless the broker says so.
    /// A connection that moved is not contacted: the local record goes, and the old broker keeps its registration.
    func disable(_ connection: SavedConnection, completion: @escaping (Result<Void, Error>) -> Void) {
        guard let entry = registration(for: connection) else {
            completion(.success(()))
            return
        }
        guard entry.destination == connection.pushDestination else {
            store.remove(for: connection.name)
            completion(.success(()))
            return
        }
        guard inFlight.insert(connection.name).inserted else {
            completion(.failure(PushError.busy))
            return
        }
        onSeparateConnection(connection, { try $0.pushRemove(registration: entry.registration) }) { [self] result in
            inFlight.remove(connection.name)
            if case .success = result { store.remove(for: connection.name) }
            completion(result)
        }
    }

    /// The SSH connection to `connection` was just made: bring the broker's token up to date. A failure is shown,
    /// and nothing enrolls again: a registration the broker revoked stays revoked.
    func connected(to connection: SavedConnection) {
        guard let entry = store.registration(for: connection.name),
              entry.effectiveKind == .apns, PushCapability.isAvailable else { return }
        if token == nil {
            requestToken { [self] result in
                if case .success = result { refresh(connection) }
            }
        } else {
            refresh(connection)
        }
    }

    /// Always on a connection of its own to `connection`, never on whichever one is open, and only while that
    /// connection still is where the registration was made.
    private func refresh(_ connection: SavedConnection) {
        let name = connection.name
        guard let entry = store.registration(for: name), entry.effectiveKind == .apns, let token else { return }
        guard entry.destination == connection.pushDestination else {
            var moved = entry
            moved.attention = String(describing: PushError.moved)
            store.set(moved, for: name)
            return
        }
        guard inFlight.insert(name).inserted else { return }
        onSeparateConnection(connection, { try $0.pushRefresh(registration: entry.registration, token: token) }) { [self] result in
            inFlight.remove(name)
            guard var current = store.registration(for: name), current.registration == entry.registration else { return }
            switch result {
            case .success: current.attention = nil
            case .failure(let error): current.attention = String(describing: error)
            }
            store.set(current, for: name)
        }
    }

    // MARK: taps

    func handle(_ tap: PushTap) {
        guard pendingTap != tap else { return }
        pendingTap = tap
        deliverPending()
    }

    func deliverPending() {
        guard let tap = pendingTap, let router else { return }
        router.openPush(tap)
    }

    /// The tap opened, or the person gave it up.
    func finish(_ tap: PushTap) {
        if pendingTap == tap { pendingTap = nil }
    }

    func userNotificationCenter(
        _ center: UNUserNotificationCenter, willPresent notification: UNNotification,
        withCompletionHandler completionHandler: @escaping (UNNotificationPresentationOptions) -> Void
    ) {
        completionHandler([.banner, .sound])
    }

    func userNotificationCenter(
        _ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse,
        withCompletionHandler completionHandler: @escaping () -> Void
    ) {
        let tap = PushTap(userInfo: response.notification.request.content.userInfo)
        DispatchQueue.main.async {
            if let tap { self.handle(tap) }
            completionHandler()
        }
    }
}

#if DEBUG
/// Simulator journeys: `-MuPushFixture` stands in for APNs, and the sample workspace's broker answers.
enum PushFixture {
    static var active: Bool { ProcessInfo.processInfo.arguments.contains("-MuPushFixture") }
    static let token = String(repeating: "ab", count: 32)
    static let registration = "11111111-2222-4333-8444-555555555555"
    static let connection = SavedConnection(
        name: "Sample workspace", host: "sample.invalid", port: 0, user: "demo", pin: "", profile: "demo")
    static let events: [String: String] = [
        "orders": "6c3a1e2b-0f4d-4a57-9b1e-3d2f7a8c5e10",
        "notes": "7d4b2f3c-1a5e-4b68-8c2f-4e308b9d6f21",
        "flaky": "8e5c3a4d-2b6f-4c79-9d30-5f419cae7032",
        "gone": "9f6d4b5e-3c70-4d8a-8e41-60520dbf8143",
    ]

    /// `-MuPushTap orders|notes|flaky|gone`: the notification the launch was "tapped" from.
    static var launchTap: PushTap? {
        let arguments = ProcessInfo.processInfo.arguments
        guard let at = arguments.firstIndex(of: "-MuPushTap"), arguments.indices.contains(at + 1),
              let event = events[arguments[at + 1]] else { return nil }
        return PushTap(registration: registration, event: event)
    }
}
#endif
