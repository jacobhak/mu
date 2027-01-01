import AVFoundation
import CryptoKit
import PhotosUI
import UIKit
import UniformTypeIdentifiers

// Self-sizing rows and workspace banners can move the end after the controller's layout pass.
private final class TranscriptTable: UITableView {
    var endMoved: ((CGFloat) -> Void)?
    #if DEBUG
    var reconfigured = 0
    override func reconfigureRows(at paths: [IndexPath]) {
        reconfigured += paths.count
        super.reconfigureRows(at: paths)
    }
    #endif
    private var lastEnd: CGFloat?

    override func layoutSubviews() {
        super.layoutSubviews()
        let end = contentSize.height - bounds.height
        let previous = lastEnd
        lastEnd = end
        if let previous, end != previous { endMoved?(end - previous) }
    }
}

private final class FloatingDock: UIStackView {
    var onLayout: (() -> Void)?
    var passThroughViews: [UIView] = []

    override func layoutSubviews() {
        super.layoutSubviews()
        onLayout?()
    }

    override func hitTest(_ point: CGPoint, with event: UIEvent?) -> UIView? {
        let hit = super.hitTest(point, with: event)
        if hit === self || passThroughViews.contains(where: { $0 === hit }) { return nil }
        return hit
    }
}

/// Slows polling while a session has nothing to say.
struct PollBackoff {
    /// Unchanged polls before the interval starts to grow.
    static let grace = 10
    static let ceiling: TimeInterval = 2.4
    private var unchanged = 0

    mutating func reset() { unchanged = 0 }
    mutating func idled() { unchanged = min(unchanged + 1, Self.grace + 16) }

    func interval(base: TimeInterval) -> TimeInterval {
        guard unchanged > Self.grace else { return base }
        return min(base * pow(1.5, Double(unchanged - Self.grace)), max(base, Self.ceiling))
    }

    #if DEBUG
    static func smokeFailure() -> String? {
        var backoff = PollBackoff()
        for _ in 0..<grace { backoff.idled() }
        guard backoff.interval(base: 0.3) == 0.3 else { return "polling slowed within its grace" }
        backoff.idled()
        guard backoff.interval(base: 0.3) > 0.3 else { return "idle polling did not slow" }
        for _ in 0..<100 { backoff.idled() }
        guard backoff.interval(base: 0.3) == ceiling, backoff.interval(base: 5) == 5 else { return "wrong idle poll limit" }
        backoff.reset()
        return backoff.interval(base: 0.3) == 0.3 ? nil : "polling stayed slow after a change"
    }
    #endif
}

final class SessionViewController: UIViewController, UITableViewDataSource, UITextViewDelegate,
    PHPickerViewControllerDelegate, UIImagePickerControllerDelegate, UINavigationControllerDelegate,
    UIDocumentPickerDelegate, UITableViewDelegate, UIGestureRecognizerDelegate
{
    let agent: Agent
    let model: SessionModel
    private let smoke: Bool

    /// Set by the workspace: this pane was touched, and what it shows changed.
    var onFocus: (() -> Void)?
    var onState: ((PaneState) -> Void)?
    var onWorkspaceCommand: ((SessionNativeAlias, UIViewController) -> Void)?
    /// This conversation was just archived with nothing unsent; `true` when the workspace left for the list.
    var onArchived: ((SessionRow) -> Bool)?
    private var lastState = PaneState.connecting

    /// The host predates lifecycle state until a row says otherwise: the toolbar keeps Changes.
    private var lifecycleSupported = false
    private var sessionRow: SessionRow?
    private var pushedRow: SessionRow?
    private var rowGeneration = 0
    private var acting = false
    /// A message held while the agent for a stored conversation starts.
    private var pendingSend: (text: String, afterTurn: Bool)?
    private var continuing = false
    private var coldPath: String? { drafts.cold[draftKey] }
    /// Showing a stored conversation: there is no agent to control.
    private var readingStored: Bool { !detached && snap?.cold == true && (snap?.ready ?? false) }
    private let archiveButton = UIButton(type: .system)
    private let archivedBar = UIStackView()
    private let unarchiveButton = UIButton(type: .system)
    private let offerFooter = UIView()
    private let offerButton = UIButton(type: .system)
    private let undoBanner = UndoBanner()
    /// An unfocused or hidden pane polls less often.
    var pollInterval: TimeInterval = 0.3 {
        didSet {
            guard pollInterval != oldValue else { return }
            backoff.reset()
            if timer != nil { scheduleTimer() }
        }
    }
    private var backoff = PollBackoff()

    private var rows: [Row] = [] {
        didSet { rowRevision += 1 }
    }
    private var rowRevision = 0
    private var liveJobs: [JobDetail] = []
    private var outlineActivity: String?
    private var snap: Snapshot?
    private var detached = false
    /// The agent channel is detached while the app is in the background.
    private var suspended = false
    /// The workspace's focused pane; a single conversation always is.
    var presenceFocused = true {
        didSet { if presenceFocused != oldValue { presenceChanged() } }
    }
    private var onScreen = false
    /// The agent was last told the person is here.
    private var announced = false
    /// The last snapshot had a connection in control, which is where presence can be sent.
    private var wasControlling = false
    /// The session has been ready once, so a later catch-up is a reconnect.
    private var opened = false
    /// Back from the background: the reconnect can finish before any not-ready snapshot is polled.
    private var resumed = false
    private var checkingSetup = false
    private var checkedModel: String?
    /// A submission waiting for the agent to report the model it was told to select.
    private var awaitingModel: ((String) -> Void)?
    private var busy = false
    private var polling = false
    private var pollGeneration = 0
    private var linkTask: Task<Void, Never>?
    private var timer: Timer?
    private var observers: [NSObjectProtocol] = []

    private var attachments: [Attachment] = [] {
        didSet { updateSendButtons(); saveDraft() }
    }
    private var history: [ComposerDraft] = []
    private var historyIndex: Int?
    private var historyDraft = ComposerDraft()

    private var conversationEdge: NSLayoutConstraint!

    func reserveInspector(width: CGFloat) {
        conversationEdge.constant = -width
    }

    private let statusLabel = UILabel.themed()
    private let modeLabel = UILabel.themed()
    private let contextButton = UIButton(type: .system)
    private let recoveredButton = UIButton(type: .system)
    private let activitySpinner = UIActivityIndicatorView(style: .medium)
    private let activity = UIStackView()
    private let prChipRow = UIStackView(arrangedSubviews: [UIView()])

    private var interrupting = false
    private var submissions = 0
    private var commands = 0
    private let progressButton = UIButton(type: .system)
    private let prChip: PullRequestChip
    private lazy var terminalEntry = TerminalEntry(model: model) { [weak self] in self }
    private weak var todoSheet: TodoViewController?
    private weak var subagentSheet: SubagentTranscriptViewController?
    private let emptyLabel = UILabel.themed()
    private let table = TranscriptTable(frame: .zero, style: .plain)
    private let latest = UIButton(type: .system)
    private let pending = UIStackView()
    private let showPending = UIButton(type: .system)
    private var minimizedQuestion: UInt64?
    private let input = ComposerTextView()
    private let sendButton = UIButton(type: .system)
    private let interruptButton = UIButton(type: .system)
    private let reviewButton = UIButton(type: .system)
    private let attachButton = UIButton(type: .system)
    private let modelButton = UIButton(type: .system)
    private let thinkingButton = UIButton(type: .system)
    private let strip = AttachmentStrip()
    private let reconnectButton = UIButton(type: .system)
    private let queueBox = UIStackView()
    private let queueLabel = UILabel.themed()
    private let clearQueueButton = UIButton(type: .system)
    private let approvalBox = UIStackView()
    private let approvalScroll = UIScrollView()
    private let approvalTitle = UILabel.themed()
    private let approvalText = UITextView.themed()
    private let allowButton = UIButton(type: .system)
    private let denyButton = UIButton(type: .system)
    private let secretNote = UILabel.themed()
    private let secretField = UITextField()
    private let dock = RequestDock()
    private let detailsButton = UIButton(type: .system)
    private var questionSheet: QuestionSheetViewController?
    private let retryButton = UIButton(type: .system)
    private let historyHeader = UIView()
    private let historyStack = UIStackView()
    private let historyPreview = UILabel.themed()

    private let historyStatus = UILabel.themed()
    private let historySpinner = UIActivityIndicatorView(style: .medium)
    private var pagingStart: CGFloat?
    private let suggestionList = SuggestionList()
    private let findBar = FindBar()
    private let selectionBar = SelectionBar()
    private let toast = UILabel.themed()
    private let composerBar = UIStackView()
    private let bottomStack = FloatingDock()
    private let dockArea = UIStackView()
    private var emptyCenterY: NSLayoutConstraint!

    /// What the table shows after folding work groups. Rows stay the retained messages.
    private var outline = Outline()
    private var rowHeights: [String: CGFloat] = [:]
    private var rowHeightWidth: CGFloat = 0
    private var displayedKeys: [ObjectIdentifier: String] = [:]
    private var visiblePresentations = NSHashTable<PresentationCell>.weakObjects()
    private var deferredTailKey: String?
    private var items: [OutlineItem] { outline.items }
    private var defaultDepth = TranscriptDefaults.depth
    private var defaultThinking = TranscriptSetting.showThinking.enabled
    private var depth = TranscriptDefaults.depth
    private var showThinking = TranscriptSetting.showThinking.enabled
    private var appearanceSize = DeviceAppearance.textSize
    private var appearancePalette = DeviceAppearance.customPalette
    /// Folds the reader set, by item key; they outlast streaming and a call finishing, and a depth change clears them.
    private var folds: [String: Bool] = [:]
    /// Which tool cards show all their output lines, by call id.
    private var fullTools: Set<String> = []
    private var loadingResults: Set<String> = []
    private var findQuery = ""
    /// Matches in retained rows, folded or not.
    private var matches: [(row: Int, occurrence: Int)] = []
    private var matchIndex: Int?
    private var matchPath: [String] = []
    private var renderedText: [String: [String]] = [:]
    private var tableOffsets: [String: [Int: CGFloat]] = [:]
    private var selecting = false
    private var selected: Set<String> = []
    private var toastWork: DispatchWorkItem?

    private var suggestions: [Suggestion] = builtinSuggestions()
    private var suggestionsLoaded = false
    private var suggestionsFetched = false
    private var afterSuggestions: [() -> Void] = []
    /// A submitted slash line that waits for the host's list to say whether it is a command or a message.
    private var heldSubmit: (text: String, afterTurn: Bool)?
    private var shownSuggestions: [Suggestion] = []
    private var suggestionIndex = 0
    private var suggestionsDismissedFor: String?
    private var loadingEarlier = false
    private var requestedCursor: String?
    private var afterEarlier: (() -> Void)?
    private var inspecting = false

    private var smokeStage = 0
    private var secretApproval: UInt64?

    private let drafts: DraftStore
    private var draftKey: SessionKey { SessionKey(scope: model.key.scope, id: liveAgent.id) }
    private var restoredThrough: UInt64 = 0
    private var openingRestoredDraft = false
    private func saveDraft() { drafts.save(draftKey, text: input.draft, attachments: attachments) }
    private let reading: ReadingAnchor?
    private let saveReading: (ReadingAnchor) -> Void
    private var restoredReading = false
    private var cached: SavedTranscript?
    private var followingCatchUp = false
    private var historyPages = 0
    private var displayedTranscript: SavedTranscript {
        cached ?? SavedTranscript(rows: rows, pages: historyPages)
    }

    init(
        agent: Agent, model: SessionModel, smoke: Bool, drafts: DraftStore, prBadges: PrBadges,
        reading: ReadingAnchor? = nil, saveReading: @escaping (ReadingAnchor) -> Void = { _ in }
    ) {
        self.drafts = drafts
        self.reading = reading
        self.saveReading = saveReading
        self.agent = agent
        prChip = PullRequestChip(badges: prBadges)
        self.model = model
        self.smoke = smoke
        super.init(nibName: nil, bundle: nil)
        title = agent.title.isEmpty ? agent.id : agent.title
        input.draft = drafts.text(model.key)
        attachments = drafts.attachments(model.key)
    }

    required init?(coder: NSCoder) { fatalError() }

    private var cwd: String { snap.flatMap { $0.cwd.isEmpty ? nil : $0.cwd } ?? agent.cwd }
    private var attachID: String { attachedID ?? agent.id }
    private var attachedID: String?
    var liveAgent: Agent { Agent(id: attachID, title: title ?? agent.title, cwd: cwd) }
    private var running: Bool { snap?.running ?? false }
    private var controlling: Bool { !detached && !resumed && !busy && (snap?.ready ?? false) && (snap?.control ?? false) }
    var requestVisible: Bool { questionSheet != nil }

    override var canBecomeFirstResponder: Bool { true }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .themeBackground
        reviewButton.setImage(UIImage(systemName: "doc.text.magnifyingglass"), for: .normal)
        reviewButton.addAction(UIAction { [weak self] _ in self?.review() }, for: .touchUpInside)
        reviewButton.accessibilityLabel = "Changes"
        reviewButton.accessibilityIdentifier = "review"
        archiveButton.setImage(UIImage(systemName: "archivebox"), for: .normal)
        archiveButton.addAction(UIAction { [weak self] _ in self?.performRowAction() }, for: .touchUpInside)
        archiveButton.accessibilityIdentifier = "archiveSession"
        archiveButton.accessibilityLabel = "Archive"
        archiveButton.isHidden = true
        let more = UIButton(type: .system)
        more.setImage(UIImage(systemName: "ellipsis.circle"), for: .normal)
        more.showsMenuAsPrimaryAction = true
        more.menu = UIMenu(children: [
            UIDeferredMenuElement.uncached { [weak self] completion in
                let detach = UIAction(title: "Detach", image: UIImage(systemName: "rectangle.portrait.and.arrow.right"),
                                      attributes: self?.detached == false ? [] : .disabled) { [weak self] _ in self?.detach() }
                completion([detach])
            },
            UIAction(title: "Rename…", image: UIImage(systemName: "pencil")) { [weak self] _ in self?.promptRename() },
            UIAction(title: "Commands…", image: UIImage(systemName: "slash.circle")) { [weak self] _ in self?.chooseCommand() },
            UIAction(title: "Settings", image: UIImage(systemName: "gearshape")) { [weak self] _ in self?.openSettings() },
            UIMenu(title: "Host & Agents", image: UIImage(systemName: "rectangle.stack"), children: [
                UIDeferredMenuElement.uncached { [weak self] completion in
                    guard let self else { completion([]); return }
                    let actions: [(String, String, SessionNativeAlias, Bool)] = [
                        ("Message Another Agent…", "envelope", .message, self.controlling),
                        ("Move to Another Host…", "arrow.left.arrow.right", .move, self.controlling),
                        ("Parked Plans", "doc.text", .plans, true),
                        ("Deliver…", "arrow.triangle.branch", .deliver, self.controlling),
                        ("Scheduled Prompts", "calendar", .schedule, true),
                        ("Skills", "book", .skills, true),
                        ("Plugins", "puzzlepiece.extension", .plugins, true),
                        ("Context Trust", "checkmark.shield", .context, true),
                    ]
                    completion(actions.map { title, symbol, alias, enabled in
                        UIAction(title: title, image: UIImage(systemName: symbol), attributes: enabled ? [] : .disabled) {
                            [weak self] _ in self?.openAlias(alias)
                        }
                    })
                },
            ]),
            UIAction(title: "Session Details", image: UIImage(systemName: "info.circle")) {
                [weak self] _ in self?.showSessionDetails()
            },
            UIAction(title: "Queued Messages", image: UIImage(systemName: "text.badge.plus")) {
                [weak self] _ in self?.showQueue()
            },
            UIAction(title: "Clear Queue", image: UIImage(systemName: "trash"), attributes: .destructive) {
                [weak self] _ in self?.clearQueue()
            },
        ])
        more.accessibilityLabel = "More"
        more.accessibilityIdentifier = "more"
        // A single item keeps long titles from folding both actions into a second More menu.
        let actions = UIStackView(arrangedSubviews: [reviewButton, archiveButton, more])
        for button in [reviewButton, archiveButton, more] {
            button.tintColor = .themeLabel
            // A hidden arranged button collapses, which a required width would fight.
            let width = button.widthAnchor.constraint(equalToConstant: 44)
            width.priority = UILayoutPriority(999)
            width.isActive = true
            button.heightAnchor.constraint(equalToConstant: 44).isActive = true
        }
        navigationItem.rightBarButtonItem = UIBarButtonItem(customView: actions)
        more.menu = UIMenu(children: [
            UIMenu(options: .displayInline, children: [
                UIDeferredMenuElement.uncached { [weak self] completion in completion(self?.lifecycleMenu() ?? []) },
            ]),
            UIMenu(options: .displayInline, children: [
                UIDeferredMenuElement.uncached { [weak self] completion in
                    let cycle = UIAction(title: "Cycle Transcript Detail", image: UIImage(systemName: "list.bullet.indent")) {
                        [weak self] _ in self?.cycleDepth()
                    }
                    let thinking = UIAction(
                        title: "Show Thinking", image: UIImage(systemName: "brain"),
                        state: self?.showThinking == true ? .on : .off) { [weak self] _ in self?.toggleShowThinking() }
                    completion([cycle, thinking])
                },
            ]),
            UIMenu(title: "Transcript", options: .displayInline, children: [
                UIAction(title: "Find in Conversation", image: UIImage(systemName: "magnifyingglass")) {
                    [weak self] _ in self?.openFind()
                },
                UIAction(title: "Select Messages", image: UIImage(systemName: "checkmark.circle")) {
                    [weak self] _ in self?.beginSelecting()
                },
                UIAction(title: "Load Earlier History", image: UIImage(systemName: "clock.arrow.circlepath")) {
                    [weak self] _ in self?.loadEarlier()
                },
                UIAction(title: "Previous Prompt", image: UIImage(systemName: "arrow.up.to.line")) {
                    [weak self] _ in self?.jumpPrompt(-1)
                },
                UIAction(title: "Next Prompt", image: UIImage(systemName: "arrow.down.to.line")) {
                    [weak self] _ in self?.jumpPrompt(1)
                },
                UIAction(title: "Top of Transcript", image: UIImage(systemName: "arrow.up")) {
                    [weak self] _ in self?.scrollTop()
                },
                UIAction(title: "Latest", image: UIImage(systemName: "arrow.down")) {
                    [weak self] _ in self?.scrollBottom()
                },
            ]),
        ] + (more.menu?.children ?? []))

        let summaryText = UIConfigurationTextAttributesTransformer { attrs in
            var attrs = attrs
            attrs.font = MobileStyle.summary
            return attrs
        }
        statusLabel.font = MobileStyle.summary
        statusLabel.textColor = .themeSecondaryLabel
        statusLabel.adjustsFontForContentSizeCategory = true
        statusLabel.numberOfLines = 0
        statusLabel.accessibilityIdentifier = "sessionStatus"
        modeLabel.font = MobileStyle.summary
        modeLabel.adjustsFontForContentSizeCategory = true
        modeLabel.textColor = .themeSecondaryLabel
        modeLabel.numberOfLines = 0
        statusLabel.isHidden = true
        modeLabel.isHidden = true
        modeLabel.accessibilityIdentifier = "modeStatus"
        var contextConfig = UIButton.Configuration.plain()
        contextConfig.contentInsets = NSDirectionalEdgeInsets(top: 0, leading: 6, bottom: 0, trailing: 6)
        contextConfig.titleLineBreakMode = .byTruncatingTail
        contextConfig.titleTextAttributesTransformer = UIConfigurationTextAttributesTransformer {
            var attributes = $0
            attributes.font = MobileStyle.secondary
            return attributes
        }
        contextConfig.baseForegroundColor = .themeSecondaryLabel
        contextButton.configuration = contextConfig
        contextButton.accessibilityIdentifier = "contextUsage"
        contextButton.accessibilityHint = "Shows session details"
        contextButton.addAction(UIAction { [weak self] _ in self?.showSessionDetails() }, for: .touchUpInside)
        contextButton.setContentHuggingPriority(.required, for: .horizontal)
        contextButton.setContentCompressionResistancePriority(.required, for: .horizontal)
        contextButton.heightAnchor.constraint(greaterThanOrEqualToConstant: 48).isActive = true
        contextButton.isHidden = true
        recoveredButton.titleLabel?.font = MobileStyle.summary
        recoveredButton.titleLabel?.adjustsFontForContentSizeCategory = true
        recoveredButton.accessibilityIdentifier = "restoredDrafts"
        recoveredButton.addAction(UIAction { [weak self] _ in self?.showRecoveredDrafts() }, for: .touchUpInside)
        recoveredButton.isHidden = true
        let sessionStatus = UIStackView(arrangedSubviews: [statusLabel, modeLabel])
        sessionStatus.axis = .vertical
        sessionStatus.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)

        reconnectButton.setTitle("Reconnect", for: .normal)
        reconnectButton.accessibilityIdentifier = "reconnect"
        reconnectButton.addAction(UIAction { [weak self] _ in self?.attach() }, for: .touchUpInside)
        progressButton.accessibilityIdentifier = "todoProgress"
        progressButton.isHidden = true
        for button in [reconnectButton, retryButton, progressButton] {
            button.titleLabel?.font = MobileStyle.summary
            button.titleLabel?.adjustsFontForContentSizeCategory = true
            for anchor in [button.widthAnchor, button.heightAnchor] {
                let minimum = anchor.constraint(greaterThanOrEqualToConstant: 48)
                minimum.priority = UILayoutPriority(999)
                minimum.isActive = true
            }
        }
        progressButton.setContentCompressionResistancePriority(.required, for: .horizontal)
        progressButton.addAction(UIAction { [weak self] _ in self?.showProgress() }, for: .touchUpInside)
        activitySpinner.accessibilityIdentifier = "sessionActivity"
        activitySpinner.isAccessibilityElement = true
        activitySpinner.hidesWhenStopped = true
        let activitySpacer = UIView()
        activitySpacer.isUserInteractionEnabled = false
        prChip.open = { [weak self] link in self?.openPullRequest(link) }
        for subview in [sessionStatus, reconnectButton, retryButton, activitySpacer, prChip, progressButton] {
            activity.addArrangedSubview(subview)
        }
        activity.spacing = 8
        activity.alignment = .center
        activity.isLayoutMarginsRelativeArrangement = true
        activity.layoutMargins = UIEdgeInsets(top: 0, left: 16, bottom: 0, right: 16)
        activity.isHidden = true
        prChipRow.alignment = .center
        prChipRow.isLayoutMarginsRelativeArrangement = true
        prChipRow.layoutMargins = activity.layoutMargins
        prChipRow.isHidden = true
        statusLabel.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)


        table.dataSource = self
        table.delegate = self
        table.endMoved = { [weak self] delta in self?.keepLatestVisible(lost: delta) }
        table.alwaysBounceVertical = true
        table.allowsSelection = false
        table.separatorStyle = .none
        table.rowHeight = UITableView.automaticDimension
        table.estimatedRowHeight = 64
        table.keyboardDismissMode = .interactive
        table.alwaysBounceVertical = true
        let dismiss = UITapGestureRecognizer(target: self, action: #selector(transcriptTapped))
        dismiss.cancelsTouchesInView = false
        dismiss.delegate = self
        table.addGestureRecognizer(dismiss)
        table.register(TranscriptCell.self, forCellReuseIdentifier: TranscriptCell.reuse)
        table.register(ToolCell.self, forCellReuseIdentifier: ToolCell.reuse)
        table.register(PresentationCell.self, forCellReuseIdentifier: PresentationCell.reuse)
        table.register(PresentedChartCell.self, forCellReuseIdentifier: PresentedChartCell.reuse)
        table.register(PresentedDiagramCell.self, forCellReuseIdentifier: PresentedDiagramCell.reuse)
        table.register(GroupCell.self, forCellReuseIdentifier: GroupCell.reuse)
        table.accessibilityIdentifier = "transcript"
        table.backgroundColor = MobileStyle.transcriptBackground
        table.contentInset = UIEdgeInsets(top: 8, left: 0, bottom: 12, right: 0)
        table.cellLayoutMarginsFollowReadableWidth = false
        emptyLabel.text = "No messages yet\nSend a message to start."
        emptyLabel.numberOfLines = 0
        emptyLabel.textAlignment = .center
        emptyLabel.textColor = appearancePalette?.text.color ?? .themeSecondaryLabel
        emptyLabel.font = MobileStyle.body
        emptyLabel.adjustsFontForContentSizeCategory = true
        emptyLabel.accessibilityIdentifier = "emptyTranscript"
        emptyLabel.isHidden = true
        emptyLabel.translatesAutoresizingMaskIntoConstraints = false
        let emptyBackdrop = UIView()
        emptyBackdrop.addSubview(emptyLabel)
        emptyCenterY = emptyLabel.centerYAnchor.constraint(equalTo: emptyBackdrop.centerYAnchor)
        NSLayoutConstraint.activate([
            emptyLabel.centerXAnchor.constraint(equalTo: emptyBackdrop.centerXAnchor),
            emptyCenterY,
            emptyLabel.leadingAnchor.constraint(greaterThanOrEqualTo: emptyBackdrop.leadingAnchor, constant: 32),
            emptyLabel.trailingAnchor.constraint(lessThanOrEqualTo: emptyBackdrop.trailingAnchor, constant: -32),
        ])
        table.backgroundView = emptyBackdrop
        registerForTraitChanges([UITraitPreferredContentSizeCategory.self]) { (controller: SessionViewController, _) in
            controller.refreshTranscriptType()
        }
        NotificationCenter.default.addObserver(self, selector: #selector(preferencesChanged),
                                               name: DevicePreferences.changed, object: nil)

        queueLabel.font = MobileStyle.summary
        queueLabel.heightAnchor.constraint(greaterThanOrEqualToConstant: 48).isActive = true
        queueLabel.adjustsFontForContentSizeCategory = true
        queueLabel.numberOfLines = 3
        queueLabel.accessibilityIdentifier = "queue"
        queueLabel.isUserInteractionEnabled = true
        queueLabel.accessibilityTraits = .button
        queueLabel.accessibilityHint = "Shows each queued message"
        queueLabel.addGestureRecognizer(UITapGestureRecognizer(target: self, action: #selector(showQueue)))
        clearQueueButton.setTitle("Clear", for: .normal)
        clearQueueButton.titleLabel?.font = MobileStyle.summary
        clearQueueButton.titleLabel?.adjustsFontForContentSizeCategory = true
        clearQueueButton.widthAnchor.constraint(greaterThanOrEqualToConstant: 48).isActive = true
        clearQueueButton.heightAnchor.constraint(greaterThanOrEqualToConstant: 48).isActive = true
        clearQueueButton.accessibilityIdentifier = "clearQueue"
        clearQueueButton.addAction(UIAction { [weak self] _ in self?.clearQueue() }, for: .touchUpInside)
        clearQueueButton.setContentHuggingPriority(.required, for: .horizontal)
        queueBox.addArrangedSubview(queueLabel)
        queueBox.addArrangedSubview(clearQueueButton)
        queueBox.spacing = 10
        queueBox.alignment = .center
        queueBox.isLayoutMarginsRelativeArrangement = true
        queueBox.layoutMargins = UIEdgeInsets(top: 4, left: 16, bottom: 4, right: 16)
        queueBox.backgroundColor = .themeSurface
        queueBox.isHidden = true

        approvalTitle.text = "Approval requested"
        approvalTitle.font = MobileStyle.heading
        approvalTitle.adjustsFontForContentSizeCategory = true
        approvalTitle.numberOfLines = 0
        approvalText.isEditable = false
        approvalText.font = MobileStyle.code
        approvalText.adjustsFontForContentSizeCategory = true
        approvalText.backgroundColor = .themeInset
        approvalText.layer.cornerRadius = 10
        approvalText.textContainerInset = UIEdgeInsets(top: 12, left: 10, bottom: 12, right: 10)
        approvalText.accessibilityIdentifier = "approvalText"
        approvalText.isScrollEnabled = false
        allowButton.setTitle("Allow once", for: .normal)
        allowButton.accessibilityIdentifier = "allow"
        allowButton.addAction(UIAction { [weak self] _ in self?.answer(allow: true) }, for: .touchUpInside)
        denyButton.setTitle("Deny", for: .normal)
        denyButton.setTitleColor(.themeRed, for: .normal)
        denyButton.accessibilityIdentifier = "deny"
        denyButton.addAction(UIAction { [weak self] _ in self?.answer(allow: false) }, for: .touchUpInside)
        let buttons = UIStackView(arrangedSubviews: [UIView(), denyButton, allowButton])
        buttons.spacing = 12
        for button in [denyButton, allowButton] {
            button.widthAnchor.constraint(greaterThanOrEqualToConstant: 48).isActive = true
            button.heightAnchor.constraint(greaterThanOrEqualToConstant: 48).isActive = true
            button.titleLabel?.font = MobileStyle.summary
            button.titleLabel?.adjustsFontForContentSizeCategory = true
        }
        var allowStyle = UIButton.Configuration.filled()
        allowStyle.baseBackgroundColor = .themeLabel
        allowStyle.baseForegroundColor = .themeBackground
        allowStyle.cornerStyle = .medium
        allowStyle.titleTextAttributesTransformer = summaryText
        allowButton.configuration = allowStyle
        approvalBox.axis = .vertical
        approvalBox.spacing = 10
        approvalBox.isLayoutMarginsRelativeArrangement = true
        approvalBox.layoutMargins = UIEdgeInsets(top: 12, left: 16, bottom: 12, right: 16)
        detailsButton.setTitle("Details", for: .normal)
        detailsButton.titleLabel?.font = MobileStyle.summary
        detailsButton.titleLabel?.adjustsFontForContentSizeCategory = true
        detailsButton.widthAnchor.constraint(greaterThanOrEqualToConstant: 48).isActive = true
        detailsButton.heightAnchor.constraint(greaterThanOrEqualToConstant: 48).isActive = true
        detailsButton.accessibilityIdentifier = "approvalDetails"
        detailsButton.accessibilityHint = "Reads the whole request in a full sheet"
        detailsButton.addAction(UIAction { [weak self] _ in self?.showApprovalDetails() }, for: .touchUpInside)
        let approvalHeader = UIStackView(arrangedSubviews: [approvalTitle, detailsButton])
        approvalHeader.alignment = .center
        approvalHeader.spacing = 8
        secretNote.font = MobileStyle.secondary
        secretNote.adjustsFontForContentSizeCategory = true
        secretNote.numberOfLines = 0
        secretNote.accessibilityIdentifier = "secretNote"
        secretNote.isHidden = true
        secretField.placeholder = "Secret (sent once, never saved)"
        secretField.applyThemedBorder()
        secretField.font = MobileStyle.body
        secretField.adjustsFontForContentSizeCategory = true
        let secretHeight = secretField.heightAnchor.constraint(greaterThanOrEqualToConstant: 48)
        secretHeight.priority = UILayoutPriority(999)
        secretHeight.isActive = true
        secretField.setContentCompressionResistancePriority(.init(999), for: .vertical)
        secretField.isSecureTextEntry = true
        secretField.autocorrectionType = .no
        secretField.autocapitalizationType = .none
        secretField.spellCheckingType = .no
        secretField.smartQuotesType = .no
        secretField.smartDashesType = .no
        secretField.returnKeyType = .done
        secretField.clearButtonMode = .never
        secretField.accessibilityIdentifier = "secretField"
        secretField.isHidden = true
        secretField.addAction(UIAction { [weak self] _ in self?.secretField.resignFirstResponder() }, for: .primaryActionTriggered)
        let approvalContent = UIStackView(arrangedSubviews: [approvalHeader, approvalText, secretNote])
        approvalContent.axis = .vertical
        approvalContent.spacing = 10
        approvalScroll.fitPrompt(approvalContent)
        approvalBox.addArrangedSubview(approvalScroll)
        approvalBox.addArrangedSubview(secretField)
        approvalBox.addArrangedSubview(buttons)
        approvalBox.backgroundColor = .themeSurface
        approvalBox.layer.cornerRadius = 16
        approvalBox.layer.cornerCurve = .continuous
        approvalBox.isHidden = true
        approvalBox.accessibilityIdentifier = "approval"

        dock.isHidden = true
        dock.onSubmit = { [weak self] answers in self?.respond(answers) }
        dock.onInspect = { [weak self] q, o in self?.inspectArtifact(q, o) }

        retryButton.setTitle("Retry", for: .normal)
        retryButton.accessibilityIdentifier = "retry"
        retryButton.accessibilityHint = "Resends the last request after a failed or stopped turn"
        retryButton.titleLabel?.numberOfLines = 0
        retryButton.addAction(UIAction { [weak self] _ in self?.retry() }, for: .touchUpInside)

        historyStack.axis = .vertical
        historyStack.spacing = 6
        historyStack.translatesAutoresizingMaskIntoConstraints = false
        historyHeader.addSubview(historyStack)
        let historyColumn = TranscriptLayout.readingColumn(in: historyHeader)
        NSLayoutConstraint.activate([
            historyStack.topAnchor.constraint(equalTo: historyHeader.topAnchor, constant: 6),
            historyStack.bottomAnchor.constraint(equalTo: historyHeader.bottomAnchor, constant: -6),
            historyStack.leadingAnchor.constraint(equalTo: historyColumn.leadingAnchor, constant: TranscriptLayout.margin),
            historyStack.trailingAnchor.constraint(equalTo: historyColumn.trailingAnchor, constant: -TranscriptLayout.margin),
        ])
        historyPreview.numberOfLines = 3
        historyPreview.lineBreakMode = .byTruncatingTail
        historyPreview.accessibilityIdentifier = "historyPreview"
        historyStatus.textAlignment = .center
        historyStatus.text = "⋯"
        historyStatus.accessibilityLabel = "Scroll up for earlier history"
        historySpinner.accessibilityLabel = "Loading earlier history"
        for label in [historyPreview, historyStatus] {
            label.font = MobileStyle.summary
            label.adjustsFontForContentSizeCategory = true
            label.textColor = .themeSecondaryLabel
            historyStack.addArrangedSubview(label)
        }
        historyStack.addArrangedSubview(historySpinner)


        suggestionList.onPick = { [weak self] i in self?.acceptSuggestion(i) }
        input.suggestionsVisible = { [weak self] in self?.suggestionList.isHidden == false }
        input.onSuggestionTab = { [weak self] in self?.acceptSuggestion(self?.suggestionIndex ?? 0) }
        input.onSuggestionStep = { [weak self] step in self?.stepSuggestion(step) }

        if traitCollection.userInterfaceIdiom == .pad {
            let touch = UITapGestureRecognizer(target: self, action: #selector(touched))
            touch.cancelsTouchesInView = false
            view.addGestureRecognizer(touch)
        }
        input.delegate = self
        input.onContentChange = { [weak self] in self?.updateSendButtons() }
        input.accessibilityIdentifier = "input"
        input.accessibilityLabel = "Message"
        input.accessibilityHint = "Return adds a line. With a hardware keyboard, Return sends and Shift-Return adds a line."
        input.onSend = { [weak self] in self?.submit() }
        input.onHistory = { [weak self] step in self?.browseHistory(step) }
        input.canHistoryDown = { [weak self] in self?.historyIndex != nil }
        input.onPasteImages = { [weak self] images in self?.add(images: images) }
        var sendConfig = UIButton.Configuration.themedFilled()
        sendConfig.image = UIImage(systemName: "arrow.up")
        sendConfig.cornerStyle = .capsule
        sendConfig.contentInsets = .zero
        sendButton.configuration = sendConfig
        sendButton.accessibilityLabel = "Send"
        sendButton.accessibilityIdentifier = "send"
        sendButton.accessibilityHint = "Sends the message"
        sendButton.addAction(UIAction { [weak self] _ in self?.submit() }, for: .touchUpInside)
        var stopConfig = UIButton.Configuration.plain()
        stopConfig.image = UIImage(systemName: "stop.circle.fill")
        stopConfig.preferredSymbolConfigurationForImage = UIImage.SymbolConfiguration(textStyle: .title3)
        stopConfig.contentInsets = .zero
        stopConfig.baseForegroundColor = .themeRed
        interruptButton.configuration = stopConfig
        interruptButton.isHidden = true
        interruptButton.accessibilityLabel = "Interrupt"
        interruptButton.accessibilityIdentifier = "interrupt"
        interruptButton.addAction(UIAction { [weak self] _ in self?.interrupt() }, for: .touchUpInside)

        attachButton.setImage(UIImage(systemName: "paperclip"), for: .normal)
        attachButton.accessibilityLabel = "Attach or insert"
        attachButton.accessibilityIdentifier = "attach"
        attachButton.accessibilityHint = "Attachments, commands and mode"
        attachButton.showsMenuAsPrimaryAction = true
        attachButton.preferredMenuElementOrder = .fixed
        attachButton.menu = UIMenu(children: [
            UIDeferredMenuElement.uncached { [weak self] completion in completion(self?.composerMenu() ?? []) },
        ])
        sendButton.widthAnchor.constraint(equalToConstant: 48).isActive = true
        sendButton.heightAnchor.constraint(equalTo: sendButton.widthAnchor).isActive = true
        attachButton.widthAnchor.constraint(equalToConstant: 48).isActive = true
        attachButton.heightAnchor.constraint(equalTo: attachButton.widthAnchor).isActive = true
        interruptButton.setContentHuggingPriority(.required, for: .horizontal)
        interruptButton.setContentCompressionResistancePriority(.required, for: .horizontal)
        let stopWidth = interruptButton.widthAnchor.constraint(greaterThanOrEqualToConstant: 36)
        stopWidth.priority = UILayoutPriority(999)
        stopWidth.isActive = true
        interruptButton.heightAnchor.constraint(greaterThanOrEqualToConstant: 48).isActive = true

        let bar = UIStackView(arrangedSubviews: [attachButton, input, sendButton])
        bar.spacing = 6
        bar.setCustomSpacing(0, after: attachButton)
        bar.alignment = .bottom
        bar.isLayoutMarginsRelativeArrangement = true
        bar.layoutMargins = UIEdgeInsets(top: 6, left: 4, bottom: 0, right: 8)

        for (button, symbol, id) in [(modelButton, "cpu", "model"), (thinkingButton, "brain", "thinking")] {
            var config = UIButton.Configuration.plain()
            config.image = UIImage(systemName: symbol)
            config.preferredSymbolConfigurationForImage = UIImage.SymbolConfiguration(textStyle: .footnote)
            config.imagePadding = 4
            config.contentInsets = NSDirectionalEdgeInsets(top: 0, leading: 5, bottom: 0, trailing: 8)
            config.titleLineBreakMode = .byTruncatingTail
            config.titleTextAttributesTransformer = UIConfigurationTextAttributesTransformer {
                var attributes = $0
                attributes.font = MobileStyle.secondary
                return attributes
            }
            config.baseForegroundColor = .themeSecondaryLabel
            button.configuration = config
            button.accessibilityIdentifier = id
            let width = button.widthAnchor.constraint(greaterThanOrEqualToConstant: 44)
            width.priority = .defaultHigh
            width.isActive = true
            button.heightAnchor.constraint(greaterThanOrEqualToConstant: 48).isActive = true
        }
        // A long model name gives way before the thinking level does.
        modelButton.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        modelButton.addAction(UIAction { [weak self] _ in self?.chooseModel() }, for: .touchUpInside)
        thinkingButton.showsMenuAsPrimaryAction = true
        thinkingButton.menu = UIMenu(children: [
            UIDeferredMenuElement.uncached { [weak self] completion in completion(self?.thinkingMenu() ?? []) },
        ])
        let selectors = UIStackView(arrangedSubviews: [
            modelButton, thinkingButton, UIView(), contextButton, activitySpinner, interruptButton,
        ])
        selectors.spacing = 4
        selectors.alignment = .center
        selectors.isLayoutMarginsRelativeArrangement = true
        selectors.layoutMargins = UIEdgeInsets(top: 0, left: 12, bottom: 0, right: 8)

        composerBar.axis = .vertical
        composerBar.addArrangedSubview(bar)
        composerBar.addArrangedSubview(selectors)
        pending.axis = .vertical
        pending.isLayoutMarginsRelativeArrangement = true
        pending.layoutMargins = UIEdgeInsets(top: 4, left: 16, bottom: 4, right: 16)
        pending.spacing = 10
        pending.addArrangedSubview(approvalBox)
        showPending.isHidden = true
        showPending.titleLabel?.font = MobileStyle.summary
        showPending.titleLabel?.adjustsFontForContentSizeCategory = true
        let showPendingHeight = showPending.heightAnchor.constraint(greaterThanOrEqualToConstant: 48)
        showPendingHeight.priority = UILayoutPriority(999)
        showPendingHeight.isActive = true
        showPending.accessibilityIdentifier = "showPending"
        showPending.addAction(UIAction { [weak self] _ in
            self?.minimizedQuestion = nil
            self?.dismissKeyboard()
            self?.updatePending()
        }, for: .touchUpInside)

        input.backgroundColor = .clear
        let composer = UIStackView(arrangedSubviews: [strip, composerBar])
        composer.axis = .vertical
        composer.translatesAutoresizingMaskIntoConstraints = false
        let composerSurface = UIVisualEffectView(effect: UIGlassEffect())
        composerSurface.cornerConfiguration = .corners(radius: .fixed(24))
        composerSurface.contentView.addSubview(composer)
        NSLayoutConstraint.activate([
            composer.topAnchor.constraint(equalTo: composerSurface.contentView.topAnchor),
            composer.leadingAnchor.constraint(equalTo: composerSurface.contentView.leadingAnchor),
            composer.trailingAnchor.constraint(equalTo: composerSurface.contentView.trailingAnchor),
            composer.bottomAnchor.constraint(equalTo: composerSurface.contentView.bottomAnchor),
        ])
        dockArea.addArrangedSubview(composerSurface)
        dockArea.isLayoutMarginsRelativeArrangement = true
        dockArea.layoutMargins = UIEdgeInsets(top: 4, left: 16, bottom: 4, right: 16)
        let topStack = UIStackView(arrangedSubviews: [findBar, table])
        topStack.axis = .vertical
        topStack.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(topStack)
        configureArchiveViews()
        for subview in [activity, prChipRow, terminalEntry.button, queueBox, recoveredButton, pending, showPending, suggestionList, selectionBar, archivedBar, dockArea] {
            bottomStack.addArrangedSubview(subview)
        }
        bottomStack.axis = .vertical
        bottomStack.accessibilityIdentifier = "sessionDock"
        bottomStack.translatesAutoresizingMaskIntoConstraints = false
        bottomStack.passThroughViews = [activity, prChipRow, dockArea]
        bottomStack.onLayout = { [weak self] in self?.updateTranscriptInsets() }
        let bottomEdge = UIScrollEdgeElementContainerInteraction()
        bottomEdge.scrollView = table
        bottomEdge.edge = .bottom
        bottomStack.addInteraction(bottomEdge)
        view.addSubview(bottomStack)
        latest.configuration = .glass()
        latest.configuration?.image = UIImage(systemName: "arrow.down")
        latest.accessibilityLabel = "Jump to latest message"
        latest.accessibilityIdentifier = "latest"
        latest.isHidden = true
        latest.translatesAutoresizingMaskIntoConstraints = false
        latest.addAction(UIAction { [weak self] _ in self?.scrollBottom() }, for: .touchUpInside)
        view.addSubview(latest)
        findBar.onQuery = { [weak self] query in self?.find(query) }
        findBar.onStep = { [weak self] step in self?.stepMatch(step) }
        findBar.onClose = { [weak self] in self?.closeFind() }
        selectionBar.onCancel = { [weak self] in self?.endSelecting() }
        selectionBar.onAll = { [weak self] in self?.selectAllRows() }
        selectionBar.onCopy = { [weak self] in self?.copySelected() }
        selectionBar.onQuote = { [weak self] in self?.quoteSelected() }
        selectionBar.update(count: 0)
        toast.font = MobileStyle.secondary
        toast.adjustsFontForContentSizeCategory = true
        toast.textColor = .white
        toast.backgroundColor = UIColor.black.withAlphaComponent(0.75)
        toast.textAlignment = .center
        toast.layer.cornerRadius = 14
        toast.layer.masksToBounds = true
        toast.accessibilityIdentifier = "toast"
        toast.isHidden = true
        toast.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(toast)
        undoBanner.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(undoBanner)
        NSLayoutConstraint.activate([
            undoBanner.topAnchor.constraint(equalTo: table.topAnchor, constant: 8),
            undoBanner.centerXAnchor.constraint(equalTo: table.centerXAnchor),
            undoBanner.widthAnchor.constraint(lessThanOrEqualTo: table.widthAnchor, constant: -32),
        ])
        NSLayoutConstraint.activate([
            toast.centerXAnchor.constraint(equalTo: table.centerXAnchor),
            toast.topAnchor.constraint(equalTo: table.topAnchor, constant: 8),
            toast.heightAnchor.constraint(greaterThanOrEqualToConstant: 32),
            toast.widthAnchor.constraint(greaterThanOrEqualToConstant: 120),
        ])
        NSLayoutConstraint.activate([
            latest.centerXAnchor.constraint(equalTo: table.centerXAnchor),
            latest.bottomAnchor.constraint(equalTo: bottomStack.topAnchor, constant: -8),
            latest.widthAnchor.constraint(equalToConstant: 48),
            latest.heightAnchor.constraint(equalToConstant: 48),
        ])
        let pane = UILayoutGuide()
        view.addLayoutGuide(pane)
        conversationEdge = pane.trailingAnchor.constraint(equalTo: view.safeAreaLayoutGuide.trailingAnchor)
        let fill = bottomStack.widthAnchor.constraint(equalTo: pane.widthAnchor)
        fill.priority = UILayoutPriority(999)
        let readingSpace = bottomStack.topAnchor.constraint(greaterThanOrEqualTo: table.topAnchor, constant: 100)
        readingSpace.priority = UILayoutPriority(750)
        NSLayoutConstraint.activate([
            pane.leadingAnchor.constraint(equalTo: view.safeAreaLayoutGuide.leadingAnchor),
            pane.topAnchor.constraint(equalTo: view.safeAreaLayoutGuide.topAnchor),
            pane.bottomAnchor.constraint(equalTo: view.safeAreaLayoutGuide.bottomAnchor),
            conversationEdge,
            topStack.topAnchor.constraint(equalTo: pane.topAnchor),
            topStack.leadingAnchor.constraint(equalTo: pane.leadingAnchor),
            topStack.trailingAnchor.constraint(equalTo: pane.trailingAnchor),
            topStack.bottomAnchor.constraint(equalTo: view.bottomAnchor),
            bottomStack.centerXAnchor.constraint(equalTo: pane.centerXAnchor),
            bottomStack.widthAnchor.constraint(lessThanOrEqualTo: pane.widthAnchor),
            bottomStack.widthAnchor.constraint(lessThanOrEqualToConstant: TranscriptLayout.maxWidth + 2 * TranscriptLayout.margin),
            fill,
            bottomStack.bottomAnchor.constraint(equalTo: view.keyboardLayoutGuide.topAnchor),
            bottomStack.topAnchor.constraint(greaterThanOrEqualTo: table.topAnchor),
            readingSpace,
        ])

        let center = NotificationCenter.default
        observers.append(center.addObserver(forName: UIResponder.keyboardDidShowNotification, object: nil, queue: .main) {
            [weak self] _ in
            guard let self, self.input.isFirstResponder, self.followOnKeyboard, !self.table.isDragging else { return }
            self.scrollBottom()
        })
        observers.append(center.addObserver(
            forName: UIApplication.didBecomeActiveNotification, object: nil, queue: .main
        ) { [weak self] _ in self?.presenceChanged() })
        observers.append(center.addObserver(
            forName: UIApplication.willResignActiveNotification, object: nil, queue: .main
        ) { [weak self] _ in self?.blur() })
        observers.append(center.addObserver(
            forName: UIScene.didEnterBackgroundNotification, object: nil, queue: .main
        ) { [weak self] _ in self?.backgrounded() })
        observers.append(center.addObserver(
            forName: UIScene.willEnterForegroundNotification, object: nil, queue: .main
        ) { [weak self] _ in self?.foregrounded() })
        observers.append(center.addObserver(forName: SessionRow.changed, object: nil, queue: .main) { [weak self] note in
            guard let self, let row = SessionRow(note), row.id == self.attachID else { return }
            self.rowGeneration += 1
            self.sessionRow = row
            self.updateArchiveViews()
        })

        if let saved = drafts.takeTranscript(model.key) {
            cached = saved
            updateRows(saved.rows, change: .other, jobs: [], following: true)
        }
        updateControls()
        attach()
        #if DEBUG
        if AppModel.shared.isDemo || ProcessInfo.processInfo.environment["MU_REAL_HOST"] != nil,
           ProcessInfo.processInfo.arguments.contains("-MuSeedAttachment") {
            seedAttachment(wide: ProcessInfo.processInfo.arguments.contains("-MuSeedWideScreenshot"))
        }
        #endif
    }

    #if DEBUG
    /// UI tests cannot drive the system photo picker: this puts a picture through the same attachment path.
    func seedAttachment(wide: Bool, large: Bool = ProcessInfo.processInfo.arguments.contains("-MuLargeAttachment")) {
        let size = wide ? CGSize(width: 1400, height: 600) : CGSize(width: 1200, height: 800)
        let tile = large ? 5 : 200
        let columns = Int(size.width) / tile
        let rows = Int(size.height) / tile
        let image = UIGraphicsImageRenderer(size: size).image { context in
            for column in 0..<columns {
                for row in 0..<rows {
                    let hue = large ? CGFloat((column * 35 + row * 65) % 97) / 97
                                    : CGFloat(column * rows + row) / CGFloat(columns * rows)
                    UIColor(hue: hue, saturation: 0.6, brightness: 0.9, alpha: 1).setFill()
                    context.fill(CGRect(x: column * tile, y: row * tile, width: tile, height: tile))
                    if large { continue }
                    ("\(column + 1)-\(row + 1)" as NSString).draw(
                        at: CGPoint(x: column * tile + 60, y: row * tile + 80),
                        withAttributes: [.font: UIFont.boldSystemFont(ofSize: 48), .foregroundColor: UIColor.white])
                }
            }
        }
        guard let item = Attachment.make(image) else { return }
        if large { assert(item.data.count > 256 << 10) }
        attachments = [item]
        refreshStrip()
    }
    #endif

    override func viewIsAppearing(_ animated: Bool) {
        super.viewIsAppearing(animated)
        guard cached != nil, !restoredReading else { return }
        restoredReading = true
        view.layoutIfNeeded()
        followingCatchUp = false
        if let reading, !reading.following, restoreReading(reading) { return }
        followingCatchUp = true
        if !items.isEmpty {
            table.scrollToRow(at: IndexPath(row: items.count - 1, section: 0), at: .bottom, animated: false)
        }
    }

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        onScreen = true
        presenceChanged()
        presentQuestionIfNeeded()
    }

    override func viewWillDisappear(_ animated: Bool) {
        super.viewWillDisappear(animated)
        onScreen = false
        blur()
    }

    // MARK: presence

    /// The person is at this pane: focused, on screen, app active, connected. Only a focus change or a real
    /// interaction says so; polling and incoming messages never do.
    private var present: Bool {
        presenceFocused && onScreen && !detached && !suspended && UIApplication.shared.applicationState == .active
    }

    private func presenceChanged() {
        if present { pulse() } else { blur() }
    }

    /// An actual interaction, or focus arriving. The core throttles repeats.
    func pulse() {
        guard present else { return }
        announced = true
        model.presence(true)
    }

    private func blur() {
        guard announced else { return }
        announced = false
        model.presence(false)
    }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        updateActivityBarVisibility()
        updateTranscriptInsets()
        if table.tableHeaderView != nil { sizeHistoryHeader() }
        if table.tableFooterView != nil { sizeOfferFooter() }
    }

    deinit {
        observers.forEach { NotificationCenter.default.removeObserver($0) }
        linkTask?.cancel()
        timer?.invalidate()
    }

    /// Ends this session's attachment and keeps its unsent text; the workspace calls it when the pane goes away.
    func close() {
        blur()
        saveDraft()
        if let anchor = readingAnchor() { saveReading(anchor) }
        if !rows.isEmpty {
            drafts.saveTranscript(displayedTranscript, for: draftKey)
        }
        clearSecret()
        stopPolling()
        if !detached { model.detach() }
        model.onSnapshot = nil
    }

    // MARK: attach / detach

    private func attach() {
        stopPolling()
        minimizedQuestion = nil
        approvalBox.isHidden = true
        dock.isHidden = true
        clearSecret()
        busy = true
        detached = false
        suspended = false
        snap = nil
        awaitingModel = nil
        model.elapsedClock.estimated = true
        reportState(.connecting)
        updateControls()
        let id = attachID
        restoredThrough = 0
        let cold = coldPath
        let stored = (title: title ?? "", cwd: cwd)
        var started = false
        model.run({ client in
            guard let cold else {
                try client.attach(id: id, take: false)
                return
            }
            // Another device may have started the agent since the list was read.
            if try client.sessionRow(id: id).row?.live == true {
                try client.attach(id: id, take: false)
                started = true
            } else {
                try client.attachCold(path: cold, title: stored.title, cwd: stored.cwd)
            }
        }) { [weak self] error in
            guard let self else { return }
            self.busy = false
            if let error {
                let message = String(describing: error)
                self.markDetached("Attach failed: \(message)")
                presentError(error, from: self, title: "Attach failed")
            } else {
                if started { self.drafts.cold[self.draftKey] = nil }
                self.startPolling()
            }
            self.updateControls()
        }
    }

    private func detach() {
        stopPolling()
        model.detach()
        markDetached("Detached")
    }

    /// The agent detaches while the app is away; what is on screen and the unsent text stay. A secret being
    /// typed does not: it is cleared here.
    private func backgrounded() {
        saveDraft()
        drafts.flush()
        // A stored conversation has no connection to drop.
        guard !detached, !suspended, snap?.cold != true, navigationController != nil else { return }
        clearSecret()
        stopPolling()
        suspended = true
        resumed = true
        model.elapsedClock.estimated = true
        activitySpinner.stopAnimating()
        model.run({ try $0.suspend() }) { [weak self] error in
            guard let self, error != nil, self.suspended else { return }
            self.suspended = false
            self.markDetached("Disconnected while the app was in the background")
        }
    }

    /// Reconnects without taking control. Messages without a receipt are resent only if the core can prove it is the
    /// same agent process and that this client controls it; otherwise it says so.
    private func foregrounded() {
        if readingStored { refreshRow() }
        guard suspended, !detached, navigationController != nil else { return }
        suspended = false
        updateControls()
        model.run({ try $0.resume() }) { [weak self] error in
            guard let self, !self.detached else { return }
            if error != nil {
                self.attach()
            } else {
                self.startPolling()
            }
        }
    }

    private func clearSecret() {
        secretField.text = ""
        secretField.resignFirstResponder()
    }

    private func markDetached(_ message: String) {
        stopPolling()
        clearSecret()
        detached = true
        pendingSend = nil
        model.elapsedClock.estimated = true
        setStatusText(message)

        reportState(PaneState(kind: .detached, text: message))
        updateControls()
    }

    // MARK: polling

    private func startPolling() {
        guard timer == nil, !detached, !suspended else { return }
        scheduleTimer()
        linkTask = Task { [weak self, client = model.client] in
            var ready = false
            while !Task.isCancelled {
                let changed = await client.waitForLinkChange(ready: ready)
                guard !Task.isCancelled, let self else { return }
                self.poll(linkChanged: true)
                if !changed { return }
                ready.toggle()
            }
        }
    }

    private func scheduleTimer() {
        timer?.invalidate()
        timer = Timer.scheduledTimer(withTimeInterval: backoff.interval(base: pollInterval), repeats: true) { [weak self] _ in
            self?.poll()
        }
    }

    /// Something is happening or is about to: poll at full rate again.
    private func wake() { updateBackoff { $0.reset() } }

    private func updateBackoff(_ change: (inout PollBackoff) -> Void) {
        let before = backoff.interval(base: pollInterval)
        change(&backoff)
        if timer != nil, backoff.interval(base: pollInterval) != before { scheduleTimer() }
    }

    /// Nothing is running or awaited here, and no sheet that can act on the session is up.
    private var quiescent: Bool {
        guard let s = snap, s.ready, cached == nil, presentedViewController == nil else { return false }
        return !s.running && !s.compacting && !s.sending && !s.reconnecting && !s.jobDetails.contains(where: \.isActive)
            && !interrupting && !loadingEarlier && loadingResults.isEmpty && submissions == 0 && commands == 0
    }

    private func stopPolling() {
        linkTask?.cancel()
        linkTask = nil
        timer?.invalidate()
        timer = nil
        polling = false
        pollGeneration += 1
        backoff.reset()
    }

    private func poll(linkChanged: Bool = false) {
        guard timer != nil, !polling || linkChanged else { return }
        // A short transcript can be pulled past its top. UIKit is still returning to the old edge until bounce ends.
        if !linkChanged, requestedCursor != nil, table.isDragging || (table.isDecelerating && table.contentOffset.y < -table.adjustedContentInset.top) { return }
        polling = true
        let generation = pollGeneration
        let revision = rowRevision
        model.changedSnapshot(from: rows) { [weak self] s, change in
            guard let self, self.pollGeneration == generation else { return }
            self.polling = false
            guard !self.detached else { return }
            guard let s else {
                if !linkChanged, self.quiescent { self.updateBackoff { $0.idled() } } else { self.wake() }
                return
            }
            self.wake()
            // A link change can start a second poll before the first result is applied.
            self.apply(s, change: revision == self.rowRevision ? change : .other)
        }
    }

    private func reportState(_ state: PaneState) {
        guard state != lastState else { return }
        lastState = state
        onState?(state)
    }

    private func apply(_ s: Snapshot, change: TranscriptChange = .other) {
        let connecting = s.ready && (snap?.ready != true || resumed || snap?.connectionGeneration != s.connectionGeneration)
        let resultAnchor = change == .other && !connecting ? arrivingResultAnchor(s.rows) : nil
        // Opening starts at the latest; a reconnect keeps the reader's place.
        let follow = resultAnchor == nil && (followingCatchUp || (connecting && !opened && !restoredReading)
            || rows.isEmpty || distanceFromLatest <= 40)
        let pageChanged = snap?.earlier != s.earlier
        if connecting || pageChanged { requestedCursor = nil }
        let prepending = !connecting && s.ready && pageChanged && snap?.earlier != nil
        if connecting {
            loadingResults.removeAll()
            // A ready connection has the latest page, not necessarily the history already on screen.
            if !rows.isEmpty { cached = displayedTranscript }
            historyPages = 0
        }
        if prepending {
            historyPages += 1
            pagingStart = nil
        }
        if !s.sessionId.isEmpty, s.sessionId != attachID { cached = nil }
        if s.ready, cached?.needsEarlier(s, loaded: historyPages) == false { cached = nil }
        followingCatchUp = follow && (!s.ready || cached != nil) && !table.isDragging && !table.isDecelerating
        let places = cached == nil && !follow && (connecting || prepending) ? readingPlaces() : []
        let before = rows
        if s.ready {
            opened = true
            resumed = false
        }
        if snap?.approval?.id != s.approval?.id { approvalScroll.contentOffset = .zero }
        let previousDir = cwd
        let previousKey = draftKey
        if !s.sessionId.isEmpty, s.sessionId != attachID {
            attachedID = s.sessionId
            sessionRow = nil
            drafts.save(previousKey, text: ComposerDraft(), attachments: [])
            let recovered = drafts.recovered.removeValue(forKey: previousKey) ?? []
            drafts.recovered[draftKey, default: []].append(contentsOf: recovered)
            saveDraft()
        }
        // Presence belongs to a connection: a new one, or a regained role, announces again.
        let inControl = s.ready && s.control
        if inControl != wasControlling || connecting {
            wasControlling = inControl
            announced = false
            if inControl { pulse() }
        }
        snap = s
        if let awaiting = awaitingModel, !s.modelId.isEmpty {
            awaitingModel = nil
            DispatchQueue.main.async { awaiting(s.modelId) }
        }
        if cwd != previousDir { invalidateSuggestions() }
        if !s.title.isEmpty, title != s.title { title = s.title }
        receiveRestoredDrafts(s.restoredDrafts)
        model.elapsedClock.estimated = !s.ready

        model.publish(s)
        var usedAssistantTailFastPath = false
        if cached != nil {
            if s.ready { loadEarlier() }
        } else if s.ready || !s.rows.isEmpty {
            let activity: String? = s.compacting ? "Compacting" : s.running ? "Thinking" : nil
            usedAssistantTailFastPath = updateRows(
                s.rows, change: change, jobs: s.jobDetails.filter(\.isActive), activity: activity,
                following: follow, prepending: prepending)
        }
        if s.status.lowercased().hasPrefix("disconnected") || s.status.hasPrefix("Detached") {
            #if DEBUG
            if smoke && s.status.hasPrefix("Disconnected") { SmokeConfig.fail(s.status) }
            #endif
            approvalBox.isHidden = true
            dock.isHidden = true
            markDetached(s.status)
            return
        }
        if !s.running || !s.control || !s.ready { interrupting = false }
        showSupervision(s)
        terminalEntry.update(s)
        if let a = s.approval, s.control, s.ready {
            if approvalText.text != a.text { approvalText.text = a.text }
            if let secret = a.secret {
                let parts: [String?] = [
                    secret.cwd.isEmpty ? nil : "in \(secret.cwd)", secret.host.isEmpty ? nil : "on \(secret.host)",
                ]
                let place = parts.compactMap { $0 }.joined(separator: " ")
                secretNote.text = "Enter \(secret.label), passed to the command as \(secret.env)"
                    + (place.isEmpty ? "" : ", which runs \(place)")
                    + ". It is sent once to the agent and never saved on this device."
                secretNote.isHidden = false
                secretField.isHidden = false
                allowButton.setTitle("Allow once with secret", for: .normal)
            } else {
                secretNote.isHidden = true
                secretField.isHidden = true
                allowButton.setTitle("Allow once", for: .normal)
            }
            if secretApproval != a.id { clearSecret() }
            secretApproval = a.secret == nil ? nil : a.id
            approvalBox.isHidden = false
        } else {
            approvalBox.isHidden = true
            if secretApproval != nil { clearSecret(); secretApproval = nil }
        }
        if let r = s.request, s.control, s.ready {
            if dock.requestID != r.id, input.isFirstResponder {
                dismissKeyboard()
            }
            dock.configure(r)
            dock.isHidden = false
        } else {
            dock.isHidden = true
        }
        queueBox.isHidden = s.queue.isEmpty
        if dock.isHidden, let sheet = questionSheet {
            sheet.dismiss(animated: true)
        }
        queueLabel.text = "Queued (\(s.queue.count)): " + s.queue.joined(separator: " · ")
        reportState(PaneState(s))
        // A slash draft that was there before the session could be asked, such as a restored one.
        if s.ready, !suggestionsLoaded, input.text?.hasPrefix("/") == true { updateSuggestions() }
        if s.sessionRow != pushedRow {
            pushedRow = s.sessionRow
            if let row = s.sessionRow {
                rowGeneration += 1
                lifecycleSupported = true
                sessionRow = row
            }
        }
        if s.ready, connecting || previousKey != draftKey { refreshRow() }
        updateControls()
        if let held = pendingSend, controlling, !s.cold {
            pendingSend = nil
            if input.text == held.text { submit(afterTurn: held.afterTurn) }
        }
        restorePlaces(places, from: before, prepending: prepending)
        if let resultAnchor { UIView.performWithoutAnimation { restore(resultAnchor) } }
        var restored = false
        if s.ready, cached == nil, !restoredReading, !rows.isEmpty {
            restoredReading = true
            if let anchor = reading, !anchor.following { restored = restoreReading(anchor) }
        }
        if follow, !restored, !items.isEmpty, !table.isDragging, !table.isDecelerating, !selecting, findBar.isHidden {
            UIView.performWithoutAnimation {
                if usedAssistantTailFastPath {
                    let gap = distanceFromLatest
                    if gap > 0.5 { table.contentOffset.y += gap }
                } else {
                    view.layoutIfNeeded()
                    guard distanceFromLatest > 0.5 else { return }
                    table.scrollToRow(at: IndexPath(row: items.count - 1, section: 0), at: .bottom, animated: false)
                    table.layoutIfNeeded()
                }
            }
        }
        if prepending, s.earlier != nil, table.isDragging || table.isDecelerating {
            pagingStart = table.contentOffset.y
        }
        #if DEBUG
        if connecting, ProcessInfo.processInfo.arguments.contains("-MuResume") {
            SmokeConfig.elapsed("session ready")
        }
        if smoke { stepSmoke(s) }
        #endif
    }

    /// The item at the top of the screen, how far into it, and what holds it: kept through folding and older history.
    private struct Viewport {
        var key: String
        var ancestors: [String]
        var within: CGFloat
    }

    private func viewport(of key: String? = nil) -> Viewport? {
        guard isViewLoaded, !items.isEmpty else { return nil }
        let at = key.flatMap { outline.index[$0] } ?? table.indexPathsForVisibleRows?.map(\.row).min()
        guard let at, items.indices.contains(at) else { return nil }
        let within = table.contentOffset.y - table.rectForRow(at: IndexPath(row: at, section: 0)).minY
        return Viewport(key: items[at].key, ancestors: items[at].ancestors, within: within)
    }

    private func restore(_ port: Viewport?) {
        guard let port else { return }
        let exact = outline.index[port.key]
        guard let at = exact ?? port.ancestors.reversed().compactMap({ outline.index[$0] }).first else { return }
        let path = IndexPath(row: at, section: 0)
        table.scrollToRow(at: path, at: .top, animated: false)
        guard exact != nil else { return }
        table.layoutIfNeeded()
        let wanted = table.rectForRow(at: path).minY + port.within
        let most = max(table.contentSize.height + table.adjustedContentInset.bottom - table.bounds.height, -table.adjustedContentInset.top)
        table.contentOffset.y = min(max(wanted, -table.adjustedContentInset.top), most)
    }

    /// An item on screen before a reconnect: its first source row, the depth of a group, and where it sat.
    private struct Place {
        var row: Int
        var groupDepth: Int?
        var within: CGFloat
    }

    private func readingPlaces() -> [Place] {
        (table.indexPathsForVisibleRows ?? []).sorted().compactMap { path in
            guard items.indices.contains(path.row) else { return nil }
            let item = items[path.row]
            guard let row = item.own.first ?? item.all.first else { return nil }
            return Place(
                row: row, groupDepth: item.own.isEmpty ? item.ancestors.count : nil,
                within: table.contentOffset.y - table.rectForRow(at: path).minY)
        }
    }

    /// Puts the topmost retained item back where it was. A reconnect can drop older rows, so look-alike rows are told
    /// apart by their neighbours, not their index. Nothing is loaded to find a row that was dropped.
    private func restorePlaces(_ places: [Place], from old: [Row], prepending: Bool) {
        let _metric = ScrollMetrics.begin("apply.restorePlaces")
        defer { _metric.end() }
        func same(_ a: Row, _ b: Row) -> Bool { a.matchesStart(of: b) }
        func context(_ i: Int, _ j: Int) -> Int {
            var before = 1
            while before <= 3, i >= before, j >= before, same(old[i - before], rows[j - before]) { before += 1 }
            var after = 1
            while after <= 3, i + after < old.count, j + after < rows.count, same(old[i + after], rows[j + after]) { after += 1 }
            return before + after
        }
        for place in places {
            let i = place.row
            let found = rows.indices.filter { same(old[i], rows[$0]) }.max { a, b in
                let (x, y) = (context(i, a), context(i, b))
                if x != y { return x < y }
                let end = old.count - i
                return abs(rows.count - a - end) > abs(rows.count - b - end)
            }
            guard let j = found else { continue }
            let chain = outline.chains[j] ?? []
            let group = place.groupDepth.flatMap { chain.indices.contains($0) ? outline.index[chain[$0]] : nil }
            guard let at = group ?? outline.owner[j] else { continue }
            UIView.performWithoutAnimation {
                view.layoutIfNeeded()
                if prepending {
                    // Correct only the residual after UIKit positions self-sizing inserts. A scrollToRow stops momentum.
                    let y = table.rectForRow(at: IndexPath(row: at, section: 0)).minY + place.within
                    if abs(table.contentOffset.y - y) > 0.5 { table.contentOffset.y = y }
                } else {
                    restore(Viewport(key: items[at].key, ancestors: [], within: place.within))
                }
            }
            scrollViewDidScroll(table)
            return
        }
    }

    private func rebuildOutline() {
        var visible = folds
        for key in matchPath { visible[key] = true }
        outline = OutlineBuilder.build(
            rows: rows, depth: depth, showThinking: showThinking, folds: visible, pinned: selecting ? selected : [],
            activeActivity: outlineActivity)
        outline.updateJobs(liveJobs, depth: depth, folds: folds)
    }

    /// Keep visible cells in place as text streams and new messages push the live job cards down.
    private func applyItems(from old: [OutlineItem], streamingAfter historyCount: Int? = nil,
                            unchangedThrough prefix: Int? = nil, keeping port: Viewport?) {
        let new = items
        let start = prefix ?? 0
        guard old[start...] != new[start...] else { return }
        // Only the newest history rows can regroup during streaming. Older changes need viewport restoration.
        let settled = prefix ?? historyCount.map { max($0 - 2, 0) } ?? old.count
        var changed: [IndexPath] = []
        var common = start
        while common < min(old.count, new.count) {
            let a = old[common], b = new[common]
            if a != b {
                // A message key includes its first 24 characters, which can still be arriving.
                if a.key != b.key {
                    guard common + 1 == historyCount, case .row = a.kind, case .row = b.kind,
                          let start = a.rows.first, let next = b.rows.first, start.tool == nil, next.tool == nil,
                          start.role == next.role, next.text.hasPrefix(start.text) else { break }
                }
                changed.append(IndexPath(row: common, section: 0))
            }
            common += 1
        }
        if !old.isEmpty, common >= settled,
           historyCount != nil || changed.count <= 6 {
            let previous = old[common...]
            let current = new[common...]
            let moves = current.map(\.key).difference(from: previous.map(\.key))
            var removed: [IndexPath] = []
            var added: [IndexPath] = []
            for move in moves {
                switch move {
                case .remove(let row, _, _): removed.append(IndexPath(row: common + row, section: 0))
                case .insert(let row, _, _): added.append(IndexPath(row: common + row, section: 0))
                }
            }
            let previousByKey = Dictionary(grouping: previous, by: \.key)
            for i in current.indices where previousByKey[new[i].key]?.contains(where: { $0 != new[i] }) == true {
                changed.append(IndexPath(row: i, section: 0))
            }
            for path in changed where new.indices.contains(path.row) {
                rowHeights.removeValue(forKey: new[path.row].key)
            }
            UIView.performWithoutAnimation {
                if !moves.isEmpty {
                    table.performBatchUpdates {
                        table.deleteRows(at: removed, with: .none)
                        table.insertRows(at: added, with: .none)
                    }
                }
                if let prefix, prefix == historyCount {
                    table.reconfigureRows(at: changed)
                } else if historyCount != nil {
                    // A completed presentation replaces the running tool cell with a different cell class.
                    let oldRich = Set(old.filter { $0.rows.first?.tool?.rich != nil }.map(\.key))
                    let resized = changed.filter { path in
                        let item = new[path.row]
                        return oldRich.contains(item.key) != (item.rows.first?.tool?.rich != nil)
                    }
                    let rest = Set(resized)
                    if !resized.isEmpty { table.reloadRows(at: resized, with: .none) }
                    table.reconfigureRows(at: changed.filter { !rest.contains($0) })
                } else {
                    // A disclosure can change the cell from a single line to a full output panel.
                    table.reloadRows(at: changed, with: .none)
                }
                if let boundary = prefix ?? historyCount, let port, old[boundary...].contains(where: { $0.key == port.key }),
                   !table.isDragging, !table.isDecelerating {
                    table.layoutIfNeeded()
                    restore(port)
                }
            }
        } else {
            UIView.performWithoutAnimation {
                table.reloadData()
                table.layoutIfNeeded()
                restore(port)
            }
        }
        if selecting { selectionBar.update(count: selected.count) }
    }

    @discardableResult
    private func updateRows(_ new: [Row], change: TranscriptChange, jobs: [JobDetail], activity: String? = nil,
                            following: Bool, prepending: Bool = false) -> Bool {
        if jobs == liveJobs && activity == outlineActivity {
            if change == .unchanged { return false }
            if case .assistantTail(let key) = change, let last = new.last, let at = outline.owner[new.count - 1] {
                ScrollMetrics.shared.recordStreamTick()
                let _metric = ScrollMetrics.begin("updateRows.assistantTail")
                defer { _metric.end() }
                rows = new
                if let key {
                    let oldKey = items[at].key
                    outline.index.removeValue(forKey: oldKey)
                    outline.items[at].key = key
                    outline.index[key] = at
                    if let cached = rowHeights.removeValue(forKey: oldKey) { rowHeights[key] = cached }
                    if selected.remove(oldKey) != nil { selected.insert(key) }
                    if deferredTailKey == oldKey { deferredTailKey = key }
                }
                outline.items[at].rows = [last]
                let path = IndexPath(row: at, section: 0)
                if table.isDragging || table.isDecelerating {
                    deferredTailKey = items[at].key
                    return true
                }
                deferredTailKey = nil
                reconfigureTailCell(at: path, item: items[at], row: last)
                refreshMatches()
                return true
            }
        }
        let old = items
        let port = following || prepending ? nil : viewport()
        let historyCount = outline.historyCount
        let activityChanged = activity != outlineActivity
        liveJobs = jobs
        folds = retainLiveJobFolds(folds: folds, jobs: Outline.liveJobEntries(liveJobs))
        outlineActivity = activity
        if change == .unchanged && !activityChanged {
            outline.updateJobs(liveJobs, depth: depth, folds: folds)
            applyItems(from: old, streamingAfter: historyCount, unchangedThrough: historyCount, keeping: port)
        } else {
            ScrollMetrics.shared.recordFullUpdate()
            if prepending { ScrollMetrics.shared.recordPrepend() }
            let _metric = ScrollMetrics.begin("updateRows.full")
            defer { _metric.end() }
            rows = new
            rebuildOutline()
            let added = items.count - old.count
            // Source indexes shift, but the cells the reader is moving through usually haven't changed.
            if prepending, !following, added > 0, zip(old, items.dropFirst(added)).allSatisfy({ a, b in
                a.key == b.key && a.kind == b.kind && a.rows == b.rows && a.open == b.open && a.indent == b.indent
            }) {
                UIView.performWithoutAnimation {
                    table.insertRows(at: (0..<added).map { IndexPath(row: $0, section: 0) }, with: .none)
                }
            } else {
                applyItems(from: old, streamingAfter: historyCount, keeping: port)
            }
            refreshMatches()
        }
        if !table.isDragging, !table.isDecelerating {
            flushDeferredTailIfNeeded()
        }
        return false
    }

    private func reconfigureTailCell(at path: IndexPath, item: OutlineItem, row: Row) {
        guard let plain = table.cellForRow(at: path) as? TranscriptCell else { return }
        let key = item.key
        let oldHeight = plain.bounds.height
        displayedKeys[ObjectIdentifier(plain)] = key
        plain.onTableScroll = { [weak self] index, x in self?.tableOffsets[key, default: [:]][index] = x }
        plain.onPullRequest = { [weak self] link in self?.openPullRequest(link) }
        plain.onFileReference = { [weak self, sourceCwd = row.sourceCwd] reference in
            self?.openFileReference(reference, sourceCwd: sourceCwd)
        }
        plain.configure(
            row, clock: model.elapsedClock, find: highlight(forItem: item), disclosure: nil,
            indent: item.indent, jobTitle: nil, jobCost: nil, tableOffsets: tableOffsets[key] ?? [:])
        plain.configureImages(row.images, load: loadImage)
        plain.onToggle = { [weak self] in self?.toggleFold(key) }
        plain.onQuote = { [weak self] text in self?.quote(text) }
        plain.onSelect = { [weak self] in self?.beginSelecting(preselect: key) }
        let width = table.bounds.width
        let fitted = width > 0
            ? plain.contentView.systemLayoutSizeFitting(
                CGSize(width: width, height: UIView.layoutFittingCompressedSize.height),
                withHorizontalFittingPriority: .required,
                verticalFittingPriority: .fittingSizeLevel).height
            : oldHeight
        if abs(fitted - oldHeight) > 0.5 {
            rowHeights[key] = fitted
            UIView.performWithoutAnimation {
                table.beginUpdates()
                table.endUpdates()
            }
        }
    }

    private func flushDeferredTailIfNeeded() {
        guard let key = deferredTailKey else { return }
        deferredTailKey = nil
        if let at = outline.index[key], items.indices.contains(at), let row = items[at].rows.first {
            reconfigureTailCell(at: IndexPath(row: at, section: 0), item: items[at], row: row)
            refreshMatches()
        } else if let last = rows.last, let at = outline.owner[rows.count - 1], items.indices.contains(at) {
            reconfigureTailCell(at: IndexPath(row: at, section: 0), item: items[at], row: last)
            refreshMatches()
        }
    }

    // Expanding a deferred result resizes the row twice, first for its input and then for its output.
    private func arrivingResultAnchor(_ new: [Row]) -> Viewport? {
        guard !table.isDragging, !table.isDecelerating else { return nil }
        for path in table.indexPathsForVisibleRows ?? [] where items.indices.contains(path.row) {
            let item = items[path.row]
            guard item.open == true, let tool = item.rows.first?.tool, tool.deferred != nil,
                  let i = item.own.first, new.indices.contains(i), let loaded = new[i].tool,
                  loaded.id == tool.id, loaded.loadedToken == tool.deferred else { continue }
            return viewport(of: item.key)
        }
        return nil
    }

    /// Rebuilds after a fold, depth or thinking change; the item the reader acted on stays where it is on screen.
    private func refold(anchoring key: String? = nil) {
        let old = items
        let port = viewport(of: key)
        rebuildOutline()
        applyItems(from: old, keeping: port)
        if let key, let at = outline.index[key], items[at].rows.first?.tool?.deferred != nil {
            UIView.performWithoutAnimation { restore(port) }
        }
    }

    private func toggleFold(_ key: String) {
        guard let at = outline.index[key], let open = items[at].open, !items[at].required else { return }
        followingCatchUp = false
        folds[key] = !open
        if !open {
            for ancestor in items[at].ancestors { folds[ancestor] = true }
        }
        guard at >= outline.historyCount else { refold(anchoring: key); return }
        let old = items
        let port = viewport(of: key)
        outline.updateJobs(liveJobs, depth: depth, folds: folds)
        applyItems(from: old, unchangedThrough: outline.historyCount, keeping: port)
        if !open {
            table.layoutIfNeeded()
            let path = IndexPath(row: at, section: 0)
            let visibleBottom = table.bounds.maxY - table.adjustedContentInset.bottom
            let delegate: Bool = if case .liveJob(_, _, let command) = old[at].kind { !command } else { false }
            // Make room for the first revealed line if the disclosure was at the bottom of the viewport.
            if delegate || table.rectForRow(at: path).minY + 72 > visibleBottom {
                table.scrollToRow(at: path, at: .top, animated: false)
            }
        }
    }

    @objc private func preferencesChanged() {
        let newDepth = TranscriptDefaults.depth
        let newThinking = TranscriptSetting.showThinking.enabled
        var refolding = false
        if defaultDepth != newDepth {
            defaultDepth = newDepth
            depth = newDepth
            folds.removeAll()
            refolding = true
        }
        if defaultThinking != newThinking {
            defaultThinking = newThinking
            showThinking = newThinking
            refolding = true
        }
        if refolding { refold() }

        let size = DeviceAppearance.textSize
        let palette = DeviceAppearance.customPalette
        if appearanceSize != size || appearancePalette != palette {
            appearanceSize = size
            appearancePalette = palette
            table.backgroundColor = MobileStyle.transcriptBackground
            emptyLabel.textColor = palette?.text.color ?? .themeSecondaryLabel
            emptyLabel.font = MobileStyle.body
            statusLabel.font = MobileStyle.summary
            modeLabel.font = MobileStyle.summary
            input.refreshTypography()
            refreshTranscriptType()
        }
        updateConversationControls()
    }


    private func cycleDepth() {
        depth = depth.next
        folds.removeAll()
        refold()
        showNote("Transcript detail: \(depth.title)")
    }

    private func toggleShowThinking() {
        showThinking.toggle()
        refold()
        showNote(showThinking ? "Thinking shown" : "Thinking folded into work")
    }

    private func readingAnchor() -> ReadingAnchor? {
        guard isViewLoaded, !rows.isEmpty else { return nil }
        if distanceFromLatest <= 40 {
            let last = rows.count - 1
            return ReadingAnchor(following: true, index: last, role: rows[last].role, text: String(rows[last].text.prefix(120)), within: 0)
        }
        guard let top = table.indexPathsForVisibleRows?.map(\.row).min(), items.indices.contains(top),
              let source = items[top].own.first ?? items[top].all.first, rows.indices.contains(source) else { return nil }
        let within = table.contentOffset.y - table.rectForRow(at: IndexPath(row: top, section: 0)).minY
        return ReadingAnchor(
            following: false, index: source, role: rows[source].role, text: String(rows[source].text.prefix(120)),
            within: within)
    }

    /// Puts the row the reader left at the top of the screen again; false when it is no longer in the transcript.
    private func restoreReading(_ anchor: ReadingAnchor) -> Bool {
        let matching = rows.indices.filter { rows[$0].role == anchor.role && String(rows[$0].text.prefix(120)) == anchor.text }
        guard let source = matching.min(by: { abs($0 - anchor.index) < abs($1 - anchor.index) }),
              let row = outline.owner[source] else { return false }
        view.layoutIfNeeded()
        let path = IndexPath(row: row, section: 0)
        UIView.performWithoutAnimation {
            table.scrollToRow(at: path, at: .top, animated: false)
            table.layoutIfNeeded()
            let wanted = table.rectForRow(at: path).minY + anchor.within
            let most = max(table.contentSize.height + table.adjustedContentInset.bottom - table.bounds.height, -table.adjustedContentInset.top)
            table.contentOffset.y = min(max(wanted, -table.adjustedContentInset.top), most)
        }
        scrollViewDidScroll(table)
        return true
    }

    private func updateConversationControls() {
        if cached == nil, !detached, let snap, snap.ready {
            historyStatus.isHidden = loadingEarlier
            if loadingEarlier { historySpinner.startAnimating() } else { historySpinner.stopAnimating() }
            historyPreview.text = snap.historyPreview
            historyPreview.isHidden = historyPreview.text == nil
            if snap.earlier != nil {
                sizeHistoryHeader()
            } else if table.tableHeaderView != nil {
                table.tableHeaderView = nil
            }
        }
        updateRetryButton()

        let modelName = snap?.model ?? ""
        modelButton.configuration?.title = TranscriptSetting.showModel.enabled ? (modelName.isEmpty ? "Model" : modelName) : nil
        modelButton.accessibilityLabel = modelName.isEmpty ? "Model" : "Model: \(modelName)"
        modelButton.isEnabled = controlling
        let level = snap?.thinking ?? ""
        thinkingButton.isHidden = snap?.reasoning != true
        thinkingButton.configuration?.title = TranscriptSetting.showThinkingLevel.enabled ? (level == "persistent" ? "∞" : level) : nil
        thinkingButton.accessibilityLabel = "Thinking: \(level)"
        thinkingButton.isEnabled = controlling
        let mode = snap?.mode ?? ""
        modeLabel.isHidden = !TranscriptSetting.showMode.enabled || mode.isEmpty
        modeLabel.text = modeLabel.isHidden ? nil : "\(mode.capitalized) mode"
        let context = snap.flatMap { sessionContext($0, compact: true) }
        contextButton.isHidden = context == nil
        contextButton.configuration?.title = context
        contextButton.accessibilityLabel = context.map { "Context \($0)" } ?? "Context"
        updateRecoveredButton()
        prChip.update(links: snap?.prLinks ?? [], running: snap?.running ?? false,
                      client: !detached && snap?.ready == true ? model.client : nil, scope: model.key.scope)
        updateActivityBarVisibility()
    }

    private func openPullRequest(_ link: PrLinkRow) {
        let detail = PullRequestDetailController(host: SettingsHost(client: model.client, scope: model.key.scope),
                                                 repo: link.repo, number: link.number, ask: askAgent)
        detail.navigationItem.leftBarButtonItem = UIBarButtonItem(systemItem: .done, primaryAction: UIAction { [weak detail] _ in
            detail?.dismiss(animated: true)
        })
        detail.navigationItem.leftBarButtonItem?.accessibilityIdentifier = "prDone"
        let sheet = PullRequestSheet(rootViewController: detail)
        sheet.modalPresentationStyle = .formSheet
        sheet.closed = { [weak self] in self?.prChip.read() }
        view.endEditing(true)
        present(sheet, animated: true)
    }

    private func openFileReference(_ reference: Markdown.FileReference, sourceCwd: String?) {
        guard !selecting, presentedViewController == nil,
              let path = previewPath(file: reference.path, cwd: sourceCwd ?? cwd) else { return }
        let file = InspectionFileController(path: path, model: model, line: reference.line)
        file.title = (path as NSString).lastPathComponent
        file.navigationItem.leftBarButtonItem = UIBarButtonItem(systemItem: .done, primaryAction: UIAction { [weak file] _ in
            file?.dismiss(animated: true)
        })
        view.endEditing(true)
        presentSheet(file, from: self)
    }

    private var askAgent: PrAsk {
        { [weak self] text, done in
            guard let self, controlling else {
                done(AccountsMessage(text: "This conversation cannot send right now. Reconnect, then try again."))
                return
            }
            submissions += 1
            updateActivity()
            wake()
            model.run({ try $0.submitMessage(text: text, images: [], steer: false) }) { [weak self] error in
                self?.submissions -= 1
                self?.updateActivity()
                done(error)
            }
        }
    }


    private func thinkingMenu() -> [UIMenuElement] {
        model.client.thinkingLevels().map { name in
            UIAction(title: name.capitalized, state: name == snap?.thinking ? .on : .off) { [weak self] _ in
                self?.setThinking(name)
            }
        }
    }

    private func composerMenu() -> [UIMenuElement] {
        let attributes: UIMenuElement.Attributes = controlling ? [] : .disabled
        func action(_ title: String, _ symbol: String, _ run: @escaping (SessionViewController) -> Void) -> UIAction {
            UIAction(title: title, image: UIImage(systemName: symbol), attributes: attributes) { [weak self] _ in
                if let self { run(self) }
            }
        }
        var menu: [UIMenuElement] = []
        if running, hasContent {
            let queue = action("Queue after this turn", "text.badge.plus") { $0.submit(afterTurn: true) }
            queue.subtitle = "Runs when the turn ends"
            menu.append(UIMenu(options: .displayInline, children: [queue]))
        }
        var sources: [UIMenuElement] = []
        if UIImagePickerController.isSourceTypeAvailable(.camera) {
            sources.append(action("Take Photo", "camera") { $0.openCamera() })
        }
        sources.append(action("Photo Library", "photo") { $0.openPhotos() })
        sources.append(action("Files", "folder") { $0.openFiles() })
        menu.append(UIMenu(options: .displayInline, children: sources))
        menu.append(UIMenu(options: .displayInline, children: [
            action("Commands…", "slash.circle") { $0.chooseCommand() },
            action("Full-Screen Editor", "arrow.up.left.and.arrow.down.right") { $0.openEditor() },
        ]))
        if let mode = snap?.mode, !mode.isEmpty {
            menu.append(UIMenu(options: .displayInline, children: [
                action("Leave \(mode) mode", "xmark.circle") { $0.leaveMode() },
            ]))
        }
        return menu
    }

    private var hasContent: Bool {
        !attachments.isEmpty || !(input.text ?? "").trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    private func updateSendButtons() {
        sendButton.isEnabled = (controlling || readingStored) && hasContent
        sendButton.accessibilityHint = running
            ? "Steers the running turn between tool calls. Touch and hold to queue instead."
            : "Sends the message"
        sendButton.menu = running && hasContent ? UIMenu(children: [
            UIAction(title: "Steer now", subtitle: "Delivered between tool calls", image: UIImage(systemName: "arrow.turn.down.right")) {
                [weak self] _ in self?.submit()
            },
            UIAction(title: "Queue after this turn", subtitle: "Runs when the turn ends", image: UIImage(systemName: "text.badge.plus")) {
                [weak self] _ in self?.submit(afterTurn: true)
            },
        ]) : nil
    }

    private func setStatusText(_ text: String?) {
        let trimmed = text?.trimmingCharacters(in: .whitespacesAndNewlines)
        let shown = trimmed?.isEmpty == false ? trimmed : nil
        statusLabel.text = shown
        statusLabel.isHidden = shown == nil
        updateActivityBarVisibility()
    }

    private func updateActivityBarVisibility() {
        let hasStatus = !statusLabel.isHidden || !modeLabel.isHidden || !reconnectButton.isHidden || !retryButton.isHidden
        // The linked PR can take its own line rather than squeezing the status and its recovery controls.
        let compact = bottomStack.bounds.width < 350 || traitCollection.preferredContentSizeCategory.isAccessibilityCategory
        let separate = !prChip.isHidden && compact && hasStatus
        if separate && prChip.superview !== prChipRow {
            prChip.removeFromSuperview()
            prChipRow.addArrangedSubview(prChip)
        } else if !separate && prChip.superview !== activity {
            prChip.removeFromSuperview()
            activity.insertArrangedSubview(prChip, at: activity.arrangedSubviews.count - 1)
        }
        prChipRow.isHidden = !separate || requestVisible
        activity.isHidden = requestVisible || (!hasStatus && progressButton.isHidden && (prChip.isHidden || separate))
    }

    private func updateRetryButton() {
        retryButton.isEnabled = controlling && snap?.canRetry == true
        retryButton.isHidden = !retryButton.isEnabled
    }

    private func updateActivity() {
        updateRetryButton()
        guard !detached, !suspended else {
            activitySpinner.stopAnimating()
            updateActivityBarVisibility()
            return
        }
        var operation: String?
        var status: String?
        if resumed {
            operation = "Reconnecting"
        } else if let s = snap, s.ready {
            // A stored conversation reads like any other; sending continues it.
            status = s.cold || (s.control && ["idle", "working"].contains(s.status)) ? nil : s.status
            if continuing { operation = "Starting the agent" }
            else if interrupting { operation = "Interrupting" }
            else if inspecting { operation = "Opening artifact" }
            else if submissions > 0 || s.sending { operation = "Sending" }
            else if commands > 0 { operation = "Running command" }
            else if s.compacting {
                operation = "Compacting context"
                status = status ?? operation
            } else if s.running, s.approval == nil, s.request == nil {
                operation = "Working"
            }
        } else if let s = snap, !s.status.isEmpty {
            operation = s.status.prefix(1).uppercased() + s.status.dropFirst()
            // Routine progress uses the named spinner without adding a row above the composer.
            if rows.isEmpty || !["connecting", "catching up", "reconnecting"].contains(s.status) {
                status = operation
            }
        } else {
            operation = "Connecting"
            if rows.isEmpty { status = operation }
        }
        setStatusText(status)
        activitySpinner.accessibilityLabel = operation
        if operation != nil { activitySpinner.startAnimating() } else { activitySpinner.stopAnimating() }
    }


    private func updateControls() {
        let can = controlling
        let stored = readingStored
        sendButton.accessibilityLabel = running ? "Steer" : "Send"
        sendButton.configuration?.image = UIImage(systemName: "arrow.up")
        updateSendButtons()
        statusLabel.textColor = running ? .tintColor : .themeSecondaryLabel
        emptyLabel.isHidden = !(items.isEmpty && !detached && (snap?.ready ?? false))
        table.backgroundView?.isHidden = emptyLabel.isHidden
        interruptButton.isHidden = !running
        interruptButton.isEnabled = can && !interrupting
        updateActivity()
        attachButton.isEnabled = !detached && !resumed && (snap?.ready ?? false)
        reviewButton.isEnabled = !detached
        // The draft stays editable while the connection is being reopened; only sending waits for control.
        let reconnecting = !detached && (snap?.reconnecting ?? false)
        input.isEditable = can || stored || reconnecting || suspended || resumed
        input.alpha = can || stored ? 1 : 0.5
        reconnectButton.isHidden = !detached
        reconnectButton.isEnabled = !busy
        updateConversationControls()
        if detached || resumed {
            approvalBox.isHidden = true
            dock.isHidden = true
        }
        updatePending()
        updateArchiveViews()
    }

    // MARK: archive

    private func configureArchiveViews() {
        let label = UILabel.themed()
        label.text = "Archived"
        label.font = MobileStyle.summary
        label.adjustsFontForContentSizeCategory = true
        label.textColor = .themeSecondaryLabel
        unarchiveButton.setTitle("Unarchive", for: .normal)
        unarchiveButton.titleLabel?.font = MobileStyle.emphasis
        unarchiveButton.titleLabel?.adjustsFontForContentSizeCategory = true
        unarchiveButton.accessibilityIdentifier = "unarchive"
        unarchiveButton.addAction(UIAction { [weak self] _ in self?.performRowAction() }, for: .touchUpInside)
        unarchiveButton.heightAnchor.constraint(greaterThanOrEqualToConstant: 44).isActive = true
        let dot = UILabel.themed()
        dot.text = "·"
        dot.textColor = .themeSecondaryLabel
        dot.isAccessibilityElement = false
        [label, dot, unarchiveButton, UIView()].forEach(archivedBar.addArrangedSubview)
        archivedBar.spacing = 8
        archivedBar.alignment = .center
        archivedBar.isLayoutMarginsRelativeArrangement = true
        archivedBar.layoutMargins = UIEdgeInsets(top: 0, left: 20, bottom: 0, right: 16)
        archivedBar.accessibilityIdentifier = "archivedBar"
        archivedBar.isHidden = true

        var config = UIButton.Configuration.themedFilled()
        config.title = SessionActionKind.acceptOffer.title
        config.image = UIImage(systemName: "archivebox")
        config.imagePadding = 6
        config.cornerStyle = .capsule
        offerButton.configuration = config
        offerButton.accessibilityIdentifier = "archiveOffer"
        offerButton.addAction(UIAction { [weak self] _ in
            guard let self, let offer = self.sessionRow?.offer else { return }
            self.perform(offer)
        }, for: .touchUpInside)
        offerButton.translatesAutoresizingMaskIntoConstraints = false
        offerFooter.addSubview(offerButton)
        let column = TranscriptLayout.readingColumn(in: offerFooter)
        NSLayoutConstraint.activate([
            offerButton.topAnchor.constraint(equalTo: offerFooter.topAnchor, constant: 6),
            offerButton.bottomAnchor.constraint(equalTo: offerFooter.bottomAnchor, constant: -10),
            offerButton.leadingAnchor.constraint(equalTo: column.leadingAnchor, constant: TranscriptLayout.margin),
            offerButton.trailingAnchor.constraint(lessThanOrEqualTo: column.trailingAnchor, constant: -TranscriptLayout.margin),
            offerButton.heightAnchor.constraint(greaterThanOrEqualToConstant: 44),
        ])
    }

    /// A read failure keeps the row on screen.
    private func refreshRow() {
        let id = attachID
        rowGeneration += 1
        let mine = rowGeneration
        model.call({ try $0.sessionRow(id: id) }) { [weak self] result in
            guard let self, mine == self.rowGeneration, case .success(let found) = result else { return }
            self.lifecycleSupported = found.supported
            self.sessionRow = found.row
            self.updateArchiveViews()
        }
    }

    private var needsAnswer: Bool {
        sessionRow?.group == .needsYou || snap?.approval != nil || snap?.request != nil
    }

    private var canFile: Bool { !detached && !acting && sessionRow?.action != nil && !needsAnswer }

    private func updateArchiveViews() {
        reviewButton.isHidden = lifecycleSupported
        archiveButton.isHidden = !lifecycleSupported
        let action = sessionRow?.action
        archiveButton.setImage(UIImage(systemName: action?.kind.symbol ?? "archivebox"), for: .normal)
        archiveButton.accessibilityLabel = action?.kind.title ?? "Archive"
        archiveButton.isEnabled = canFile
        archivedBar.isHidden = !(lifecycleSupported && sessionRow?.group == .archived)
        let large = traitCollection.preferredContentSizeCategory.isAccessibilityCategory
        archivedBar.axis = large ? .vertical : .horizontal
        archivedBar.alignment = large ? .leading : .center
        archivedBar.arrangedSubviews[1].isHidden = large
        unarchiveButton.isEnabled = canFile
        // Offered under the final reply only: a later prompt has already passed it by.
        let offered = sessionRow?.offer != nil && !running && !detached && !needsAnswer
            && rows.last(where: { $0.role == "user" || $0.role == "assistant" })?.role == "assistant"
        offerButton.isEnabled = !acting
        if offered != (table.tableFooterView != nil) {
            let follow = distanceFromLatest <= 40
            if offered {
                table.tableFooterView = offerFooter
                sizeOfferFooter()
                if follow { view.layoutIfNeeded(); table.scrollRectToVisible(offerFooter.frame, animated: false) }
            } else {
                table.tableFooterView = nil
            }
        }
    }

    private func sizeOfferFooter() {
        let width = table.bounds.width
        guard width > 0 else { return }
        let size = offerFooter.systemLayoutSizeFitting(
            CGSize(width: width, height: 0), withHorizontalFittingPriority: .required, verticalFittingPriority: .fittingSizeLevel)
        let fitted = CGSize(width: width, height: ceil(size.height))
        guard offerFooter.frame.size != fitted else { return }
        offerFooter.frame = CGRect(origin: .zero, size: fitted)
        table.tableFooterView = offerFooter
    }

    private func lifecycleMenu() -> [UIMenuElement] {
        guard lifecycleSupported else { return [] }
        let changes = UIAction(title: "Changes", image: UIImage(systemName: "doc.text.magnifyingglass"),
                               attributes: detached ? .disabled : []) { [weak self] _ in self?.review() }
        let action = sessionRow?.action
        let kind = action?.kind ?? .archive
        let item = UIAction(title: kind.title, image: UIImage(systemName: kind.symbol),
                            attributes: canFile ? [] : .disabled) { [weak self] _ in
            guard let self, let action else { return }
            guard self.canFile, self.sessionRow?.action?.request == action.request else {
                self.showNote("Session changed. Check its status and try again.")
                self.refreshRow()
                return
            }
            self.perform(action)
        }
        return [changes, item]
    }

    private func performRowAction() {
        if canFile, let action = sessionRow?.action { perform(action) }
    }

    /// `/archive` accepts a standing offer, as the terminal does.
    private func archiveCommand() {
        guard let action = sessionRow?.offer ?? sessionRow?.action, action.kind != .unarchive, action.kind != .cancelArchive,
              canFile else {
            showNote(lifecycleSupported ? "This session cannot be archived now" : "Update mu on the host to archive sessions")
            return
        }
        perform(action)
    }

    private func unarchiveCommand() {
        guard canFile, let action = sessionRow?.action, action.kind == .unarchive else {
            showNote(lifecycleSupported ? "This session is not archived" : "Update mu on the host to archive sessions")
            return
        }
        perform(action)
    }

    private func perform(_ action: SessionAction) {
        guard !acting, let id = sessionRow?.id else { return }
        acting = true
        rowGeneration += 1
        updateArchiveViews()
        model.call({ try $0.sessionAct(id: id, request: action.request) }) { [weak self] result in
            guard let self else { return }
            self.acting = false
            switch result {
            case .failure(let error):
                presentError(error, from: self, title: "\(action.kind.title) failed")
                self.refreshRow()
            case .success(let outcome):
                if let row = outcome.row {
                    self.sessionRow = row
                    row.announce()
                }
                if let refusal = outcome.refusal {
                    self.showNote("\(action.kind.title) failed: \(refusal)")
                    self.refreshRow()
                } else if action.kind.files, let row = outcome.row {
                    self.filed(row)
                }
            }
            self.updateArchiveViews()
        }
    }

    /// Returns to the list unless that would hide an unsent draft.
    private func filed(_ row: SessionRow) {
        let unsent = !input.draft.trimmed.text.isEmpty || !input.draft.pasted.isEmpty || !attachments.isEmpty
        if !unsent, onArchived?(row) == true { return }
        let undo = row.action.flatMap { $0.kind == .unarchive ? $0 : nil }
        undoBanner.show("Archived ‘\(row.displayTitle)’", undo: undo.map { action in { [weak self] in self?.perform(action) } })
    }

    /// Sending from a stored conversation starts its agent, then sends; the draft stays until it is accepted.
    private func continueSession(afterTurn: Bool) {
        let draft = input.draft.trimmed
        guard !draft.text.isEmpty || !draft.pasted.isEmpty || !attachments.isEmpty else { return }
        if draft.pasted.isEmpty, SessionNativeAlias(line: draft.text) != nil {
            runSlash(draft.text, fromComposer: true)
            return
        }
        guard !continuing, let path = coldPath else { return }
        continuing = true
        let held = (text: input.text ?? "", afterTurn: afterTurn)
        let dir = cwd
        updateActivity()
        model.call({ try $0.resumeSession(path: path, cwd: dir) }) { [weak self] result in
            guard let self else { return }
            self.continuing = false
            self.updateActivity()
            switch result {
            case .success(let agent): self.startedAgent(agent, sending: held)
            case .failure(let error): self.explainStartFailure(error, path: path, cwd: dir, held: held)
            }
        }
    }

    private func startedAgent(_ agent: Agent, sending held: (text: String, afterTurn: Bool)) {
        drafts.cold[draftKey] = nil
        attachedID = agent.id
        attach()
        pendingSend = held
    }

    /// A removed folder is the one failure the reader can fix here: offer another, never the home directory unasked.
    private func explainStartFailure(_ error: Error, path: String, cwd: String, held: (text: String, afterTurn: Bool)) {
        model.call({ try $0.completeDirectories(partial: cwd) }) { [weak self] result in
            guard let self else { return }
            let trimmed = { (dir: String) in dir.hasSuffix("/") ? String(dir.dropLast()) : dir }
            if case .success(let dirs) = result, !dirs.contains(where: { trimmed($0) == trimmed(cwd) }) {
                self.chooseFolder(for: path, missing: cwd, held: held)
            } else {
                presentError(error, from: self, title: "Could not continue")
            }
        }
    }

    private func chooseFolder(for path: String, missing: String, held: (text: String, afterTurn: Bool)) {
        let picker = DraftAgentViewController(recents: RecentDirectories(scope: model.key.scope)) { [weak self] agent in
            self?.dismiss(animated: true) { self?.startedAgent(agent, sending: held) }
        }
        picker.title = "Choose Folder"
        picker.startTitle = "Continue"
        picker.notice = "\(missing) no longer exists. Choose a folder to continue in; your draft is kept."
        picker.launch = { [model] dir, done in model.call({ try $0.resumeSession(path: path, cwd: dir) }, completion: done) }
        present(UINavigationController(rootViewController: picker), animated: true)
    }

    // MARK: composer

    func textViewDidChange(_ textView: UITextView) {
        wake()
        pulse()
        input.refresh()
        updateSendButtons()
        updateSuggestions()
        saveDraft()
    }

    private var followOnKeyboard = false

    func textViewDidBeginEditing(_ textView: UITextView) {
        followOnKeyboard = distanceFromLatest <= 40
        pulse()
        onFocus?()
        updatePending()
    }

    func textViewDidEndEditing(_ textView: UITextView) {
        updatePending()
    }

    private func updatePending() {
        let browsing = selecting || !findBar.isHidden
        let composing = input.isFirstResponder && traitCollection.horizontalSizeClass == .compact
        // The dock is temporarily hidden while the same request replays after a reconnect.
        if minimizedQuestion != dock.requestID { minimizedQuestion = nil }
        pending.isHidden = browsing || composing || approvalBox.isHidden
        let questionHidden = !dock.isHidden && questionSheet == nil
        let approvalHidden = !approvalBox.isHidden && pending.isHidden
        showPending.isHidden = browsing || (!questionHidden && !approvalHidden)
        let title = questionHidden ? dock.returnButtonTitle : "Review pending approval"
        showPending.setTitle(questionHidden && approvalHidden ? "Review pending requests" : title, for: .normal)
        if dockArea.isHidden != requestVisible {
            dockArea.isHidden = requestVisible
            updateActivityBarVisibility()
            updateSuggestions()
            onState?(lastState)
        }
        presentQuestionIfNeeded()
    }

    func gestureRecognizer(_ gestureRecognizer: UIGestureRecognizer,
                           shouldRecognizeSimultaneouslyWith otherGestureRecognizer: UIGestureRecognizer) -> Bool {
        false
    }

    @objc private func transcriptTapped() {
        dismissKeyboard()
    }

    @objc private func dismissKeyboard() {
        view.endEditing(true)
        becomeFirstResponder()
    }

    func submit(afterTurn: Bool = false) {
        if readingStored {
            continueSession(afterTurn: afterTurn)
            return
        }
        let original = input.draft
        var draft = original.pasted.isEmpty ? original.trimmed : original
        draft.literal = draft.literal || original.text.contains(where: \.isNewline)
        let text = draft.text
        guard controlling, !original.trimmed.text.isEmpty || !draft.pasted.isEmpty || !attachments.isEmpty else { return }
        pulse()
        if draft.pasted.isEmpty, let name = slashName(line: text), suggestions.contains(where: { $0.name == name }) {
            guard attachments.isEmpty else {
                showNote("Remove attachments before running a slash command")
                return
            }
            runSlash(text, fromComposer: true)
            return
        }
        if draft.pasted.isEmpty, attachments.isEmpty, slashName(line: text) != nil {
            if !suggestionsFetched {
                holdSubmit(text, afterTurn: afterTurn)
                return
            }
        }
        guard setupPassed(then: { [weak self] in self?.submit(afterTurn: afterTurn) }) else { return }
        if !items.isEmpty {
            table.scrollToRow(at: IndexPath(row: items.count - 1, section: 0), at: .bottom, animated: false)
        }
        let sent = attachments
        let images = sent.map(\.data)
        let steer = !afterTurn
        if draft.pasted.isEmpty, !text.isEmpty, history.last?.text != text || history.last?.literal != draft.literal {
            history.append(draft)
        }
        historyIndex = nil
        input.draft = ComposerDraft()
        attachments = []
        strip.set([]) { _ in }
        saveDraft()
        let pasted = draft.pasteBytes
        let literal = draft.literal
        submissions += 1
        updateActivity()
        wake()
        model.run({ [transcriptImages] client in
            // Large attachments can come back as just a SHA-256 blob name.
            for data in images {
                let blob = SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined()
                transcriptImages.setObject(data as NSData, forKey: blob as NSString, cost: data.count)
            }
            try client.submitDraft(text: text, images: images, pasted: pasted, literal: literal, steer: steer)
        }) { [weak self] error in
            guard let self else { return }
            self.submissions -= 1
            self.updateActivity()
            guard let error else { return }
            if self.input.text?.isEmpty == true { self.input.draft = original }
            if self.attachments.isEmpty { self.attachments = sent; self.refreshStrip() }
            self.saveDraft()
            presentError(error, from: self, title: afterTurn ? "Queue failed" : "Send failed")
        }
    }

    /// A first task waits for the host's readiness answer; the draft stays in the composer meanwhile.
    private func setupPassed(then resume: @escaping () -> Void) -> Bool {
        if AppModel.shared.isDemo { return true }
        guard !checkingSetup else { return false }
        let current = snap?.modelId ?? ""
        if checkedModel == current { return true }
        checkingSetup = true
        awaitingModel = nil
        let pending = PendingFirstTask(model: current, draft: input.draft, images: attachments.map(\.data))
        model.call({ client in
            try client.sessionReadiness(selector: current.isEmpty ? nil : current)
        }) { [weak self] result in
            guard let self else { return }
            checkingSetup = false
            guard pending.canResume(visible: viewIfLoaded?.window != nil && presentedViewController == nil,
                                    model: snap?.modelId ?? "", draft: input.draft,
                                    images: attachments.map(\.data)) else { return }
            switch result {
            case .success(let state):
                switch SetupStep(model: current, canSend: state?.canSend, readyModel: state?.readyModel) {
                case .send:
                    checkedModel = current
                    resume()
                case .select(let ready):
                    selectModel(ready, isDefault: ready == state?.defaultModel, for: pending, then: resume)
                case .setUp:
                    showSetup(selector: current.isEmpty ? nil : current, permissionsFlag: state?.permissionsFlag)
                }
            case .failure(let error):
                presentError(error, from: self, title: "Not sent: could not check this host's setup")
            }
        }
        return false
    }

    /// The draft is sent only once the agent reports the model; a refusal leaves it in the composer.
    private func selectModel(_ ready: String, isDefault: Bool, for pending: PendingFirstTask<ComposerDraft>,
                             then resume: @escaping () -> Void) {
        awaitingModel = { [weak self] reported in
            guard let self, SetupStep.confirms(reported, selected: ready),
                  pending.canResume(visible: viewIfLoaded?.window != nil && presentedViewController == nil,
                                    model: pending.model, draft: input.draft,
                                    images: attachments.map(\.data)) else { return }
            resume()
        }
        // `@default` keeps the default role's fallbacks.
        model.run({ try $0.setModel(id: isDefault ? "@default" : ready) }) { [weak self] error in
            guard let self, let error else { return }
            awaitingModel = nil
            presentError(error, from: self, title: "Not sent: could not select the model")
        }
    }

    private func showSetup(selector: String?, permissionsFlag: String?) {
        let host = SettingsHost(client: model.client, scope: model.key.scope)
        let setup = HostSetupViewController(host: host, scope: model.key.scope, selector: selector)
        setup.permissionsFlag = permissionsFlag
        setup.useModel = { [weak self] id in
            self?.model.run({ try $0.setModel(id: id) }) { error in
                if let self, let error { presentError(error, from: self, title: "Could not switch model") }
            }
        }
        setup.usePermissions = { [weak self] mode in
            self?.model.run({ try $0.setPermissions(mode: mode) }) { error in
                if let self, let error { presentError(error, from: self, title: "Could not set permissions") }
            }
        }
        view.endEditing(true)
        HostOnboarding.present(setup, from: self)
    }

    private func holdSubmit(_ text: String, afterTurn: Bool) {
        let waiting = heldSubmit != nil
        heldSubmit = (text, afterTurn)
        guard !waiting else { return }
        commands += 1
        updateActivity()
        wake()
        loadSuggestions { [weak self] in
            guard let self, let held = self.heldSubmit else { return }
            self.heldSubmit = nil
            self.commands -= 1
            self.updateActivity()
            // An edited draft is no longer what was submitted.
            let now = (self.input.text ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            if now == held.text, self.attachments.isEmpty { self.submit(afterTurn: held.afterTurn) }
        }
    }

    private func browseHistory(_ step: Int) {
        guard !history.isEmpty else { return }
        if step < 0 {
            if historyIndex == nil { historyDraft = input.draft; historyIndex = history.count }
            historyIndex = max(0, historyIndex! - 1)
            input.draft = history[historyIndex!]
        } else if let i = historyIndex {
            if i + 1 < history.count {
                historyIndex = i + 1
                input.draft = history[i + 1]
            } else {
                historyIndex = nil
                input.draft = historyDraft
            }
        }
        input.selectedRange = NSRange(location: (input.text as NSString).length, length: 0)
    }

    private func quote(_ selected: String) { quote(blocks: [selected]) }

    /// Each block quoted line by line, a bare `>` line between blocks, appended to the draft.
    private func quote(blocks: [String]) {
        let quoted = blocks.map { block in
            block.split(separator: "\n", omittingEmptySubsequences: false).map { $0.isEmpty ? ">" : "> \($0)" }
                .joined(separator: "\n")
        }.joined(separator: "\n>\n")
        let gap = input.draft.text.isEmpty ? "" : "\n"
        input.draft.text += gap + quoted + "\n\n"
        input.becomeFirstResponder()
    }

    /// Review feedback appended to this session's draft: kept, never sent, and the keyboard is not raised.
    func addFeedback(_ text: String) {
        let existing = input.text ?? ""
        let gap = existing.isEmpty || existing.hasSuffix("\n\n") ? "" : existing.hasSuffix("\n") ? "\n" : "\n\n"
        var draft = input.draft
        draft.text += gap + text + "\n\n"
        draft.literal = true
        input.draft = draft
        textViewDidChange(input)
        input.selectedRange = NSRange(location: (input.text as NSString).length, length: 0)
    }

    func interrupt() {
        guard controlling, running, !interrupting else { return }
        interrupting = true
        updateControls()
        wake()
        model.run({ try $0.interrupt() }) { [weak self] error in
            guard let self, let error else { return }
            self.interrupting = false
            self.updateControls()
            presentError(error, from: self, title: "Interrupt failed")
        }
    }

    private func clearQueue() {
        guard controlling, !(snap?.queue.isEmpty ?? true) else { return }
        wake()
        model.run({ try $0.clearQueue() }) { [weak self] error in
            if let self, let error { presentError(error, from: self, title: "Clear queue failed") }
        }
    }

    private func promptRename() {
        guard controlling else { return }
        let alert = UIAlertController(title: "Rename session", message: nil, preferredStyle: .alert)
        alert.addTextField { [weak self] field in
            field.text = self?.title
            field.autocapitalizationType = .sentences
            field.accessibilityIdentifier = "renameField"
        }
        alert.addAction(UIAlertAction(title: "Cancel", style: .cancel))
        alert.addAction(UIAlertAction(title: "Rename", style: .default) { [weak self, weak alert] _ in
            let name = (alert?.textFields?.first?.text ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            guard let self, !name.isEmpty else { return }
            self.wake()
            self.model.run({ try $0.rename(title: name) }) { error in
                if let error { presentError(error, from: self, title: "Rename failed") } else { self.title = name }
            }
        })
        present(alert, animated: true)
    }

    private func showSupervision(_ s: Snapshot) {
        let counts = s.todoCounts
        progressButton.isHidden = counts.total == 0
        updateActivityBarVisibility()

        if counts.total > 0 {
            var config = UIButton.Configuration.plain()
            config.image = UIImage(systemName: "checklist")
            config.baseForegroundColor = .themeSecondaryLabel
            config.buttonSize = .small
            config.title = "\(counts.done)/\(counts.total)"
            config.imagePadding = 6
            config.contentInsets = NSDirectionalEdgeInsets(top: 4, leading: 8, bottom: 4, trailing: 8)
            config.titleTextAttributesTransformer = UIConfigurationTextAttributesTransformer { attrs in
                var attrs = attrs
                attrs.font = MobileStyle.summary
                return attrs
            }
            progressButton.configuration = config
            let current = s.currentTask.map { ", now: \($0.content)" } ?? ""
            progressButton.accessibilityLabel = "Progress, \(counts.done) of \(counts.total) tasks done\(current)"
        }
        todoSheet?.update(s)
        subagentSheet?.update(s)
    }

    /// The subagent job named `name`, the latest when a finished one shares the name.
    private func subagentJob(named name: String) -> JobDetail? {
        snap?.jobDetails.filter { $0.isSubagent && $0.name == name && $0.startedMs != nil }
            .max { ($0.startedMs ?? 0) < ($1.startedMs ?? 0) }
    }

    private func openSubagentTranscript(_ job: JobDetail) {
        guard let started = job.startedMs, snap?.ready == true else { return }
        let transcript = SubagentTranscriptViewController(client: model.client, job: job, started: started)
        transcript.navigationItem.leftBarButtonItem = UIBarButtonItem(systemItem: .close, primaryAction: UIAction { [weak transcript] _ in
            transcript?.dismiss(animated: true)
        })
        transcript.navigationItem.leftBarButtonItem?.accessibilityIdentifier = "closeSubagentTranscript"
        subagentSheet = transcript
        presentSheet(transcript, from: self)
    }

    func showProgress() {
        let list = TodoViewController()
        let nav = UINavigationController(rootViewController: list)
        if let sheet = nav.sheetPresentationController { sheet.detents = [.medium(), .large()] }
        todoSheet = list
        present(nav, animated: true)
        if let s = snap { list.update(s) }
    }

    func review() {
        showInspection(from: self, agent: liveAgent, model: model)
    }

    private func openSettings(_ destination: SettingsDestination = .home) {
        presentSettings(from: self, context: SettingsContext(
            scope: model.key.scope, client: model.client, session: model, agent: liveAgent, ask: askAgent), destination: destination)
    }

    private func totalSessionCost(_ snapshot: Snapshot) -> Double {
        max(0, snapshot.cost) + max(0, snapshot.subagentCost)
    }

    private func sessionCost(_ snapshot: Snapshot) -> String? {
        let total = totalSessionCost(snapshot)
        guard total > 0 else { return nil }
        return formatCost(total)
    }

    private func sessionContext(_ snapshot: Snapshot, compact: Bool) -> String? {
        if compact {
            var parts: [String] = []
            if let used = snapshot.contextTokens {
                if snapshot.contextWindow > 0 {
                    let fraction = Double(used) / Double(snapshot.contextWindow)
                    parts.append(fraction.formatted(.percent.precision(.fractionLength(0))))
                } else {
                    parts.append("\(used.formatted()) tok")
                }
            }
            if let cost = sessionCost(snapshot) {
                parts.append(cost)
            }
            return parts.isEmpty ? nil : parts.joined(separator: " · ")
        }
        guard let used = snapshot.contextTokens else { return nil }
        let tokens = used.formatted()
        guard snapshot.contextWindow > 0 else { return "\(tokens) tokens" }
        let fraction = Double(used) / Double(snapshot.contextWindow)
        let percent = fraction.formatted(.percent.precision(.fractionLength(0)))
        return "\(tokens) / \(snapshot.contextWindow.formatted()) tokens (\(percent))"
    }

    @objc private func showSessionDetails() {
        guard presentedViewController == nil else { return }
        let snapshot = snap
        let path = snapshot?.sessionPath ?? ""
        var fields: [PickerItem] = []
        if let snapshot, let cost = sessionCost(snapshot) {
            let subtitle: String
            if snapshot.subagentCost > 0 {
                subtitle = "\(cost) (session \(formatCost(max(0, snapshot.cost))) · subagents \(formatCost(snapshot.subagentCost)))"
            } else {
                subtitle = cost
            }
            fields.append(PickerItem(id: "session-cost", title: "Session Cost", subtitle: subtitle))
            let pricedSubagents = snapshot.jobDetails.filter { $0.isSubagent && ($0.cost ?? 0) > 0 }
            if !pricedSubagents.isEmpty {
                var parts = pricedSubagents.map { "\($0.name) \(formatCost($0.cost ?? 0))" }
                let listed = pricedSubagents.reduce(0.0) { $0 + ($1.cost ?? 0) }
                let remainder = snapshot.subagentCost - listed
                if remainder >= 0.01 {
                    parts.append("other \(formatCost(remainder))")
                }
                fields.append(PickerItem(id: "session-subagent-costs", title: "Subagents", subtitle: parts.joined(separator: " · ")))
            }
        }
        fields.append(contentsOf: [
            PickerItem(id: "session-context", title: "Estimated Context Usage", subtitle: snapshot.flatMap { sessionContext($0, compact: false) } ?? "Not reported by the host"),
            PickerItem(id: "session-title", title: "Title", subtitle: title ?? "Untitled"),
            PickerItem(id: "session-directory", title: "Working Directory", subtitle: cwd),
            PickerItem(id: "session-file", title: "Session File", subtitle: path.isEmpty ? "Not saved yet" : path),
            PickerItem(id: "session-model", title: "Model", subtitle: snapshot?.modelId ?? ""),
            PickerItem(id: "session-permissions", title: "Permissions", subtitle: snapshot?.permissions ?? ""),
        ])

        let picker = PickerViewController(title: "Session Details", noun: "details", items: fields,
                                          searchable: false, selectable: false) { _ in }
        presentSheet(picker, from: self)
    }

    // MARK: older history and transcript navigation

    private func sizeHistoryHeader() {
        let width = table.bounds.width
        guard width > 0 else { return }
        let contentWidth = max(0, min(width, TranscriptLayout.maxWidth + 2 * TranscriptLayout.margin) - 2 * TranscriptLayout.margin)
        historyPreview.preferredMaxLayoutWidth = contentWidth
        let size = historyHeader.systemLayoutSizeFitting(
            CGSize(width: width, height: 0), withHorizontalFittingPriority: .required, verticalFittingPriority: .fittingSizeLevel)
        let fitted = CGSize(width: width, height: ceil(size.height))
        guard table.tableHeaderView == nil || historyHeader.frame.size != fitted else { return }
        historyHeader.frame = CGRect(origin: .zero, size: fitted)
        table.tableHeaderView = historyHeader
    }

    private func loadResult(_ run: ToolRun, key: String) {
        guard cached == nil, snap?.ready == true, let token = run.deferred,
              loadingResults.insert(token).inserted else { return }
        model.call({ try $0.loadToolResult(id: run.id, token: token) }) { [weak self] result in
            guard let self, self.loadingResults.remove(token) != nil else { return }
            if case .success = result { self.wake(); self.poll(); return }
            guard case .failure(let error) = result, let at = self.outline.index[key],
                  self.items[at].rows.first?.tool?.deferred == token, self.items[at].open == true else { return }
            self.folds[key] = false
            self.refold(anchoring: key)
            presentError(error, from: self, title: "Tool output unavailable")
        }
    }

    private func loadEarlier() {
        // The request can finish before the next snapshot publishes its new cursor.
        guard !loadingEarlier, !detached, let cursor = snap?.earlier, requestedCursor != cursor else { return }
        requestedCursor = cursor
        loadingEarlier = true
        updateConversationControls()
        model.call({ try $0.loadEarlier() }) { [weak self] result in
            guard let self else { return }
            self.loadingEarlier = false
            self.wake()
            self.updateConversationControls()
            if case .failure(let error) = result {
                self.requestedCursor = nil
                if self.cached != nil, let snapshot = self.snap, snapshot.ready {
                    self.cached = nil
                    self.apply(snapshot)
                }
                presentError(error, from: self, title: "Earlier history unavailable")
            } else {
                // Fetch during the pan, but don't change the table's coordinate system under the finger.
                if !self.table.isDragging { self.poll() }
                if self.cached != nil, self.snap?.ready == true { self.loadEarlier() }
            }
            let next = self.afterEarlier
            self.afterEarlier = nil
            next?()
        }
    }

    /// The row of the prompt before (`step < 0`) or after the row at the top of the screen.
    static func promptTarget(rows: [Row], top: Int, step: Int) -> Int? {
        let prompts = rows.indices.filter { rows[$0].role == "user" }
        return step < 0 ? prompts.last(where: { $0 < top }) : prompts.first(where: { $0 > top })
    }

    /// The same for the table's visible items.
    static func promptTarget(items: [OutlineItem], top: Int, step: Int) -> Int? {
        let prompts = items.indices.filter { items[$0].rows.first?.role == "user" }
        return step < 0 ? prompts.last(where: { $0 < top }) : prompts.first(where: { $0 > top })
    }

    private func scrollTop() {
        guard !items.isEmpty else { return }
        followingCatchUp = false
        table.scrollToRow(at: IndexPath(row: 0, section: 0), at: .top, animated: true)
    }

    private var distanceFromLatest: CGFloat {
        table.contentSize.height + table.adjustedContentInset.bottom - table.bounds.maxY
    }

    private func refreshTranscriptType() {
        rowHeights.removeAll()
        guard let visible = table.indexPathsForVisibleRows, !visible.isEmpty else { return }
        let following = distanceFromLatest <= 40 && !selecting && findBar.isHidden
        let port = following ? nil : viewport()
        UIView.performWithoutAnimation {
            table.reconfigureRows(at: visible)
            view.layoutIfNeeded()
            if following {
                table.scrollToRow(at: IndexPath(row: items.count - 1, section: 0), at: .bottom, animated: false)
            } else {
                restore(port)
            }
        }
    }

    private var visibleTranscriptHeight: CGFloat {
        max(0, bottomStack.convert(bottomStack.bounds, to: view).minY - table.convert(table.bounds, to: view).minY)
    }

    private func keepLatestVisible(lost: CGFloat) {
        let gap = distanceFromLatest
        if gap > 0.5, followingCatchUp || (lost > 0 && gap <= lost + 40), !items.isEmpty, !table.isDragging, !table.isDecelerating,
           !selecting, findBar.isHidden {
            table.contentOffset.y += gap
        }
        scrollViewDidScroll(table)
    }

    private func updateTranscriptInsets() {
        let tableFrame = table.convert(table.bounds, to: view)
        let dockFrame = bottomStack.convert(bottomStack.bounds, to: view)
        let overlap = max(0, tableFrame.maxY - dockFrame.minY)
        let desiredBottom = overlap + 8
        let insetBottom = max(8, desiredBottom - table.safeAreaInsets.bottom)
        let oldAdjusted = table.adjustedContentInset.bottom
        if abs(table.contentInset.bottom - insetBottom) > 0.5 {
            table.contentInset.bottom = insetBottom
            table.verticalScrollIndicatorInsets.bottom = insetBottom
        }
        let targetCenterY = -table.adjustedContentInset.bottom / 2
        if abs(emptyCenterY.constant - targetCenterY) > 0.5 {
            emptyCenterY.constant = targetCenterY
        }
        keepLatestVisible(lost: table.adjustedContentInset.bottom - oldAdjusted)
    }

    func scrollViewWillBeginDragging(_ scrollView: UIScrollView) {
        guard scrollView === table else { return }
        ScrollMetrics.shared.beginScroll(table: table)
        pulse()
        followOnKeyboard = false
        followingCatchUp = false
        pagingStart = snap?.earlier != nil ? table.contentOffset.y : nil
    }

    func scrollViewDidEndDragging(_ scrollView: UIScrollView, willDecelerate decelerate: Bool) {
        guard scrollView === table else { return }
        if !decelerate {
            ScrollMetrics.shared.endScroll()
            flushDeferredTailIfNeeded()
            if requestedCursor != nil, !loadingEarlier { poll() }
        }
    }

    func scrollViewDidEndDecelerating(_ scrollView: UIScrollView) {
        guard scrollView === table else { return }
        ScrollMetrics.shared.endScroll()
        flushDeferredTailIfNeeded()
        if requestedCursor != nil, !loadingEarlier { poll() }
    }

    func scrollViewDidScroll(_ scrollView: UIScrollView) {
        guard scrollView === table else { return }
        let _metric = ScrollMetrics.begin("scrollViewDidScroll")
        defer { _metric.end() }
        ScrollMetrics.shared.didScroll(table: table)
        latest.isHidden = visibleTranscriptHeight < 100 || distanceFromLatest < 80
        if visiblePresentations.count > 0 {
            for presentation in visiblePresentations.allObjects { presentation.loadVisible() }
        }
        if table.isDragging || table.isDecelerating {
            maybePreloadEarlier()
        }
    }

    private func maybePreloadEarlier() {
        // Re-arm only after insertion, so layout alone cannot walk through the entire session.
        guard let start = pagingStart, !loadingEarlier,
              table.contentOffset.y < start, table.contentOffset.y + table.adjustedContentInset.top <= 1.5 * visibleTranscriptHeight else { return }
        pagingStart = nil
        loadEarlier()
    }

    private func scrollBottom() {
        guard !items.isEmpty else { return }
        table.scrollToRow(at: IndexPath(row: items.count - 1, section: 0), at: .bottom, animated: true)
    }

    /// Moves to the prompt before or after the one at the top of the screen; before the first, offers older history.
    private func jumpPrompt(_ step: Int) {
        let top = table.indexPathsForVisibleRows?.map(\.row).min() ?? 0
        if let target = Self.promptTarget(items: items, top: top, step: step) {
            followingCatchUp = false
            table.scrollToRow(at: IndexPath(row: target, section: 0), at: .top, animated: true)
        } else if step < 0, snap?.earlier != nil {
            loadEarlier()
        } else {
            setStatusText(step < 0 ? "No earlier prompt in this transcript" : "No later prompt: this is the latest")

        }
    }

    // MARK: slash commands, model, thinking and retry

    private var suggestionRevision = 0

    private func invalidateSuggestions() {
        suggestionRevision += 1
        suggestionsLoaded = false
        suggestionsFetched = false
        suggestions = builtinSuggestions()
        if !afterSuggestions.isEmpty || input.text?.hasPrefix("/") == true { updateSuggestions(); loadSuggestions() }
    }

    /// The host's list is read on first demand, once; `then` runs when it is in.
    private func loadSuggestions(then: (() -> Void)? = nil) {
        if suggestionsFetched { then?(); return }
        if let then { afterSuggestions.append(then) }
        guard !suggestionsLoaded, snap?.ready == true, !resumed, !detached else { return }
        suggestionsLoaded = true
        let dir = cwd
        let revision = suggestionRevision
        model.call({ $0.slashSuggestions(cwd: dir) }) { [weak self] result in
            guard let self, self.suggestionRevision == revision else { return }
            self.suggestionsFetched = true
            if case .success(let list) = result, !list.isEmpty {
                // A selection moved to with the keyboard stays on its command.
                let chosen = self.suggestionIndex > 0 ? self.shownSuggestions[self.suggestionIndex].name : nil
                self.suggestions = list
                self.updateSuggestions()
                if let i = self.shownSuggestions.firstIndex(where: { $0.name == chosen }) {
                    self.stepSuggestion(i - self.suggestionIndex)
                }
            }
            let next = self.afterSuggestions
            self.afterSuggestions = []
            next.forEach { $0() }
        }
    }

    private func updateSuggestions() {
        let text = input.text ?? ""
        guard !requestVisible, text.hasPrefix("/"), !text.contains(where: \.isWhitespace), text != suggestionsDismissedFor else {
            shownSuggestions = []
            suggestionIndex = 0
            suggestionList.show([], selected: 0)
            return
        }
        suggestionIndex = 0
        shownSuggestions = Array(rankSuggestions(all: suggestions.filter { $0.name != "review" }, query: String(text.dropFirst())).prefix(6))
        suggestionList.show(shownSuggestions, selected: suggestionIndex)
        loadSuggestions()
    }

    private func stepSuggestion(_ step: Int) {
        guard !shownSuggestions.isEmpty else { return }
        suggestionIndex = max(0, min(shownSuggestions.count - 1, suggestionIndex + step))
        suggestionList.show(shownSuggestions, selected: suggestionIndex)
    }

    private func acceptSuggestion(_ i: Int) {
        guard shownSuggestions.indices.contains(i) else { return }
        let item = shownSuggestions[i]
        guard item.available else {
            setStatusText("/\(item.name): \(item.note)")

            return
        }
        input.text = "/\(item.name) "
        input.selectedRange = NSRange(location: (input.text as NSString).length, length: 0)
        updateSuggestions()
        input.becomeFirstResponder()
    }

    private func runSlash(_ line: String, fromComposer: Bool = false) {
        guard let name = slashName(line: line) else { return }
        let argument = line.split(maxSplits: 1, whereSeparator: \.isWhitespace).dropFirst().first
        let alias = SessionNativeAlias(line: line)
        let local = alias != nil || name == "session" || name == "rewind" || (name == "cd" && argument == nil)
        if local, argument != nil {
            showNote("Use /\(name) without arguments to open its controls")
            return
        }
        if name == "review" {
            showNote("Use Changes to inspect the worktree. Plan review opens when the agent asks.")
            return
        }
        if !local, SetupStep.slashStartsTask(name: name, argument: argument.map(String.init),
                                             builtins: builtinSuggestions().map(\.name), mode: snap?.mode ?? ""),
           !setupPassed(then: { [weak self] in self?.runSlash(line, fromComposer: fromComposer) }) {
            return
        }
        if history.last?.text != line { history.append(ComposerDraft(text: line)) }
        historyIndex = nil
        if fromComposer {
            input.draft = ComposerDraft()
            saveDraft()
            updateSuggestions()
        }
        if local {
            if let alias { openAlias(alias) }
            else if name == "rewind" { presentRewind(from: self, model: model) }
            else { showSessionDetails() }
            return
        }
        let dir = cwd
        commands += 1
        updateActivity()
        wake()
        model.call({ try $0.runSlash(line: line, cwd: dir) }) { [weak self] result in
            guard let self else { return }
            self.commands -= 1
            self.updateActivity()
            if case .success = result {
                if name == "reload" { self.invalidateSuggestions() }
                return
            }
            if case .failure(let error) = result {
                if fromComposer {
                    self.addRecovered([RestoredDraft(id: 0, text: line, images: [], pasted: [])])
                }
                presentError(error, from: self, title: "Command failed")
            }
        }
    }

    private func openAlias(_ alias: SessionNativeAlias) {
        switch alias {
        case .archive: archiveCommand()
        case .unarchive: unarchiveCommand()
        case .new, .agents, .resume: onWorkspaceCommand?(alias, self)
        case .copy: beginSelecting()
        case .jobs: showNativeInspection(.jobs, from: self, agent: liveAgent, model: model)
        case .usage: showUsage(from: self, model: model)

        case .image: openPhotos()
        case .upload:
            FileUploadFlow.present(from: self, directory: cwd, model: model) { [weak self] file in
                self?.showNote("Uploaded \((file.path as NSString).lastPathComponent)")
            }
        case .open: showNativeInspection(.files, from: self, agent: liveAgent, model: model)
        case .move:
            guard controlling else { return }
            presentMoveSession(from: self, model: model)
        case .roles: openSettings(.roles)
        case .modelset: openSettings(.modelset)
        case .web: openSettings(.web)
        case .login: openSettings(.login)
        case .logout: openSettings(.logout)
        case .memory: openSettings(.memory)
        case .dependencies: openSettings(.dependencies)
        case .mcp: openSettings(.mcp)
        case .settings: openSettings()
        case .plans, .deliver:
            presentParkedPlans(from: self, client: model.client, cwd: cwd, canMutate: controlling, delivery: alias == .deliver)
        case .schedule:
            presentSchedule(from: self, client: model.client, canMutate: { [weak self] in self?.controlling == true })
        case .skills: presentContextInspection(.skills(cwd: cwd), from: self, client: model.client)
        case .plugins: presentContextInspection(.plugins, from: self, client: model.client)
        case .context: presentContextInspection(.trust(cwd: cwd, canMutate: controlling), from: self, client: model.client)
        case .message:
            guard controlling else { return }
            presentAgentMessage(from: self, model: model, excluding: liveAgent.id) { [weak self] outcome in
                self?.showNote(outcome)
            }
        }
    }

    private func askCommandArgument(_ name: String, title: String, placeholder: String, action: String) {
        let alert = UIAlertController(title: title, message: nil, preferredStyle: .alert)
        alert.addTextField { field in
            field.placeholder = placeholder
            field.autocapitalizationType = .none
            field.autocorrectionType = .no
        }
        alert.addAction(UIAlertAction(title: "Cancel", style: .cancel))
        alert.addAction(UIAlertAction(title: action, style: .default) { [weak self, weak alert] _ in
            guard let self, let text = alert?.textFields?.first?.text else { return }
            self.runSlash("/\(name) \(text)")
        })
        present(alert, animated: true)
    }

    private func chooseModel() {
        guard controlling else { return }
        guard presentedViewController == nil else { return }
        let current = snap?.modelId ?? ""
        let picker = PickerViewController(
            title: "Model", noun: "models", items: [], emptyText: "The host lists no models"
        ) { [weak self] item in
            guard let self else { return }
            self.wake()
            self.model.run({ try $0.setModel(id: item.id) }) { error in
                if let error { presentError(error, from: self, title: "Model change failed") }
            }
        }
        picker.showLoading()
        presentSheet(picker, from: self)
        let scope = model.key.scope
        var listed: [ModelChoice] = []
        // What the user chose in this sheet: a list read before the write must not undo it.
        var chosen: [String: Bool] = [:]
        var saving: Set<String> = []
        func items(_ choices: [ModelChoice]) -> [PickerItem] {
            listed = choices
            return choices.map { choice in
                PickerItem(
                    id: choice.id, title: choice.id, subtitle: choice.detail, selected: choice.id == current,
                    enabled: !saving.contains(choice.id), hidden: choice.hidden.map { chosen[choice.id] ?? $0 })
            }
        }
        model.call({ client in
            let channel = try client.openHostChannel(expectedScope: scope)
            return (channel, try channel.modelChoices(refresh: false))
        }) { [weak picker, weak self] result in
            guard let picker, let self else { return }
            switch result {
            case .failure(let error):
                picker.setMessage("Models unavailable: \(inspectionMessage(error))")
            case .success(let (channel, cached)):
                picker.onSetHidden = { [weak picker, weak self] item, hidden in
                    guard let self else { return }
                    guard saving.insert(item.id).inserted else { return }
                    chosen[item.id] = hidden
                    picker?.setItems(items(listed))
                    self.model.call({ _ in try channel.setModelExcluded(id: item.id, excluded: hidden) }) { [weak picker, weak self] result in
                        saving.remove(item.id)
                        if case .failure = result { chosen[item.id] = !hidden }
                        picker?.setItems(items(listed))
                        guard case .failure(let error) = result else { return }
                        let shown: UIViewController? = picker?.viewIfLoaded?.window != nil ? picker : self
                        guard var top = shown else { return }
                        while let next = top.presentedViewController { top = next }
                        presentError(error, from: top, title: hidden ? "Couldn't hide model" : "Couldn't restore model")
                    }
                }
                picker.setItems(items(cached), refreshing: true)
                self.model.call({ _ in try channel.modelChoices(refresh: true) }) { [weak picker] refreshed in
                    switch refreshed {
                    case .success(let choices): picker?.setItems(items(choices))
                    case .failure(let error):
                        if cached.isEmpty { picker?.setMessage("Models unavailable: \(inspectionMessage(error))") }
                        else { picker?.setItems(items(cached)) }
                    }
                }
            }
        }
    }

    /// Every command this client can run, from the host's own list: a mode, a skill or a custom command included.
    private func chooseCommand() {
        guard controlling, presentedViewController == nil else { return }
        let picker = PickerViewController(
            title: "Commands", noun: "commands", items: [], emptyText: "This host lists no commands"
        ) { [weak self] item in self?.runCommand(item.id) }
        picker.setItems(commandItems())
        presentSheet(picker, from: self)
        loadSuggestions { [weak self, weak picker] in
            guard let self else { return }
            picker?.setItems(self.commandItems())
        }
    }

    private func commandItems() -> [PickerItem] {
        var items: [PickerItem] = []
        if let mode = snap?.mode, !mode.isEmpty {
            items.append(PickerItem(id: "leave-mode", title: "Leave \(mode) mode", subtitle: "Turns the mode off", symbol: "xmark.circle"))
        }
        items += suggestions.filter(\.available).map {
            PickerItem(id: $0.name, title: "/\($0.name)", subtitle: $0.desc)
        }
        return items
    }

    private func runCommand(_ name: String) {
        guard controlling else { return }
        if name == "leave-mode" { leaveMode(); return }
        guard let command = suggestions.first(where: { $0.name == name }) else { return }
        switch name {
        case "model": chooseModel()
        case "rename": promptRename()
        case "retry": retry()
        case "cd": askCommandArgument("cd", title: "Change Directory", placeholder: "Directory on the host", action: "Change")
        case "compact": askCommandArgument("compact", title: "Compact Context", placeholder: "Focus (optional)", action: "Compact")
        default:
            if !command.args.isEmpty {
                let args = name == "thinking" ? model.client.thinkingLevels() : command.args
                let picker = PickerViewController(
                    title: "/\(name)", noun: "options",
                    items: args.map { PickerItem(id: $0, title: $0.capitalized, selected: $0 == snap?.thinking && name == "thinking") },
                    searchable: false
                ) { [weak self] item in self?.runSlash("/\(name) \(item.id)") }
                presentSheet(picker, from: self, medium: true)
            } else if command.needsArg {
                let prefix = "/\(name) "
                var draft = input.draft
                draft.text = prefix + draft.text
                draft.pasted = draft.pasted.map { NSRange(location: $0.location + prefix.utf16.count, length: $0.length) }
                input.draft = draft
                saveDraft()
                updateSuggestions()
                input.selectedRange = NSRange(location: (input.text as NSString).length, length: 0)
                input.becomeFirstResponder()
            } else {
                runSlash("/\(name)")
            }
        }
    }

    private func leaveMode() {
        guard controlling else { return }
        wake()
        model.call({ try $0.exitMode() }) { [weak self] result in
            if let self, case .failure(let error) = result { presentError(error, from: self, title: "Leave mode failed") }
        }
    }

    private func openEditor() {
        guard controlling || input.isEditable, presentedViewController == nil else { return }
        let editor = ComposerEditorViewController(draft: input.draft) { [weak self] draft in
            guard let self else { return }
            self.input.draft = draft
            self.saveDraft()
            self.updateSuggestions()
        }
        presentSheet(editor, from: self)
    }

    @objc private func showQueue() {
        guard let queue = snap?.queue, !queue.isEmpty, presentedViewController == nil else { return }
        let picker = PickerViewController(
            title: "Queued (\(queue.count))", noun: "messages",
            items: queue.enumerated().map { PickerItem(id: "\($0.offset)", title: $0.element, subtitle: $0.offset == 0 ? "Next" : "") },
            searchable: false, selectable: false
        ) { _ in }
        let clear = UIBarButtonItem(title: "Clear All", primaryAction: UIAction { [weak self, weak picker] _ in
            picker?.dismiss(animated: true) { self?.clearQueue() }
        })
        clear.tintColor = .themeRed
        clear.accessibilityIdentifier = "clearQueueSheet"
        if controlling {
            let take = UIBarButtonItem(title: "Take Back Newest", primaryAction: UIAction { [weak self, weak picker] _ in
                picker?.dismiss(animated: true) { self?.takeNewestQueued() }
            })
            take.accessibilityIdentifier = "takeNewestQueued"
            take.isEnabled = snap?.canTakeQueued == true
            picker.navigationItem.rightBarButtonItems = [clear, take]
        }
        presentSheet(picker, from: self, medium: true)
    }

    private func takeNewestQueued() {
        wake()
        model.run({ try $0.takeNewestQueued() }) { [weak self] error in
            if let self, let error { presentError(error, from: self, title: "Could not take back message") }
        }
    }

    private func receiveRestoredDrafts(_ items: [RestoredDraft]) {
        let fresh = items.filter { $0.id > restoredThrough }
        guard let last = fresh.last else { return }
        addRecovered(fresh)
        restoredThrough = last.id
        model.run({ $0.acknowledgeRestoredDrafts(through: last.id) }) { _ in }
    }

    private func addRecovered(_ items: [RestoredDraft]) {
        drafts.recovered[draftKey, default: []].append(contentsOf: items)
        if input.text?.isEmpty == true, attachments.isEmpty, !openingRestoredDraft,
           let last = drafts.recovered[draftKey]?.last, last.images.allSatisfy({ !$0.data.isEmpty }) {
            openRecoveredDraft(at: (drafts.recovered[draftKey]?.count ?? 1) - 1)
        }
        updateRecoveredButton()
    }

    private func updateRecoveredButton() {
        let count = drafts.recovered[draftKey]?.count ?? 0
        recoveredButton.setTitle("Restored Drafts (\(count))", for: .normal)
        recoveredButton.isHidden = count == 0
        recoveredButton.isEnabled = !openingRestoredDraft
    }

    private func showRecoveredDrafts() {
        guard let entries = drafts.recovered[draftKey], !entries.isEmpty, presentedViewController == nil else { return }
        let picker = PickerViewController(title: "Restored Drafts", noun: "drafts", items: entries.enumerated().map { index, draft in
            PickerItem(id: String(index), title: draft.text.isEmpty ? "Images" : draft.text,
                       subtitle: draft.images.isEmpty ? "" : "\(draft.images.count) attachment(s)")
        }, searchable: false) { [weak self] item in
            if let index = Int(item.id) { self?.openRecoveredDraft(at: index) }
        }
        presentSheet(picker, from: self)
    }

    private func openRecoveredDraft(at index: Int) {
        let key = draftKey
        guard !openingRestoredDraft, let saved = drafts.recovered[key], saved.indices.contains(index) else { return }
        let draft = saved[index]
        guard !draft.images.isEmpty else { applyRecovered(draft, at: index, key: key, images: []); return }
        openingRestoredDraft = true
        model.call({ client -> [Attachment] in
            try draft.images.map { image in
                let data = image.data.isEmpty ? try client.transcriptImage(blob: image.blob) : image.data
                guard let thumbnail = UIImage(data: data) else {
                    throw NSError(domain: "mu", code: 2, userInfo: [NSLocalizedDescriptionKey: "A restored attachment could not be opened"])
                }
                return Attachment(thumbnail: thumbnail, data: data)
            }
        }) { [weak self] result in
            guard let self else { return }
            self.openingRestoredDraft = false
            switch result {
            case .success(let loaded): self.applyRecovered(draft, at: index, key: key, images: loaded)
            case .failure(let error): presentError(error, from: self, title: "Could not open draft")
            }
            self.updateRecoveredButton()
        }
    }

    private func applyRecovered(_ draft: RestoredDraft, at index: Int, key: SessionKey, images: [Attachment]) {
        guard draftKey == key, let saved = drafts.recovered[key], saved.indices.contains(index), saved[index] == draft else { return }
        drafts.recovered[key]?.remove(at: index)
        if input.text?.isEmpty == false || !attachments.isEmpty {
            let saved = attachments.map { TranscriptImage(blob: "", data: $0.data) }
            let existing = input.draft
            drafts.recovered[key, default: []].append(RestoredDraft(id: 0, text: existing.text, images: saved, pasted: existing.pasteBytes))
        }
        input.draft = ComposerDraft(restored: draft)
        attachments = images
        refreshStrip()
        textViewDidChange(input)
        updateRecoveredButton()
    }

    private func showApprovalDetails() {
        guard let a = snap?.approval, presentedViewController == nil else { return }
        let sheet = TextSheetViewController(title: "Approval requested", text: a.text, actions: [
            .init(title: "Allow once", identifier: "allowDetail", enabled: a.secret == nil) { [weak self] in
                if self?.snap?.approval?.id == a.id { self?.answer(allow: true) }
            },
            .init(title: "Deny", identifier: "denyDetail", destructive: true) { [weak self] in
                if self?.snap?.approval?.id == a.id { self?.answer(allow: false) }
            },
        ])
        presentSheet(sheet, from: self)
    }

    private func presentQuestionIfNeeded() {
        guard !dock.isHidden, dock.requestID != nil, minimizedQuestion != dock.requestID,
              questionSheet == nil, viewIfLoaded?.window != nil, presentedViewController == nil,
              !selecting, findBar.isHidden else { return }
        dismissKeyboard()
        let sheet = QuestionSheetViewController(dock: dock) { [weak self] _ in
            guard let self else { return }
            self.questionSheet = nil
            if !self.dock.isHidden {
                self.minimizedQuestion = self.dock.requestID
            }
            self.updatePending()
        }
        questionSheet = sheet
        presentSheet(sheet, from: self)
        updatePending()
    }

    private func previewAttachment(_ i: Int) {
        guard attachments.indices.contains(i), presentedViewController == nil else { return }
        let content = ArtifactContent(
            kind: .image, name: "Attachment \(i + 1)", mimeType: "image/jpeg", text: nil, image: attachments[i].data)
        let viewer = ArtifactViewController(content: content) { [weak self] in
            guard let self, self.attachments.indices.contains(i) else { return }
            self.attachments.remove(at: i)
            self.refreshStrip()
        }
        present(UINavigationController(rootViewController: viewer), animated: true)
    }

    private func setThinking(_ level: String) {
        wake()
        model.run({ try $0.setThinking(level: level) }) { [weak self] error in
            if let self, let error { presentError(error, from: self, title: "Thinking change failed") }
        }
    }

    private func cycleThinking() {
        guard controlling else { return }
        guard snap?.reasoning == true else {
            setStatusText("This model has no thinking levels")

            return
        }
        let levels = model.client.thinkingLevels()
        guard let at = levels.firstIndex(of: snap?.thinking ?? "") else { return }
        setThinking(levels[(at + 1) % levels.count])
    }

    private func retry() {
        let restart = snap?.requestActive == true
        guard controlling, restart || snap?.canRetry == true else { return }
        wake()
        model.run({ client in
            if restart { try client.restartRequest() } else { try client.retry() }
        }) { [weak self] error in
            if let self, let error { presentError(error, from: self, title: "Retry failed") }
        }
    }

    // MARK: question artifacts

    /// `completion` runs once the viewer or the link confirmation is on screen, or with the error that was shown.
    private func inspectArtifact(_ q: Int, _ o: Int, completion: ((Error?) -> Void)? = nil) {
        guard !inspecting, !detached, let r = snap?.request, r.id == dock.requestID else { return }
        inspecting = true
        updateActivity()
        model.call({
            try $0.openArtifact(request: r.id, question: UInt32(q), option: UInt32(o))
        }) { [weak self] result in
            guard let self else { return }
            self.inspecting = false
            self.updateActivity()
            switch result {
            case .failure(let error):
                presentError(error, from: self.questionSheet ?? self, title: "Artifact unavailable")
                completion?(error)
            case .success(let content): self.showArtifact(content) { completion?(nil) }
            }
        }
    }

    // A page opens only after the user confirms the address; images and documents come from the agent's host.
    private func showArtifact(_ content: ArtifactContent, shown: @escaping () -> Void) {
        let host: UIViewController = questionSheet ?? self
        guard content.kind == .web else {
            let viewer = UINavigationController(rootViewController: ArtifactViewController(content: content))
            host.present(viewer, animated: true, completion: shown)
            return
        }
        guard let text = content.text, let url = URL(string: text), ["http", "https"].contains(url.scheme?.lowercased()) else {
            presentError(NSError(domain: "mu", code: 4, userInfo: [NSLocalizedDescriptionKey: "This is not a web address."]),
                         from: host, title: "Link unavailable")
            shown()
            return
        }
        let alert = UIAlertController(
            title: "Open this link?", message: "\(text)\n\nIt opens outside mu, in the system's browser.", preferredStyle: .alert)
        alert.addAction(UIAlertAction(title: "Cancel", style: .cancel))
        alert.addAction(UIAlertAction(title: "Open", style: .default) { _ in UIApplication.shared.open(url) })
        host.present(alert, animated: true, completion: shown)
    }

    private let transcriptImages: NSCache<NSString, NSData> = {
        let cache = NSCache<NSString, NSData>()
        cache.totalCostLimit = 12 << 20
        return cache
    }()

    private func loadImage(_ image: TranscriptImage, into button: TranscriptImageButton) {
        let cache = transcriptImages
        model.call({ client -> (Data, UIImage) in
            let key = image.blob as NSString
            let data: Data
            if !image.data.isEmpty {
                data = image.data
            } else if let cached = cache.object(forKey: key) {
                data = cached as Data
            } else {
                data = try client.transcriptImage(blob: image.blob)
                cache.setObject(data as NSData, forKey: key, cost: data.count)
            }
            guard let thumbnail = UIImage(data: data)?.preparingThumbnail(of: CGSize(width: 1600, height: 1200)) else {
                throw MobileError.Failed(message: "Image unavailable")
            }
            return (data, thumbnail)
        }) { [weak self, weak button] result in
            guard let button else { return }
            button.configuration?.showsActivityIndicator = false
            switch result {
            case .failure:
                button.setTitle("Image unavailable · Tap to retry", for: .normal)
                button.accessibilityLabel = "Retry loading attached image"
                let retryID = UIAction.Identifier("mu.retryImage")
                button.addAction(UIAction(identifier: retryID) { [weak self, weak button] _ in
                    guard let button else { return }
                    button.removeAction(identifiedBy: retryID, for: .touchUpInside)
                    button.setTitle(nil, for: .normal)
                    button.accessibilityLabel = "Loading attached image"
                    button.configuration?.showsActivityIndicator = true
                    self?.loadImage(image, into: button)
                }, for: .touchUpInside)
            case .success(let (data, thumbnail)):
                if thumbnail.size.width > 0 {
                    let ratio = min(max(thumbnail.size.height / thumbnail.size.width, 0.2), 1.5)
                    if button.setAspect(ratio), let table = self?.table, button.isDescendant(of: table) {
                        UIView.performWithoutAnimation {
                            table.beginUpdates()
                            table.endUpdates()
                            table.layoutIfNeeded()
                        }
                    }
                }
                let preview = UIImageView(frame: button.bounds)
                preview.autoresizingMask = [.flexibleWidth, .flexibleHeight]
                preview.contentMode = .scaleAspectFit
                preview.layer.cornerRadius = 10
                preview.clipsToBounds = true
                preview.image = thumbnail
                button.addSubview(preview)
                button.accessibilityLabel = "View attached image"
                button.addAction(UIAction { [weak self] _ in
                    let content = ArtifactContent(kind: .image, name: "Attachment", mimeType: "", text: nil, image: data)
                    self?.showArtifact(content) {}
                }, for: .touchUpInside)
            }
        }
    }

    // MARK: presentations

    private var presentationPages: [String: Int] = [:]
    private var openReport: OpenPresentedReport?
    private let presentedThumbnails: NSCache<NSString, UIImage> = {
        let cache = NSCache<NSString, UIImage>()
        cache.totalCostLimit = 12 << 20
        return cache
    }()

    private var presentedImages: PresentedImageAccess {
        PresentedImageAccess(thumbnail: { [weak self] blob, done in self?.loadPresentedThumbnail(blob, done: done) },
                             open: { [weak self] picture, owner in self?.openPresentedImage(picture, from: owner) })
    }

    private func loadPresentedThumbnail(_ blob: String, done: @escaping (UIImage?) -> Void) {
        let cache = presentedThumbnails
        let key = blob as NSString
        if let image = cache.object(forKey: key) { done(image); return }
        model.call({ client -> UIImage in
            let data = try client.presentedThumbnail(blob: blob)
            guard let image = UIImage(data: data), let decoded = image.preparingForDisplay() else {
                throw MobileError.Failed(message: "Image unavailable")
            }
            cache.setObject(decoded, forKey: key, cost: Int(decoded.size.width * decoded.size.height * 4))
            return decoded
        }) { result in done(try? result.get()) }
    }

    private func openPresentedImage(_ picture: PresentedPicture, from owner: UIViewController?) {
        guard !inspecting, !detached else { return }
        let presenter = owner ?? self
        inspecting = true
        updateActivity()
        model.call({ try $0.presentedOriginal(blob: picture.blob) }) { [weak self, weak presenter] result in
            guard let self else { return }
            inspecting = false
            updateActivity()
            guard let presenter, presenter.viewIfLoaded?.window != nil, presenter.presentedViewController == nil,
                  !detached else { return }
            switch result {
            case .failure(let error): presentError(error, from: presenter, title: "Image unavailable")
            case .success(let data):
                let content = ArtifactContent(kind: .image, name: picture.title, mimeType: picture.mime, text: nil, image: data)
                let viewer = UINavigationController(rootViewController: ArtifactViewController(content: content, shareable: true))
                viewer.modalPresentationStyle = .fullScreen
                presenter.present(viewer, animated: true)
            }
        }
    }

    private func togglePresentedReport(_ report: PresentedReport, key: String) {
        let previous = openReport
        if previous?.key == key, previous?.report.blob == report.blob {
            openReport = nil
            reloadItem(key)
            return
        }
        let token = UUID()
        openReport = OpenPresentedReport(key: key, token: token, report: report)
        if let previous, previous.key != key { reloadItem(previous.key) }
        reloadItem(key)
        model.call({ try $0.presentedReport(report: report) }) { [weak self] result in
            guard let self, openReport?.token == token else { return }
            openReport?.result = result
            reloadItem(key)
        }
    }

    private func readPresentedReport(_ key: String) {
        guard let report = openReport, report.key == key, case .success(let parts) = report.result else { return }
        let reader = PresentedReportViewController(title: report.report.title, parts: parts, access: presentedImages)
        let navigation = UINavigationController(rootViewController: reader)
        navigation.modalPresentationStyle = .fullScreen
        present(navigation, animated: true)
    }

    // MARK: attachments

    private static let maxAttachments = 4

    private func refreshStrip() {
        strip.set(attachments, onRemove: { [weak self] i in
            guard let self, self.attachments.indices.contains(i) else { return }
            self.attachments.remove(at: i)
            self.refreshStrip()
        }, onOpen: { [weak self] i in self?.previewAttachment(i) })
    }

    func add(images: [UIImage]) {
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let made = images.compactMap { Attachment.make($0) }
            DispatchQueue.main.async { [weak self] in
                guard let self else { return }
                if made.count < images.count {
                    presentError(
                        NSError(domain: "mu", code: 2, userInfo: [NSLocalizedDescriptionKey: "An image could not be read."]),
                        from: self, title: "Attachment failed")
                }
                guard self.attachments.count + made.count <= Self.maxAttachments else {
                    presentError(NSError(domain: "mu", code: 3, userInfo: [NSLocalizedDescriptionKey: "Attach up to four images at a time."]), from: self, title: "Too many images")
                    return
                }
                self.attachments += made
                self.refreshStrip()
            }
        }
    }

    private func openCamera() {
        switch AVCaptureDevice.authorizationStatus(for: .video) {
        case .denied, .restricted:
            let alert = UIAlertController(
                title: "Camera unavailable", message: "Allow camera access for mu in Settings.", preferredStyle: .alert)
            alert.addAction(UIAlertAction(title: "Cancel", style: .cancel))
            alert.addAction(UIAlertAction(title: "Settings", style: .default) { _ in
                if let url = URL(string: UIApplication.openSettingsURLString) { UIApplication.shared.open(url) }
            })
            present(alert, animated: true)
        default:
            let picker = UIImagePickerController()
            picker.sourceType = .camera
            picker.delegate = self
            present(picker, animated: true)
        }
    }

    private func openPhotos() {
        var config = PHPickerConfiguration()
        config.filter = .images
        config.selectionLimit = max(1, Self.maxAttachments - attachments.count)
        let picker = PHPickerViewController(configuration: config)
        picker.delegate = self
        present(picker, animated: true)
    }

    private func openFiles() {
        let picker = UIDocumentPickerViewController(forOpeningContentTypes: [.image], asCopy: true)
        picker.allowsMultipleSelection = true
        picker.delegate = self
        present(picker, animated: true)
    }

    func picker(_ picker: PHPickerViewController, didFinishPicking results: [PHPickerResult]) {
        picker.dismiss(animated: true)
        let providers = results.map(\.itemProvider).filter { $0.canLoadObject(ofClass: UIImage.self) }
        guard !providers.isEmpty else { return }
        let group = DispatchGroup()
        var loaded = [UIImage?](repeating: nil, count: providers.count)
        var failed = false
        for (i, p) in providers.enumerated() {
            group.enter()
            p.loadObject(ofClass: UIImage.self) { object, error in
                DispatchQueue.main.async {
                    if let image = object as? UIImage { loaded[i] = image } else { failed = true; _ = error }
                    group.leave()
                }
            }
        }
        group.notify(queue: .main) { [weak self] in
            guard let self else { return }
            if failed {
                presentError(
                    NSError(domain: "mu", code: 2, userInfo: [NSLocalizedDescriptionKey: "A photo could not be loaded."]),
                    from: self, title: "Attachment failed")
            }
            self.add(images: loaded.compactMap { $0 })
        }
    }

    func imagePickerController(
        _ picker: UIImagePickerController, didFinishPickingMediaWithInfo info: [UIImagePickerController.InfoKey: Any]
    ) {
        picker.dismiss(animated: true)
        if let image = info[.originalImage] as? UIImage { add(images: [image]) }
    }

    func imagePickerControllerDidCancel(_ picker: UIImagePickerController) {
        picker.dismiss(animated: true)
    }

    func documentPicker(_ controller: UIDocumentPickerViewController, didPickDocumentsAt urls: [URL]) {
        let images = urls.compactMap { url in (try? Data(contentsOf: url)).flatMap(UIImage.init(data:)) }
        if images.count < urls.count {
            presentError(
                NSError(domain: "mu", code: 2, userInfo: [NSLocalizedDescriptionKey: "A file is not a readable image."]),
                from: self, title: "Attachment failed")
        }
        add(images: images)
    }

    // MARK: requests and approvals

    func answer(allow: Bool) {
        guard !detached, !busy, let a = snap?.approval else { return }
        wake()
        if allow, a.secret != nil {
            guard let typed = secretField.text, !typed.isEmpty else {
                setStatusText("Enter the secret first")
                return
            }
            let secret = Data(typed.utf8)
            clearSecret()
            approvalBox.isHidden = true
            model.run({ try $0.approveWithSecret(id: a.id, secret: secret) }) { [weak self] error in
                if let self, let error {
                    if !self.detached, self.snap?.approval?.id == a.id { self.approvalBox.isHidden = false }
                    presentError(error, from: self, title: "Approval failed")
                }
            }
            return
        }
        approvalBox.isHidden = true
        model.run({ try $0.approve(id: a.id, allow: allow) }) { [weak self] error in
            if let self, let error {
                if !self.detached, self.snap?.approval?.id == a.id { self.approvalBox.isHidden = false }
                presentError(error, from: self, title: "Approval failed")
            }
        }
    }

    private func respond(_ answers: [ReplyChoice]) {
        guard !detached, !busy, let r = snap?.request, r.id == dock.requestID else { return }
        wake()
        dock.endEditing(true)
        dock.isHidden = true
        if let sheet = questionSheet { sheet.dismiss(animated: true) }
        updatePending()
        model.run({ try $0.respond(id: r.id, answers: answers) }) { [weak self] error in
            if let self, let error {
                if !self.detached, self.snap?.request?.id == r.id {
                    self.dock.isHidden = false
                    self.updatePending()
                }
                presentError(error, from: self, title: "Answer failed")
            }
        }
    }

    // MARK: hardware keyboard

    override var keyCommands: [UIKeyCommand]? {
        let routes: [(DeviceShortcut, Selector)] = [
            (.interrupt, #selector(keyInterrupt)),
            (.primary, #selector(keyPrimary)),
            (.deny, #selector(keyDeny)),
            (.review, #selector(keyReview)),
            (.clearQueue, #selector(keyClearQueue)),
            (.rename, #selector(keyRename)),
            (.focus, #selector(keyFocus)),
            (.find, #selector(keyFind)),
            (.select, #selector(keySelect)),
            (.nextMatch, #selector(keyNextMatch)),
            (.previousMatch, #selector(keyPrevMatch)),
            (.model, #selector(keyModel)),
            (.palette, #selector(keyPalette)),
            (.editor, #selector(keyEditor)),
            (.queue, #selector(keyQueue)),
            (.expand, #selector(keyExpand)),
            (.thinking, #selector(keyThinking)),
            (.depth, #selector(keyDepth)),
            (.showThinking, #selector(keyShowThinking)),
            (.retry, #selector(keyRetry)),
            (.earlier, #selector(keyEarlier)),
            (.previousPrompt, #selector(keyPrevPrompt)),
            (.nextPrompt, #selector(keyNextPrompt)),
            (.top, #selector(keyTop)),
            (.bottom, #selector(keyBottom)),
        ]
        return routes.compactMap { $0.0.command(action: $0.1) }
            + DeviceShortcut.chooseOptions.compactMap { $0.command(action: #selector(keyOption(_:))) }
            + DeviceShortcut.inspectOptions.compactMap { $0.command(action: #selector(keyInspect(_:))) }
    }

    @objc private func keyInterrupt() {
        if selecting {
            endSelecting()
        } else if !findBar.isHidden {
            closeFind()
        } else if suggestionList.isHidden == false {
            suggestionsDismissedFor = input.text
            updateSuggestions()
        } else {
            interrupt()
        }
    }

    @objc private func keyModel() { chooseModel() }
    @objc private func keyPalette() { chooseCommand() }
    @objc private func keyEditor() { openEditor() }
    @objc private func keyQueue() { showQueue() }
    @objc private func keyExpand() {
        guard !dock.isHidden, questionSheet == nil else { return }
        minimizedQuestion = nil
        presentQuestionIfNeeded()
    }
    @objc private func keyThinking() { cycleThinking() }
    @objc private func keyDepth() { cycleDepth() }
    @objc private func keyShowThinking() { toggleShowThinking() }
    @objc private func keyRetry() { retry() }
    @objc private func keyEarlier() { loadEarlier() }
    @objc private func keyPrevPrompt() { jumpPrompt(-1) }
    @objc private func keyNextPrompt() { jumpPrompt(1) }
    @objc private func keyTop() { scrollTop() }
    @objc private func keyBottom() { scrollBottom() }

    @objc private func keyInspect(_ command: UIKeyCommand) {
        guard requestVisible, let index = DeviceShortcut.optionIndex(for: command) else { return }
        dock.inspectOption(index)
    }
    @objc private func keyReview() { review() }
    @objc private func keyClearQueue() { clearQueue() }
    @objc private func keyRename() { promptRename() }
    @objc private func keyFocus() {
        if let sheet = questionSheet { sheet.dismiss(animated: true) }
        input.becomeFirstResponder()
    }
    @objc private func keyFind() { openFind() }
    @objc private func keySelect() { selecting ? endSelecting() : beginSelecting() }
    @objc private func keyNextMatch() { stepMatch(1) }
    @objc private func keyPrevMatch() { stepMatch(-1) }
    @objc private func touched() {
        pulse()
        onFocus?()
    }

    @objc private func keyPrimary() {
        if requestVisible { dock.submit() }
        else if !pending.isHidden && !approvalBox.isHidden { answer(allow: true) }
        else { submit() }
    }

    @objc private func keyDeny() {
        if !pending.isHidden && !approvalBox.isHidden { answer(allow: false) }
    }

    @objc private func keyOption(_ command: UIKeyCommand) {
        guard requestVisible, let index = DeviceShortcut.optionIndex(for: command) else { return }
        dock.selectOption(index)
    }

    // MARK: table

    func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int { items.count }

    func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        let _metric = ScrollMetrics.begin("cellForRowAt")
        defer { _metric.end() }
        let item = items[indexPath.row]
        let key = item.key
        let mark = highlight(forItem: item)
        let cell: UITableViewCell
        switch item.kind {
        case .group(let heading):
            let group = tableView.dequeueReusableCell(withIdentifier: GroupCell.reuse, for: indexPath) as! GroupCell
            group.configure(heading, open: item.open ?? false, indent: item.indent, clock: model.elapsedClock)
            group.onToggle = { [weak self] in self?.toggleFold(key) }
            group.onSelect = { [weak self] in self?.beginSelecting(preselect: key) }
            cell = group
        case .row where item.rows.first?.tool != nil:
            let row = item.rows[0]
            let run = row.tool!
            switch run.rich {
            case .presentation(let items, let notes):
                let presentation = tableView.dequeueReusableCell(withIdentifier: PresentationCell.reuse, for: indexPath) as! PresentationCell
                presentation.configure(items, notes: notes, timing: row.workTiming, page: presentationPages[key] ?? 0,
                    report: openReport?.key == key ? openReport : nil, viewport: table, access: presentedImages,
                    moved: { [weak self] page in self?.presentationPages[key] = page },
                    toggle: { [weak self] report in self?.togglePresentedReport(report, key: key) },
                    read: { [weak self] in self?.readPresentedReport(key) })
                cell = presentation
            case .chart(let chart):
                let plot = tableView.dequeueReusableCell(withIdentifier: PresentedChartCell.reuse, for: indexPath) as! PresentedChartCell
                plot.configure(chart, timing: row.workTiming)
                cell = plot
            case .diagram(let diagram):
                let diagramCell = tableView.dequeueReusableCell(withIdentifier: PresentedDiagramCell.reuse, for: indexPath) as! PresentedDiagramCell
                diagramCell.configure(diagram, timing: row.workTiming)
                cell = diagramCell
            case nil:
                let tool = tableView.dequeueReusableCell(withIdentifier: ToolCell.reuse, for: indexPath) as! ToolCell
                let current = mark?.current != nil
                let expanded = run.detail && (current || item.open == true)
                if expanded { loadResult(run, key: key) }
                tool.configure(run, timing: row.workTiming, clock: model.elapsedClock,
                               expanded: expanded, all: current || fullTools.contains(run.id),
                               find: mark, indent: item.indent)
                tool.onToggle = { [weak self] in self?.toggleFold(key) }
                tool.onShowAll = { [weak self] in
                    self?.fullTools.insert(run.id)
                    self?.reloadItem(key)
                }
                tool.onQuote = { [weak self] text in self?.quote(text) }
                tool.onCopy = { [weak self] text in self?.copy(text, note: "Copied") }
                tool.onSelect = { [weak self] in self?.beginSelecting(preselect: key) }
                tool.onTerminal = snap?.terminal?.tool == run.id ? { [weak self] in self?.terminalEntry.open() } : nil
                if let path = run.file.flatMap({ previewPath(file: $0, cwd: snap?.cwd ?? "") }) {
                    tool.filePreview = ((path as NSString).lastPathComponent, { [weak self] in
                        guard let self else { return }
                        FileDownloadFlow.present(from: self, path: path, model: self.model, action: .open)
                    })
                }
                if !run.output.isEmpty {
                    tool.onPreviewOutput = { [weak self] in
                        guard let self else { return }
                        FileDownloadFlow.preview(text: run.output, from: self)
                    }
                }
                if run.activity == "delegate", let job = run.job.flatMap(subagentJob(named:)) {
                    tool.onSubagentTranscript = { [weak self] in self?.openSubagentTranscript(job) }
                }
                cell = tool
            }
        default:
            let plain = tableView.dequeueReusableCell(withIdentifier: TranscriptCell.reuse, for: indexPath) as! TranscriptCell
            var row = item.rows.first ?? Row(role: "notice", text: "", tool: nil, images: [], startedMs: nil, durationMs: nil)
            var disclosure: Disclosure?
            var jobTitle: String?
            var jobCost: Double?
            switch item.kind {
            case .liveJobGroup(let title, let subagents):
                row.role = "job"
                disclosure = Disclosure(
                    title: title, open: item.open == true,
                    identifier: subagents ? "subagentsToggle" : "backgroundJobsToggle", compact: true)
            case .liveJob(let title, let cost, _):
                jobCost = cost
                if let open = item.open {
                    disclosure = Disclosure(title: title, open: open, identifier: "liveJobToggle", compact: true)
                } else if row.text != title {
                    jobTitle = title
                }
            case .thought:
                row = Row(role: "thinking", text: item.rows.map(\.text).joined(separator: "\n\n"), tool: nil, images: [],
                          startedMs: nil, durationMs: nil)
                if let open = item.open {
                    disclosure = Disclosure(title: "Thinking", open: open, identifier: "thoughtToggle")
                }
            default:
                break
            }
            plain.onTableScroll = { [weak self] index, x in self?.tableOffsets[key, default: [:]][index] = x }
            plain.onPullRequest = { [weak self] link in self?.openPullRequest(link) }
            plain.onFileReference = { [weak self, sourceCwd = row.sourceCwd] reference in
                self?.openFileReference(reference, sourceCwd: sourceCwd)
            }
            plain.configure(row, clock: model.elapsedClock, find: mark, disclosure: disclosure, indent: item.indent, jobTitle: jobTitle,
                            jobCost: jobCost, tableOffsets: tableOffsets[key] ?? [:])
            if case .liveJob(_, _, command: false) = item.kind, item.open == true,
               let job = liveJobs.first(where: { $0.isSubagent && liveJobKey(name: $0.name) == key }) {
                plain.onOpenTranscript = { [weak self] in self?.openSubagentTranscript(job) }
            }
            plain.configureImages(row.images, load: loadImage)
            plain.onToggle = { [weak self] in self?.toggleFold(key) }
            plain.onQuote = { [weak self] text in self?.quote(text) }
            plain.onSelect = { [weak self] in self?.beginSelecting(preselect: key) }
            cell = plain
        }
        cell.accessibilityIdentifier = "row-\(indexPath.row)"
        return cell
    }

    func tableView(_ tableView: UITableView, estimatedHeightForRowAt indexPath: IndexPath) -> CGFloat {
        guard items.indices.contains(indexPath.row) else { return 64 }
        let item = items[indexPath.row]
        if abs(tableView.bounds.width - rowHeightWidth) <= 0.5, let cached = rowHeights[item.key] {
            return cached
        }
        switch item.kind {
        case .group:
            return 40
        case .row where item.rows.first?.tool != nil:
            return item.open == true ? 180 : 44
        default:
            let chars = item.rows.first?.text.count ?? 0
            return min(600, max(48, CGFloat(chars) * 0.45 + 44))
        }
    }

    func tableView(_ tableView: UITableView, willDisplay cell: UITableViewCell, forRowAt indexPath: IndexPath) {
        if abs(tableView.bounds.width - rowHeightWidth) > 0.5 {
            rowHeights.removeAll()
            rowHeightWidth = tableView.bounds.width
        }
        if items.indices.contains(indexPath.row) {
            let key = items[indexPath.row].key
            displayedKeys[ObjectIdentifier(cell)] = key
            if cell.bounds.height > 1 { rowHeights[key] = cell.bounds.height }
        }
        if let presentation = cell as? PresentationCell {
            visiblePresentations.add(presentation)
            presentation.loadVisible()
        }
        if selecting, selected.contains(items[indexPath.row].key), !cell.isSelected {
            tableView.selectRow(at: indexPath, animated: false, scrollPosition: .none)
        }
    }

    func tableView(_ tableView: UITableView, didEndDisplaying cell: UITableViewCell, forRowAt indexPath: IndexPath) {
        if let presentation = cell as? PresentationCell {
            visiblePresentations.remove(presentation)
        }
        if let key = displayedKeys.removeValue(forKey: ObjectIdentifier(cell)),
           cell.bounds.height > 1, abs(tableView.bounds.width - rowHeightWidth) <= 0.5 {
            rowHeights[key] = cell.bounds.height
        }
    }

    func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) {
        guard selecting else { return }
        selected.insert(items[indexPath.row].key)
        selectionBar.update(count: selected.count)
    }

    func tableView(_ tableView: UITableView, didDeselectRowAt indexPath: IndexPath) {
        guard selecting else { return }
        selected.remove(items[indexPath.row].key)
        selectionBar.update(count: selected.count)
    }

    func tableView(_ tableView: UITableView, editingStyleForRowAt indexPath: IndexPath) -> UITableViewCell.EditingStyle { .none }

    // MARK: folds

    private func reloadItem(_ key: String) {
        rowHeights.removeValue(forKey: key)
        guard let i = outline.index[key] else { return }
        UIView.performWithoutAnimation { table.reloadRows(at: [IndexPath(row: i, section: 0)], with: .none) }
    }

    // MARK: find

    private func openFind() {
        guard !selecting else { return }
        findBar.show(true)
        updatePending()
        find(findBar.field.text ?? "")
    }

    private func closeFind() {
        findBar.show(false)
        updatePending()
        findBar.field.text = ""
        find("")
    }

    private func segments(_ row: Row) -> [String] {
        guard row.role == "assistant", row.tool == nil else { return row.segments }
        if renderedText.count > 2000 { renderedText.removeAll() }
        if let hit = renderedText[row.text] { return hit }
        let text = row.segments
        renderedText[row.text] = text
        return text
    }

    private func find(_ query: String) {
        findQuery = query.trimmingCharacters(in: .whitespacesAndNewlines)
        matchIndex = nil
        recomputeMatches()
        if !matches.isEmpty {
            // The first match at or after the top of the screen, so searching does not jump far.
            let top = table.indexPathsForVisibleRows?.map(\.row).min() ?? 0
            let start = matches.firstIndex { (outline.owner[$0.row] ?? 0) >= top } ?? 0
            reveal(start)
        } else {
            revealPath([])
            repaintVisible()
        }
    }

    private func recomputeMatches() {
        matches = []
        guard !findQuery.isEmpty else {
            findBar.update(current: nil, total: 0, query: "")
            return
        }
        for (i, row) in rows.enumerated() where outline.owner[i] != nil {
            var n = 0
            for text in segments(row) { n += FindMark.ranges(of: findQuery, in: text).count }
            matches.append(contentsOf: (0..<n).map { (i, $0) })
        }
        findBar.update(current: matchIndex, total: matches.count, query: findQuery)
    }

    /// Rows changed under an open search: the same match stays current when it still exists.
    private func refreshMatches() {
        guard !findQuery.isEmpty else { return }
        let was = matchIndex.flatMap { matches.indices.contains($0) ? matches[$0] : nil }
        recomputeMatches()
        matchIndex = was.flatMap { w in matches.firstIndex { $0.row == w.row && $0.occurrence == w.occurrence } }
        findBar.update(current: matchIndex, total: matches.count, query: findQuery)
    }

    private func stepMatch(_ step: Int) {
        guard !matches.isEmpty else { return }
        let next = matchIndex.map { ($0 + step + matches.count) % matches.count } ?? (step < 0 ? matches.count - 1 : 0)
        reveal(next)
    }

    /// Search reveals ancestors without changing the reader's own disclosures.
    private func revealPath(_ path: [String]) {
        guard matchPath != path else { return }
        matchPath = path
        refold()
    }

    private func reveal(_ index: Int) {
        followingCatchUp = false
        matchIndex = index
        let match = matches[index]
        revealPath(outline.chains[match.row] ?? [])
        // Keep measured heights above the hit: reloading the table resets them to estimates and
        // moves the matched line back offscreen when UIKit resolves the preceding rows.
        repaintVisible()
        guard let at = outline.owner[match.row] else { return }
        let path = IndexPath(row: at, section: 0)
        table.scrollToRow(at: path, at: .middle, animated: false)
        table.layoutIfNeeded()
        let query = findQuery
        DispatchQueue.main.async { [weak self] in
            guard let self, self.matchIndex == index, self.findQuery == query, !self.table.isDragging else { return }
            self.centerMatch(at: path)
        }
    }

    private func centerMatch(at path: IndexPath) {
        guard let cell = table.cellForRow(at: path),
              let rect = (cell as? TranscriptCell)?.currentMatchRect ?? (cell as? ToolCell)?.currentMatchRect,
              !rect.isEmpty else { return }
        let y = cell.convert(rect, to: table).midY - table.bounds.height / 2
        let bottom = table.contentSize.height + table.adjustedContentInset.bottom - table.bounds.height
        table.contentOffset.y = max(-table.adjustedContentInset.top, min(y, bottom))
    }

    private func repaintVisible() {
        findBar.update(current: matchIndex, total: matches.count, query: findQuery)
        guard let visible = table.indexPathsForVisibleRows else { return }
        UIView.performWithoutAnimation { table.reloadRows(at: visible, with: .none) }
    }

    private func highlight(forItem item: OutlineItem) -> FindHighlight? {
        guard !findQuery.isEmpty else { return nil }
        // An item that merges rows counts a match after the matches of the rows before it.
        let current = matchIndex.flatMap { index -> Int? in
            guard matches.indices.contains(index), item.own.contains(matches[index].row) else { return nil }
            let before = matches.filter { $0.row < matches[index].row && item.own.contains($0.row) }.count
            return before + matches[index].occurrence
        }
        return FindHighlight(query: findQuery, current: current)
    }

    // MARK: select, copy and quote across blocks

    private func beginSelecting(preselect: String? = nil) {
        guard !selecting, !rows.isEmpty else { return }
        selecting = true
        selected = preselect.map { [$0] } ?? []
        dismissKeyboard()
        if !findBar.isHidden { closeFind() }
        composerBar.isHidden = true
        updatePending()
        suggestionList.isHidden = true
        selectionBar.isHidden = false
        selectionBar.update(count: selected.count)
        table.allowsMultipleSelectionDuringEditing = true
        table.setEditing(true, animated: false)
        if let preselect, let at = outline.index[preselect] {
            table.selectRow(at: IndexPath(row: at, section: 0), animated: false, scrollPosition: .none)
        }
    }

    private func endSelecting() {
        guard selecting else { return }
        selecting = false
        selected = []
        table.setEditing(false, animated: false)
        refold()
        selectionBar.isHidden = true
        composerBar.isHidden = false
        updateConversationControls()
        updatePending()
    }

    private func selectAllRows() {
        guard selecting else { return }
        selected = Set(items.map(\.key))
        for i in items.indices { table.selectRow(at: IndexPath(row: i, section: 0), animated: false, scrollPosition: .none) }
        selectionBar.update(count: selected.count)
    }

    private func selectedTexts(limitTool: Bool) -> [String] {
        items.filter { selected.contains($0.key) }.map { item in
            if case .group(let heading) = item.kind { return heading.summary }
            switch item.kind {
            case .liveJobGroup(let title, _), .liveJob(let title, _, _): return title
            default: break
            }
            let text = item.rows.map(\.plainText).joined(separator: "\n\n")
            guard limitTool, item.rows.first?.tool != nil else { return text }
            let lines = text.components(separatedBy: "\n")
            return lines.count > 40 ? (lines.prefix(40) + ["… \(lines.count - 40) more lines"]).joined(separator: "\n") : text
        }
    }

    private func copySelected() {
        let texts = selectedTexts(limitTool: false)
        guard !texts.isEmpty else { return }
        copy(texts.joined(separator: "\n\n"), note: texts.count == 1 ? "Copied 1 message" : "Copied \(texts.count) messages")
        endSelecting()
    }

    private func quoteSelected() {
        let texts = selectedTexts(limitTool: true)
        guard !texts.isEmpty else { return }
        endSelecting()
        quote(blocks: texts)
    }

    private func copy(_ text: String, note: String) {
        UIPasteboard.general.string = text
        showNote(note)
    }

    private func showNote(_ note: String) {
        toast.text = "  \(note)  "
        toast.isHidden = false
        UIAccessibility.post(notification: .announcement, argument: note)
        toastWork?.cancel()
        let work = DispatchWorkItem { [weak self] in self?.toast.isHidden = true }
        toastWork = work
        DispatchQueue.main.asyncAfter(deadline: .now() + 2, execute: work)
    }

    // MARK: smoke (DEBUG)

    #if DEBUG
    private func stepSmoke(_ s: Snapshot) {
        let hasText: (String) -> Bool = { t in s.rows.contains { $0.text.contains(t) } }
        switch smokeStage {
        case 0 where s.ready && s.control:
            smokeStage = -1
            input.text = "hello from smoke test"
            backgrounded()
            guard suspended else { SmokeConfig.fail("background suspend"); return }
            foregrounded()
        case -1 where s.ready && s.control:
            guard input.text == "hello from smoke test" else { SmokeConfig.fail("lost draft"); return }
            smokeStage = 1
            let image = UIGraphicsImageRenderer(size: CGSize(width: 32, height: 32)).image { context in
                UIColor.themeBlue.setFill()
                context.fill(CGRect(x: 0, y: 0, width: 32, height: 32))
            }
            guard let item = Attachment.make(image) else { SmokeConfig.fail("JPEG conversion"); return }
            attachments = [item]
            submit()
        case 1 where hasText("Hello from SSH") && s.approval?.id == 42:
            smokeStage = 2
            answer(allow: true)
        case 2 where hasText("Approved via SSH") && s.approval == nil && s.request?.id == 43:
            smokeStage = 3
            dock.selectOption(0)
            dock.submit()
        case 3 where hasText("Updated README.md") && s.request == nil:
            view.layoutIfNeeded()
            if ProcessInfo.processInfo.arguments.contains("-MuReview") { smokeStage = 100; review(); return }
            smokeStage = 4
            if s.earlier == nil { SmokeConfig.fail("the older history was not offered"); return }
            if s.model != "Sonnet" || s.thinking != "medium" { SmokeConfig.fail("agent status not shown"); return }
            loadEarlier()
        case 4 where hasText("Earlier smoke answer") && s.earlier != nil:
            smokeStage = 5
            if loadingEarlier { afterEarlier = { [self] in loadEarlier() } } else { loadEarlier() }
        case 5 where hasText("Oldest smoke answer") && s.earlier == nil:
            smokeStage = 6
            let order = s.rows.prefix(4).map(\.text)
            guard order == ["Oldest smoke question", "Oldest smoke answer", "Earlier smoke question", "Earlier smoke answer"]
            else { SmokeConfig.fail("older pages out of order: \(order)"); return }
            guard table.tableHeaderView == nil else { SmokeConfig.fail("Earlier still offered"); return }
            let nav = [
                Self.promptTarget(rows: s.rows, top: 0, step: 1), Self.promptTarget(rows: s.rows, top: 0, step: -1),
                Self.promptTarget(rows: s.rows, top: 3, step: -1),
            ]
            guard nav[0] == 2, nav[1] == nil, nav[2] == 2 else { SmokeConfig.fail("prompt navigation \(nav)"); return }
            // The host's own list must have arrived, so the menu is what the agent offers and not the fallback.
            guard !suggestionsLoaded else { SmokeConfig.fail("command list read before anything asked for it"); return }
            loadSuggestions { [self] in smokeSlash() }
        case 6 where s.thinking == "low":
            smokeStage = 7
            guard input.text?.isEmpty == true else { SmokeConfig.fail("slash command left in the composer"); return }
            model.call({ try $0.runSlash(line: "/theme", cwd: "") }) { [weak self] result in
                guard case .failure(let error) = result, "\(error)".contains("Not available") else {
                    SmokeConfig.fail("/theme should be refused: \(result)")
                    return
                }
                self?.input.text = "/model local/tiny"
                self?.submit()
            }
        case 7 where s.model == "Tiny" && s.canRetry:
            smokeStage = 8
            guard s.rows.contains(where: { $0.role == "error" }), !retryButton.isHidden, retryButton.isEnabled else {
                SmokeConfig.fail("retry not offered after the failed turn")
                return
            }
            retry()
        case 8 where hasText("Retried OK") && !s.canRetry && s.request?.id == 44:
            let surface = questionSheet?.view ?? view
            guard let remote = surface?.findButton("artifact-0-3") else { return }
            smokeStage = 9
            guard !remote.isEnabled else {
                SmokeConfig.fail("the agent-side file should be unavailable here")
                return
            }
            if ProcessInfo.processInfo.arguments.contains("-MuDock") {
                surface?.layoutIfNeeded()
                SmokeConfig.ok("question lists its artifacts")
                return
            }
            let host: UIViewController = questionSheet ?? self
            // Each artifact is opened by its own deliberate request and proven once it is on screen.
            inspectArtifact(0, 0) { [self] error in
                guard error == nil, shownArtifact()?.content.image != nil else {
                    SmokeConfig.fail("image artifact not shown: \(error.map { "\($0)" } ?? "no viewer")")
                    return
                }
                if ProcessInfo.processInfo.arguments.contains("-MuArtifact") {
                    SmokeConfig.ok("artifact viewer shows the image")
                    return
                }
                host.dismiss(animated: false) { [self] in
                    inspectArtifact(0, 1) { [self] error in
                        guard error == nil, shownArtifact()?.content.text?.contains("Smoke notes") == true else {
                            SmokeConfig.fail("document artifact not shown: \(error.map { "\($0)" } ?? "no viewer")")
                            return
                        }
                        host.dismiss(animated: false) { [self] in
                            inspectArtifact(0, 2) { [self] error in
                                let link = (host.presentedViewController as? UIAlertController)?.message ?? ""
                                guard error == nil, link.contains("https://example.com/mu-smoke") else {
                                    SmokeConfig.fail("link not confirmed first: \(error.map { "\($0)" } ?? link)")
                                    return
                                }
                                host.dismiss(animated: false) { [self] in
                                    dock.selectOption(0)
                                    dock.submit()
                                }
                            }
                        }
                    }
                }
            }
        case 9 where hasText("Artifacts reviewed") && s.request == nil:
            smokeStage = 10
            SmokeConfig.ok("rows=\(s.rows.count) status=\(s.status)")
        default:
            break
        }
    }

    private func smokeSlash() {
        input.text = "/th"
        updateSuggestions()
        let shown = shownSuggestions.map { "\($0.name):\($0.available)" }
        guard shown.starts(with: ["thinking:true", "theme:false"]),
              shownSuggestions.first?.desc == "Set the smoke agent's thinking level", !suggestionList.isHidden else {
            SmokeConfig.fail("suggestions \(shown)")
            return
        }
        if ProcessInfo.processInfo.arguments.contains("-MuSlash") {
            view.layoutIfNeeded()
            scrollTop()
            SmokeConfig.ok("slash suggestions \(shown)")
            return
        }
        input.text = "/thinking low"
        updateSuggestions()
        submit()
    }

    var smokeRows: [Row] { rows }
    var smokeSnapshot: Snapshot? { snap }
    var smokeSecretIsMasked: Bool { secretField.isSecureTextEntry && !secretField.isHidden }
    var smokeSecretText: String { secretField.text ?? "" }
    private(set) var smokeKeyboardShown = false
    func smokeFocusSecret() {
        observers.append(NotificationCenter.default.addObserver(
            forName: UIResponder.keyboardDidShowNotification, object: nil, queue: .main
        ) { [weak self] _ in self?.smokeKeyboardShown = true })
        secretField.becomeFirstResponder()
    }
    func smokeRevealSecret() -> Bool {
        view.layoutIfNeeded()
        let note = secretNote.convert(secretNote.bounds, to: approvalScroll)
        approvalScroll.scrollRectToVisible(note, animated: false)
        let field = secretField.convert(secretField.bounds, to: view)
        let point = CGPoint(x: field.midX, y: field.midY)
        let noteSize = secretNote.sizeThatFits(CGSize(width: secretNote.bounds.width, height: .greatestFiniteMagnitude))
        return field.height >= secretField.intrinsicContentSize.height - 1
            && secretNote.bounds.height >= noteSize.height - 1
            && approvalScroll.bounds.height > 0 && approvalScroll.bounds.maxY >= note.maxY - 1
            && field.maxY <= view.keyboardLayoutGuide.layoutFrame.minY
            && view.hitTest(point, with: nil)?.isDescendant(of: secretField) == true
    }

    func smokeEnterSecret(_ text: String) { secretField.text = text }
    func smokeAllow() { answer(allow: true) }
    func smokeBackground() { backgrounded() }
    func smokeForeground() { foregrounded() }
    var smokeInput: String { input.text ?? "" }
    var smokeControlling: Bool { controlling }
    var smokeStatusText: String { statusLabel.text ?? "" }
    var smokeActivityName: String { activitySpinner.accessibilityLabel ?? "" }
    var smokeActivityVisible: Bool { activitySpinner.isAnimating && !activitySpinner.isHidden && activitySpinner.window != nil }

    func smokeCompose(_ text: String) {
        input.text = text
        textViewDidChange(input)
    }

    func smokeSubmit() { submit() }
    func smokeDetach() { detach() }
    func smokeComposerMenu() -> [UIMenuElement] { composerMenu() }
    func smokeCycleDepth() { cycleDepth() }
    func smokeToggleShowThinking() { toggleShowThinking() }
    func smokeOpenFind() { openFind() }
    func smokeBeginSelecting() { beginSelecting() }
    func smokeScrollTop() { scrollTop() }
    func smokeScrollBottom() { scrollBottom() }
    func smokeSimulateScrollTowardsTop(to y: CGFloat) {
        scrollViewWillBeginDragging(table)
        table.contentOffset = CGPoint(x: 0, y: y)
        maybePreloadEarlier()
    }

    func smokeAttachImage() {
        guard var next = snap, let data = UIImage(systemName: "iphone")?.pngData() else { return }
        next.jobDetails = []
        next.rows = (1...30).map { i in
            Row(role: "assistant", text: "Reviewing screenshot \(i).", tool: nil, images: [], startedMs: nil, durationMs: nil)
        } + [
            Row(role: "user", text: "What’s in this image?", tool: nil, images: [TranscriptImage(blob: "", data: data)],
                startedMs: nil, durationMs: nil),
            Row(role: "assistant", text: "I’ll take a look.", tool: nil, images: [], startedMs: nil, durationMs: nil)
        ]
        apply(next)
        table.scrollToRow(at: IndexPath(row: items.count - 1, section: 0), at: .bottom, animated: false)
        table.layoutIfNeeded()
        if abs(distanceFromLatest) > 1 { SmokeConfig.fail("not at end before image load: \(distanceFromLatest)") }
    }

    func smokeImageRefresh() -> Bool? {
        guard var next = snap, let image = table.findButton("transcriptImage"),
              image.accessibilityLabel == "View attached image" else { return nil }
        guard readingAnchor()?.following == true else {
            SmokeConfig.fail("image load lost latest: gap \(distanceFromLatest)")
            return nil
        }
        next.rows.append(Row(role: "assistant", text: "It shows a phone.", tool: nil, images: [], startedMs: nil, durationMs: nil))
        next.running = true
        next.status = "working"
        next.compacting = true
        apply(next)
        view.layoutIfNeeded()
        guard abs(distanceFromLatest) <= 1 else {
            SmokeConfig.fail("stream after image load: gap \(distanceFromLatest)")
            return nil
        }
        guard smokeActivityVisible, smokeStatusText == "Compacting context", activitySpinner.accessibilityLabel == smokeStatusText else {
            SmokeConfig.fail("missing compaction progress")
            return nil
        }
        return table.findButton("transcriptImage") === image && image.configuration?.showsActivityIndicator == false
    }

    private func smokeStream(_ original: Snapshot) -> String? {
        var next = original
        next.jobDetails = []
        next.rows = (0..<100).map { i in
            Row(role: "assistant", text: "**Step \(i)**: checking the build logs for the current release.", tool: nil, images: [],
                startedMs: nil, durationMs: nil)
        }
        let last = next.rows.count - 1
        let prompt = "Just close it"
        next.rows[last - 1].role = "user"
        next.rows[last - 1].text = prompt
        next.rows[last].text = "| Build | Result |\n| --- | --- |\n| iOS | OK |\n\nChecking"
        apply(next)
        table.scrollToRow(at: IndexPath(row: 30, section: 0), at: .top, animated: false)
        table.layoutIfNeeded()
        let offset = table.contentOffset
        let before = table.reconfigured
        for chunk in [" the **release** build logs.", " More output."] {
            next.rows[last].text += chunk
            apply(next, change: .between(rows, next.rows))
        }
        guard table.reconfigured == before else { return "reconfigured offscreen reply" }
        guard table.contentOffset == offset else { return "stream moved reader from \(offset) to \(table.contentOffset)" }
        let path = IndexPath(row: items.count - 1, section: 0)
        table.scrollToRow(at: path, at: .bottom, animated: false)
        table.layoutIfNeeded()
        func shows(_ view: UIView, _ suffix: String) -> Bool {
            if let text = view as? UITextView { return text.text.hasSuffix(suffix) }
            return view.subviews.contains { shows($0, suffix) }
        }
        guard let cell = table.cellForRow(at: path), shows(cell, " More output.") else { return "stale stream" }
        guard let reply = cell as? TranscriptCell, let input = reply.smokeSelection else { return "missing table selection" }
        input.selectedTextRange = input.textRange(from: input.beginningOfDocument, to: input.endOfDocument)
        next.rows[last].text += " Done."
        apply(next, change: .between(rows, next.rows))
        table.layoutIfNeeded()
        guard shows(cell, " Done.") else { return "visible stream stopped updating" }
        guard let updated = reply.smokeSelection, let range = updated.selectedTextRange,
              updated.text(in: range) == "Build\tResult\niOS\tOK\nChecking the release build logs. More output." else {
            return "stream changed selected reply text"
        }
        updated.selectedTextRange = nil
        guard let sent = table.cellForRow(at: IndexPath(row: last - 1, section: 0)),
              let body = sent.smokeFind("sentPrompt") as? UITextView, body.text == prompt,
              body.bounds.width >= (prompt as NSString).size(withAttributes: [.font: MobileStyle.body]).width else {
            return "collapsed prompt after scrolling back to the streaming reply"
        }
        table.scrollToRow(at: IndexPath(row: 30, section: 0), at: .top, animated: false)
        table.layoutIfNeeded()
        guard let previous = table.cellForRow(at: IndexPath(row: 30, section: 0)),
              shows(previous, "Step 30: checking the build logs for the current release.") else { return "stale Markdown on return" }
        table.scrollToRow(at: path, at: .bottom, animated: false)
        table.layoutIfNeeded()
        for line in 1...40 {
            next.rows[last].text += "\n\n**Check \(line)**: reviewing the latest release build logs and running the integration tests."
            apply(next, change: .between(rows, next.rows))
            table.layoutIfNeeded()
            guard abs(distanceFromLatest) <= 1 else { return "stream line \(line): gap \(distanceFromLatest)" }
        }
        let width = table.bounds.width
        table.bounds.size.width = min(320, width - 40)
        table.layoutIfNeeded()
        guard readingAnchor()?.following == true else { return "lost end on resize: gap \(distanceFromLatest)" }
        table.bounds.size.width = width
        table.layoutIfNeeded()
        next.status = "idle"
        next.request = nil
        next.earlier = "older"
        apply(next)
        view.layoutIfNeeded()
        let end = table.rectForRow(at: path).maxY - table.contentOffset.y
        var replay = next
        replay.ready = false
        replay.control = false
        replay.status = "catching up"
        replay.earlier = nil
        apply(replay)
        view.layoutIfNeeded()
        let shift = table.rectForRow(at: path).maxY - table.contentOffset.y - end
        guard smokeActivityName == "Catching up", smokeActivityVisible else { return "missing catch-up activity" }
        // Self-sizing can revise the offset before the next poll, without a drag.
        table.contentOffset.y -= 90
        replay.ready = true
        replay.control = true
        replay.status = "idle"
        replay.rows = Array(next.rows.suffix(10))
        replay.earlier = "recent"
        // Hold the page request until the next snapshot.
        loadingEarlier = true
        apply(replay)
        view.layoutIfNeeded()
        loadingEarlier = false
        guard rows == next.rows, abs(shift) <= 1, abs(distanceFromLatest) <= 1 else {
            return "catch-up: kept \(rows.count)/\(next.rows.count), shifted \(shift), gap \(distanceFromLatest)"
        }
        next.rows[last].text += "\n\nFinished checking the release."
        apply(next)
        view.layoutIfNeeded()
        guard rows == next.rows, abs(distanceFromLatest) <= 1 else { return "restored history gap \(distanceFromLatest)" }
        // The entire disconnect can pass between polls. A reader who scrolls away must stay there.
        replay.connectionGeneration += 1
        loadingEarlier = true
        apply(replay)
        loadingEarlier = false
        guard rows == next.rows else { return "fast reconnect dropped history" }
        scrollViewWillBeginDragging(table)
        table.scrollToRow(at: IndexPath(row: 30, section: 0), at: .top, animated: false)
        table.layoutIfNeeded()
        let readingOffset = table.contentOffset.y
        next.connectionGeneration = replay.connectionGeneration
        apply(next)
        view.layoutIfNeeded()
        guard abs(table.contentOffset.y - readingOffset) <= 1 else { return "catch-up moved the reader" }
        table.scrollToRow(at: path, at: .bottom, animated: false)
        table.layoutIfNeeded()
        apply(original)
        return nil
    }

    func smokeRefresh() -> String? {
        if let issue = Markdown.smokeIncrementalFailure() ?? PollBackoff.smokeFailure() { return issue }
        guard var next = snap, let call = next.rows.firstIndex(where: { $0.tool != nil }) else { return "no tool call" }
        let cell = TranscriptCell(style: .default, reuseIdentifier: TranscriptCell.reuse)
        if let issue = cell.smokeJobReuse(in: view, clock: model.elapsedClock) { return issue }
        if let issue = smokeStream(next) { return issue }
        next.rows[call].tool?.job = "bg_1"
        next.rows[call].tool?.liveJob = "Queued"
        next.jobDetails = (1...3).map { n in
            JobDetail(
                name: "bg_\(n)", kind: "bash", isSubagent: false, state: n == 1 ? "queued" : "running", task: "make \(n)",
                output: "", note: "", model: "",
                ports: [], tools: 0, started: Int64(n), startedMs: nil, durationMs: nil, cost: nil, tail: ["step 1"], result: "")
        }
        func cells() -> [String: UITableViewCell] {
            table.layoutIfNeeded()
            var shown: [String: UITableViewCell] = [:]
            for path in table.indexPathsForVisibleRows ?? [] { shown[items[path.row].key] = table.cellForRow(at: path) }
            return shown
        }
        func update(_ what: String, _ change: () -> Void) -> String? {
            let before = cells()
            change()
            apply(next, change: .between(rows, next.rows))
            let after = cells()
            let kept = before.keys.filter { after[$0] != nil }
            guard kept.contains(where: { $0 == Outline.backgroundJobsKey || $0 == Outline.subagentsKey || $0.hasPrefix("live:") }) else {
                return "\(what): no job card stayed on screen"
            }
            let replaced = kept.filter { before[$0] !== after[$0] }.sorted()
            return replaced.isEmpty ? nil : "\(what) replaced cells: \(replaced.joined(separator: ", "))"
        }
        apply(next)
        let summary = Outline.backgroundJobsKey
        let first = liveJobKey(name: "bg_1")
        let second = liveJobKey(name: "bg_2")
        guard let at = outline.index[summary], items[at].kind == .liveJobGroup("Background jobs · 2 running · 1 queued", subagents: false),
              items[at].open == false, outline.index[first] == nil else { return "Missing collapsed queued summary" }
        let before = table.reconfigured
        next.jobDetails[1].tail.append("step 2")
        apply(next, change: .between(rows, next.rows))
        guard table.reconfigured == before else { return "Hidden job output reconfigured the transcript" }
        toggleFold(summary)
        toggleFold(first)
        let issue = update("job output") {
            next.jobDetails[0].state = "running"
            next.jobDetails[0].started += 5
            next.jobDetails[0].tail.append("step 2")
        } ?? update("a new message") {
            next.rows.append(Row(role: "assistant", text: "Still building.", tool: nil, images: [], startedMs: nil, durationMs: nil))
        }
        if let issue { return issue }
        guard let group = outline.index[summary], items[group].kind == .liveJobGroup("Background jobs · 3 running", subagents: false),
              let opened = outline.index[first], items[opened].rows.first?.text.hasSuffix("step 2") == true,
              items[opened].open == true, let closed = outline.index[second], items[closed].open == false else {
            return "Job streaming changed the reader's folds"
        }
        next.jobDetails = [next.jobDetails[1]]
        apply(next, change: .between(rows, next.rows))
        guard outline.index[summary] == nil, let solo = outline.index[second],
              items[solo].indent == 0, items[solo].open == false else {
            return "Single background job kept the group wrapper"
        }
        toggleFold(second)
        guard let soloOpen = outline.index[second], items[soloOpen].open == true,
              items[soloOpen].rows.first?.text.contains("$ make 2") == true else {
            return "Single background job did not open directly"
        }
        next.jobDetails = [
            JobDetail(
                name: "Runner", kind: "task", isSubagent: true, state: "running", task: "Run tests",
                output: "bash cargo test", note: "", model: "sonnet",
                ports: [], tools: 10, started: 10, startedMs: nil, durationMs: nil, cost: 0.07, tail: [], result: ""),
            JobDetail(
                name: "Medical", kind: "task", isSubagent: true, state: "queued", task: "Check medical flow",
                output: "", note: "", model: "",
                ports: [], tools: 0, started: 11, startedMs: nil, durationMs: nil, cost: nil, tail: [], result: ""),
        ]
        apply(next, change: .between(rows, next.rows))
        let subagents = Outline.subagentsKey
        let runner = liveJobKey(name: "Runner")
        let medical = liveJobKey(name: "Medical")
        guard let subAt = outline.index[subagents],
              items[subAt].kind == .liveJobGroup("Subagents · 1 running · 1 queued", subagents: true),
              items[subAt].open == false, outline.index[runner] == nil else {
            return "Missing collapsed subagents summary"
        }
        toggleFold(subagents)
        guard let runnerAt = outline.index[runner], items[runnerAt].open == false, items[runnerAt].indent == 1,
              items[runnerAt].rows.first?.text.isEmpty == true,
              let medicalAt = outline.index[medical], items[medicalAt].open == false else {
            return "Subagents did not expand into compact rows"
        }
        toggleFold(runner)
        guard let runnerOpen = outline.index[runner], items[runnerOpen].open == true,
              items[runnerOpen].rows.first?.text.contains("sonnet") == true,
              items[runnerOpen].rows.first?.text.contains("bash cargo test") == true else {
            return "Subagent row did not expand its model and activity"
        }
        let twoSubagents = next.jobDetails
        next.jobDetails = [twoSubagents[0]]
        apply(next, change: .between(rows, next.rows))
        guard outline.index[subagents] == nil, let soloSub = outline.index[runner],
              items[soloSub].indent == 0, items[soloSub].open == true else {
            return "Single subagent kept group wrapper or lost its fold"
        }
        next.jobDetails = []
        apply(next, change: .between(rows, next.rows))
        next.jobDetails = twoSubagents
        apply(next, change: .between(rows, next.rows))
        guard let resetAt = outline.index[subagents], items[resetAt].open == false, outline.index[runner] == nil else {
            return "New subagent group reused stale open fold"
        }
        let workRows = [
            Row(role: "tool", text: "", tool: ToolRun(
                id: "w1", name: "read", title: "a.swift", input: "", detail: false, output: "ok", status: .done,
                label: "Read", facts: "", activity: "read", job: nil, liveJob: nil, liveJobStartedMs: nil,
                warning: false, barrier: false, rich: nil, file: nil, deferred: nil, loadedToken: nil),
                images: [], startedMs: nil, durationMs: 100),
            Row(role: "tool", text: "", tool: ToolRun(
                id: "w2", name: "edit", title: "a.swift", input: "", detail: false, output: "ok", status: .done,
                label: "Edit", facts: "", activity: "edit", job: nil, liveJob: nil, liveJobStartedMs: nil,
                warning: false, barrier: false, rich: nil, file: nil, deferred: nil, loadedToken: nil),
                images: [], startedMs: nil, durationMs: 100),
            Row(role: "thinking", text: "Checking", tool: nil, images: [], startedMs: 500, durationMs: nil),
            Row(role: "thinking", text: "Checking next step", tool: nil, images: [], startedMs: 1000, durationMs: nil),
        ]
        let activeOutline = OutlineBuilder.build(
            rows: workRows, depth: .compact, showThinking: false, folds: [:], activeActivity: "Thinking")
        guard case .group(let activeHeading) = activeOutline.items.last?.kind,
              activeHeading.running, activeHeading.facts == "Thinking" else {
            return "Trailing folded work group did not show Thinking while busy"
        }
        guard activeHeading.timing == WorkTiming(started: 1000, duration: nil) else {
            return "Trailing folded work group did not time the thinking in progress"
        }
        let compacting = OutlineBuilder.build(
            rows: workRows, depth: .compact, showThinking: false, folds: [:], activeActivity: "Compacting")
        guard case .group(let compactingHeading) = compacting.items.last?.kind, compactingHeading.timing == nil else {
            return "Compacting was timed as thinking"
        }
        let idleOutline = OutlineBuilder.build(
            rows: workRows, depth: .compact, showThinking: false, folds: [:], activeActivity: nil)
        guard case .group(let idleHeading) = idleOutline.items.last?.kind,
              !idleHeading.running, idleHeading.facts.isEmpty else {
            return "Trailing folded work group kept Thinking after turn ended"
        }
        return nil
    }

    private func shownArtifact() -> ArtifactViewController? {
        let presented = questionSheet?.presentedViewController ?? presentedViewController
        return (presented as? UINavigationController)?.topViewController as? ArtifactViewController
    }

    #endif
}
