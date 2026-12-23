import PhotosUI
import UIKit
import UniformTypeIdentifiers

/// A picked file copied into app storage so the picker's own access can end; sent only after confirmation.
struct UploadItem {
    let name: String
    let url: URL
    let size: Int64

    func discard() { try? FileManager.default.removeItem(at: url.deletingLastPathComponent()) }
}

private struct UploadFailure: LocalizedError {
    let message: String
    var errorDescription: String? { message }
}

private func byteCount(_ bytes: Int64) -> String { ByteCountFormatter.string(fromByteCount: bytes, countStyle: .file) }

/// Picks a photo or document, confirms the destination, and sends it to a host folder over the session's client.
final class FileUploadFlow: NSObject, PHPickerViewControllerDelegate, UIDocumentPickerDelegate {
    private static var active: FileUploadFlow?

    private weak var presenter: UIViewController?
    private let directory: String
    private let model: SessionModel
    private let anchor: UIPopoverPresentationControllerSourceItem?
    private let onUploaded: (UploadedFile) -> Void
    private weak var sheet: UploadSheetController?

    static func present(
        from presenter: UIViewController, directory: String, model: SessionModel,
        anchor: UIPopoverPresentationControllerSourceItem? = nil, onUploaded: @escaping (UploadedFile) -> Void
    ) {
        let flow = FileUploadFlow(presenter: presenter, directory: directory, model: model, anchor: anchor, onUploaded: onUploaded)
        active = flow
        flow.start()
    }

    private init(
        presenter: UIViewController, directory: String, model: SessionModel,
        anchor: UIPopoverPresentationControllerSourceItem?, onUploaded: @escaping (UploadedFile) -> Void
    ) {
        self.presenter = presenter
        self.directory = directory
        self.model = model
        self.anchor = anchor
        self.onUploaded = onUploaded
    }

    private var top: UIViewController? {
        var top = presenter
        while let next = top?.presentedViewController, !next.isBeingDismissed { top = next }
        return top
    }

    private func finish() {
        if Self.active === self { Self.active = nil }
    }

    private func start() {
        #if DEBUG
        if AppModel.shared.isDemo, ProcessInfo.processInfo.arguments.contains("-MuUploadSample") {
            showSheet { done in done(Result { try Self.sampleItem(limit: self.limit) }) }
            return
        }
        #endif
        guard let top else { return finish() }
        let folder = (directory as NSString).lastPathComponent
        let choices = UIAlertController(title: "Upload to \(folder.isEmpty ? directory : folder)", message: nil, preferredStyle: .actionSheet)
        choices.view.accessibilityIdentifier = "uploadSource"
        choices.addAction(UIAlertAction(title: "Photos", style: .default) { [weak self] _ in self?.openPhotos() })
        choices.addAction(UIAlertAction(title: "Files", style: .default) { [weak self] _ in self?.openFiles() })
        choices.addAction(UIAlertAction(title: "Cancel", style: .cancel) { [weak self] _ in self?.finish() })
        if let popover = choices.popoverPresentationController {
            if let anchor {
                popover.sourceItem = anchor
            } else {
                popover.sourceView = top.view
                popover.sourceRect = CGRect(x: top.view.bounds.midX, y: top.view.bounds.midY, width: 0, height: 0)
                popover.permittedArrowDirections = []
            }
        }
        top.present(choices, animated: true)
    }

    private var limit: Int64 { Int64(model.client.uploadLimit()) }

    #if DEBUG
    private static func sampleItem(limit: Int64) throws -> UploadItem {
        let text = Data("Uploaded from the sample device.\n".utf8)
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("mu-sample-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let source = dir.appendingPathComponent("upload-sample.txt")
        try text.write(to: source)
        defer { try? FileManager.default.removeItem(at: dir) }
        return try stage(source, name: "upload-sample.txt", limit: limit)
    }
    #endif

    /// Copies a regular file of at most `limit` bytes into app storage; the size comes from file attributes, so a
    /// refused file is never read into memory.
    private static func stage(_ source: URL, name: String, limit: Int64) throws -> UploadItem {
        let values = try source.resourceValues(forKeys: [.isRegularFileKey, .fileSizeKey])
        guard values.isRegularFile == true, let size = values.fileSize.map(Int64.init) else {
            throw UploadFailure(message: "Only a single file can be uploaded.")
        }
        guard size > 0 else { throw UploadFailure(message: "\(name) is empty.") }
        guard size <= limit else {
            throw UploadFailure(message: "\(name) is \(byteCount(size)); the upload limit is \(byteCount(limit)).")
        }
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("mu-upload-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let copy = dir.appendingPathComponent("payload")
        do {
            try FileManager.default.copyItem(at: source, to: copy)
        } catch {
            try? FileManager.default.removeItem(at: dir)
            throw error
        }
        return UploadItem(name: name, url: copy, size: size)
    }

    private func showSheet(loading load: (@escaping (Result<UploadItem, Error>) -> Void) -> Void) {
        let sheet = UploadSheetController(directory: directory, host: Self.hostName(model.key.scope), model: model) { [weak self] file in
            self?.onUploaded(file)
        } closed: { [weak self] in
            self?.finish()
        }
        self.sheet = sheet
        top?.present(sheet, animated: true)
        load { [weak sheet] result in
            DispatchQueue.main.async { sheet?.received(result) }
        }
    }

    private static func hostName(_ scope: String) -> String {
        if AppModel.shared.isDemo { return "Sample workspace" }
        return scope.split(separator: ":").first.map(String.init) ?? scope
    }

    private func openPhotos() {
        var config = PHPickerConfiguration()
        config.filter = .any(of: [.images, .videos])
        config.selectionLimit = 1
        config.preferredAssetRepresentationMode = .current
        let picker = PHPickerViewController(configuration: config)
        picker.delegate = self
        top?.present(picker, animated: true)
    }

    private func openFiles() {
        let picker = UIDocumentPickerViewController(forOpeningContentTypes: [.item], asCopy: false)
        picker.allowsMultipleSelection = false
        picker.delegate = self
        top?.present(picker, animated: true)
    }

    func picker(_ picker: PHPickerViewController, didFinishPicking results: [PHPickerResult]) {
        guard let provider = results.first?.itemProvider,
              let type = provider.registeredTypeIdentifiers.first(where: {
                  UTType($0).map { $0.conforms(to: .image) || $0.conforms(to: .movie) } == true
              }) else {
            picker.dismiss(animated: true)
            finish()
            return
        }
        let limit = limit
        picker.dismiss(animated: true) { [weak self] in
            self?.showSheet { done in
                provider.loadFileRepresentation(forTypeIdentifier: type) { url, error in
                    // The file is deleted when this handler returns, so it is staged here.
                    done(Result {
                        guard let url else { throw error ?? UploadFailure(message: "The photo could not be loaded.") }
                        return try Self.stage(url, name: url.lastPathComponent, limit: limit)
                    })
                }
            }
        }
    }

    func documentPicker(_ controller: UIDocumentPickerViewController, didPickDocumentsAt urls: [URL]) {
        guard let url = urls.first else { return finish() }
        let limit = limit
        showSheet { done in
            DispatchQueue.global(qos: .userInitiated).async {
                let scoped = url.startAccessingSecurityScopedResource()
                defer { if scoped { url.stopAccessingSecurityScopedResource() } }
                done(Result { try Self.stage(url, name: url.lastPathComponent, limit: limit) })
            }
        }
    }

    func documentPickerWasCancelled(_ controller: UIDocumentPickerViewController) { finish() }
}

/// Confirm, send, and report in one sheet; nothing leaves the device before Upload.
final class UploadSheetController: UIViewController, UIAdaptivePresentationControllerDelegate {
    private enum Phase {
        case preparing
        case ready(UploadItem)
        case sending(UploadItem)
        case done(UploadedFile)
        case failed(UploadItem?, String, exists: Bool)
    }

    private let directory: String
    private let host: String
    private let model: SessionModel
    private let uploaded: (UploadedFile) -> Void
    private let closed: () -> Void
    private var phase = Phase.preparing
    private var item: UploadItem?
    private var keepBoth = false

    private let heading = UILabel.themed()
    private let target = UILabel.themed()
    private let result = UILabel.themed()
    private let spinner = UIActivityIndicatorView(style: .medium)
    private let confirm = UIButton(type: .system)
    private let keepBothButton = UIButton(type: .system)
    private let retry = UIButton(type: .system)
    private let close = UIButton(type: .system)

    init(
        directory: String, host: String, model: SessionModel, uploaded: @escaping (UploadedFile) -> Void,
        closed: @escaping () -> Void
    ) {
        self.directory = directory
        self.host = host
        self.model = model
        self.uploaded = uploaded
        self.closed = closed
        super.init(nibName: nil, bundle: nil)
        modalPresentationStyle = .pageSheet
        sheetPresentationController?.detents = [.medium(), .large()]
        sheetPresentationController?.prefersGrabberVisible = true
        presentationController?.delegate = self
    }

    func presentationControllerDidDismiss(_ presentationController: UIPresentationController) {
        item?.discard()
        item = nil
        closed()
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .themeBackground
        view.accessibilityIdentifier = "uploadSheet"
        heading.text = "Upload file"
        heading.font = MobileStyle.emphasis
        heading.accessibilityTraits = .header
        target.font = MobileStyle.body
        result.font = MobileStyle.body
        result.accessibilityIdentifier = "uploadResult"
        for label in [heading, target, result] {
            label.numberOfLines = 0
            label.adjustsFontForContentSizeCategory = true
        }
        spinner.hidesWhenStopped = true
        spinner.isAccessibilityElement = true
        spinner.accessibilityIdentifier = "uploadProgress"
        setup(confirm, "Upload", id: "uploadConfirm", primary: true) { [weak self] in self?.send(keepBoth: false) }
        setup(keepBothButton, "Keep both", id: "uploadKeepBoth", primary: true) { [weak self] in self?.send(keepBoth: true) }
        setup(retry, "Retry", id: "uploadRetry", primary: true) { [weak self] in self?.send(keepBoth: self?.keepBoth ?? false) }
        setup(close, "Cancel", id: "uploadClose", primary: false) { [weak self] in self?.dismissSheet() }
        let stack = UIStackView(arrangedSubviews: [heading, target, spinner, result, confirm, keepBothButton, retry, close])
        stack.axis = .vertical
        stack.spacing = 14
        stack.translatesAutoresizingMaskIntoConstraints = false
        let scroll = UIScrollView()
        scroll.translatesAutoresizingMaskIntoConstraints = false
        scroll.addSubview(stack)
        view.addSubview(scroll)
        NSLayoutConstraint.activate([
            scroll.topAnchor.constraint(equalTo: view.topAnchor, constant: 24),
            scroll.bottomAnchor.constraint(equalTo: view.safeAreaLayoutGuide.bottomAnchor),
            scroll.leadingAnchor.constraint(equalTo: view.safeAreaLayoutGuide.leadingAnchor),
            scroll.trailingAnchor.constraint(equalTo: view.safeAreaLayoutGuide.trailingAnchor),
            stack.topAnchor.constraint(equalTo: scroll.contentLayoutGuide.topAnchor),
            stack.bottomAnchor.constraint(equalTo: scroll.contentLayoutGuide.bottomAnchor, constant: -16),
            stack.leadingAnchor.constraint(equalTo: scroll.frameLayoutGuide.leadingAnchor, constant: 20),
            stack.trailingAnchor.constraint(equalTo: scroll.frameLayoutGuide.trailingAnchor, constant: -20),
        ])
        render()
    }

    private func setup(_ button: UIButton, _ title: String, id: String, primary: Bool, action: @escaping () -> Void) {
        var config = primary ? UIButton.Configuration.themedFilled() : UIButton.Configuration.themedGray()
        config.title = title
        config.titleTextAttributesTransformer = UIConfigurationTextAttributesTransformer { [font = MobileStyle.emphasis] in
            var attrs = $0
            attrs.font = font
            return attrs
        }
        config.buttonSize = .large
        button.configuration = config
        button.accessibilityIdentifier = id
        button.addAction(UIAction { _ in action() }, for: .touchUpInside)
    }

    func received(_ outcome: Result<UploadItem, Error>) {
        guard case .preparing = phase else {
            if case .success(let late) = outcome { late.discard() }
            return
        }
        switch outcome {
        case .success(let picked):
            item = picked
            phase = .ready(picked)
        case .failure(let error):
            phase = .failed(nil, inspectionMessage(error), exists: false)
        }
        render()
    }

    private func send(keepBoth: Bool) {
        guard let item else { return }
        self.keepBoth = keepBoth
        phase = .sending(item)
        render()
        let directory = directory
        model.call({ client -> UploadedFile in
            let data = try Data(contentsOf: item.url, options: .mappedIfSafe)
            return keepBoth
                ? try client.uploadFileUnique(dir: directory, name: item.name, data: data)
                : try client.uploadFile(dir: directory, name: item.name, data: data)
        }) { [weak self] outcome in
            guard let self else { return }
            switch outcome {
            case .success(let file):
                phase = .done(file)
                uploaded(file)
            case .failure(let error):
                if case UploadError.Exists(let path) = error {
                    phase = .failed(item, "\((path as NSString).lastPathComponent) already exists in this folder.", exists: true)
                } else {
                    phase = .failed(item, Self.message(error), exists: false)
                }
            }
            render()
        }
    }

    private static func message(_ error: Error) -> String {
        if case UploadError.Failed(let message) = error { return message }
        return inspectionMessage(error)
    }

    private func render() {
        guard isViewLoaded else { return }
        var shown: UploadItem?
        var progress: String?
        var message: String?
        var buttons: [UIButton] = []
        var closeTitle = "Cancel"
        switch phase {
        case .preparing:
            progress = "Preparing file"
        case .ready(let picked):
            shown = picked
            buttons = [confirm]
        case .sending(let picked):
            shown = picked
            progress = "Uploading file"
        case .done(let file):
            shown = item
            message = file.renamed
                ? "Saved as \((file.path as NSString).lastPathComponent) in \(directory)."
                : "Uploaded \((file.path as NSString).lastPathComponent) to \(directory)."
            closeTitle = "Done"
        case .failed(let picked, let text, let exists):
            shown = picked
            message = text
            buttons = picked == nil ? [] : [exists ? keepBothButton : retry]
        }
        target.text = shown.map { "\($0.name) · \(byteCount($0.size))\nFolder: \(directory)\nHost: \(host)" }
        target.isHidden = shown == nil
        target.accessibilityIdentifier = "uploadTarget"
        result.text = message
        result.isHidden = message == nil
        spinner.accessibilityLabel = progress
        if progress == nil { spinner.stopAnimating() } else { spinner.startAnimating() }
        for button in [confirm, keepBothButton, retry] { button.isHidden = !buttons.contains(button) }
        close.configuration?.title = closeTitle
        close.isHidden = progress == "Uploading file"
        isModalInPresentation = progress == "Uploading file"
        if let message { UIAccessibility.post(notification: .announcement, argument: message) }
    }

    private func dismissSheet() {
        item?.discard()
        item = nil
        dismiss(animated: true) { [closed] in closed() }
    }

    deinit { item?.discard() }
}
