import UIKit

/// The conversation's entry to the terminal of a command that runs on a pty: a button that says when the command
/// waits for input, and the screen it opens.
final class TerminalEntry {
    let button = UIButton(type: .system)
    private let model: SessionModel
    private let host: () -> UIViewController?
    private weak var screen: TerminalViewController?

    init(model: SessionModel, host: @escaping () -> UIViewController?) {
        self.model = model
        self.host = host
        button.isHidden = true
        button.accessibilityIdentifier = "terminalOpen"
        let height = button.heightAnchor.constraint(greaterThanOrEqualToConstant: 48)
        height.priority = UILayoutPriority(999)
        height.isActive = true
        button.addAction(UIAction { [weak self] _ in self?.open() }, for: .touchUpInside)
    }

    func update(_ s: Snapshot) {
        guard let t = s.terminal else {
            button.isHidden = true
            screen?.update(s)
            return
        }
        let needsInput = t.waiting && t.interactive
        var config = needsInput ? UIButton.Configuration.tinted() : UIButton.Configuration.plain()
        config.image = UIImage(systemName: "terminal")
        config.imagePadding = 8
        config.baseForegroundColor = needsInput ? .themeOrange : .themeSecondaryLabel
        config.baseBackgroundColor = needsInput ? .themeOrange : nil
        config.title = t.closed ? "Terminal ended" : needsInput ? "Terminal needs input" : "Terminal"
        config.titleTextAttributesTransformer = UIConfigurationTextAttributesTransformer { attrs in
            var attrs = attrs
            attrs.font = MobileStyle.summary
            return attrs
        }
        button.configuration = config
        button.accessibilityLabel = config.title
        button.accessibilityHint = "Opens the terminal of \(t.title)"
        button.isHidden = false
        screen?.update(s)
    }

    func open() {
        guard screen == nil, let host = host(), host.presentedViewController == nil else { return }
        let terminal = TerminalViewController(model: model)
        screen = terminal
        let nav = UINavigationController(rootViewController: terminal)
        nav.overrideUserInterfaceStyle = .dark
        let regular = host.view.window?.traitCollection.horizontalSizeClass == .regular
        nav.modalPresentationStyle = regular ? .pageSheet : .fullScreen
        host.present(nav, animated: true)
        if let s = model.latest { terminal.update(s) }
    }
}

/// The program's screen as a monospaced grid, with the keys a terminal needs beside the system keyboard.
final class TerminalViewController: UIViewController {
    private static let background = UIColor.themeTerminal
    private static let foreground = UIColor.themeTerminalText

    private let model: SessionModel
    private let screen = UITextView.themed()
    private let input = TerminalInputView()
    private let status = UILabel.themed()
    private let sizeLabel = UILabel.themed()
    private let spinner = UIActivityIndicatorView(style: .medium)
    private let keys = TerminalKeyBar()
    private var state: TerminalState?
    private var requestedSize: (cols: UInt16, rows: UInt16)?
    private var notice: String?
    private var noticeWork: DispatchWorkItem?
    private var resizeWork: DispatchWorkItem?
    private var wasInteractive = false
    private var controlArmed = false {
        didSet { keys.control.isSelected = controlArmed }
    }

    init(model: SessionModel) {
        self.model = model
        super.init(nibName: nil, bundle: nil)
        overrideUserInterfaceStyle = .dark
    }

    required init?(coder: NSCoder) { fatalError() }

    private var font: UIFont { MobileStyle.font(13, monospaced: true) }
    private var lineHeight: CGFloat { font.lineHeight.rounded(.up) }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = Self.background
        navigationItem.title = "Terminal"
        let hide = UIBarButtonItem(title: "Hide", primaryAction: UIAction { [weak self] _ in
            self?.dismiss(animated: true)
        })
        hide.accessibilityIdentifier = "terminalHide"
        hide.accessibilityHint = "Closes this screen; the command keeps running"
        navigationItem.leftBarButtonItem = hide
        let close = UIBarButtonItem(title: "Close", primaryAction: UIAction { [weak self] _ in self?.close() })
        close.accessibilityIdentifier = "terminalClose"
        navigationItem.rightBarButtonItem = close

        spinner.hidesWhenStopped = true
        spinner.accessibilityLabel = "Waiting for the terminal"
        spinner.accessibilityIdentifier = "terminalActivity"
        status.font = MobileStyle.secondary
        status.adjustsFontForContentSizeCategory = true
        status.textColor = .themeSecondaryLabel
        status.numberOfLines = 2
        status.accessibilityIdentifier = "terminalStatus"
        status.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        sizeLabel.font = MobileStyle.secondary
        sizeLabel.adjustsFontForContentSizeCategory = true
        sizeLabel.textColor = .themeTertiaryLabel
        sizeLabel.accessibilityIdentifier = "terminalSize"
        sizeLabel.setContentHuggingPriority(.required, for: .horizontal)
        sizeLabel.setContentCompressionResistancePriority(.required, for: .horizontal)
        let banner = UIStackView(arrangedSubviews: [spinner, status, sizeLabel])
        banner.spacing = 8
        banner.alignment = .center
        banner.setContentHuggingPriority(.required, for: .vertical)
        banner.setContentCompressionResistancePriority(.required, for: .vertical)
        banner.isLayoutMarginsRelativeArrangement = true
        banner.directionalLayoutMargins = NSDirectionalEdgeInsets(top: 4, leading: 16, bottom: 4, trailing: 16)
        banner.translatesAutoresizingMaskIntoConstraints = false

        screen.isEditable = false
        screen.isSelectable = false
        screen.isScrollEnabled = false
        screen.isUserInteractionEnabled = false
        screen.backgroundColor = .clear
        screen.textContainerInset = UIEdgeInsets(top: 8, left: 8, bottom: 8, right: 8)
        screen.textContainer.lineFragmentPadding = 0
        screen.textContainer.lineBreakMode = .byClipping
        screen.accessibilityIdentifier = "terminalView"
        screen.accessibilityLabel = "Terminal screen"
        screen.translatesAutoresizingMaskIntoConstraints = false
        // The grid takes the room there is; its text must not size the screen.
        for axis in [NSLayoutConstraint.Axis.horizontal, .vertical] {
            screen.setContentHuggingPriority(UILayoutPriority(1), for: axis)
            screen.setContentCompressionResistancePriority(UILayoutPriority(1), for: axis)
        }

        input.accessibilityIdentifier = "terminalInput"
        input.translatesAutoresizingMaskIntoConstraints = false
        input.addSubview(screen)
        input.addGestureRecognizer(UITapGestureRecognizer(target: self, action: #selector(focusInput)))
        input.onText = { [weak self] text in self?.type(text) }
        input.onDelete = { [weak self] in self?.send { try $0.terminalInput(bytes: Data([0x7f])) } }
        input.onKey = { [weak self] key in self?.send { try $0.terminalKey(key: key) } }
        input.onControl = { [weak self] letter in self?.send { try $0.terminalCtrl(key: letter) } }

        keys.translatesAutoresizingMaskIntoConstraints = false
        keys.onKey = { [weak self] key in self?.send { try $0.terminalKey(key: key) } }
        keys.onInterrupt = { [weak self] in self?.send { try $0.terminalInterrupt() } }
        keys.onEndOfInput = { [weak self] in self?.send { try $0.terminalCtrl(key: "d") } }
        keys.onControl = { [weak self] in self?.controlArmed.toggle() }
        keys.onKeyboard = { [weak self] in
            guard let self else { return }
            if self.input.isFirstResponder { self.input.resignFirstResponder() } else { self.focusIfPossible() }
        }

        view.addSubview(banner)
        view.addSubview(input)
        view.addSubview(keys)
        NSLayoutConstraint.activate([
            banner.topAnchor.constraint(equalTo: view.safeAreaLayoutGuide.topAnchor),
            banner.leadingAnchor.constraint(equalTo: view.safeAreaLayoutGuide.leadingAnchor),
            banner.trailingAnchor.constraint(equalTo: view.safeAreaLayoutGuide.trailingAnchor),
            input.topAnchor.constraint(equalTo: banner.bottomAnchor),
            input.leadingAnchor.constraint(equalTo: view.safeAreaLayoutGuide.leadingAnchor),
            input.trailingAnchor.constraint(equalTo: view.safeAreaLayoutGuide.trailingAnchor),
            input.bottomAnchor.constraint(equalTo: keys.topAnchor),
            screen.topAnchor.constraint(equalTo: input.topAnchor),
            screen.leadingAnchor.constraint(equalTo: input.leadingAnchor),
            screen.trailingAnchor.constraint(equalTo: input.trailingAnchor),
            screen.bottomAnchor.constraint(equalTo: input.bottomAnchor),
            keys.leadingAnchor.constraint(equalTo: view.safeAreaLayoutGuide.leadingAnchor),
            keys.trailingAnchor.constraint(equalTo: view.safeAreaLayoutGuide.trailingAnchor),
            keys.bottomAnchor.constraint(equalTo: view.keyboardLayoutGuide.topAnchor),
        ])
        registerForTraitChanges([UITraitPreferredContentSizeCategory.self]) { (self: Self, _) in
            self.requestedSize = nil
            if let t = self.state { self.render(t) }
            self.view.setNeedsLayout()
        }
        if let t = state { render(t) }
    }

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        focusIfPossible()
    }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        reportSize()
    }

    private func gridSize() -> (cols: UInt16, rows: UInt16)? {
        // The text view is laid out after this controller's callback; its container is already placed.
        let inset = screen.textContainerInset
        let width = input.bounds.width - inset.left - inset.right
        let height = input.bounds.height - inset.top - inset.bottom
        let cell = ("M" as NSString).size(withAttributes: [.font: font]).width
        guard width > 0, height > 0, cell > 0 else { return nil }
        let cols = UInt16(max(1, min(300, (width / cell).rounded(.down))))
        let rows = UInt16(max(1, min(120, (height / lineHeight).rounded(.down))))
        return (cols, rows)
    }

    /// Sent once the size has settled (a keyboard or rotation animates through many), also while the command is not
    /// ours to type into: the host keeps it for the next terminal.
    private func reportSize() {
        resizeWork?.cancel()
        guard let size = gridSize(), requestedSize?.cols != size.cols || requestedSize?.rows != size.rows else { return }
        let work = DispatchWorkItem { [weak self] in
            guard let self, let size = self.gridSize() else { return }
            guard self.requestedSize?.cols != size.cols || self.requestedSize?.rows != size.rows else { return }
            self.requestedSize = size
            self.send { try $0.terminalResize(cols: size.cols, rows: size.rows) }
        }
        resizeWork = work
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.2, execute: work)
    }

    func update(_ s: Snapshot) {
        guard let t = s.terminal else {
            state = nil
            if presentingViewController != nil, !isBeingDismissed { dismiss(animated: true) }
            return
        }
        guard t != state else { return }
        state = t
        if isViewLoaded { render(t) }
    }

    private func render(_ t: TerminalState) {
        navigationItem.title = t.title.isEmpty ? "Terminal" : t.title
        navigationItem.rightBarButtonItem?.title = t.closed ? "Done" : "Close"
        navigationItem.rightBarButtonItem?.accessibilityHint = t.closed
            ? "Removes this terminal" : "Stops the command after you confirm"
        sizeLabel.text = "\(t.cols)×\(t.rows)"
        sizeLabel.accessibilityLabel = "\(t.cols) columns by \(t.rows) rows"
        let offline = !t.interactive && !t.closed && t.status.hasPrefix("Not connected")
        if t.closing || offline { spinner.startAnimating() } else { spinner.stopAnimating() }
        let message = notice ?? (t.status.isEmpty ? (t.waiting ? "Waiting for your input" : "") : t.status)
        status.text = message
        status.textColor = notice == nil ? .themeSecondaryLabel : .themeOrange
        let text = Self.text(t, font: font, lineHeight: lineHeight)
        if screen.attributedText != text { screen.attributedText = text }
        screen.accessibilityValue = t.screen
            .map { $0.runs.map(\.text).joined().trimmingCharacters(in: .whitespaces) }
            .joined(separator: "\n")
        for button in keys.buttons { button.isEnabled = t.interactive }
        input.acceptsInput = t.interactive
        if t.interactive, !wasInteractive { focusIfPossible() }
        if !t.interactive, input.isFirstResponder { input.resignFirstResponder() }
        wasInteractive = t.interactive
    }

    private func focusIfPossible() {
        guard viewIfLoaded?.window != nil, input.acceptsInput, !input.isFirstResponder else { return }
        input.becomeFirstResponder()
    }

    @objc private func focusInput() { focusIfPossible() }

    private func type(_ text: String) {
        if controlArmed, text.count == 1 {
            controlArmed = false
            send { try $0.terminalCtrl(key: text) }
            return
        }
        let bytes = Array(text.replacingOccurrences(of: "\r\n", with: "\r").replacingOccurrences(of: "\n", with: "\r").utf8)
        var start = 0
        while start < bytes.count {
            var end = min(bytes.count, start + 4096)
            // Never split a UTF-8 sequence: continuation bytes begin 0b10.
            while end < bytes.count, end > start, bytes[end] & 0xC0 == 0x80 { end -= 1 }
            let chunk = Data(bytes[start..<end])
            send { try $0.terminalInput(bytes: chunk) }
            start = end
        }
    }

    private func send(_ work: @escaping (MobileClient) throws -> Void) {
        model.run(work) { [weak self] error in
            guard let self, let error else { return }
            self.show(notice: inspectionMessage(error))
        }
    }

    private func show(notice message: String) {
        notice = message
        noticeWork?.cancel()
        let work = DispatchWorkItem { [weak self] in
            self?.notice = nil
            if let t = self?.state { self?.render(t) }
        }
        noticeWork = work
        DispatchQueue.main.asyncAfter(deadline: .now() + 4, execute: work)
        if let t = state { render(t) }
    }

    private func close() {
        guard let t = state, !t.closed else {
            model.run({ try $0.terminalDismiss() }) { [weak self] _ in self?.dismiss(animated: true) }
            return
        }
        let alert = UIAlertController(
            title: "Stop this command?", message: "Closing the terminal ends \(t.title.isEmpty ? "the command" : t.title).",
            preferredStyle: .alert)
        alert.addAction(UIAlertAction(title: "Keep Running", style: .cancel))
        let stop = UIAlertAction(title: "Stop Command", style: .destructive) { [weak self] _ in
            self?.send { try $0.terminalClose() }
        }
        alert.addAction(stop)
        present(alert, animated: true)
    }

    // MARK: drawing

    static func text(_ t: TerminalState, font: UIFont, lineHeight: CGFloat) -> NSAttributedString {
        let paragraph = NSMutableParagraphStyle()
        paragraph.minimumLineHeight = lineHeight
        paragraph.maximumLineHeight = lineHeight
        paragraph.lineBreakMode = .byClipping
        let base: [NSAttributedString.Key: Any] = [.font: font, .foregroundColor: foreground, .paragraphStyle: paragraph]
        let out = NSMutableAttributedString()
        for (r, row) in t.screen.enumerated() {
            let line = NSMutableAttributedString()
            for run in row.runs {
                line.append(NSAttributedString(string: run.text, attributes: attributes(run, base: base, font: font)))
            }
            if t.interactive, !t.closed, r == Int(t.cursorRow) {
                while line.string.count <= Int(t.cursorCol) {
                    line.append(NSAttributedString(string: " ", attributes: base))
                }
                let at = line.string.index(line.string.startIndex, offsetBy: Int(t.cursorCol))
                let range = NSRange(at...at, in: line.string)
                line.addAttributes([.backgroundColor: foreground, .foregroundColor: background], range: range)
            }
            out.append(line)
            if r < t.screen.count - 1 { out.append(NSAttributedString(string: "\n", attributes: base)) }
        }
        return out
    }

    private static func attributes(
        _ run: TerminalRun, base: [NSAttributedString.Key: Any], font: UIFont
    ) -> [NSAttributedString.Key: Any] {
        var attrs = base
        var fg = run.fg?.uiColor ?? foreground
        var bg = run.bg?.uiColor
        if run.inverse {
            let swapped = bg ?? background
            bg = fg
            fg = swapped
        }
        if run.dim { fg = fg.withAlphaComponent(0.6) }
        attrs[.foregroundColor] = fg
        if let bg { attrs[.backgroundColor] = bg }
        if run.bold { attrs[.font] = UIFont.monospacedSystemFont(ofSize: font.pointSize, weight: .bold) }
        if run.italic { attrs[.obliqueness] = 0.2 }
        if run.underline { attrs[.underlineStyle] = NSUnderlineStyle.single.rawValue }
        return attrs
    }
}

extension TerminalColor {
    /// xterm's palette: the 16 named colours, a 6×6×6 cube, then 24 greys.
    var uiColor: UIColor {
        switch self {
        case .rgb(let r, let g, let b):
            return UIColor(red: CGFloat(r) / 255, green: CGFloat(g) / 255, blue: CGFloat(b) / 255, alpha: 1)
        case .ansi(let index):
            let named: [UInt32] = [
                0x000000, 0xcd3131, 0x0dbc79, 0xe5e510, 0x2472c8, 0xbc3fbc, 0x11a8cd, 0xe5e5e5,
                0x666666, 0xf14c4c, 0x23d18b, 0xf5f543, 0x3b8eea, 0xd670d6, 0x29b8db, 0xffffff,
            ]
            let i = Int(index)
            func color(_ hex: UInt32) -> UIColor {
                UIColor(red: CGFloat((hex >> 16) & 255) / 255, green: CGFloat((hex >> 8) & 255) / 255,
                        blue: CGFloat(hex & 255) / 255, alpha: 1)
            }
            if i < 16 { return color(named[i]) }
            if i < 232 {
                let level: [CGFloat] = [0, 95, 135, 175, 215, 255]
                let n = i - 16
                return UIColor(red: level[n / 36] / 255, green: level[(n / 6) % 6] / 255, blue: level[n % 6] / 255, alpha: 1)
            }
            let grey = CGFloat(8 + 10 * (i - 232)) / 255
            return UIColor(white: grey, alpha: 1)
        }
    }
}

/// Takes the system keyboard's text, deletes and, from a hardware keyboard, the keys that are no text.
final class TerminalInputView: UIView, UIKeyInput {
    var onText: ((String) -> Void)?
    var onDelete: (() -> Void)?
    var onKey: ((TerminalKey) -> Void)?
    var onControl: ((String) -> Void)?
    var acceptsInput = false

    var autocorrectionType: UITextAutocorrectionType = .no
    var autocapitalizationType: UITextAutocapitalizationType = .none
    var spellCheckingType: UITextSpellCheckingType = .no
    var smartQuotesType: UITextSmartQuotesType = .no
    var smartDashesType: UITextSmartDashesType = .no
    var smartInsertDeleteType: UITextSmartInsertDeleteType = .no
    var keyboardType: UIKeyboardType = .asciiCapable
    var returnKeyType: UIReturnKeyType = .default

    override var canBecomeFirstResponder: Bool { acceptsInput }
    var hasText: Bool { true }

    func insertText(_ text: String) { onText?(text) }
    func deleteBackward() { onDelete?() }

    override func pressesBegan(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
        let rest = presses.filter { press in !(press.key.map(handle) ?? false) }
        if !rest.isEmpty { super.pressesBegan(rest, with: event) }
    }

    private func handle(_ key: UIKey) -> Bool {
        let flags = key.modifierFlags
        if flags.contains(.command) { return false }
        if flags.contains(.control) {
            let letter = key.charactersIgnoringModifiers.lowercased()
            guard letter.count == 1, letter.unicodeScalars.allSatisfy(\.isASCII) else { return false }
            onControl?(letter)
            return true
        }
        let mapped: TerminalKey
        switch key.keyCode {
        case .keyboardEscape: mapped = .escape
        case .keyboardTab: mapped = flags.contains(.shift) ? .backTab : .tab
        case .keyboardUpArrow: mapped = .up
        case .keyboardDownArrow: mapped = .down
        case .keyboardLeftArrow: mapped = .left
        case .keyboardRightArrow: mapped = .right
        case .keyboardHome: mapped = .home
        case .keyboardEnd: mapped = .end
        case .keyboardPageUp: mapped = .pageUp
        case .keyboardPageDown: mapped = .pageDown
        case .keyboardDeleteForward: mapped = .delete
        default: return false
        }
        onKey?(mapped)
        return true
    }
}

/// Esc, Tab, a sticky Ctrl, the arrows, and the two Ctrl keys a prompt most often wants.
final class TerminalKeyBar: UIView {
    var onKey: ((TerminalKey) -> Void)?
    var onInterrupt: (() -> Void)?
    var onEndOfInput: (() -> Void)?
    var onControl: (() -> Void)?
    var onKeyboard: (() -> Void)?
    let control = UIButton(type: .system)
    private(set) var buttons: [UIButton] = []

    override init(frame: CGRect) {
        super.init(frame: frame)
        backgroundColor = .themeTerminalBar
        let stack = UIStackView()
        stack.spacing = 6
        stack.isLayoutMarginsRelativeArrangement = true
        stack.directionalLayoutMargins = NSDirectionalEdgeInsets(top: 6, leading: 8, bottom: 6, trailing: 8)
        stack.translatesAutoresizingMaskIntoConstraints = false
        let scroll = UIScrollView()
        scroll.showsHorizontalScrollIndicator = false
        scroll.translatesAutoresizingMaskIntoConstraints = false
        scroll.addSubview(stack)
        addSubview(scroll)
        let entries: [(String, String, String, () -> Void)] = [
            ("", "Keyboard", "terminalKeyKeyboard", { [weak self] in self?.onKeyboard?() }),
            ("Esc", "Escape", "terminalKeyEsc", { [weak self] in self?.onKey?(.escape) }),
            ("Tab", "Tab", "terminalKeyTab", { [weak self] in self?.onKey?(.tab) }),
            ("Ctrl", "Control", "terminalKeyCtrl", { [weak self] in self?.onControl?() }),
            ("↑", "Up arrow", "terminalKeyUp", { [weak self] in self?.onKey?(.up) }),
            ("↓", "Down arrow", "terminalKeyDown", { [weak self] in self?.onKey?(.down) }),
            ("←", "Left arrow", "terminalKeyLeft", { [weak self] in self?.onKey?(.left) }),
            ("→", "Right arrow", "terminalKeyRight", { [weak self] in self?.onKey?(.right) }),
            ("^C", "Interrupt, Control C", "terminalKeyInterrupt", { [weak self] in self?.onInterrupt?() }),
            ("^D", "End of input, Control D", "terminalKeyEOF", { [weak self] in self?.onEndOfInput?() }),
        ]
        for (title, label, id, action) in entries {
            let button = id == "terminalKeyCtrl" ? control : UIButton(type: .system)
            var config = UIButton.Configuration.themedGray()
            if id == "terminalKeyKeyboard" {
                config.image = UIImage(systemName: "keyboard.chevron.compact.down")
            } else {
                config.title = title
            }
            config.contentInsets = NSDirectionalEdgeInsets(top: 8, leading: 12, bottom: 8, trailing: 12)
            config.titleTextAttributesTransformer = UIConfigurationTextAttributesTransformer { attrs in
                var attrs = attrs
                attrs.font = MobileStyle.font(15, weight: .semibold, monospaced: true)
                return attrs
            }
            button.configuration = config
            button.configurationUpdateHandler = { button in
                var config = button.configuration
                config?.baseBackgroundColor = button.isSelected ? .tintColor : nil
                config?.baseForegroundColor = button.isSelected ? .black : nil
                button.configuration = config
            }
            button.accessibilityLabel = label
            button.accessibilityIdentifier = id
            button.addAction(UIAction { _ in action() }, for: .touchUpInside)
            for anchor in [button.widthAnchor, button.heightAnchor] {
                let minimum = anchor.constraint(greaterThanOrEqualToConstant: 44)
                minimum.priority = UILayoutPriority(999)
                minimum.isActive = true
            }
            stack.addArrangedSubview(button)
            buttons.append(button)
        }
        control.accessibilityTraits.insert(.toggleButton)
        NSLayoutConstraint.activate([
            scroll.topAnchor.constraint(equalTo: topAnchor),
            scroll.bottomAnchor.constraint(equalTo: bottomAnchor),
            scroll.leadingAnchor.constraint(equalTo: leadingAnchor),
            scroll.trailingAnchor.constraint(equalTo: trailingAnchor),
            stack.topAnchor.constraint(equalTo: scroll.contentLayoutGuide.topAnchor),
            stack.bottomAnchor.constraint(equalTo: scroll.contentLayoutGuide.bottomAnchor),
            stack.leadingAnchor.constraint(equalTo: scroll.contentLayoutGuide.leadingAnchor),
            stack.trailingAnchor.constraint(equalTo: scroll.contentLayoutGuide.trailingAnchor),
            scroll.frameLayoutGuide.heightAnchor.constraint(equalTo: scroll.contentLayoutGuide.heightAnchor),
        ])
    }

    required init?(coder: NSCoder) { fatalError() }
}
