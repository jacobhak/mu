import UIKit

/// One model set: what it defaults to, and the host's own switch, rename and delete.
func makeSetScreen(host: SettingsHost, name: String) -> UIViewController {
    ModelsTableViewController(title: name, identifier: "settingsSetScreen") { screen, done in
        host.load({ try $0.modelsSets() }, done: { result in
            switch result {
            case .failure(let error): done(.failure(error))
            case .success(let found):
                guard let row = found.sets.first(where: { $0.name == name }) else {
                    screen.navigationController?.popViewController(animated: true)
                    done(.success([]))
                    return
                }
                done(.success(setSections(row, host: host, screen: screen)))
            }
        })
    }
}

private func setSections(_ row: ModelsSetRow, host: SettingsHost, screen: ModelsTableViewController) -> [ModelsSection] {
    let name = row.name
    var actions: [ModelsRow] = []
    if !row.active {
        actions.append(ModelsRow(title: "Switch to this set", detail: "Roles resolve through it from now on", identifier: "settingsSetSwitch") { [weak screen] in
            guard let screen else { return }
            modelsRun(host, from: screen, title: "Could not switch", { try $0.modelsSwitchSet(name: name) }) { switched in
                modelsAlert("Model set \(name) is active", switchedText(name, switched), from: screen) { screen.reload() }
            }
        })
    }
    if row.active {
        actions.append(ModelsRow(title: "Edit default model…", detail: "Edit @default for this set", identifier: "settingsSetEditDefault", chevron: true) { [weak screen] in
            guard let screen else { return }
            modelsRun(host, from: screen, title: "Could not read roles", { try $0.modelsRoleTable() }) { table in
                guard table.set == name, let role = table.roles.first(where: { $0.name == "default" }) else {
                    screen.reload()
                    return
                }
                let editor = makeRoleEditor(host: host, table: table, role: role)
                screen.navigationController?.pushViewController(editor, animated: true)
            }
        })
    }
    actions.append(ModelsRow(title: "Rename…", identifier: "settingsSetRename") { [weak screen] in
        guard let screen else { return }
        modelsPrompt("Rename \(name)", message: "A letter, then letters, digits, - or _", text: name, placeholder: "name",
                     fieldIdentifier: "settingsSetRenameField", action: "Rename", from: screen) { new in
            modelsRun(host, from: screen, title: "Could not rename", { try $0.modelsRenameSet(old: name, new: new) }) { _ in
                screen.navigationController?.popViewController(animated: true)
            }
        }
    })
    if !row.active {
        actions.append(ModelsRow(title: "Delete set…", identifier: "settingsSetDelete", destructive: true) { [weak screen] in
            guard let screen else { return }
            modelsConfirm("Delete model set \(name)?", "Its role assignments and failover alternatives are removed. This cannot be undone.",
                          action: "Delete", from: screen) {
                modelsRun(host, from: screen, title: "Could not delete \(name)", { try $0.modelsDeleteSet(name: name) }) { _ in
                    screen.navigationController?.popViewController(animated: true)
                }
            }
        })
    }
    return [
        ModelsSection(title: "Model set", rows: [
            ModelsRow(title: "Default model", detail: row.default ?? "(none)", identifier: "settingsSetDefault", monospaced: row.default != nil),
            ModelsRow(title: "Status", detail: row.active ? "Active" : "Not active", identifier: "settingsSetStatus"),
        ]),
        ModelsSection(title: "", rows: actions),
    ]
}

/// What the host says the switch changed: the mode's model when there is one, else the set's default.
func switchedText(_ name: String, _ switched: ModelsSwitched) -> String {
    if let mode = switched.modeModel { return "The active mode now serves \(mode)." }
    if let model = switched.default { return "Default model: \(model)." }
    return "Model set \(name) has no default model."
}

/// What a pi or omp import would copy, and the import itself after a confirmation.
func makeImportScreen(host: SettingsHost, source: String) -> UIViewController {
    ModelsTableViewController(title: "Import from \(source)", identifier: "settingsImportScreen") { screen, done in
        host.load({ try $0.modelsImportOffers() }, done: { [weak screen] result in
            switch result {
            case .failure(let error): done(.failure(error))
            case .success(let offers):
                guard let offer = offers.first(where: { $0.source == source }) else {
                    done(.success([ModelsSection(title: "", rows: [
                        ModelsRow(title: "Nothing to import", detail: "No \(source) setup is found", identifier: "settingsImportNone"),
                    ])]))
                    return
                }
                let lines = offer.lines.enumerated().map { index, line in
                    ModelsRow(title: line, identifier: "settingsImportLine-\(index)")
                }
                let run = ModelsRow(title: "Import from \(source)", detail: "Into \(offer.modelsPath)", identifier: "settingsImportRun") { [weak screen] in
                    guard let screen else { return }
                    modelsConfirm("Import from \(source)?", "Copies the setup listed above into \(offer.modelsPath). Anything mu already has is kept.",
                                  action: "Import", from: screen, destructive: false) {
                        modelsRun(host, from: screen, title: "Could not import", { try $0.modelsImport(source: source, preview: offer.preview) }) { imported in
                            var text = imported.lines.joined(separator: "\n")
                            if !imported.failed.isEmpty { text += "\n\nCould not write:\n" + imported.failed.joined(separator: "\n") }
                            text += "\n\nModels file: \(imported.path)."
                            modelsAlert("Imported from \(source)", text, from: screen) {
                                screen.navigationController?.popViewController(animated: true)
                            }
                        }
                    }
                }
                done(.success([
                    ModelsSection(title: "What would be copied", rows: lines),
                    ModelsSection(title: "", rows: [run]),
                ]))
            }
        })
    }
}
