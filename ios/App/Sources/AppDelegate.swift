import UIKit
import UserNotifications

@main
final class AppDelegate: UIResponder, UIApplicationDelegate {
    func application(
        _ application: UIApplication,
        didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]? = nil
    ) -> Bool {
        if ProcessInfo.processInfo.environment["MU_DISABLE_ANIMATIONS"] == "1" {
            UIView.setAnimationsEnabled(false)
        }
        DownloadFolder.purgeStale()
        // The delegate is set before launch finishes, so a tap that cold-starts the app is delivered.
        UNUserNotificationCenter.current().delegate = PushCoordinator.shared
        PushCoordinator.shared.launched(application)
        return true
    }

    func application(_ application: UIApplication, didRegisterForRemoteNotificationsWithDeviceToken deviceToken: Data) {
        PushCoordinator.shared.didRegister(deviceToken: deviceToken)
    }

    func application(_ application: UIApplication, didFailToRegisterForRemoteNotificationsWithError error: Error) {
        PushCoordinator.shared.didFailToRegister(error)
    }
}

final class SceneDelegate: UIResponder, UIWindowSceneDelegate {
    var window: UIWindow?

    func scene(
        _ scene: UIScene,
        willConnectTo session: UISceneSession,
        options connectionOptions: UIScene.ConnectionOptions
    ) {
        guard let windowScene = scene as? UIWindowScene else { return }
        let window = UIWindow(windowScene: windowScene)
        self.window = window
        ThemeAppearance.install()
        applyAppearance()
        window.rootViewController = UINavigationController(rootViewController: ConnectViewController())
        window.makeKeyAndVisible()
        NotificationCenter.default.addObserver(self, selector: #selector(applyAppearance),
                                               name: DevicePreferences.changed, object: nil)
        if let response = connectionOptions.notificationResponse,
           let tap = PushTap(userInfo: response.notification.request.content.userInfo) {
            PushCoordinator.shared.handle(tap)
        } else if let url = connectionOptions.urlContexts.first?.url,
                  let tap = PushTap(url: url) {
            PushCoordinator.shared.handle(tap)
        }
    }

    func scene(_ scene: UIScene, openURLContexts URLContexts: Set<UIOpenURLContext>) {
        if let url = URLContexts.first?.url, let tap = PushTap(url: url) {
            PushCoordinator.shared.handle(tap)
        }
    }

    @objc private func applyAppearance() {
        if let window { ThemeAppearance.apply(to: window) }
    }
}
