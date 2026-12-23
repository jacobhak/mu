import QuickLook
import UIKit

enum FileDownloadAction { case share, open, save }

/// A private directory for one download; removed when the last reference goes, which is after the sheet
/// that shows its file is gone.
final class DownloadFolder {
    private static var root: URL { URL(fileURLWithPath: NSTemporaryDirectory(), isDirectory: true).appendingPathComponent("mu-downloads") }
    let directory: URL

    init() throws {
        directory = Self.root.appendingPathComponent(UUID().uuidString, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true,
                                                attributes: [.posixPermissions: 0o700])
    }

    deinit { try? FileManager.default.removeItem(at: directory) }

    /// Drops what an earlier run left behind; call once at launch, before any flow starts.
    static func purgeStale() { try? FileManager.default.removeItem(at: root) }

    /// `name` is already sanitized by the core; the file is created only inside this folder.
    func write(_ file: DownloadedFile) throws -> URL {
        let url = directory.appendingPathComponent(file.name, isDirectory: false)
        try file.data.write(to: url, options: [.atomic, .completeFileProtection])
        return url
    }
}

/// Downloads one host file and hands it to Share, Quick Look or Save to Files.
final class FileDownloadFlow {
    private let path: String
    private let model: SessionModel
    private let action: FileDownloadAction
    private let anchor: UIBarButtonItem?
    private weak var presenter: UIViewController?
    private weak var progress: DownloadProgressViewController?
    private var cancelled = false
    private var shown = false
    private var arrived: Result<DownloadedFile, Error>?

    private init(path: String, model: SessionModel, action: FileDownloadAction, anchor: UIBarButtonItem?,
                 presenter: UIViewController) {
        self.path = path
        self.model = model
        self.action = action
        self.anchor = anchor
        self.presenter = presenter
    }

    /// `size` is shown while downloading when the caller already knows it.
    static func present(from presenter: UIViewController, path: String, model: SessionModel,
                        action: FileDownloadAction, size: UInt64? = nil, anchor: UIBarButtonItem? = nil) {
        guard presenter.presentedViewController == nil else { return }
        FileDownloadFlow(path: path, model: model, action: action, anchor: anchor, presenter: presenter)
            .start(size: size)
    }

    /// Quick Look on text the app already has, such as a tool's output.
    static func preview(text: String, from presenter: UIViewController) {
        guard presenter.presentedViewController == nil else { return }
        let data = Data(text.utf8)
        show(DownloadedFile(name: "Tool output.txt", size: UInt64(data.count), mime: "text/plain", data: data),
             action: .open, anchor: nil, from: presenter)
    }

    private func start(size: UInt64?) {
        guard let presenter else { return }
        let name = path.split(separator: "/").last.map(String.init) ?? path
        let detail = size.map { "\(name) · \(ByteCountFormatter.string(fromByteCount: Int64($0), countStyle: .file))" } ?? name
        // The flow lives as long as the sheet and the pending load hold it.
        let sheet = DownloadProgressViewController(detail: detail) { self.cancel() }
        progress = sheet
        presenter.present(sheet, animated: true) {
            self.shown = true
            if let arrived = self.arrived { self.finish(arrived) }
        }
        let path = path
        model.load({ try $0.downloadFile(path: path) }) { result in self.finish(result) }
    }

    private func cancel() {
        cancelled = true
        progress?.dismiss(animated: true)
    }

    private func finish(_ result: Result<DownloadedFile, Error>) {
        guard !cancelled, let presenter else { return }
        guard shown else {
            arrived = result
            return
        }
        let action = action
        let anchor = anchor
        let show = { [weak presenter] in
            guard let presenter else { return }
            switch result {
            case .failure(let error):
                presentError(error, from: presenter, title: "Cannot download file")
            case .success(let file):
                Self.show(file, action: action, anchor: anchor, from: presenter)
            }
        }
        if let progress { progress.dismiss(animated: true, completion: show) } else { show() }
    }

    private static func show(_ file: DownloadedFile, action: FileDownloadAction, anchor: UIBarButtonItem?,
                             from presenter: UIViewController) {
        let folder: DownloadFolder
        let url: URL
        do {
            folder = try DownloadFolder()
            url = try folder.write(file)
        } catch {
            presentError(error, from: presenter, title: "Cannot save file on this device")
            return
        }
        switch action {
        case .share:
            let sheet = UIActivityViewController(activityItems: [url], applicationActivities: nil)
            if let anchor {
                sheet.popoverPresentationController?.sourceItem = anchor
            } else {
                sheet.popoverPresentationController?.sourceView = presenter.view
                sheet.popoverPresentationController?.sourceRect = CGRect(x: presenter.view.bounds.midX, y: presenter.view.bounds.midY, width: 0, height: 0)
            }
            sheet.completionWithItemsHandler = { _, _, _, _ in withExtendedLifetime(folder) {} }
            presenter.present(sheet, animated: true)
        case .open:
            let preview = FilePreviewController(url: url, folder: folder)
            presenter.present(preview, animated: true)
        case .save:
            let picker = ExportPickerController(url: url, folder: folder)
            presenter.present(picker, animated: true)
        }
    }
}

private final class FilePreviewController: QLPreviewController, QLPreviewControllerDataSource {
    private let item: URL
    private let folder: DownloadFolder

    init(url: URL, folder: DownloadFolder) {
        item = url
        self.folder = folder
        super.init(nibName: nil, bundle: nil)
        dataSource = self
        view.accessibilityIdentifier = "filePreview"
    }

    required init?(coder: NSCoder) { fatalError() }

    func numberOfPreviewItems(in controller: QLPreviewController) -> Int { 1 }

    func previewController(_ controller: QLPreviewController, previewItemAt index: Int) -> QLPreviewItem {
        item as NSURL
    }
}

private final class ExportPickerController: UIDocumentPickerViewController {
    private let folder: DownloadFolder

    init(url: URL, folder: DownloadFolder) {
        self.folder = folder
        super.init(forExporting: [url], asCopy: true)
        view.accessibilityIdentifier = "fileSavePicker"
    }

    required init?(coder: NSCoder) { fatalError() }
}

private final class DownloadProgressViewController: UIViewController {
    private let detail: String
    private let onCancel: () -> Void

    init(detail: String, onCancel: @escaping () -> Void) {
        self.detail = detail
        self.onCancel = onCancel
        super.init(nibName: nil, bundle: nil)
        isModalInPresentation = true
        modalPresentationStyle = .pageSheet
        if let sheet = sheetPresentationController {
            sheet.detents = [.custom { _ in 200 }]
        }
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .themeBackground
        let spinner = UIActivityIndicatorView(style: .large)
        spinner.startAnimating()
        spinner.isAccessibilityElement = true
        spinner.accessibilityLabel = "Downloading file"
        spinner.accessibilityIdentifier = "fileDownloading"
        let label = UILabel.themed()
        label.text = detail
        label.font = MobileStyle.body
        label.adjustsFontForContentSizeCategory = true
        label.textAlignment = .center
        label.numberOfLines = 2
        label.lineBreakMode = .byTruncatingMiddle
        let cancel = UIButton(configuration: .bordered())
        cancel.setTitle("Cancel", for: .normal)
        cancel.accessibilityIdentifier = "fileDownloadCancel"
        cancel.addAction(UIAction { [weak self] _ in self?.onCancel() }, for: .touchUpInside)
        let stack = UIStackView(arrangedSubviews: [spinner, label, cancel])
        stack.axis = .vertical
        stack.alignment = .center
        stack.spacing = 14
        stack.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(stack)
        NSLayoutConstraint.activate([
            stack.centerYAnchor.constraint(equalTo: view.centerYAnchor),
            stack.leadingAnchor.constraint(equalTo: view.layoutMarginsGuide.leadingAnchor),
            stack.trailingAnchor.constraint(equalTo: view.layoutMarginsGuide.trailingAnchor),
        ])
    }
}
