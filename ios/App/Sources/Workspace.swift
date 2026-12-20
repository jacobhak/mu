import UIKit

/// The sessions of one destination in one window: one pane, or two side by side on a wide iPad. Each pane has its own
/// client, attachment, draft, composer and inspector, so nothing typed or answered in one reaches the other, and a
/// supervisor follows the other agents' states.
final class WorkspaceViewController: UIViewController {
    private final class Pane {
        let agent: Agent
        let model: SessionModel
        let session: SessionViewController
        let root: UIViewController
        let container = UIView()
        let focusBar = UIView()
        var state = PaneState.connecting
        var listedTitle: String?

        init(agent: Agent, model: SessionModel, session: SessionViewController) {
            self.agent = agent
            self.model = model
            self.session = session
            // Only independent tablet panes need their own inspection stacks. On iPhone the list,
            // conversation and inspector share UIKit's back button and interactive transitions.
            root = UIDevice.current.userInterfaceIdiom == .phone ? session : UINavigationController(rootViewController: session)
        }
    }

    /// Below this width only the focused pane shows.
    static let comparisonWidth: CGFloat = 704
    weak var tablet: TabletWorkspace?
    var canCompare: Bool { tablet?.wide ?? sideBySide }

    private let scope: String
    private let destination: String
    private let drafts: DraftStore
    private let first: Agent
    private let smoke: Bool
    private let initialAgents: [AgentStatus]?
    private var supervisor: Supervisor?
    private var supervisorError: String?
    private var initialOpenError: Error?
    private var panes: [Pane] = []
    private var focused = 0
    private let stack = UIStackView()
    private let row = UIStackView()
    private let banner = UIButton(type: .system)
    private let bannerHolder = UIView()
    private var bannerAgent: AgentStatus?
    private var phone: Bool { UIDevice.current.userInterfaceIdiom == .phone }
    private var demo: Bool { AppModel.shared.isDemo }
    private var observers: [NSObjectProtocol] = []
    private var started = false

    init(
        scope: String, destination: String, agent: Agent, smoke: Bool, drafts: DraftStore,
        initialAgents: [AgentStatus]? = nil
    ) {
        self.scope = scope
        self.destination = destination
        self.first = agent
        self.smoke = smoke
        self.drafts = drafts
        self.initialAgents = initialAgents
        super.init(nibName: nil, bundle: nil)
    }

    required init?(coder: NSCoder) { fatalError() }

    deinit {
        observers.forEach { NotificationCenter.default.removeObserver($0) }
    }

    override var canBecomeFirstResponder: Bool { true }

    // MARK: structure

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .systemBackground
        var config = UIButton.Configuration.gray()
        config.baseForegroundColor = .label
        config.cornerStyle = .medium
        config.image = UIImage(systemName: "flag.fill", withConfiguration: UIImage.SymbolConfiguration(textStyle: .footnote))
        config.imageColorTransformer = UIConfigurationColorTransformer { _ in .systemOrange }
        config.imagePadding = 8
        config.titleLineBreakMode = .byWordWrapping
        config.contentInsets = NSDirectionalEdgeInsets(top: 8, leading: 12, bottom: 8, trailing: 12)
        banner.configuration = config
        banner.isHidden = true
        bannerHolder.isHidden = true
        banner.accessibilityIdentifier = "waitingBanner"
        banner.accessibilityHint = "Opens the agent that needs you"
        banner.addAction(UIAction { [weak self] _ in self?.openBannerAgent() }, for: .touchUpInside)
        banner.translatesAutoresizingMaskIntoConstraints = false
        bannerHolder.addSubview(banner)
        let bannerHeight = banner.heightAnchor.constraint(greaterThanOrEqualToConstant: 48)
        bannerHeight.priority = .defaultHigh
        NSLayoutConstraint.activate([
            banner.topAnchor.constraint(equalTo: bannerHolder.topAnchor),
            banner.bottomAnchor.constraint(equalTo: bannerHolder.bottomAnchor),
            bannerHeight,
            banner.centerXAnchor.constraint(equalTo: bannerHolder.centerXAnchor),
            banner.leadingAnchor.constraint(greaterThanOrEqualTo: bannerHolder.layoutMarginsGuide.leadingAnchor),
            banner.trailingAnchor.constraint(lessThanOrEqualTo: bannerHolder.layoutMarginsGuide.trailingAnchor),
        ])

        row.axis = .horizontal
        row.distribution = .fillEqually
        row.spacing = 1
        row.backgroundColor = .separator
        row.accessibilityIdentifier = "panes"

        stack.axis = .vertical
        stack.spacing = 4
        stack.translatesAutoresizingMaskIntoConstraints = false
        stack.addArrangedSubview(bannerHolder)
        stack.addArrangedSubview(row)
        view.addSubview(stack)
        NSLayoutConstraint.activate([
            stack.topAnchor.constraint(equalTo: view.safeAreaLayoutGuide.topAnchor),
            stack.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            stack.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            stack.bottomAnchor.constraint(equalTo: view.bottomAnchor),
        ])

        do {
            try add(first)
        } catch {
            initialOpenError = error
        }

        let center = NotificationCenter.default
        observers.append(center.addObserver(forName: UIScene.didEnterBackgroundNotification, object: nil, queue: .main) {
            [weak self] _ in self?.supervisor?.stop()
        })
        observers.append(center.addObserver(forName: UIScene.willEnterForegroundNotification, object: nil, queue: .main) {
            [weak self] _ in self?.resumed()
        })
    }

    override func viewWillAppear(_ animated: Bool) {
        super.viewWillAppear(animated)
        if !phone, tablet == nil, !panes.isEmpty { navigationController?.setNavigationBarHidden(true, animated: animated) }
    }

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        guard !started else { return }
        started = true
        if let initialOpenError {
            presentError(initialOpenError, from: self, title: "Cannot open session")
            return
        }
        // The first pane is installed before it has a window and can receive hardware shortcuts.
        panes[safe: focused]?.session.becomeFirstResponder()
        startSupervisor()
    }

    override func viewWillDisappear(_ animated: Bool) {
        super.viewWillDisappear(animated)
        if !phone, tablet == nil, isMovingFromParent { navigationController?.setNavigationBarHidden(false, animated: animated) }
    }

    override func didMove(toParent parent: UIViewController?) {
        super.didMove(toParent: parent)
        // A cancelled edge swipe also calls viewWillDisappear, but never removes the workspace.
        guard parent == nil, tablet?.relocating != true else { return }
        tablet?.detailRemoved()
        if tablet == nil { supervisor?.stop() }
        for pane in panes { pane.session.close() }
    }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        applyLayout()
    }

    private var sideBySide: Bool {
        !phone && traitCollection.horizontalSizeClass == .regular && view.bounds.width >= Self.comparisonWidth
    }

    private func applyLayout() {
        let both = sideBySide
        for (index, pane) in panes.enumerated() {
            let visible = both || index == focused
            if pane.container.isHidden == visible { pane.container.isHidden = !visible }
            pane.session.pollInterval = !visible ? 1.5 : index == focused ? 0.3 : 0.6
        }
        updateChrome()
    }

    private func leave() {
        if let tablet { tablet.clearDetail() } else { navigationController?.popViewController(animated: true) }
    }

    // MARK: panes

    private func makePane(_ agent: Agent) throws -> Pane {
        let key = SessionKey(scope: scope, destination: destination, id: agent.id)
        let model = try AppModel.shared.openSession(key)
        let drafts = drafts
        let session = SessionViewController(
            agent: agent, model: model, smoke: smoke, draft: drafts[key], saveDraft: { text in drafts[key] = text },
            reading: drafts.reading(key), saveReading: { drafts.setReading($0, for: key) })
        session.title = agent.displayTitle
        let pane = Pane(agent: agent, model: model, session: session)
        session.onFocus = { [weak self, weak pane] in
            guard let self, let pane, let index = self.panes.firstIndex(where: { $0 === pane }) else { return }
            self.focus(index, fromTouch: true)
        }
        session.onState = { [weak self, weak pane] state in
            guard let self, let pane else { return }
            self.stateChanged(pane, state)
        }
        session.navigationItem.titleMenuProvider = { [weak self, weak pane] _ in
            guard let self, let pane else { return nil }
            return self.switcher(for: pane)
        }
        pane.focusBar.translatesAutoresizingMaskIntoConstraints = false
        pane.focusBar.isUserInteractionEnabled = false
        pane.root.view.translatesAutoresizingMaskIntoConstraints = false
        pane.container.addSubview(pane.root.view)
        pane.container.addSubview(pane.focusBar)
        NSLayoutConstraint.activate([
            pane.focusBar.topAnchor.constraint(equalTo: pane.container.topAnchor),
            pane.focusBar.leadingAnchor.constraint(equalTo: pane.container.leadingAnchor),
            pane.focusBar.trailingAnchor.constraint(equalTo: pane.container.trailingAnchor),
            pane.focusBar.heightAnchor.constraint(equalToConstant: 2),
            pane.root.view.topAnchor.constraint(equalTo: pane.container.topAnchor),
            pane.root.view.leadingAnchor.constraint(equalTo: pane.container.leadingAnchor),
            pane.root.view.trailingAnchor.constraint(equalTo: pane.container.trailingAnchor),
            pane.root.view.bottomAnchor.constraint(equalTo: pane.container.bottomAnchor),
        ])
        pane.container.backgroundColor = .systemBackground
        pane.container.accessibilityIdentifier = "pane-\(agent.id)"
        return pane
    }

    private func install(_ pane: Pane, at index: Int) {
        addChild(pane.root)
        if phone {
            navigationItem.title = pane.session.title
            navigationItem.titleMenuProvider = pane.session.navigationItem.titleMenuProvider
            navigationItem.rightBarButtonItems = pane.session.navigationItem.rightBarButtonItems
            navigationItem.backButtonDisplayMode = .minimal
        }
        row.insertArrangedSubview(pane.container, at: index)
        pane.root.didMove(toParent: self)
    }

    private func remove(_ pane: Pane) {
        pane.session.close()
        pane.root.willMove(toParent: nil)
        pane.container.removeFromSuperview()
        pane.root.removeFromParent()
    }

    private func add(_ agent: Agent) throws {
        let pane = try makePane(agent)
        panes.append(pane)
        install(pane, at: panes.count - 1)
        focus(panes.count - 1)
    }

    /// Opens `agent` in the focused pane, or beside it when there is room for two. An agent that is already open is
    /// focused instead: one agent is shown in one pane.
    func open(_ agent: Agent, beside: Bool) {
        open(agent, beside: beside, from: focused)
    }

    private func open(_ agent: Agent, beside: Bool, from source: Int) {
        if let index = panes.firstIndex(where: { $0.agent.id == agent.id }) {
            focus(index)
            return
        }
        do {
            let pane = try makePane(agent)
            if beside, canCompare {
                tablet?.prepareComparison()
                if panes.count < 2 {
                    panes.append(pane)
                    install(pane, at: 1)
                    focus(1)
                } else {
                    replace(1 - source, with: pane)
                    focus(1 - source)
                }
            } else {
                replace(source, with: pane)
                focus(source)
            }
        } catch {
            presentError(error, from: self, title: "Cannot open session")
        }
    }

    private func replace(_ index: Int, with pane: Pane) {
        remove(panes[index])
        panes[index] = pane
        install(pane, at: index)
    }

    private func closePane(_ pane: Pane) {
        guard let index = panes.firstIndex(where: { $0 === pane }) else { return }
        guard panes.count > 1 else {
            leave()
            return
        }
        remove(pane)
        panes.remove(at: index)
        focus(min(focused > index ? focused - 1 : focused, panes.count - 1))
    }

    private func focus(_ index: Int, fromTouch: Bool = false) {
        guard panes.indices.contains(index) else { return }
        if fromTouch, focused == index { return }
        if focused != index { panes[safe: focused]?.container.endEditing(true) }
        focused = index
        tablet?.agents.select(panes[index].agent.id)
        applyLayout()
        // Touch focus belongs to the actual control, including text fields inside a request.
        if !fromTouch { panes[index].session.becomeFirstResponder() }
        refreshBanner()
    }

    private func updateChrome() {
        for (index, pane) in panes.enumerated() {
            pane.focusBar.backgroundColor = sideBySide && panes.count > 1 && index == focused ? view.tintColor : .clear
            let detail = subtitle(for: pane)
            if phone {
                if navigationItem.title != pane.session.title { navigationItem.title = pane.session.title }
                if navigationItem.subtitle != detail { navigationItem.subtitle = detail }
                continue
            }
            let item: UIBarButtonItem
            if let tablet, index == 0 || !sideBySide {
                let wide = tablet.wide
                item = UIBarButtonItem(image: UIImage(systemName: wide ? "sidebar.left" : "chevron.backward"), primaryAction: UIAction { [weak tablet] _ in
                    tablet?.toggleSidebar()
                })
                item.accessibilityLabel = wide ? "Toggle Agents" : "Back to Agents"
                item.accessibilityIdentifier = wide ? "toggleAgents" : "back"
            } else if index == 0 {
                item = UIBarButtonItem(image: UIImage(systemName: "chevron.backward"), primaryAction: UIAction { [weak self] _ in self?.leave() })
                item.accessibilityLabel = "Back to Agents"
                item.accessibilityIdentifier = "back"
            } else {
                item = UIBarButtonItem(image: UIImage(systemName: "xmark"), primaryAction: UIAction {
                    [weak self, weak pane] _ in if let pane { self?.closePane(pane) }
                })
                item.accessibilityLabel = "Close pane"
                item.accessibilityIdentifier = "closePane"
            }
            if pane.session.navigationItem.leftBarButtonItem?.accessibilityIdentifier != item.accessibilityIdentifier {
                pane.session.navigationItem.leftBarButtonItem = item
            }
            if pane.session.navigationItem.subtitle != detail { pane.session.navigationItem.subtitle = detail }
        }
    }

    // MARK: indicators

    private func subtitle(for pane: Pane) -> String? {
        let state: String
        switch pane.state.kind {
        case .waiting: state = "Needs you"
        case .idle, .connecting, .running: state = ""
        default: state = pane.state.text
        }
        let parts = [demo ? "Sample" : "", pane.agent.projectName, state].filter { !$0.isEmpty }
        return parts.isEmpty ? nil : parts.joined(separator: " · ")
    }

    /// Agents that need an answer and are not this pane's: the other pane's by its own state, the rest as listed.
    private func waitingElsewhere(than pane: Pane?) -> [AgentStatus] {
        var result: [AgentStatus] = []
        for status in supervisor?.agents ?? [] where status.id != pane?.agent.id {
            if let other = panes.first(where: { $0.agent.id == status.id }) {
                if other.state.kind == .waiting { result.append(status) }
            } else if status.state == "waiting" {
                result.append(status)
            }
        }
        return result
    }

    private func stateChanged(_ pane: Pane, _ state: PaneState) {
        let was = pane.state
        pane.state = state
        if state.kind == .waiting, was.kind != .waiting, panes.firstIndex(where: { $0 === pane }) != focused {
            UINotificationFeedbackGenerator().notificationOccurred(.warning)
        }
        updateChrome()
        refreshBanner()
    }

    func agentsChanged(_ agents: [AgentStatus], began: [AgentStatus]) {
        for pane in panes {
            guard let listed = agents.first(where: { $0.id == pane.agent.id }), pane.listedTitle != listed.title else { continue }
            pane.listedTitle = listed.title
            if !listed.title.isEmpty || pane.session.title == Agent.firstMessageTitle { pane.session.title = listed.listTitle }
        }
        let outside = began.filter { status in !panes.contains { $0.agent.id == status.id } }
        if !outside.isEmpty { UINotificationFeedbackGenerator().notificationOccurred(.warning) }
        updateChrome()
        refreshBanner()
    }

    private func refreshBanner() {
        let target = waitingElsewhere(than: panes[safe: focused])
        let name = target.first?.listTitle
        bannerAgent = target.first
        guard let name else {
            banner.isHidden = true
            bannerHolder.isHidden = true
            return
        }
        let title = target.count > 1 ? "\(target.count) agents waiting · Open next" : "\(name) is waiting"
        banner.configuration?.title = title
        banner.accessibilityLabel = title
        banner.isHidden = false
        bannerHolder.isHidden = false
    }

    private func openBannerAgent() {
        guard let status = bannerAgent else { return }
        open(status.agent, beside: false)
    }

    private func startSupervisor() {
        if let tablet {
            supervisor = tablet.agents.connectWatch()
            if let supervisor { agentsChanged(supervisor.agents, began: []) }
            return
        }
        do {
            let model = try AppModel.shared.openSession(SessionKey(scope: scope, destination: destination, id: "supervisor"))
            let supervisor = Supervisor(model: model, initialAgents: initialAgents)
            supervisor.onChange = { [weak self] agents, began in self?.agentsChanged(agents, began: began) }
            self.supervisor = supervisor
            supervisorError = nil
            if initialAgents != nil { agentsChanged(supervisor.agents, began: []) }
            supervisor.start()
        } catch {
            supervisorError = inspectionMessage(error)
        }
    }

    private func resumed() {
        guard started, !panes.isEmpty else { return }
        if let supervisor, tablet == nil {
            supervisor.start()
        } else {
            startSupervisor()
        }
        supervisor?.refresh()
    }

    // MARK: switching

    private func available(for pane: Pane?) -> [AgentStatus] {
        (supervisor?.agents ?? []).filter { status in
            status.note.isEmpty && !panes.contains { $0 !== pane && $0.agent.id == status.id }
        }
    }

    private func switcher(for pane: Pane) -> UIMenu {
        func item(_ agent: Agent, status: AgentStatus?, beside: Bool) -> UIAction {
            let open = panes.firstIndex { $0.agent.id == agent.id }
            let badge = status?.badge
            var detail = [agent.projectName, badge?.text ?? ""].filter { !$0.isEmpty }
            if let open, panes.count > 1 { detail.append("Pane \(open + 1)") }
            let icon = badge.flatMap { UIImage(systemName: $0.symbol)?.withTintColor($0.color, renderingMode: .alwaysOriginal) }
            let action = UIAction(
                title: status?.listTitle ?? open.flatMap { panes[$0].session.title } ?? agent.displayTitle,
                subtitle: detail.joined(separator: " · "), image: icon,
                attributes: status?.note.isEmpty != false || open != nil ? [] : .disabled,
                state: agent.id == pane.agent.id ? .on : .off
            ) { [weak self, weak pane] _ in
                guard let self, let pane, let index = self.panes.firstIndex(where: { $0 === pane }) else { return }
                self.open(agent, beside: beside, from: index)
            }
            action.accessibilityIdentifier = beside ? "beside-\(agent.id)" : "switch-\(agent.id)"
            return action
        }
        let listed = supervisor?.agents ?? []
        let openPanes = panes.map { open in
            item(open.agent, status: listed.first { $0.id == open.agent.id }, beside: false)
        }
        var sections: [UIMenuElement] = [UIMenu(title: "Open panes", options: .displayInline, children: openPanes)]
        let others = listed.filter { status in !panes.contains { $0.agent.id == status.id } }
        if others.isEmpty {
            if let failure = supervisor?.failure ?? supervisorError {
                sections.append(UIAction(title: "Cannot list agents: \(failure)", attributes: .disabled) { _ in })
            } else if supervisor?.isLoading == false {
                sections.append(UIAction(title: "No other agents", attributes: .disabled) { _ in })
            }
        } else {
            // What needs the reader comes first, in the order the list shows.
            for group in AgentGroup.allCases {
                let members = others.filter { $0.group == group }
                if !members.isEmpty {
                    sections.append(UIMenu(title: group.title, options: .displayInline, children: members.map { item($0.agent, status: $0, beside: false) }))
                }
            }
        }
        if canCompare, !others.isEmpty {
            sections.append(UIMenu(title: "Open beside", options: .displayInline, children: others.map { item($0.agent, status: $0, beside: true) }))
        }
        if panes.count > 1 {
            sections.append(UIAction(title: "Close this pane", image: UIImage(systemName: "xmark")) { [weak self, weak pane] _ in
                if let pane { self?.closePane(pane) }
            })
        }
        return UIMenu(title: "Agents", children: sections)
    }

    // MARK: keyboard

    override var keyCommands: [UIKeyCommand]? {
        func command(_ input: String, _ mods: UIKeyModifierFlags, _ title: String, _ action: Selector) -> UIKeyCommand {
            let c = UIKeyCommand(title: title, action: action, input: input, modifierFlags: mods)
            c.wantsPriorityOverSystemBehavior = true
            return c
        }
        var list = [
            command("\t", .control, "Next Agent", #selector(keyNextAgent)),
            command("\t", [.control, .shift], "Previous Agent", #selector(keyPreviousAgent)),
            command("j", .command, "Go to Waiting Agent", #selector(keyWaiting)),
            command("w", .command, "Close Pane", #selector(keyClosePane)),
            command("b", [.command, .shift], "Open Beside", #selector(keyBeside)),
            command("j", [.command, .shift], "Jobs", #selector(keyJobs)),
            command("u", [.command, .shift], "Usage", #selector(keyUsage)),
        ]
        if panes.count > 1 {
            list.append(command(UIKeyCommand.inputRightArrow, [.command, .alternate], "Next Pane", #selector(keyNextPane)))
            list.append(command(UIKeyCommand.inputLeftArrow, [.command, .alternate], "Previous Pane", #selector(keyPreviousPane)))
        }
        return list
    }

    private func cycle(_ step: Int) {
        guard let pane = panes[safe: focused] else { return }
        let all = available(for: pane)
        guard !all.isEmpty else { return }
        let at = all.firstIndex { $0.id == pane.agent.id } ?? (step > 0 ? -1 : 0)
        let next = all[((at + step) % all.count + all.count) % all.count]
        guard next.id != pane.agent.id else { return }
        open(next.agent, beside: false)
    }

    @objc private func keyNextAgent() { cycle(1) }
    @objc private func keyPreviousAgent() { cycle(-1) }

    @objc private func keyWaiting() {
        guard let status = waitingElsewhere(than: panes[safe: focused]).first else { return }
        open(status.agent, beside: false)
    }

    @objc private func keyBeside() {
        guard canCompare, let status = available(for: nil).first(where: { s in !panes.contains { $0.agent.id == s.id } }) else { return }
        open(status.agent, beside: true)
    }

    @objc private func keyClosePane() {
        if let pane = panes[safe: focused] { closePane(pane) }
    }

    @objc private func keyNextPane() { focus((focused + 1) % panes.count) }
    @objc private func keyPreviousPane() { focus((focused + panes.count - 1) % panes.count) }

    @objc private func keyJobs() {
        guard let pane = panes[safe: focused] else { return }
        showInspection(from: pane.session, agent: pane.agent, model: pane.model, tab: 2)
    }

    @objc private func keyUsage() {
        guard let pane = panes[safe: focused] else { return }
        showInspection(from: pane.session, agent: pane.agent, model: pane.model, tab: 3)
    }

    #if DEBUG
    /// The panes' agent ids, left to right, and which one has focus.
    var smokeLayout: (ids: [String], focused: Int) { (panes.map(\.agent.id), focused) }
    var smokeSideBySide: Bool { sideBySide }
    var smokeBanner: String? { bannerHolder.isHidden ? nil : banner.configuration?.title }
    func smokePane(_ id: String) -> SessionViewController? { panes.first { $0.agent.id == id }?.session }
    func smokeFocus(_ id: String) {
        if let index = panes.firstIndex(where: { $0.agent.id == id }) { focus(index) }
    }
    func smokeTapBanner() { openBannerAgent() }
    func smokeCompare() { keyBeside() }
    func smokeOpen(_ agent: Agent, beside: Bool) { open(agent, beside: beside) }
    func smokeInspect(tab: Int) {
        if tab == 2 { keyJobs() } else { keyUsage() }
    }
    #endif
}

private extension Array {
    subscript(safe index: Int) -> Element? { indices.contains(index) ? self[index] : nil }
}
