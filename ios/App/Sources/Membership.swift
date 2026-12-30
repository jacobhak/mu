import UIKit

extension SessionActionKind {
    var title: String {
        switch self {
        case .archive: return "Archive"
        case .archiveWhenFinished: return "Archive When Finished"
        case .cancelArchive: return "Cancel Archive"
        case .unarchive: return "Unarchive"
        case .acceptOffer: return "Archive Session"
        }
    }

    var symbol: String {
        switch self {
        case .archive, .archiveWhenFinished, .acceptOffer: return "archivebox"
        case .cancelArchive: return "archivebox.fill"
        case .unarchive: return "tray.and.arrow.up"
        }
    }

    var progress: String {
        switch self {
        case .unarchive: return "Unarchiving session"
        case .cancelArchive: return "Cancelling archive"
        default: return "Archiving session"
        }
    }

    /// The action files the session away now, so it offers Undo and may leave the conversation.
    var files: Bool { self == .archive || self == .acceptOffer }
}

extension SessionRow {
    var displayTitle: String {
        let name = title.trimmingCharacters(in: .whitespacesAndNewlines)
        return name.isEmpty ? "Untitled session" : String(name.prefix(60))
    }

    var agent: Agent { Agent(id: id, title: title, cwd: cwd) }

    /// Carries the row a lifecycle action left, so the list and an open conversation agree on it.
    static let changed = Notification.Name("mu.session.row.changed")

    func announce() {
        NotificationCenter.default.post(name: Self.changed, object: nil, userInfo: ["row": self])
    }

    init?(_ note: Notification) {
        guard let row = note.userInfo?["row"] as? SessionRow else { return nil }
        self = row
    }
}

enum HostSessions {
    static func membership(live: [String], _ done: @escaping (Result<Membership?, Error>) -> Void) {
        inspectionLoad({ try $0.sessionMembership(live: live) }, done: done)
    }

    static func archived(cursor: String?, _ done: @escaping (Result<SessionPage?, Error>) -> Void) {
        inspectionLoad({ try $0.archivedSessions(cursor: cursor) }, done: done)
    }

    static func row(id: String, _ done: @escaping (Result<SessionLookup, Error>) -> Void) {
        inspectionLoad({ try $0.sessionRow(id: id) }, done: done)
    }

    static func act(id: String, request: String, _ done: @escaping (Result<SessionOutcome, Error>) -> Void) {
        inspectionLoad({ try $0.sessionAct(id: id, request: request) }, done: done)
    }
}

/// "Archived ‘title’" with Undo: transient, never takes focus, and Unarchive stays available after it goes.
final class UndoBanner: UIView {
    private let label = UILabel.themed()
    private let button = UIButton(type: .system)
    private let row = UIStackView()
    private var hide: DispatchWorkItem?
    private var undo: (() -> Void)?
    var onVisibilityChange: (() -> Void)?

    override init(frame: CGRect) {
        super.init(frame: frame)
        backgroundColor = .themeSurface
        layer.cornerRadius = 14
        layer.cornerCurve = .continuous
        layer.borderWidth = 1
        layer.borderColor = UIColor.themeSeparator.cgColor
        accessibilityIdentifier = "undoBanner"
        label.font = MobileStyle.secondary
        label.adjustsFontForContentSizeCategory = true
        label.numberOfLines = 0
        label.accessibilityIdentifier = "undoMessage"
        button.setTitle("Undo", for: .normal)
        button.titleLabel?.font = MobileStyle.emphasis
        button.titleLabel?.adjustsFontForContentSizeCategory = true
        button.accessibilityIdentifier = "undoArchive"
        button.setContentCompressionResistancePriority(.required, for: .horizontal)
        button.addAction(UIAction { [weak self] _ in
            let undo = self?.undo
            self?.dismiss()
            undo?()
        }, for: .touchUpInside)
        [label, button].forEach(row.addArrangedSubview)
        row.spacing = 12
        row.alignment = .center
        row.translatesAutoresizingMaskIntoConstraints = false
        addSubview(row)
        NSLayoutConstraint.activate([
            row.topAnchor.constraint(equalTo: topAnchor, constant: 8),
            row.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -8),
            row.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 14),
            row.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -14),
            button.heightAnchor.constraint(greaterThanOrEqualToConstant: 44),
            button.widthAnchor.constraint(greaterThanOrEqualToConstant: 44),
        ])
        isHidden = true
    }

    required init?(coder: NSCoder) { fatalError() }

    /// `undo` is `nil` when the host gave nothing to take back.
    func show(_ message: String, undo: (() -> Void)?) {
        hide?.cancel()
        self.undo = undo
        label.text = message
        button.isHidden = undo == nil
        let large = traitCollection.preferredContentSizeCategory.isAccessibilityCategory
        row.axis = large ? .vertical : .horizontal
        row.alignment = large ? .leading : .center
        isHidden = false
        superview?.bringSubviewToFront(self)
        onVisibilityChange?()
        UIAccessibility.post(notification: .announcement, argument: message)
        let work = DispatchWorkItem { [weak self] in self?.dismiss() }
        hide = work
        DispatchQueue.main.asyncAfter(deadline: .now() + (UIAccessibility.isVoiceOverRunning ? 20 : 8), execute: work)
    }

    func dismiss() {
        hide?.cancel()
        let wasVisible = !isHidden
        isHidden = true
        undo = nil
        if wasVisible { onVisibilityChange?() }
    }
}
