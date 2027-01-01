import UIKit

struct PresentedImageAccess {
    var thumbnail: (String, @escaping (UIImage?) -> Void) -> Void
    var open: (PresentedPicture, UIViewController?) -> Void

    /// For markdown with no stored figures.
    static let none = PresentedImageAccess(thumbnail: { _, done in done(nil) }, open: { _, _ in })
}

/// A scrolling reader for a report body at the readable width, filling `view`'s safe area.
func layoutReportReader(_ body: UIView, in scroll: UIScrollView, of view: UIView) {
    scroll.translatesAutoresizingMaskIntoConstraints = false
    scroll.alwaysBounceVertical = true
    view.addSubview(scroll)
    body.translatesAutoresizingMaskIntoConstraints = false
    scroll.addSubview(body)
    let fill = body.widthAnchor.constraint(equalTo: scroll.frameLayoutGuide.widthAnchor, constant: -32)
    fill.priority = UILayoutPriority(999)
    NSLayoutConstraint.activate([
        scroll.leadingAnchor.constraint(equalTo: view.safeAreaLayoutGuide.leadingAnchor),
        scroll.trailingAnchor.constraint(equalTo: view.safeAreaLayoutGuide.trailingAnchor),
        scroll.topAnchor.constraint(equalTo: view.safeAreaLayoutGuide.topAnchor),
        scroll.bottomAnchor.constraint(equalTo: view.safeAreaLayoutGuide.bottomAnchor),
        scroll.contentLayoutGuide.widthAnchor.constraint(equalTo: scroll.frameLayoutGuide.widthAnchor),
        body.topAnchor.constraint(equalTo: scroll.contentLayoutGuide.topAnchor, constant: 16),
        body.bottomAnchor.constraint(equalTo: scroll.contentLayoutGuide.bottomAnchor, constant: -16),
        body.centerXAnchor.constraint(equalTo: scroll.contentLayoutGuide.centerXAnchor),
        body.widthAnchor.constraint(lessThanOrEqualTo: scroll.frameLayoutGuide.widthAnchor, constant: -32),
        body.widthAnchor.constraint(lessThanOrEqualToConstant: TranscriptLayout.maxWidth),
        fill,
    ])
}

private func presentationLabel(_ text: String, style: UIFont.TextStyle, color: UIColor = .themeLabel) -> UILabel {
    let label = UILabel.themed()
    label.font = .preferredFont(forTextStyle: style)
    label.adjustsFontForContentSizeCategory = true
    label.textColor = color
    label.text = text
    label.numberOfLines = 0
    return label
}

private func presentationButton(_ title: String, icon: String, id: String, action: @escaping () -> Void) -> UIButton {
    var config = UIButton.Configuration.tinted()
    config.title = title
    config.image = UIImage(systemName: icon)
    config.imagePadding = 7
    let button = UIButton(configuration: config, primaryAction: UIAction { _ in action() })
    button.accessibilityIdentifier = id
    button.heightAnchor.constraint(greaterThanOrEqualToConstant: 44).isActive = true
    return button
}

/// Keeps prose and controls at the readable width, centred, inside a full-width stack.
private final class ReadableColumn: UIView {
    init(_ child: UIView) {
        super.init(frame: .zero)
        child.translatesAutoresizingMaskIntoConstraints = false
        addSubview(child)
        let fill = child.widthAnchor.constraint(equalTo: widthAnchor)
        fill.priority = UILayoutPriority(999)
        NSLayoutConstraint.activate([
            child.topAnchor.constraint(equalTo: topAnchor),
            child.bottomAnchor.constraint(equalTo: bottomAnchor),
            child.centerXAnchor.constraint(equalTo: centerXAnchor),
            child.leadingAnchor.constraint(greaterThanOrEqualTo: leadingAnchor),
            child.widthAnchor.constraint(lessThanOrEqualToConstant: TranscriptLayout.maxWidth),
            fill,
        ])
    }

    required init?(coder: NSCoder) { fatalError() }
}

private final class PresentedImageButton: UIButton {
    private let image = UIImageView()
    private let picture: PresentedPicture
    private let access: PresentedImageAccess
    private var requested = false

    init(_ picture: PresentedPicture, access: PresentedImageAccess, owner: UIViewController? = nil) {
        self.picture = picture
        self.access = access
        super.init(frame: .zero)
        var config = UIButton.Configuration.plain()
        config.image = UIImage(systemName: "photo")
        configuration = config
        backgroundColor = .themeFill
        clipsToBounds = true
        layer.cornerRadius = 9
        accessibilityIdentifier = "presentedImage"
        accessibilityLabel = picture.title
        accessibilityHint = "Opens the original image"
        image.isUserInteractionEnabled = false
        image.contentMode = .scaleAspectFit
        image.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        addSubview(image)
        image.frame = bounds
        addAction(UIAction { [weak owner] _ in access.open(picture, owner) }, for: .touchUpInside)
    }

    required init?(coder: NSCoder) { fatalError() }

    func load(in viewport: UIScrollView, clippedBy gallery: UIScrollView? = nil) {
        guard !requested, let blob = picture.thumbnail?.blob, window != nil,
              !bounds.isEmpty, convert(bounds, to: viewport).intersects(viewport.bounds.inset(by: viewport.adjustedContentInset)),
              gallery.map({ convert(bounds, to: $0).intersects($0.bounds) }) ?? true else { return }
        requested = true
        configuration?.showsActivityIndicator = true
        access.thumbnail(blob) { [weak self] preview in
            guard let self else { return }
            configuration?.showsActivityIndicator = false
            if let preview {
                configuration?.image = nil
                image.image = preview
                accessibilityValue = "Thumbnail loaded"
            } else {
                configuration?.image = UIImage(systemName: "photo.badge.exclamationmark")
                accessibilityValue = "Thumbnail unavailable"
            }
        }
    }
}

private final class PresentationGallery: UIStackView, UIScrollViewDelegate {
    private let pages = UIScrollView()
    private let dots = UIPageControl()
    private var images: [PresentedImageButton] = []
    private var pendingPage: Int?
    private var page: Int
    private let changed: (Int) -> Void
    weak var viewport: UIScrollView?

    init(_ items: [PresentedItem], page: Int, reportOpen: String?, access: PresentedImageAccess,
         changed: @escaping (Int) -> Void, toggle: @escaping (PresentedReport) -> Void) {
        let initial = min(max(0, page), max(0, items.count - 1))
        self.page = initial
        self.pendingPage = initial
        self.changed = changed
        super.init(frame: .zero)
        axis = .vertical
        spacing = 6
        pages.delegate = self
        pages.showsHorizontalScrollIndicator = false
        pages.isPagingEnabled = true
        pages.isScrollEnabled = items.count > 1
        pages.accessibilityIdentifier = "presentationGallery"
        addArrangedSubview(pages)
        let illustrated = items.contains { item in
            if case .report(let report) = item { return !report.figures.isEmpty }
            return true
        }
        let tiles = UIStackView()
        tiles.translatesAutoresizingMaskIntoConstraints = false
        pages.addSubview(tiles)
        let minimum = min(illustrated ? 300 : 180,
            UIFontMetrics(forTextStyle: .body).scaledValue(for: illustrated ? 248 : 122))
        let preferred = illustrated
            ? pages.heightAnchor.constraint(equalTo: pages.widthAnchor, multiplier: 0.6, constant: 48)
            : pages.heightAnchor.constraint(equalToConstant: minimum)
        preferred.priority = UILayoutPriority(999)
        NSLayoutConstraint.activate([
            tiles.leadingAnchor.constraint(equalTo: pages.contentLayoutGuide.leadingAnchor),
            tiles.trailingAnchor.constraint(equalTo: pages.contentLayoutGuide.trailingAnchor),
            tiles.topAnchor.constraint(equalTo: pages.contentLayoutGuide.topAnchor),
            tiles.bottomAnchor.constraint(equalTo: pages.contentLayoutGuide.bottomAnchor),
            tiles.heightAnchor.constraint(equalTo: pages.frameLayoutGuide.heightAnchor),
            pages.heightAnchor.constraint(greaterThanOrEqualToConstant: minimum),
            preferred,
        ])
        for item in items {
            let tile = UIStackView()
            tile.axis = .vertical
            tile.spacing = 4
            tile.isLayoutMarginsRelativeArrangement = true
            tile.directionalLayoutMargins = NSDirectionalEdgeInsets(top: 0, leading: 1, bottom: 0, trailing: 1)
            let title: String
            let caption: String
            if case .image(let picture, let note) = item {
                title = picture.title
                caption = note
                let image = PresentedImageButton(picture, access: access)
                tile.addArrangedSubview(image)
                images.append(image)
            } else if case .report(let report) = item {
                title = report.title
                caption = report.caption
                let open = reportOpen == report.blob
                if let figure = report.figures.first {
                    let picture = PresentedPicture(title: report.title, blob: figure.blob, thumbnail: figure.thumbnail,
                                                   mime: figure.mime, width: figure.width, height: figure.height)
                    let preview = PresentedImageButton(picture, access: access)
                    preview.accessibilityIdentifier = "presentedReportCover"
                    tile.addArrangedSubview(preview)
                    images.append(preview)
                }
                let button = presentationButton(open ? "Collapse report" : "Read report",
                    icon: open ? "chevron.up" : "doc.richtext", id: "togglePresentedReport") { toggle(report) }
                button.accessibilityValue = open ? "expanded" : "collapsed"
                button.setContentHuggingPriority(.required, for: .vertical)
                tile.addArrangedSubview(button)
            } else { continue }
            let heading = presentationLabel(title, style: .headline)
            heading.numberOfLines = 1
            heading.setContentHuggingPriority(.required, for: .vertical)
            tile.addArrangedSubview(heading)
            if !caption.isEmpty {
                let detail = presentationLabel(caption, style: .subheadline, color: .themeSecondaryLabel)
                detail.numberOfLines = 2
                detail.setContentHuggingPriority(.required, for: .vertical)
                tile.addArrangedSubview(detail)
            }
            tiles.addArrangedSubview(tile)
            tile.widthAnchor.constraint(equalTo: pages.frameLayoutGuide.widthAnchor).isActive = true
        }
        if items.count > 1 {
            dots.numberOfPages = items.count
            dots.currentPage = initial
            dots.pageIndicatorTintColor = .themeTertiaryLabel
            dots.currentPageIndicatorTintColor = .themeLabel
            dots.allowsContinuousInteraction = false
            dots.accessibilityIdentifier = "presentationPages"
            dots.addAction(UIAction { [weak self] _ in
                guard let self else { return }
                pages.setContentOffset(CGPoint(x: CGFloat(dots.currentPage) * pages.bounds.width, y: 0), animated: true)
            }, for: .valueChanged)
            addArrangedSubview(dots)
        }
    }

    required init(coder: NSCoder) { fatalError() }

    override func layoutSubviews() {
        super.layoutSubviews()
        if pages.bounds.width > 0, let pendingPage {
            self.pendingPage = nil
            pages.contentOffset.x = CGFloat(pendingPage) * pages.bounds.width
        }
        loadVisible()
    }

    func loadVisible() {
        guard pendingPage == nil, let viewport else { return }
        for image in images { image.load(in: viewport, clippedBy: pages) }
    }

    func scrollViewDidScroll(_ scrollView: UIScrollView) {
        guard pendingPage == nil, pages.bounds.width > 0 else { return }
        let index = min(max(0, Int((pages.contentOffset.x / pages.bounds.width).rounded())), max(0, dots.numberOfPages - 1))
        if page != index {
            page = index
            dots.currentPage = index
            changed(index)
        }
        loadVisible()
    }
}

final class PresentedReportBody: UIStackView {
    private var images: [PresentedImageButton] = []

    init(_ parts: [ReportPart], preview: Bool, access: PresentedImageAccess, owner: UIViewController? = nil) {
        super.init(frame: .zero)
        func prose(_ view: UIView) -> UIView { preview ? ReadableColumn(view) : view }
        axis = .vertical
        spacing = 14
        func textView(_ value: NSAttributedString) -> UITextView {
            let text = messageTextView()
            text.dataDetectorTypes = []
            let inert = NSMutableAttributedString(attributedString: value)
            inert.removeAttribute(.link, range: NSRange(location: 0, length: inert.length))
            text.attributedText = inert
            return text
        }
        for part in preview ? Array(parts.prefix(5)) : parts {
            switch part {
            case .markdown(let source):
                let markdown = preview && source.count > 1100 ? String(source.prefix(1100)) + "…" : source
                for block in Markdown.parts(markdown) {
                    switch block {
                    case .text(let value): addArrangedSubview(prose(textView(value)))
                    case .table(let rows): addArrangedSubview(MarkdownTableBox(MarkdownGrid(rows, makeCell: textView), readingColumn: preview))
                    case .diagram(let source): addArrangedSubview(DiagramBlockView(source: source))
                    }
                }
            case .figure(let alt, let picture):
                if let picture {
                    let image = PresentedImageButton(picture, access: access, owner: owner)
                    addArrangedSubview(image)
                    if picture.width > 0, picture.height > 0 {
                        let ratio = CGFloat(picture.height) / CGFloat(picture.width)
                        let scaled = image.heightAnchor.constraint(equalTo: image.widthAnchor, multiplier: ratio)
                        scaled.priority = .defaultHigh
                        scaled.isActive = true
                    }
                    let cap = preview ? image.heightAnchor.constraint(lessThanOrEqualTo: image.widthAnchor, multiplier: 0.75)
                        : image.heightAnchor.constraint(lessThanOrEqualToConstant: 320)
                    cap.isActive = true
                    let height = image.heightAnchor.constraint(equalToConstant: preview ? 200 : 320)
                    height.priority = .defaultLow
                    height.isActive = true
                    images.append(image)
                }
                if !alt.isEmpty {
                    addArrangedSubview(prose(presentationLabel(alt, style: .footnote, color: .themeSecondaryLabel)))
                }
            }
        }
    }

    required init(coder: NSCoder) { fatalError() }

    func loadVisible(in scroll: UIScrollView) {
        for image in images { image.load(in: scroll) }
    }
}

final class PresentationCell: UITableViewCell {
    static let reuse = "PresentationCell"
    private let stack = UIStackView()
    private var gallery: PresentationGallery?
    private var reportBody: PresentedReportBody?
    weak var viewport: UIScrollView?

    override init(style: UITableViewCell.CellStyle, reuseIdentifier: String?) {
        super.init(style: style, reuseIdentifier: reuseIdentifier)
        backgroundColor = .clear
        separatorInset = UIEdgeInsets(top: 0, left: 10000, bottom: 0, right: 0)
        stack.axis = .vertical
        stack.spacing = 12
        stack.backgroundColor = .themeSurface
        stack.layer.cornerRadius = 14
        stack.isLayoutMarginsRelativeArrangement = true
        stack.directionalLayoutMargins = NSDirectionalEdgeInsets(top: 12, leading: 12, bottom: 12, trailing: 12)
        stack.translatesAutoresizingMaskIntoConstraints = false
        contentView.addSubview(stack)
        NSLayoutConstraint.activate([
            stack.topAnchor.constraint(equalTo: contentView.topAnchor, constant: 6),
            stack.bottomAnchor.constraint(equalTo: contentView.bottomAnchor, constant: -6),
            stack.leadingAnchor.constraint(equalTo: contentView.leadingAnchor, constant: TranscriptLayout.margin),
            stack.trailingAnchor.constraint(equalTo: contentView.trailingAnchor, constant: -TranscriptLayout.margin),
        ])
    }

    required init?(coder: NSCoder) { fatalError() }

    override func layoutSubviews() {
        super.layoutSubviews()
        loadVisible()
    }

    override func setEditing(_ editing: Bool, animated: Bool) {
        super.setEditing(editing, animated: animated)
        stack.isUserInteractionEnabled = !editing
    }

    func configure(_ items: [PresentedItem], notes: [String], timing: WorkTiming?, page: Int, report: OpenPresentedReport?,
                   viewport: UIScrollView, access: PresentedImageAccess, moved: @escaping (Int) -> Void,
                   toggle: @escaping (PresentedReport) -> Void, read: @escaping () -> Void) {
        for child in stack.arrangedSubviews { child.removeFromSuperview() }
        self.viewport = viewport
        reportBody = nil
        let gallery = PresentationGallery(items, page: page, reportOpen: report?.report.blob, access: access,
                                          changed: moved, toggle: toggle)
        self.gallery = gallery
        gallery.viewport = viewport
        stack.addArrangedSubview(gallery)
        if let report {
            switch report.result {
            case nil:
                let spinner = UIActivityIndicatorView(style: .medium)
                spinner.accessibilityLabel = "Report"
                spinner.startAnimating()
                stack.addArrangedSubview(ReadableColumn(spinner))
            case .failure(let error):
                stack.addArrangedSubview(ReadableColumn(
                    presentationLabel(error.localizedDescription, style: .body, color: .themeSecondaryLabel)))
            case .success(let parts):
                let reportBody = PresentedReportBody(parts, preview: true, access: access)
                self.reportBody = reportBody
                stack.addArrangedSubview(reportBody)
                stack.addArrangedSubview(ReadableColumn(presentationButton(
                    "Open full report", icon: "arrow.up.left.and.arrow.down.right", id: "openPresentedReport", action: read)))
                stack.addArrangedSubview(ReadableColumn(presentationButton(
                    "Collapse report", icon: "chevron.up", id: "collapsePresentedReport") { toggle(report.report) }))
            }
        }
        for note in notes {
            stack.addArrangedSubview(ReadableColumn(presentationLabel(note, style: .footnote, color: .themeSecondaryLabel)))
        }
        if let time = timing?.display(at: Date(), estimated: false) {
            let elapsed = presentationLabel(time.short, style: .footnote, color: .themeSecondaryLabel)
            elapsed.accessibilityLabel = time.spoken
            stack.addArrangedSubview(ReadableColumn(elapsed))
        }
    }

    func loadVisible() {
        guard let viewport else { return }
        gallery?.loadVisible()
        reportBody?.loadVisible(in: viewport)
    }
}

struct OpenPresentedReport {
    var key: String
    var token: UUID
    var report: PresentedReport
    var result: Result<[ReportPart], Error>?
}

final class PresentedReportViewController: UIViewController, UIScrollViewDelegate {
    private let scroll = UIScrollView()
    private let parts: [ReportPart]
    private let access: PresentedImageAccess
    private var body: PresentedReportBody?

    init(title: String, parts: [ReportPart], access: PresentedImageAccess) {
        self.parts = parts
        self.access = access
        super.init(nibName: nil, bundle: nil)
        self.title = title
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .themeBackground
        navigationItem.rightBarButtonItem = UIBarButtonItem(title: "Close", primaryAction: UIAction { [weak self] _ in
            self?.dismiss(animated: true)
        })
        navigationItem.rightBarButtonItem?.accessibilityIdentifier = "closePresentedReport"
        scroll.accessibilityIdentifier = "presentedReportReader"
        scroll.delegate = self
        let body = PresentedReportBody(parts, preview: false, access: access, owner: self)
        self.body = body
        layoutReportReader(body, in: scroll, of: view)
    }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        body?.loadVisible(in: scroll)
    }

    func scrollViewDidScroll(_ scrollView: UIScrollView) { body?.loadVisible(in: scroll) }
}
