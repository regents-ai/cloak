import AppKit
import CloakAntseed
import CloakChat
import SwiftUI
import UniformTypeIdentifiers

struct AntseedColonySection: View {
    let mode: AntseedMode
    let chatModelID: String?
    let openModels: () -> Void
    let openChat: (String?) -> Void
    var openPrivateFunds: () -> Void = {}

    @State private var refreshing = false
    @State private var probe: Task<Void, Never>?
    @State private var probeResult: String?
    @State private var chatHandoff: Task<Void, Never>?
    @State private var joinImportMessage: String?
    @State private var joinImportIsError = false
    @State private var payoutWalletInput = ""
    @State private var copiedDiagnostics = false

    private var worker: ColonyWorker { mode.colony }
    private var chosen: AntseedLocalModel? { mode.localModels.first { $0.id == worker.plan.modelID } }
    private var chat: AntseedLocalModel? { mode.localModels.first { $0.id == chatModelID } }

    var body: some View {
        Section("Colony") {
            AntseedAdaptiveRow {
                phase
            } trailing: {
                TMFlowLayout(spacing: 8) { actions }
            }
            if let collision = worker.externalColony.collisionNotice {
                AntseedAdaptiveRow {
                    warningLabel(collision, symbol: "exclamationmark.triangle.fill")
                } trailing: {
                    Button("Re-check") { worker.refreshEnvironmentDiagnostics(model: chosen) }
                        .controlSize(.small).fixedSize().accessibilityIdentifier("colony.recheckExternal")
                }
            }
            if let verdict = worker.poolCodeVerdict, let notice = verdict.notice {
                warningLabel(notice)
            }
            if let message = worker.message {
                warningLabel(message)
            }
            if (worker.phase == .connecting || worker.phase == .retrying || worker.probePoolError != nil),
               let vpnHint = worker.networkConflicts.diagnosticHint {
                warningLabel(vpnHint, symbol: "network.badge.shield.half.filled")
            }
            hostReadinessRow
            if !worker.active {
                if let reason = worker.readiness(model: chosen) {
                    note(reason)
                } else {
                    note(
                        "Built directly into Cloak — no Antseed Colony app or Node.js required. Uses direct wss:// outside Tor "
                            + "with end-to-end encryption to this Mac, and pauses automatically if Cloak local AI needs memory."
                    )
                }
            } else if let session = worker.session, worker.phase != .starting {
                AntseedKeyValueRow(title: "Service", value: session.plan.service, monospaced: true, ltr: true)
                AntseedKeyValueRow(title: "Pool", value: session.plan.pool, monospaced: true, ltr: true)
                AntseedKeyValueRow(title: "Model", value: "\(session.model.model) · \(session.model.server)")
                if let leaseBytes = worker.activeLeaseBytes {
                    AntseedKeyValueRow(
                        title: "Memory lease",
                        value: "\(ColonyMemorySizing.formattedGiB(leaseBytes)) reserved (Memory Governor)",
                        allowTruncation: false
                    ).monospacedDigit()
                }
                if !mode.localModels.contains(session.model) {
                    note("Model missing. Stop sharing, restart your model server and refresh.", warning: true)
                }
                if let share = session.share?.trimmingCharacters(in: .whitespacesAndNewlines), !share.isEmpty,
                   worker.phase == .sharing || worker.phase == .paused {
                    let pct = Double(share).flatMap { $0.isFinite ? min(max($0, 0), 100).formatted(.number.precision(.fractionLength(0...2))) : nil } ?? share
                    AntseedKeyValueRow(title: "Worker share", value: "\(pct)% reported by pool", allowTruncation: false).monospacedDigit()
                }
                if let prot = worker.protection { note(prot.summary) }
                if worker.phase == .retrying { note("Reconnecting to pool. Stop to edit pool settings.") }
            }
            diagnosticsRow
        }
        .onDisappear { chatHandoff?.cancel() }
        .onChange(of: worker.plan.trimmedPool) { worker.clearStalePoolProbeIfNeeded() }

        if !worker.active {
            AntseedActionGuideSection(
                steps: AntseedActionGraph.colonySteps(
                    worker: worker,
                    localModels: mode.localModels,
                    chosenModel: chosen,
                    chatModel: chat,
                    downloadedModels: mode.downloadedModels
                ),
                onIntent: handleColonyIntent
            )
        }

        if let issue = worker.installation {
            Section("Built-in worker identity") {
                LabeledContent("Status") {
                    TMFlowLayout(spacing: 8) {
                        CalmStatusLabel(issue.words, .attention)
                        Button("Retry") { Task { await worker.checkInstallation() } }
                            .disabled(worker.checking).fixedSize().accessibilityIdentifier("colony.check")
                    }
                }
                if let detail = issue.detail { note(detail, warning: true) }
            }
        }
        if !worker.active {
            pool
            model
        }
        if let session = worker.session, worker.phase != .starting {
            activity(session)
            estimates(session)
            if worker.poolCodeVerdict == .verified { payoutSection }
        }
    }

    @ViewBuilder private var actions: some View {
        if worker.active {
            if worker.phase == .stopping {
                ProgressView().controlSize(.small).accessibilityLabel("Stopping")
            } else {
                if worker.phase == .sharing {
                    Button("Pause") { worker.pause() }
                        .help("Temporarily stop accepting new requests without dropping the pool connection.")
                        .fixedSize().accessibilityIdentifier("colony.pause")
                } else if worker.phase == .paused {
                    Button("Resume") { worker.resume() }
                        .buttonStyle(.cloakProminent).fixedSize().accessibilityIdentifier("colony.resume")
                }
                if (worker.phase == .sharing || worker.phase == .paused), let chat, worker.session?.model == chat {
                    Button("Stop and Chat") {
                        let activeModelID = worker.session?.model.id
                        chatHandoff?.cancel()
                        chatHandoff = Task {
                            await worker.stop()
                            if !Task.isCancelled, worker.phase == .stopped { openChat(activeModelID) }
                        }
                    }.help("Stop Colony and return to this model in Cloak Chat.").fixedSize()
                }
                Button(stopTitle, role: .destructive) { Task { await worker.stop() } }
                    .fixedSize().accessibilityIdentifier("colony.stop")
            }
        } else {
            Button(worker.phase == .failed ? "Retry Sharing" : "Start Sharing") {
                if let chosen { worker.start(model: chosen) }
            }.buttonStyle(.cloakProminent).fixedSize()
                .disabled(worker.readiness(model: chosen) != nil || probe != nil || refreshing)
                .accessibilityIdentifier("colony.start")
            Button("Connected Apps", systemImage: "app.connected.to.app.below.fill") {
                AppDelegate.current?.showAgents()
            }
            .fixedSize()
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
        case .idle: CalmStatusLabel("Built-in · Off", .off)
        case .starting: CalmStatusLabel("Starting", .working)
        case .connecting: CalmStatusLabel("Connecting", .working)
        case .waiting: CalmStatusLabel("Handshaking", .working)
        case .sharing: CalmStatusLabel("Sharing (E2EE)", .ready)
        case .paused: CalmStatusLabel("Paused", .attention)
        case .retrying: CalmStatusLabel("Reconnecting", .working)
        case .stopping: CalmStatusLabel("Stopping", .working)
        case .stopUnconfirmed: CalmStatusLabel("Stop unconfirmed", .blocked)
        case .stopped: CalmStatusLabel("Stopped", .off)
        case .failed: CalmStatusLabel("Failed", .blocked)
        }
    }

    private var pool: some View {
        @Bindable var worker = mode.colony
        let importBtn = Button("Import Join File (.command / .zip)…") { openJoinFilePanel() }
            .fixedSize().accessibilityIdentifier("colony.importJoin")
        let probeControls: some View = Group {
            if worker.probingPool {
                ProgressView().controlSize(.small).accessibilityLabel("Inspecting pool")
                Button("Cancel") { worker.cancelPoolProbe() }.fixedSize()
            } else {
                Button("Inspect Pool Models") { worker.probePoolOffers() }
                    .disabled(worker.plan.poolProblem != nil)
                    .fixedSize().accessibilityIdentifier("colony.inspectPool")
            }
        }
        return Section("Pool") {
            TMFlowLayout(spacing: 8) {
                importBtn
                probeControls
            }
            if let msg = joinImportMessage { note(msg, warning: joinImportIsError) }
            if let err = worker.probePoolError { note(err, warning: true) }

            TextField("Address", text: $worker.plan.pool, prompt: Text("wss://pool.example.org"), axis: .vertical)
                .lineLimit(1...3)
                .autocorrectionDisabled().environment(\.layoutDirection, .leftToRight).accessibilityIdentifier("colony.pool")
            if !worker.plan.trimmedPool.isEmpty, let prob = worker.plan.poolProblem { note(prob, warning: true) }

            if !worker.poolOffers.isEmpty {
                VStack(alignment: .leading, spacing: 6) {
                    TMFlowLayout(spacing: 6) {
                        Text("Models accepted by pool (\(worker.poolOffers.count.formatted()))")
                            .font(.subheadline.weight(.medium)).monospacedDigit()
                        if worker.poolIsFreePool { CalmStatusLabel("Free pool", .ready) }
                    }
                    AntseedBoundedList(count: worker.poolOffers.count, threshold: 8, height: 150, spacing: 6) {
                        TMFlowLayout(spacing: 6) {
                            ForEach(worker.poolOffers) { offer in
                                let fits = offer.fitsHostMemory()
                                let selected = worker.plan.trimmedService == offer.service
                                let hint = offer.estimatedMinMemoryGiB.map { " (\($0)GB+)" } ?? ""
                                Button {
                                    worker.applyOffer(offer)
                                } label: {
                                    Label {
                                        Text(verbatim: "\(offer.service)\(hint)")
                                            .lineLimit(1)
                                            .truncationMode(.middle)
                                            .frame(maxWidth: 220, alignment: .leading)
                                            .environment(\.layoutDirection, .leftToRight)
                                    } icon: {
                                        Image(systemName: selected ? "checkmark.circle.fill" : (fits ? "cpu" : "exclamationmark.triangle"))
                                    }
                                }
                                .buttonStyle(.bordered)
                                .tint(selected ? .accentColor : (fits ? .secondary : .orange))
                                .disabled(!fits)
                                .help(
                                    fits
                                        ? "\(offer.service) · \(offer.model)"
                                        : "Needs ~\(offer.estimatedMinMemoryGiB ?? 0) GB unified memory on this Mac (\(offer.service))."
                                )
                            }
                        }
                    }
                }
            }

            TextField("Service", text: $worker.plan.service, prompt: Text("Name from pool operator (e.g. qwen3.5-9b)"), axis: .vertical)
                .lineLimit(1...3)
                .autocorrectionDisabled().environment(\.layoutDirection, .leftToRight).accessibilityIdentifier("colony.service")
            if !worker.plan.trimmedService.isEmpty, let prob = worker.plan.serviceProblem { note(prob, warning: true) }

            Picker("Network", selection: $worker.plan.chain) {
                Text("Base").tag(ColonyPlan.Chain.base)
                Text("Base Sepolia").tag(ColonyPlan.Chain.test)
            }
            Stepper(value: $worker.plan.freePerHour, in: 0...10_000, step: 10) {
                let freeLabel = worker.plan.freePerHour == 0 ? "Off" : "Up to \(worker.plan.freePerHour.formatted()) per hour"
                AntseedKeyValueRow(title: "Free requests", value: freeLabel, allowTruncation: false).monospacedDigit()
            }.accessibilityIdentifier("colony.free")
            let freeQuotaCopy = worker.plan.freePerHour == 1
                ? "Serves up to 1 free buyer request per hour (one at a time). Pool health checks always run."
                : "Serves up to \(worker.plan.freePerHour.formatted()) free buyer requests per hour "
                    + "(one at a time). Pool health checks always run."
            note(
                worker.plan.freePerHour == 0
                    ? "Free requests are off — Free pools need a limit > 0 to send traffic."
                    : freeQuotaCopy,
                warning: worker.plan.freePerHour == 0
            )

            DisclosureGroup("Model revision & custom RPC") {
                poolField("Pin", text: $worker.plan.pin, prompt: "owner/model@40-char-commit",
                          trimmed: worker.plan.trimmedPin, problem: worker.plan.pinProblem)
                poolField("Custom RPC (optional)", text: $worker.plan.customRPC, prompt: "https://base.gateway.tenderly.co",
                          trimmed: worker.plan.trimmedCustomRPC, problem: worker.plan.rpcProblem)
                poolField("Channels contract (optional)", text: $worker.plan.channelsOverride, prompt: "0x…",
                          maxLines: 2, trimmed: worker.plan.trimmedChannelsOverride, problem: worker.plan.channelsProblem)
                note("Importing a .command Join file reads flags as plain text — Cloak never executes shell scripts.")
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
                    ForEach(mode.localModels) {
                        Text(verbatim: "\($0.model) · \($0.server)")
                            .lineLimit(1)
                            .truncationMode(.middle)
                            .tag($0.id)
                    }
                }.accessibilityIdentifier("colony.model")
            } else {
                note(
                    "Start a chat model in Cloak’s local mlx-serve / llama-server, Ollama, LM Studio, "
                        + "Basalt Mac, or TensorFold, then refresh."
                )
            }
            AntseedDownloadedModelsStrip(mode: mode) { started in
                worker.plan.modelID = started.id
            }
            let chatAction: some View = Group {
                if let chat, chosen != chat {
                    Button("Use Chat Model") { worker.plan.modelID = chat.id }
                        .fixedSize().help("\(chat.model) · \(chat.server)").accessibilityIdentifier("colony.chat")
                } else if chosen != nil && chosen == chat { CalmStatusLabel("Chat model", .ready) }
            }
            let openBtn = Button("Open Models", action: openModels).fixedSize()
            let refreshBtn = Button(refreshing ? "Refreshing…" : "Refresh") {
                refreshing = true
                Task { await mode.refreshModels(); refreshing = false }
            }.disabled(refreshing).fixedSize().accessibilityIdentifier("colony.refresh")
            AntseedAdaptiveRow {
                chatAction
            } trailing: {
                TMFlowLayout(spacing: 8) {
                    openBtn
                    refreshBtn
                }
            }
            if let chosen {
                AntseedKeyValueRow(title: "Server", value: "\(chosen.baseURL) · \(chosen.model)", monospaced: true, ltr: true)
                AntseedAdaptiveRow(alignment: .firstTextBaseline) {
                    if probe != nil {
                        HStack(spacing: 6) {
                            ProgressView().controlSize(.small).accessibilityLabel("Testing model")
                            Button("Cancel") { cancelProbe() }.fixedSize().accessibilityIdentifier("colony.cancelProbe")
                        }
                    } else {
                        Button("Test Model") { test(chosen) }.fixedSize().accessibilityIdentifier("colony.test")
                    }
                } trailing: {
                    AntseedNote(probeResult ?? "Sends “Reply OK” to this server. No pool connection.", font: .callout)
                }
                note("Decrypted buyer prompts are forwarded only to this local loopback server.")
            }
        }
        .onChange(of: chosen) { cancelProbe() }
        .onDisappear { cancelProbe() }
    }

    private func activity(_ session: ColonyWorker.Session) -> some View {
        Section(worker.active ? "Session" : "Last session") {
            let counts = "Channel \(session.metered.formatted()) · Free \(session.free.formatted()) · Checks \(session.checks.formatted())"
            AntseedKeyValueRow(title: "Requests served", value: counts, allowTruncation: false).monospacedDigit()
            DisclosureGroup("Activity (\(session.events.count.formatted()))") {
                if session.events.isEmpty {
                    note("No events yet.")
                } else {
                    AntseedBoundedList(count: session.events.count, threshold: 8, height: 220, spacing: 6) {
                        ForEach(session.events) { event in
                            AntseedAdaptiveRow(alignment: .firstTextBaseline, spacing: 10) {
                                Text(verbatim: AntseedFormat.timestamp(event.date, seconds: true))
                                    .font(.caption).monospacedDigit().foregroundStyle(.secondary).fixedSize()
                            } trailing: {
                                Text(verbatim: event.text).fixedSize(horizontal: false, vertical: true)
                                    .frame(maxWidth: .infinity, alignment: .leading)
                            }
                        }
                    }.font(.callout).frame(maxWidth: .infinity, alignment: .leading).padding(.vertical, 6)
                }
            }
        }
    }

    private func estimates(_ session: ColonyWorker.Session) -> some View {
        Section("Pool estimates") {
            AntseedKeyValueRow(title: worker.active ? "Source" : "Last pool", value: session.plan.pool, monospaced: true, ltr: true)
            if let address = session.address ?? worker.workerAddress {
                AntseedAdaptiveRow { Text("Worker") } trailing: {
                    AntseedShortAddress(address: address, copyLabel: "Copy Worker Address")
                }
                if let report = worker.estimate {
                    estimateRow("Today", "\(AntseedFormat.groupDecimalString(report.today)) USDC")
                    estimateRow("7 days", "\(AntseedFormat.groupDecimalString(report.week)) USDC")
                    estimateRow("All time", "\(AntseedFormat.groupDecimalString(report.total)) USDC")
                    estimateRow("Total requests", report.requests.formatted())
                    if report.outputTokens > 0 { estimateRow("Output tokens", report.outputTokens.formatted()) }
                    estimateRow("Last report", AntseedFormat.timestamp(report.readAt, seconds: true), ltr: false)
                }
                if let issue = worker.estimateProblem { note(issue, warning: true) }
                if worker.reading {
                    AntseedAdaptiveRow {
                        HStack(spacing: 6) {
                            ProgressView().controlSize(.small)
                            Text(worker.cancellingReport ? "Cancelling…" : "Requesting report…")
                        }
                    } trailing: {
                        Button("Cancel") { worker.cancelEstimate() }
                            .disabled(worker.cancellingReport).fixedSize().accessibilityIdentifier("colony.cancelReport")
                    }
                } else if worker.canRequestEstimate {
                    Button(worker.estimateProblem == nil ? "Refresh Report" : "Retry Report") { worker.refreshEstimate() }
                        .fixedSize().accessibilityIdentifier("colony.report")
                }
                note("Figures are pool-reported estimates; claimable USDC settles on-chain in the verified pool contract.")
            } else {
                note("Worker identity not initialized yet.")
            }
        }
    }

    private var payoutSection: some View {
        let trimmedPayout = payoutWalletInput.trimmingCharacters(in: .whitespacesAndNewlines)
        let payoutValid = ColonyPlan.isValidEthereumAddress(trimmedPayout)
        let antseedWalletAddr: String? = if case .ready(let addr) = mode.wallet { addr } else { nil }
        return Section("Payout wallet link") {
            if let linked = worker.linkedPayoutWallet {
                AntseedAdaptiveRow { Text("Linked payout wallet") } trailing: {
                    AntseedShortAddress(address: linked, copyLabel: "Copy Payout Wallet")
                }
            }
            TextField("Payout wallet (0x…)", text: $payoutWalletInput, prompt: Text("0x…"))
                .autocorrectionDisabled().environment(\.layoutDirection, .leftToRight)
            if !trimmedPayout.isEmpty && !payoutValid {
                note("Enter a valid non-zero 40-character 0x Ethereum address.", warning: true)
            }
            TMFlowLayout(spacing: 8) {
                signPayoutButton(valid: payoutValid)
                if let antseedWalletAddr, trimmedPayout.lowercased() != antseedWalletAddr.lowercased() {
                    Button("Use Antseed Wallet") { payoutWalletInput = antseedWalletAddr }
                        .controlSize(.small).fixedSize()
                }
                Button("Shield via Private Funds…", action: openPrivateFunds)
                    .controlSize(.small).fixedSize()
            }
            if let err = worker.payoutLinkError { note(err, warning: true) }
            if let link = worker.pendingPayoutLink {
                let preview = link.code.count > 44
                    ? "\(link.code.prefix(24))…\(link.code.suffix(12))"
                    : link.code
                AntseedAdaptiveRow {
                    Text("Link code")
                } trailing: {
                    HStack(spacing: 6) {
                        Text(verbatim: preview).font(.callout.monospaced()).foregroundStyle(.secondary)
                            .lineLimit(1).truncationMode(.middle)
                            .environment(\.layoutDirection, .leftToRight)
                            .textSelection(.enabled).help(link.code)
                        CopyButton("Copy Full Link Code", text: link.code)
                    }
                }
                note("Paste this code into the Antseed dashboard (Rewards → Link a Mac) to bind your payout wallet on Base.")
            } else {
                note("Requires Touch ID or your Mac password. Cloak only signs links for verified AntseedColonyPool contracts.")
            }
        }
    }

    private func signPayoutButton(valid: Bool) -> some View {
        Button(worker.linkingPayout ? "Signing…" : "Sign Link Code") {
            Task { await worker.generatePayoutLink(wallet: payoutWalletInput) }
        }
        .disabled(worker.linkingPayout || !valid)
        .fixedSize().accessibilityIdentifier("colony.linkPayout")
    }

    private func handleColonyIntent(_ intent: AntseedActionIntent) {
        switch intent {
        case .importColonyJoin: openJoinFilePanel()
        case .inspectColonyPool: worker.probePoolOffers()
        case .setColonyFreeLimit: worker.plan.freePerHour = max(worker.plan.freePerHour, 120)
        case .openLocalModels: openModels()
        case .refreshLocalModels:
            guard !refreshing else { return }
            refreshing = true
            Task {
                await mode.refreshModels()
                refreshing = false
            }
        case .useChatModel:
            if let chat { worker.plan.modelID = chat.id }
        case .recheckExternalColony: worker.refreshEnvironmentDiagnostics(model: chosen)
        case .startColony:
            if let chosen { worker.start(model: chosen) }
        case .startDownloadedModel:
            if let first = mode.downloadedModels.first {
                Task {
                    if let started = await mode.startDownloadedCloakModel(first.id) {
                        worker.plan.modelID = started.id
                    }
                }
            }
        case .openPrivateFunds: openPrivateFunds()
        default: break
        }
    }

    private var hostReadinessRow: some View {
        let cond = worker.hostConditions
        let powerText = cond.onBattery ? "On battery" : "AC power"
        let thermalText = cond.thermalSeriousOrCritical ? "High thermal" : "Thermal normal"
        let hasWarning = cond.onBattery || cond.lowPowerMode || cond.thermalSeriousOrCritical || !cond.ramHeadroomSufficient
        let activeModel = chosen ?? worker.session?.model
        let plannedLease = worker.activeLeaseBytes ?? ColonyMemorySizing.estimatedLeaseBytes(
            service: worker.plan.trimmedService,
            pin: worker.plan.trimmedPin,
            modelName: activeModel?.model ?? "",
            managedByCloak: activeModel?.isManagedByCloak == true
        )
        return AntseedAdaptiveRow {
            Text("Mac readiness")
        } trailing: {
            TMFlowLayout(spacing: 6) {
                CalmStatusLabel(powerText, cond.onBattery ? .attention : .ready)
                AntseedDot()
                CalmStatusLabel(thermalText, cond.thermalSeriousOrCritical ? .attention : .ready)
                if cond.lowPowerMode {
                    AntseedDot()
                    CalmStatusLabel("Low power mode", .attention)
                }
                if !cond.ramHeadroomSufficient {
                    AntseedDot()
                    CalmStatusLabel("Low RAM", .blocked)
                }
                AntseedDot()
                Text(verbatim: "Lease \(ColonyMemorySizing.formattedGiB(plannedLease))")
                    .font(.caption).monospacedDigit()
                    .foregroundStyle(hasWarning ? Color.orange : Color.secondary)
            }
        }
    }

    private var diagnosticsRow: some View {
        AntseedAdaptiveRow {
            Text("Diagnostics")
        } trailing: {
            HStack(spacing: 8) {
                Button(copiedDiagnostics ? "Copied Scrubbed Report" : "Copy Scrubbed Diagnostics") {
                    let report = worker.scrubbedDiagnosticReport()
                    Clipboard.copy(report)
                    copiedDiagnostics = true
                    Task {
                        try? await Task.sleep(for: .seconds(2))
                        copiedDiagnostics = false
                    }
                }
                .controlSize(.small).fixedSize().accessibilityIdentifier("colony.copyDiagnostics")
            }
        }
        .help(
            "Copies Colony session events and optional AntseedColonyFree/activity.log tail "
                + "with private pool URLs, wallet addresses, and secrets automatically scrubbed."
        )
    }

    private func openJoinFilePanel() {
        let commandType = UTType(filenameExtension: "command") ?? .shellScript
        guard let url = CloakFilePanel.pickModal(CloakFilePanel.open(
            title: "Import Antseed Colony Join File",
            message: "Select a .command Join file or its .zip archive. Cloak reads pool flags as data and never executes shell scripts.",
            types: [commandType, .shellScript, .plainText, .zip]
        )) else { return }
        do {
            let vals = try url.resourceValues(forKeys: [.isRegularFileKey, .fileSizeKey])
            if vals.isRegularFile == false {
                joinImportMessage = "Selected item is not a regular file."
                joinImportIsError = true
                return
            }
            if let size = vals.fileSize, size > ColonyPlan.maxJoinArchiveBytes {
                joinImportMessage = "Join file exceeds the 256 KiB safety limit."
                joinImportIsError = true
                return
            }
            let data = try Data(contentsOf: url)
            if let err = worker.importJoinFileData(data) {
                joinImportMessage = err
                joinImportIsError = true
            } else {
                joinImportMessage = "Imported pool settings from \(url.lastPathComponent). "
                    + "Click Inspect Pool Models to view accepted models."
                joinImportIsError = false
                worker.probePoolOffers()
            }
        } catch {
            joinImportMessage = "Could not read \(url.lastPathComponent): \(error.localizedDescription)"
            joinImportIsError = true
        }
    }

    private func note(_ text: String, warning: Bool = false) -> some View {
        AntseedNote(text, font: .callout, warning: warning)
    }

    private func warningLabel(_ text: String, symbol: String = "exclamationmark.triangle") -> some View {
        Label { Text(verbatim: text) } icon: { Image(systemName: symbol) }
            .font(.callout).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
    }

    private func estimateRow(_ title: String, _ value: String, ltr: Bool = true) -> some View {
        AntseedKeyValueRow(title: title, value: value, ltr: ltr, allowTruncation: false).monospacedDigit()
    }

    @ViewBuilder
    private func poolField(
        _ title: String, text: Binding<String>, prompt: String,
        maxLines: Int = 3, trimmed: String, problem: String?
    ) -> some View {
        TextField(title, text: text, prompt: Text(prompt), axis: .vertical)
            .lineLimit(1...maxLines)
            .autocorrectionDisabled().environment(\.layoutDirection, .leftToRight)
        if !trimmed.isEmpty, let problem { note(problem, warning: true) }
    }

    private func cancelProbe() {
        probe?.cancel()
        probe = nil
        probeResult = nil
    }

    private func test(_ model: AntseedLocalModel) {
        guard let url = URL(string: model.baseURL) else { return }
        probeResult = nil
        probe = Task {
            let payload: [String: Any] = [
                "messages": [["role": "user", "content": "Reply OK"]],
                "max_tokens": 128,
                "reasoning_effort": "none",
                "chat_template_kwargs": ["enable_thinking": false],
            ]
            let request = (try? JSONSerialization.data(withJSONObject: payload)) ?? Data(#"{"messages":[{"role":"user","content":"Reply OK"}],"max_tokens":128}"#.utf8)
            let start = Date()
            let data = try? await LocalServerDiscovery.complete(baseURL: url, modelID: model.model, body: request, timeout: 45)
            guard !Task.isCancelled else { return }
            probe = nil
            struct Answer: Decodable {
                struct Choice: Decodable { struct Message: Decodable { let content: String? }; let message: Message? }
                let choices: [Choice]?
                struct Usage: Decodable { let prompt_tokens, completion_tokens: Int }
                let usage: Usage?
            }
            let reply = data.flatMap { try? JSONDecoder().decode(Answer.self, from: $0) }
            let content = reply?.choices?.first?.message?.content?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            guard !content.isEmpty else {
                probeResult = "No visible reply within 128 tokens and 45 seconds. Reasoning models may need more. Check the server and retry."
                return
            }
            let timing = Date().timeIntervalSince(start).formatted(.number.precision(.fractionLength(1)))
            let usage = reply?.usage.map { " · \($0.prompt_tokens.formatted()) in · \($0.completion_tokens.formatted()) out" } ?? ""
            probeResult = "Test reply in \(timing) s\(usage)"
        }
    }
}
