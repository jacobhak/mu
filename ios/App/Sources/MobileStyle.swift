import UIKit

enum MobileStyle {
    static var heading: UIFont { font(19, weight: .semibold) }
    static var body: UIFont { font(18) }
    static var emphasis: UIFont { font(18, weight: .semibold) }
    static var summary: UIFont { font(16) }
    static var secondary: UIFont { font(15) }
    static var code: UIFont { font(16, monospaced: true) }

    static func sectionLabel(_ text: String, footer: Bool = false) -> UITableViewHeaderFooterView {
        let view = UITableViewHeaderFooterView(reuseIdentifier: nil)
        let label = UILabel()
        label.text = text
        label.font = footer ? secondary : emphasis
        label.textColor = .secondaryLabel
        label.adjustsFontForContentSizeCategory = true
        label.numberOfLines = 0
        if !footer { label.accessibilityTraits.insert(.header) }
        label.translatesAutoresizingMaskIntoConstraints = false
        view.contentView.addSubview(label)
        let margins = view.contentView.layoutMarginsGuide
        NSLayoutConstraint.activate([
            label.leadingAnchor.constraint(equalTo: margins.leadingAnchor),
            label.trailingAnchor.constraint(equalTo: margins.trailingAnchor),
            label.topAnchor.constraint(equalTo: view.contentView.topAnchor, constant: 12),
            label.bottomAnchor.constraint(equalTo: view.contentView.bottomAnchor, constant: -8),
        ])
        return view
    }

    static func font(_ size: CGFloat, weight: UIFont.Weight = .regular, monospaced: Bool = false) -> UIFont {
        let base = monospaced ? UIFont.monospacedSystemFont(ofSize: size, weight: weight) : .systemFont(ofSize: size, weight: weight)
        return UIFontMetrics(forTextStyle: .body).scaledFont(for: base)
    }
}
