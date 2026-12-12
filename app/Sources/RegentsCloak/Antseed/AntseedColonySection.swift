import CloakAntseed
import CloakChat
import SwiftUI

struct AntseedColonySection: View {
    let mode: AntseedMode
    let chatModelID: String?
    let openModels, openChat: () -> Void

    @State private var refreshing = false
    @State private var probe: Task<Void, Never>?
    @State private var probeResult: String?
    @State private var chatHandoff: Task<Void, Never>?
    private var worker: ColonyWorker { mode.colony }
    private var chosen: AntseedLocalModel? { mode.localModels.first { $0.id == worker.plan.modelID } }
    private var chat: AntseedLocalModel? { mode.localModels.first { $0.id == chatModelID } }

    var body: some View {
        Section("Colony") {
            ViewThatFits(in: .horizontal) {
                HStack { phase; Spacer(); actions }
                VStack(alignment: .leading, spacing: 8) {
                    phase
                    HStack { actions }
                }
            }
            if let message = worker.message {
                Label(message, systemImage: "exclamationmark.triangle").font(.callout).fixedSize(horizontal: false, vertical: true)
            }
            if !worker.active {
                if let reason = worker.readiness(model: chosen) { note(reason) }
                else {
                    note("Start saves this setup and runs the worker outside Tor and Cloak’s sandbox. The worker creates or reuses its key and signs in to the pool. Sharing continues outside this tab until stopped.")
                }
            } else if let session = worker.session, worker.phase != .starting {
                LabeledContent("Service", value: session.plan.service)
                LabeledContent("Pool", value: session.plan.pool)
                LabeledContent("Model", value: "\(session.model.model) · \(session.model.server)")
                if chosen == nil { note("Model missing. Stop sharing, restart your model server and refresh.", warning: true) }
                if let share = session.share, worker.phase == .sharing {
                    LabeledContent("Worker share", value: "\(share)% reported by pool")
                }
                if worker.phase == .retrying { note("The worker is retrying. Stop to edit the pool address.") }
            }
        }.onDisappear { chatHandoff?.cancel() }
        if !worker.active || worker.installation != nil { setup }
        if !worker.active {
            model
            pool
        }
        if let session = worker.session, worker.phase != .starting {
            activity(session)
            estimates(session)
        }
    }

    @ViewBuilder private var actions: some View {
        if worker.active {
            if worker.phase == .stopping {
                ProgressView().controlSize(.small).accessibilityLabel("Stopping")
            } else {
                if worker.phase == .sharing, let chat, worker.session?.model == chat {
                    Button("Stop and Chat") {
                        chatHandoff = Task {
                            await worker.stop()
                            if !Task.isCancelled, worker.phase == .stopped { openChat() }
                        }
                    }.help("Stop Colony and return to this model in Cloak Chat.")
                }
                Button(stopTitle, role: .destructive) { Task { await worker.stop() } }
                    .accessibilityIdentifier("colony.stop")
            }
        } else {
            Button(worker.phase == .failed ? "Retry Sharing" : "Start Sharing") {
                if let chosen { worker.start(model: chosen) }
            }.buttonStyle(.cloakProminent)
                .disabled(worker.readiness(model: chosen) != nil || probe != nil || refreshing)
                .accessibilityIdentifier("colony.start")
        }
    }

    private var stopTitle: String {
        switch worker.phase {
        case .starting, .connecting, .waiting, .retrying: "Cancel"
        case .stopUnconfirmed: "Retry Stop"
        default: "Stop Sharing"
        }
    }

    @ViewBuilder private var phase: some View {
        switch worker.phase {
        case .idle: StatusPill("Off", .off)
        case .starting: StatusPill("Checking setup", .working)
        case .connecting: StatusPill("Connecting", .working)
        case .waiting: StatusPill("Awaiting pool", .working)
        case .sharing: StatusPill("Service accepted", .ready)
        case .retrying: StatusPill("Reconnecting", .working)
        case .stopping: StatusPill("Stopping", .working)
        case .stopUnconfirmed: StatusPill("Stop unconfirmed", .blocked)
        case .stopped: StatusPill("Stopped", .off)
        case .failed: StatusPill("Failed", .blocked)
        }
    }

    private var setup: some View {
        Section("Pool worker") {
            LabeledContent("Antseed") {
                HStack {
                    if worker.checking { ProgressView().controlSize(.small).accessibilityLabel("Checking worker") }
                    else if let issue = worker.installation { StatusPill(issue.words, .attention) }
                    else if worker.installed { StatusPill("Installed", .ready) }
                    Button("Check Again") { Task { await worker.checkInstallation() } }
                        .disabled(worker.checking).accessibilityIdentifier("colony.check")
                }
            }
            if let issue = worker.installation {
                if let detail = issue.detail { note(detail) }
                Copyable(text: Antseed.colonyInstall)
                DownloadSourceLink(url: Antseed.colonyPackage)
            }
        }
    }

    private var model: some View {
        @Bindable var worker = mode.colony
        return Section("Local model") {
            if !mode.localModels.isEmpty {
                Picker("Model", selection: $worker.plan.modelID) {
                    Text("Choose").tag("")
                    if !worker.plan.modelID.isEmpty && chosen == nil { Text("Unavailable").tag(worker.plan.modelID) }
                    ForEach(mode.localModels) { Text("\($0.model) · \($0.server)").tag($0.id) }
                }.accessibilityIdentifier("colony.model")
            } else {
                note("Start a chat model in Ollama, LM Studio or TensorFold, then refresh.")
            }
            HStack {
                if let chat, chosen != chat {
                    Button("Use Chat Model") { worker.plan.modelID = chat.id }
                        .help("\(chat.model) · \(chat.server)").accessibilityIdentifier("colony.chat")
                } else if chosen != nil && chosen == chat { StatusPill("Chat model", .ready) }
                Spacer()
                Button("Open Models", action: openModels)
                Button(refreshing ? "Refreshing…" : "Refresh") {
                    refreshing = true
                    Task { await mode.refreshModels(); refreshing = false }
                }.disabled(refreshing).accessibilityIdentifier("colony.refresh")
            }
            if let chosen {
                LabeledContent("Server", value: "\(chosen.baseURL) · \(chosen.model)")
                HStack {
                    if probe != nil {
                        ProgressView().controlSize(.small).accessibilityLabel("Testing model")
                        Button("Cancel") { cancelProbe() }.accessibilityIdentifier("colony.cancelProbe")
                    } else {
                        Button("Test Model") { test(chosen) }.accessibilityIdentifier("colony.test")
                    }
                    note(probeResult ?? "Sends “Reply OK” to this server. No pool connection.")
                }
                note("This server receives decrypted prompts. Its plugins or remote routes may send them off this Mac.")
            }
        }
        .onChange(of: chosen) { cancelProbe() }
        .onDisappear { cancelProbe() }
    }

    private var pool: some View {
        @Bindable var worker = mode.colony
        return Section("Pool") {
            TextField("Address", text: $worker.plan.pool, prompt: Text("wss://pool.example.org"), axis: .vertical)
                .autocorrectionDisabled().accessibilityIdentifier("colony.pool")
            TextField("Service", text: $worker.plan.service, prompt: Text("Name from pool operator"), axis: .vertical)
                .autocorrectionDisabled().accessibilityIdentifier("colony.service")
            Picker("Network", selection: $worker.plan.chain) {
                Text("Base").tag(ColonyPlan.Chain.base)
                Text("Base Sepolia").tag(ColonyPlan.Chain.test)
            }
            Stepper(value: $worker.plan.freePerHour, in: 0...Int.max) {
                LabeledContent("Free requests", value: worker.plan.freePerHour == 0 ? "Off" : "Up to \(worker.plan.freePerHour) per hour")
            }.accessibilityIdentifier("colony.free")
            note("The worker takes one request at a time. Free pools need a limit above zero. It resets on restart. Checks can still run.")
            DisclosureGroup("Model revision") {
                TextField("Pin", text: $worker.plan.pin, prompt: Text("owner/model@commit"), axis: .vertical).autocorrectionDisabled()
                note("Only declare a revision you verified locally. Cloak cannot attest the model or device.")
            }
        }
    }

    private func activity(_ session: ColonyWorker.Session) -> some View {
        Section(worker.active ? "Session" : "Last session") {
            LabeledContent("Request starts", value: "Channel \(session.metered) · Free \(session.free) · Checks \(session.checks)")
            note("The worker reports starts only. It does not report completions, token counts or GPU usage.")
            DisclosureGroup("Activity") {
                VStack(alignment: .leading, spacing: 6) {
                    ForEach(session.events) { event in
                        HStack(alignment: .firstTextBaseline, spacing: 10) {
                            Text(event.date, format: .dateTime.hour().minute().second())
                                .monospacedDigit().foregroundStyle(.secondary)
                            Text(event.text)
                        }
                    }
                }.font(.callout).frame(maxWidth: .infinity, alignment: .leading)
                    .fixedSize(horizontal: false, vertical: true).padding(.vertical, 6)
            }
        }
    }

    private func estimates(_ session: ColonyWorker.Session) -> some View {
        Section("Pool estimates") {
            LabeledContent(worker.active ? "Source" : "Last pool", value: session.plan.pool)
            if let address = session.address {
                LabeledContent("Worker") { Copyable(text: address) }
                if let report = worker.estimate {
                    LabeledContent("Today", value: "\(report.today) USDC")
                    LabeledContent("7 days", value: "\(report.week) USDC")
                    LabeledContent("All time", value: "\(report.total) USDC")
                    LabeledContent("Total requests", value: report.requests.formatted())
                    LabeledContent("Last report") { Text(report.readAt, format: .dateTime.month().day().hour().minute().second()) }
                }
                if let issue = worker.estimateProblem { note(issue, warning: true) }
                if worker.reading {
                    HStack {
                        ProgressView().controlSize(.small)
                        Text(worker.cancellingReport ? "Cancelling…" : "Requesting report…")
                        Spacer()
                        Button("Cancel") { worker.cancelEstimate() }.disabled(worker.cancellingReport).accessibilityIdentifier("colony.cancelReport")
                    }
                } else if worker.canRequestEstimate {
                    Button(worker.estimateProblem == nil ? "Get Report" : "Retry Report") { worker.refreshEstimate() }
                        .accessibilityIdentifier("colony.report")
                }
                if !worker.installed { note("Reinstall the worker to request a report.") }
                note("Get Report signs a separate request with the worker key. Figures are pool estimates. Payout links, claims and verified balances are unavailable here.")
            } else {
                note("The worker has not reported its address.")
            }
        }
    }

    private func note(_ text: String, warning: Bool = false) -> some View {
        Text(text).font(.callout).foregroundStyle(warning ? Color.orange : Color.secondary)
            .fixedSize(horizontal: false, vertical: true)
    }

    private func cancelProbe() {
        probe?.cancel(); probe = nil; probeResult = nil
    }

    private func test(_ model: AntseedLocalModel) {
        guard let url = URL(string: model.baseURL) else { return }
        probeResult = nil
        probe = Task {
            let request = Data(#"{"messages":[{"role":"user","content":"Reply OK"}],"max_tokens":128}"#.utf8)
            let start = Date()
            let data = try? await LocalServerDiscovery.complete(baseURL: url, modelID: model.model, body: request, timeout: 45)
            guard !Task.isCancelled else { return }
            probe = nil
            struct Answer: Decodable {
                struct Choice: Decodable { struct Message: Decodable { let content: String }; let message: Message }
                let choices: [Choice]
                struct Usage: Decodable { let prompt_tokens, completion_tokens: Int }
                let usage: Usage?
            }
            guard let data, let reply = try? JSONDecoder().decode(Answer.self, from: data),
                  reply.choices.first?.message.content.isEmpty == false else {
                probeResult = "No visible reply within 128 tokens and 45 seconds. Reasoning models may need more. Check the server and retry."
                return
            }
            let timing = Date().timeIntervalSince(start).formatted(.number.precision(.fractionLength(1)))
            let usage = reply.usage.map { " · \($0.prompt_tokens) in · \($0.completion_tokens) out" } ?? ""
            probeResult = "Test reply in \(timing) s\(usage)"
        }
    }
}
