import UIKit

@MainActor
func presentRewind(from host: UIViewController, model: SessionModel) {
    guard host.presentedViewController == nil else { return }
    var choices: [RewindChoice] = []
    let picker = PickerViewController(
        title: "Rewind", noun: "rewind points", items: [], emptyText: "No prompts or replies to rewind to"
    ) { [weak host] item in
        guard let host, host.viewIfLoaded?.window != nil,
              let point = choices.first(where: { $0.id == item.id }) else { return }
        let prompt = !point.reply
        let whereTo = prompt ? "before this prompt" : "after this reply"
        let draft = prompt ? " The prompt returns to the composer." : ""
        let alert = UIAlertController(
            title: "Rewind \(whereTo)?",
            message: "\(item.title)\n\nLater messages will be removed from this conversation.\(draft) Files are not changed.",
            preferredStyle: .alert)
        alert.addAction(UIAlertAction(title: "Cancel", style: .cancel))
        alert.addAction(UIAlertAction(title: "Rewind", style: .destructive) { [weak host] _ in
            model.run({ try $0.rewindSession(id: item.id) }) { error in
                if let error, let host, host.viewIfLoaded?.window != nil {
                    presentError(error, from: host, title: "Rewind failed")
                }
            }
        })
        host.present(alert, animated: true)
    }
    picker.showLoading()
    presentSheet(picker, from: host)
    model.call({ try $0.rewindPoints() }) { [weak picker] result in
        switch result {
        case .failure(let error):
            picker?.setMessage(String(describing: error))
        case .success(let points):
            choices = points
            picker?.setItems(points.map { point in
                PickerItem(
                    id: point.id,
                    title: point.preview.isEmpty ? (point.reply ? "Reply" : "Image prompt") : point.preview,
                    subtitle: point.reply ? "After reply" : "Before prompt · Returns to composer",
                    symbol: point.reply ? "bubble.left" : "person")
            })
        }
    }
}
