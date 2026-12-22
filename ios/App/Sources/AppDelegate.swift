import UIKit

@main
final class AppDelegate: UIResponder, UIApplicationDelegate {
    func application(
        _ application: UIApplication,
        didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]? = nil
    ) -> Bool {
        DownloadFolder.purgeStale()
        return true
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
        applyAppearance()
        window.rootViewController = UINavigationController(rootViewController: ConnectViewController())
        window.makeKeyAndVisible()
        NotificationCenter.default.addObserver(self, selector: #selector(applyAppearance),
                                               name: DevicePreferences.changed, object: nil)
    }

    @objc private func applyAppearance() {
        let style = DeviceAppearance.theme.interfaceStyle
        if window?.overrideUserInterfaceStyle != style { window?.overrideUserInterfaceStyle = style }
    }
}
