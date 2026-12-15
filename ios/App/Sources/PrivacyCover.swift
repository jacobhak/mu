import UIKit

/// Covers the window whenever the scene is not active, so the app switcher's snapshot (and a screen recording of an
/// inactive app) never shows a conversation, a command or a secret.
final class PrivacyCover {
    private weak var window: UIWindow?
    private var cover: UIView?
    private var observers: [NSObjectProtocol] = []

    init(window: UIWindow, scene: UIScene) {
        self.window = window
        let center = NotificationCenter.default
        observers.append(center.addObserver(
            forName: UIScene.willDeactivateNotification, object: scene, queue: .main
        ) { [weak self] _ in self?.show() })
        observers.append(center.addObserver(
            forName: UIScene.didActivateNotification, object: scene, queue: .main
        ) { [weak self] _ in self?.hide() })
    }

    deinit {
        observers.forEach { NotificationCenter.default.removeObserver($0) }
    }

    func show() {
        guard let window, cover == nil else { return }
        let view = UIView(frame: window.bounds)
        view.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        view.backgroundColor = .systemBackground
        view.accessibilityIdentifier = "privacyCover"
        view.accessibilityViewIsModal = true

        let icon = UIImageView(image: UIImage(systemName: "lock.fill"))
        icon.tintColor = .secondaryLabel
        icon.preferredSymbolConfiguration = UIImage.SymbolConfiguration(pointSize: 44)
        let label = UILabel()
        label.text = "mu"
        label.font = .preferredFont(forTextStyle: .title1)
        label.textColor = .secondaryLabel
        let stack = UIStackView(arrangedSubviews: [icon, label])
        stack.axis = .vertical
        stack.alignment = .center
        stack.spacing = 12
        stack.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(stack)
        NSLayoutConstraint.activate([
            stack.centerXAnchor.constraint(equalTo: view.centerXAnchor),
            stack.centerYAnchor.constraint(equalTo: view.centerYAnchor),
        ])
        window.addSubview(view)
        cover = view
    }

    func hide() {
        cover?.removeFromSuperview()
        cover = nil
    }
}
