import UIKit

/// A custom endpoint being added or edited, as the host's panel edits it: address, label, how it takes a key, and its
/// models. The draft stays on this device until Save writes it on the host; reading `/models` and saving are the host's.
final class EndpointController: AccountsFormController {
    private let id: String?
    private var endpoint: CustomEndpoint?
    private var envNote = ""

    init(host: SettingsHost, id: String?) {
        self.id = id
        super.init(host: host, title: id == nil ? "New endpoint" : "Edit endpoint", identifier: "settingsEndpoint")
    }

    required init?(coder: NSCoder) { fatalError() }

    override func load(done: @escaping (Result<[AccountsFormSection], Error>) -> Void) {
        if let endpoint {
            done(.success(build(endpoint.view())))
            return
        }
        let id = id
        host.load({ channel in
            if let id { return try channel.customEdit(id: id) }
            return try channel.customNew()
        }) { [weak self] result in
            guard let self else { return }
            done(result.map { draft in
                self.endpoint = draft
                return self.build(draft.view())
            })
        }
    }

    private func refresh() {
        guard let endpoint else { return }
        render(build(endpoint.view()))
    }

    private func limits(_ context: UInt32?, _ output: UInt32?) -> String {
        let part = { (name: String, value: UInt32?) in value.map { "\(name) \($0)" } }
        return [part("context", context), part("output", output)].compactMap { $0 }.joined(separator: " · ")
    }

    private func build(_ view: CustomView) -> [AccountsFormSection] {
        var fields: [AccountsFormRow] = [
            AccountsFormRow(title: "Provider id", value: view.id.isEmpty ? "Not set" : view.id, identifier: "settingsEndpointId",
                            kind: view.editing ? .info : .disclosure, monospaced: true) { [weak self] in
                guard !view.editing else { return }
                self?.editId(view.id)
            },
            AccountsFormRow(title: "Label", value: view.label.isEmpty ? "None" : view.label, identifier: "settingsEndpointLabel", kind: .disclosure) { [weak self] in
                self?.prompt(title: "Label", placeholder: "Shown in model lists", text: view.label, identifier: "settingsEndpointLabelField") {
                    self?.endpoint?.setLabel(label: $0)
                    self?.refresh()
                }
            },
            AccountsFormRow(title: "Base URL", value: view.baseUrl.isEmpty ? "Not set" : view.baseUrl, identifier: "settingsEndpointURL",
                            kind: .disclosure, monospaced: true) { [weak self] in
                self?.editBaseUrl(view.baseUrl)
            },
            AccountsFormRow(title: "Key", value: keyValue(view), identifier: "settingsEndpointKey", kind: .disclosure) { [weak self] in
                self?.chooseKey(view)
            },
        ]
        let discover: (Bool) -> Void = { [weak self] on in
            self?.endpoint?.setDiscover(on: on)
            self?.refresh()
        }
        fields.append(AccountsFormRow(title: "Discover models", identifier: "settingsEndpointDiscover", kind: .toggle(view.discover, discover)))
        var found = [AccountsFormSection(title: "Endpoint", rows: fields,
                                         footer: "The definition is written to \(view.providersPath); a key goes to \(view.authPath).")]

        var models: [AccountsFormRow] = [
            AccountsFormRow(title: "Read the endpoint's models", value: listingValue(view), identifier: "settingsEndpointCheck", kind: .action,
                            warning: view.listing == .failed) { [weak self] in
                self?.check()
            },
        ]
        for listed in view.listed {
            let note = listed.configured ? " · added" : ""
            models.append(AccountsFormRow(title: listed.id, value: limits(listed.context, listed.output) + note,
                                          identifier: "settingsEndpointListed-\(listed.id)", kind: .disclosure, monospaced: true) { [weak self] in
                if let configured = view.models.first(where: { $0.id == listed.id }) {
                    self?.editModel(configured.id, configured.context, configured.output)
                } else {
                    self?.addModel(listed.id, nil, nil)
                }
            })
        }
        found.append(AccountsFormSection(title: "Models", rows: models,
                                         footer: "A listed model is added with the limits the endpoint reports, else the defaults."))

        var added = view.models.map { model in
            AccountsFormRow(title: model.id, value: limits(model.context, model.output) + " · reasoning \(model.reasoning)",
                            identifier: "settingsEndpointModel-\(model.id)", kind: .disclosure, monospaced: true) { [weak self] in
                self?.editModel(model.id, model.context, model.output)
            }
        }
        added.append(AccountsFormRow(title: "Add a model by id…", identifier: "settingsEndpointAddModel", kind: .action) { [weak self] in
            self?.prompt(title: "Model id", message: "The id the endpoint names, e.g. org/model.", placeholder: "org/model", identifier: "settingsEndpointModelField", action: "Add") {
                self?.addModel($0, nil, nil)
            }
        })
        found.append(AccountsFormSection(title: "Added models", rows: added))

        found.append(AccountsFormSection(title: "", rows: [
            AccountsFormRow(title: view.editing ? "Save changes" : "Save endpoint", identifier: "settingsEndpointSave", kind: .action) { [weak self] in
                self?.saveEndpoint()
            },
        ], footer: view.missing))
        return found
    }

    private func keyValue(_ view: CustomView) -> String {
        if view.keySource.isEmpty { return "Not chosen" }
        return envNote.isEmpty ? view.keySource : "\(view.keySource) · \(envNote)"
    }

    private func listingValue(_ view: CustomView) -> String {
        switch view.listing {
        case .unread: return "Not read yet"
        case .read: return "\(view.listed.count) listed"
        case .failed: return view.listingMessage
        }
    }

    private func report(_ error: Error, title: String) {
        presentFailure(error, title: title)
        refresh()
    }

    private func editId(_ current: String) {
        prompt(title: "Provider id", message: "Lowercase letters, digits, - and _. Models are named id/model.", placeholder: "my-endpoint",
               text: current, identifier: "settingsEndpointIdField") { [weak self] text in
            do { try self?.endpoint?.setId(id: text.trimmingCharacters(in: .whitespaces)) } catch { self?.report(error, title: "Provider id") }
            self?.refresh()
        }
    }

    private func editBaseUrl(_ current: String) {
        prompt(title: "Base URL", message: "https://…, or http:// only to this machine. /v1 is never added for you.", placeholder: "https://host/v1",
               text: current, identifier: "settingsEndpointURLField") { [weak self] text in
            do { try self?.endpoint?.setBaseUrl(url: text.trimmingCharacters(in: .whitespaces)) } catch { self?.report(error, title: "Base URL") }
            self?.envNote = ""
            self?.refresh()
        }
    }

    private func chooseKey(_ view: CustomView) {
        let alert = UIAlertController(title: "How does it take a key?", message: view.keySource.isEmpty ? nil : "Now: \(view.keySource)", preferredStyle: .alert)
        alert.addAction(UIAlertAction(title: "Paste a key…", style: .default) { [weak self] _ in
            self?.prompt(title: "Key", message: "Stored on the host. It is never shown again.", placeholder: "Paste the key", secret: true, identifier: "settingsEndpointKeyField", action: "Use") {
                self?.setKey(.literal, $0)
            }
        })
        alert.addAction(UIAlertAction(title: "Environment variable…", style: .default) { [weak self] _ in
            self?.prompt(title: "Variable", message: "The host reads it when the key is needed.", placeholder: "MY_API_KEY", identifier: "settingsEndpointKeyField", action: "Use") {
                self?.setKey(.env, $0)
            }
        })
        alert.addAction(UIAlertAction(title: "Command…", style: .default) { [weak self] _ in
            self?.prompt(title: "Command", message: "The host runs it and reads the key from its output.", placeholder: "pass show my-endpoint", identifier: "settingsEndpointKeyField", action: "Use") {
                self?.setKey(.command, $0)
            }
        })
        alert.addAction(UIAlertAction(title: "No key needed", style: .default) { [weak self] _ in self?.setKey(.keyless, "") })
        alert.addAction(UIAlertAction(title: "Cancel", style: .cancel))
        present(alert, animated: true)
    }

    private func setKey(_ kind: CustomKeyKind, _ text: String) {
        envNote = ""
        do { try endpoint?.setKey(kind: kind, text: text) } catch {
            report(error, title: "Key")
            return
        }
        refresh()
        guard kind == .env, let source = endpoint?.view().keySource else { return }
        host.load({ channel in try channel.customEnvSet(name: String(source.dropFirst())) }) { [weak self] result in
            guard let self, source == endpoint?.view().keySource else { return }
            switch result {
            case .success(let isSet):
                envNote = isSet ? "set on the host" : "not set on the host"
                refresh()
            case .failure(let error):
                presentFailure(error, title: "Could not check the variable")
            }
        }
    }

    private func addModel(_ id: String, _ context: UInt32?, _ output: UInt32?) {
        do { try endpoint?.saveModel(id: id, context: context, output: output) } catch { presentFailure(error, title: "Model") }
        refresh()
    }

    private func editModel(_ id: String, _ context: UInt32?, _ output: UInt32?) {
        let alert = UIAlertController(title: id, message: "Context window and output limit, in tokens.", preferredStyle: .alert)
        for (placeholder, value, identifier) in [("Context window", context, "settingsEndpointContextField"), ("Output limit", output, "settingsEndpointOutputField")] {
            alert.addTextField { field in
                field.placeholder = placeholder
                field.text = value.map { String($0) }
                field.keyboardType = .numberPad
                field.accessibilityIdentifier = identifier
            }
        }
        alert.addAction(UIAlertAction(title: "Cancel", style: .cancel))
        alert.addAction(UIAlertAction(title: "Remove model", style: .destructive) { [weak self] _ in
            self?.confirm(title: "Remove \(id)?", message: "It is removed from the draft. The host is unchanged until you save the endpoint.", action: "Remove") { [weak self] in
                self?.endpoint?.removeModel(id: id)
                self?.refresh()
            }
        })
        alert.addAction(UIAlertAction(title: "Reasoning and prices", style: .default) { [weak self] _ in
            guard let self, let endpoint else { return }
            do {
                let options = try endpoint.modelOptions(id: id)
                navigationController?.pushViewController(EndpointModelController(host: host, endpoint: endpoint, id: id, options: options), animated: true)
            } catch { presentFailure(error, title: "Model options") }
        })
        alert.addAction(UIAlertAction(title: "Save", style: .default) { [weak self, weak alert] _ in
            guard let self else { return }
            let typed = (alert?.textFields ?? []).map { ($0.text ?? "").trimmingCharacters(in: .whitespaces) }
            let limits = typed.map { UInt32($0) }
            guard typed.count == 2, zip(typed, limits).allSatisfy({ $0.0.isEmpty || $0.1 != nil }) else {
                presentNotice(title: "Model limits", message: "Enter positive numbers of tokens.")
                return
            }
            addModel(id, limits[0], limits[1])
        })
        present(alert, animated: true)
    }

    private func check() {
        guard let endpoint else { return }
        perform("Could not read the models", work: { channel in try channel.customCheck(endpoint: endpoint) }) { [weak self] checked in
            switch checked.kind {
            case .listed: break
            case .failed:
                self?.presentNotice(title: "The endpoint did not list its models", message: "\(checked.message). The endpoint can still be saved.")
            case .rejected, .credential:
                self?.envNote = ""
                self?.presentNotice(title: "The key was not accepted", message: "\(checked.message). Nothing was saved; choose the key again.")
            }
        }
    }

    private func saveEndpoint() {
        guard let endpoint else { return }
        let id = endpoint.view().id
        perform("Could not save the endpoint", work: { channel -> (CustomSaved, CustomEndpoint?) in
            let saved = try channel.customSave(endpoint: endpoint)
            let fresh = saved.written ? (try? channel.customEdit(id: id)) : nil
            return (saved, fresh)
        }) { [weak self] saved, fresh in
            if let fresh { self?.endpoint = fresh }
            if saved.saved {
                self?.presentNotice(title: "Endpoint saved", message: "Use it from Models, or pick one of its models in a session.") {
                    self?.navigationController?.popViewController(animated: true)
                }
            } else {
                let kept = saved.written ? "The definition was saved, but its key was not. " : "Nothing was saved. "
                self?.presentNotice(title: "Could not finish saving", message: kept + saved.message) {
                    if saved.written { self?.navigationController?.popViewController(animated: true) }
                }
            }
        }
    }
}
