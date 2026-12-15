import UIKit
import ImageIO

final class InspectionFilesController: InspectionTableController {
    private let directory: String
    private let model: SessionModel
    private var entries: [OutlineEntry] = []

    init(directory: String, model: SessionModel) {
        self.directory = directory
        self.model = model
        super.init(style: .plain)
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        tableView.accessibilityIdentifier = "inspectionFiles"
    }

    override func reload() {
        showStatus("Loading…")
        let directory = directory
        model.load({ try $0.outline(dir: directory) }) { [weak self] result in
            guard let self else { return }
            switch result {
            case .success(let found):
                entries = found
                showStatus(found.isEmpty ? "Empty folder" : nil)
                tableView.reloadData()
            case .failure(let error):
                showFailure(error)
            }
        }
    }

    override func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int { entries.count }

    override func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        let entry = entries[indexPath.row]
        let cell = UITableViewCell(style: .default, reuseIdentifier: nil)
        var content = cell.defaultContentConfiguration()
        content.text = entry.name
        content.image = UIImage(systemName: entry.dir ? "folder" : "doc.text")
        cell.contentConfiguration = content
        cell.accessoryType = entry.dir ? .disclosureIndicator : .none
        return cell
    }

    override func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) {
        tableView.deselectRow(at: indexPath, animated: true)
        let entry = entries[indexPath.row]
        let next: UIViewController =
            entry.dir
            ? InspectionFilesController(directory: entry.path, model: model)
            : InspectionFileController(path: entry.path, model: model)
        next.title = entry.name
        // The folder listing sits in the container; push on the container's navigation controller.
        (parent?.navigationController ?? navigationController)?.pushViewController(next, animated: true)
    }
}

final class InspectionFileController: UIViewController {
    private let path: String
    private let model: SessionModel
    private let textView = UITextView()
    private let preview = UIImageView()
    private let status = UILabel()
    private let retry = UIButton(type: .system)

    init(path: String, model: SessionModel) {
        self.path = path
        self.model = model
        super.init(nibName: nil, bundle: nil)
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .systemBackground
        textView.isEditable = false
        textView.font = .monospacedSystemFont(ofSize: 12, weight: .regular)
        textView.adjustsFontForContentSizeCategory = true
        textView.alwaysBounceVertical = true
        textView.accessibilityIdentifier = "inspectionFileText"
        status.numberOfLines = 0
        status.textAlignment = .center
        status.textColor = .secondaryLabel
        status.accessibilityIdentifier = "inspectionFileStatus"
        retry.setTitle("Retry", for: .normal)
        retry.addAction(UIAction { [weak self] _ in self?.load() }, for: .touchUpInside)
        let notice = UIStackView(arrangedSubviews: [status, retry])
        notice.axis = .vertical
        notice.spacing = 8
        preview.contentMode = .scaleAspectFit
        preview.accessibilityLabel = title
        preview.isAccessibilityElement = false
        for subview in [textView, preview, notice] {
            subview.translatesAutoresizingMaskIntoConstraints = false
            view.addSubview(subview)
        }
        NSLayoutConstraint.activate([
            preview.topAnchor.constraint(equalTo: view.safeAreaLayoutGuide.topAnchor),
            preview.bottomAnchor.constraint(equalTo: view.safeAreaLayoutGuide.bottomAnchor),
            preview.leadingAnchor.constraint(equalTo: view.safeAreaLayoutGuide.leadingAnchor),
            preview.trailingAnchor.constraint(equalTo: view.safeAreaLayoutGuide.trailingAnchor),
            textView.topAnchor.constraint(equalTo: view.topAnchor),
            textView.bottomAnchor.constraint(equalTo: view.bottomAnchor),
            textView.leadingAnchor.constraint(equalTo: view.safeAreaLayoutGuide.leadingAnchor),
            textView.trailingAnchor.constraint(equalTo: view.safeAreaLayoutGuide.trailingAnchor),
            notice.centerYAnchor.constraint(equalTo: view.centerYAnchor),
            notice.leadingAnchor.constraint(equalTo: view.layoutMarginsGuide.leadingAnchor),
            notice.trailingAnchor.constraint(equalTo: view.layoutMarginsGuide.trailingAnchor),
        ])
        load()
    }

    private func notify(_ text: String?, retryable: Bool = false) {
        status.text = text
        status.isHidden = text == nil
        retry.isHidden = !retryable
        textView.isHidden = text != nil
    }

    private func load() {
        notify("Loading…")
        let path = path
        model.load({ client -> (FileText, UIImage?) in
            let file = try client.readFile(path: path)
            guard let data = file.binary,
                  let source = CGImageSourceCreateWithData(data as CFData, nil) else { return (file, nil) }
            let options: [CFString: Any] = [
                kCGImageSourceCreateThumbnailFromImageAlways: true,
                kCGImageSourceCreateThumbnailWithTransform: true,
                kCGImageSourceThumbnailMaxPixelSize: 2048,
            ]
            let image = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary)
            return (file, image.map { UIImage(cgImage: $0) })
        }) { [weak self] result in
            guard let self else { return }
            switch result {
            case .success(let (file, image)):
                if let image {
                    notify(nil)
                    textView.isHidden = true
                    preview.image = image
                    preview.isAccessibilityElement = true
                    return
                }
                guard let text = file.text else {
                    notify("Binary file, \(ByteCountFormatter.string(fromByteCount: Int64(file.size), countStyle: .file))")
                    return
                }
                textView.text = text
                notify(nil)
            case .failure(let error):
                notify(inspectionMessage(error), retryable: true)
            }
        }
    }
}
