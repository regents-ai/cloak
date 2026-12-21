import AppKit
import CloakChat
import CloakControl
import CloakDoor
import CloakFFI
import CloakSupervisor
import Observation
import SwiftUI

// MARK: - Rust FFI DTOs (`core/crates/cloak-ffi/src/dispatch/agent.rs`)

struct AgentCapabilitiesDTO: Decodable, Sendable {
    let available: Bool
    let workerFound: Bool
    let workerPath: String?
    let confinementSummary: String
    let memoryOnly: Bool
    let conversationSaved: Bool
    let maxToolCalls: UInt32
    let maxFileBytes: Int
    let maxCumulativeReadBytes: Int
    let modelDeadlineSecs: UInt64
}

struct AgentSourceExcerptDTO: Decodable, Sendable, Identifiable, Equatable {
    let relativePath: String
    let fileName: String
    let lineCount: Int
    let content: String
    var id: String { relativePath }
}

struct AgentReviewChangeRowDTO: Decodable, Sendable, Identifiable, Equatable {
    let lineNumber: Int
    let currentLine: String
    let proposedLine: String
    var id: String { "\(lineNumber):\(currentLine)->\(proposedLine)" }
}

struct AgentStagedProposalDTO: Decodable, Sendable, Equatable {
    let operationId: String
    let sessionId: String
    let fileRef: String
    let relativePath: String
    let fileName: String
    let baseSha256: String
    let patchSha256: String
    let resultSha256: String
    let previewDiff: String
    let changeRows: [AgentReviewChangeRowDTO]
    let addedLines: Int
    let removedLines: Int
}

struct AgentMessageDTO: Decodable, Sendable, Identifiable, Equatable {
    let id: String
    let role: String
    let text: String
    let sourcesRead: [String]
}

struct AgentApplyOutcomeDTO: Decodable, Sendable, Equatable {
    let status: String
    let operationId: String
    let relativePath: String
    let resultSha256: String?
    let idempotentReplay: Bool?
    let reason: String?
}

struct AgentSessionSnapshotDTO: Decodable, Sendable, Equatable {
    let sessionId: String
    let generation: UInt64
    let revision: UInt64
    let phase: String
    let projectRoot: String?
    let projectName: String?
    let isSampleProject: Bool
    let sampleFiles: [String]
    let suggestedPrompt: String?
    let pinnedModel: String?
    let pinnedModelLabel: String?
    let progressStage: String?
    let progressDetail: String?
    let messages: [AgentMessageDTO]
    let sourcesRead: [String]
    let sourceExcerpts: [AgentSourceExcerptDTO]
    let stagedProposal: AgentStagedProposalDTO?
    let lastApply: AgentApplyOutcomeDTO?
    let lastError: String?
    let lastErrorCode: String?

    var isActivePhase: Bool {
        phase == "running" || phase == "stopping" || phase == "finishing_save"
    }
}

private struct AgentChooseProjectParams: Encodable, Sendable {
    let dir: String
    let pinnedModel: String
    let modelLabel: String
}

private struct AgentChooseSampleParams: Encodable, Sendable {
    let pinnedModel: String
    let modelLabel: String
}

private struct AgentStartTurnParams: Encodable, Sendable {
    let prompt: String
    let doorBaseUrl: String
    let doorToken: String
    let route: String
    let dataDir: String
    let dimensions: PolicyDimensions
}

private struct AgentApplyParams: Encodable, Sendable {
    let operationId: String
    let dataDir: String
    let dimensions: PolicyDimensions
}

private struct AgentOperationParams: Encodable, Sendable {
    let operationId: String
}

// MARK: - Store

@MainActor @Observable
final class CloakAgentStore {
    var capabilities: AgentCapabilitiesDTO?
    var snapshot: AgentSessionSnapshotDTO?
    var draftPrompt = ""
    var pendingFolderURL: URL?
    var showExactEdit = false
    var expandedSourcePath: String?
    var busy = false
    var localError: String?
    var lastSavedFileName: String?
    var lastSavedWasSample = false
    var useBoundless = false
    private(set) var target: Chat.BoundlessTarget?
    @ObservationIgnored private var passID: UUID?

    @ObservationIgnored private var opGeneration: UInt64 = 0
    @ObservationIgnored private var pollTask: Task<Void, Never>?

    var phase: String { snapshot?.phase ?? "empty" }
    var isRunning: Bool { snapshot?.isActivePhase == true }

    var activeStageLabel: String {
        if phase == "stopping" { return "Stopping" }
        if phase == "finishing_save" { return "Finishing save" }
        if let detail = snapshot?.progressDetail, !detail.isEmpty { return detail }
        switch snapshot?.progressStage {
        case "starting_model": return "Starting model"
        case "reading_file": return "Reading file"
        case "waiting_for_model": return "Waiting for model"
        case "proposing_patch": return "Preparing suggested edit"
        case "answering": return "Finishing reply"
        default: return target == nil ? "Working on this device" : "Working with Boundless"
        }
    }

    func refreshInitial() async {
        guard !busy else { return }
        let gen = nextGen()
        do {
            async let caps: AgentCapabilitiesDTO = CloakFFI.invokeDetached("agent.capabilities")
            async let snap: AgentSessionSnapshotDTO = CloakFFI.invokeDetached("agent.observe")
            let (resolvedCaps, resolvedSnap) = try await (caps, snap)
            guard opGeneration == gen else { return }
            capabilities = resolvedCaps
            applySnapshot(resolvedSnap)
        } catch {
            guard opGeneration == gen else { return }
            localError = error.localizedDescription
        }
    }

    func setPollingActive(_ active: Bool) {
        pollTask?.cancel()
        pollTask = nil
        guard active || passID != nil else { return }
        pollTask = Task { [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(for: .milliseconds(350))
                guard !Task.isCancelled, let self else { break }
                if !active && self.passID == nil { break }
                if !self.busy && (self.isRunning || self.passID != nil) {
                    await self.pollOnce()
                }
            }
        }
    }

    private func pollOnce() async {
        let gen = opGeneration
        do {
            let snap: AgentSessionSnapshotDTO = try await CloakFFI.invokeDetached("agent.observe")
            guard opGeneration == gen else { return }
            applySnapshot(snap)
        } catch {
            // Keep polling quiet on transient observe races.
        }
    }

    func pickFolder() {
        let panel = NSOpenPanel()
        panel.title = "Choose a project folder"
        panel.prompt = "Select"
        panel.canChooseFiles = false
        panel.canChooseDirectories = true
        panel.allowsMultipleSelection = false
        panel.canCreateDirectories = false
        if panel.runModal() == .OK, let url = panel.url {
            pendingFolderURL = url
            localError = nil
        }
    }

    func cancelPendingFolder() {
        pendingFolderURL = nil
    }

    func confirmPendingFolder(modelID: String, modelLabel: String, target: Chat.BoundlessTarget?) async {
        guard let folder = pendingFolderURL else { return }
        let gen = nextGen()
        busy = true
        localError = nil
        do {
            let params = AgentChooseProjectParams(
                dir: folder.path,
                pinnedModel: modelID,
                modelLabel: modelLabel
            )
            let snap: AgentSessionSnapshotDTO = try await CloakFFI.invokeDetached(
                "agent.choose_project",
                params: params
            )
            guard opGeneration == gen else { return }
            self.target = target
            pendingFolderURL = nil
            showExactEdit = false
            expandedSourcePath = nil
            lastSavedFileName = nil
            applySnapshot(snap)
        } catch {
            guard opGeneration == gen else { return }
            localError = error.localizedDescription
        }
        if opGeneration == gen { busy = false }
    }

    func chooseSample(modelID: String, modelLabel: String, target: Chat.BoundlessTarget?) async {
        let gen = nextGen()
        busy = true
        localError = nil
        do {
            let params = AgentChooseSampleParams(
                pinnedModel: modelID,
                modelLabel: modelLabel
            )
            let snap: AgentSessionSnapshotDTO = try await CloakFFI.invokeDetached(
                "agent.choose_sample",
                params: params
            )
            guard opGeneration == gen else { return }
            self.target = target
            pendingFolderURL = nil
            showExactEdit = false
            expandedSourcePath = nil
            lastSavedFileName = nil
            applySnapshot(snap)
            if let suggested = snap.suggestedPrompt, !suggested.isEmpty {
                draftPrompt = suggested
            }
        } catch {
            guard opGeneration == gen else { return }
            localError = error.localizedDescription
        }
        if opGeneration == gen { busy = false }
    }

    func startTurn(chat: Chat, overridePrompt: String? = nil) async {
        let prompt = (overridePrompt ?? draftPrompt).trimmingCharacters(in: .whitespacesAndNewlines)
        guard !prompt.isEmpty, !isRunning, !busy else { return }
        guard target != nil || chat.settings.externalLocalSelection == nil else {
            localError = "Cloak Agent uses a built-in local model on this Mac. Switch off the external server first."
            return
        }
        guard let door = AppDelegate.current?.door else {
            localError = "Cloak's local gateway is not available yet."
            return
        }
        let gen = nextGen()
        busy = true
        localError = nil
        showExactEdit = false
        expandedSourcePath = nil
        if door.state != .open {
            await door.open()
        }
        guard opGeneration == gen else { return }
        guard door.state == .open else {
            localError = "Could not open Cloak's local gateway on this Mac."
            busy = false
            return
        }
        let token: String
        if let target {
            if let reason = chat.boundlessAgentBlock(target) {
                localError = reason
                busy = false
                return
            }
            guard snapshot?.pinnedModel == target.model,
                  let pass = chat.beginBoundlessAgent(target, project: true, door: door) else {
                localError = "Review the model and connection in Cloud → Boundless."
                busy = false
                return
            }
            passID = pass.id
            token = pass.token
        } else {
            if let pinned = snapshot?.pinnedModel, !pinned.isEmpty {
                let stillInstalled = chat.downloads.contains {
                    !$0.rewords && $0.model.name == pinned && $0.state == .installed
                }
                guard stillInstalled else {
                    let shown = snapshot?.pinnedModelLabel ?? pinned
                    localError = "Pinned local model ‘\(shown)’ is no longer installed. Reinstall it in Local Models or clear this session."
                    busy = false
                    return
                }
            }
            token = door.registerInternalProjectAgentToken()
        }
        let dimensions = AgentHomeStore.liveDimensions(
            settings: chat.settings,
            supervisor: chat.supervisor
        )
        let params = AgentStartTurnParams(
            prompt: prompt,
            doorBaseUrl: door.baseURL,
            doorToken: token,
            route: target?.rail.route.rawValue ?? "local",
            dataDir: Launch.layout.support.path,
            dimensions: dimensions
        )
        do {
            let snap: AgentSessionSnapshotDTO = try await CloakFFI.invokeDetached(
                "agent.start_turn",
                params: params
            )
            guard opGeneration == gen else { return }
            if overridePrompt == nil { draftPrompt = "" }
            applySnapshot(snap)
        } catch {
            guard opGeneration == gen else { return }
            endAccess()
            localError = error.localizedDescription
            await pollOnce()
        }
        if opGeneration == gen { busy = false }
    }

    private func endAccess() {
        if let passID { AppDelegate.current?.door.endBoundlessAgent(passID) }
        passID = nil
    }

    func stop() async {
        endAccess()
        let gen = nextGen()
        busy = false
        do {
            let snap: AgentSessionSnapshotDTO = try await CloakFFI.invokeDetached("agent.stop")
            guard opGeneration == gen else { return }
            applySnapshot(snap)
        } catch {
            guard opGeneration == gen else { return }
            localError = error.localizedDescription
        }
    }

    func applyProposal(_ proposal: AgentStagedProposalDTO, chat: Chat) async {
        let gen = nextGen()
        busy = true
        localError = nil
        let dimensions = AgentHomeStore.liveDimensions(
            settings: chat.settings,
            supervisor: chat.supervisor
        )
        let params = AgentApplyParams(
            operationId: proposal.operationId,
            dataDir: Launch.layout.support.path,
            dimensions: dimensions
        )
        do {
            let outcome: AgentApplyOutcomeDTO = try await CloakFFI.invokeDetached(
                "agent.apply",
                params: params
            )
            let snap: AgentSessionSnapshotDTO = try await CloakFFI.invokeDetached("agent.observe")
            guard opGeneration == gen else { return }
            if outcome.status == "applied" {
                lastSavedFileName = proposal.fileName
                lastSavedWasSample = snap.isSampleProject
                showExactEdit = false
                expandedSourcePath = nil
            } else if let reason = outcome.reason, !reason.isEmpty {
                localError = reason
            }
            applySnapshot(snap)
        } catch {
            guard opGeneration == gen else { return }
            localError = error.localizedDescription
            await pollOnce()
        }
        if opGeneration == gen { busy = false }
    }

    @discardableResult
    func discardProposal(_ proposal: AgentStagedProposalDTO) async -> Bool {
        let gen = nextGen()
        busy = true
        localError = nil
        var discarded = false
        do {
            let snap: AgentSessionSnapshotDTO = try await CloakFFI.invokeDetached(
                "agent.discard",
                params: AgentOperationParams(operationId: proposal.operationId)
            )
            guard opGeneration == gen else { return false }
            showExactEdit = false
            expandedSourcePath = nil
            applySnapshot(snap)
            discarded = true
        } catch {
            guard opGeneration == gen else { return false }
            localError = error.localizedDescription
        }
        if opGeneration == gen { busy = false }
        return discarded
    }

    func recheckProposal(_ proposal: AgentStagedProposalDTO, chat: Chat) async {
        guard await discardProposal(proposal) else { return }
        let prompt = "Read \(proposal.relativePath) again and propose an updated edit if still needed."
        await startTurn(chat: chat, overridePrompt: prompt)
    }

    func clear() async {
        endAccess()
        let gen = nextGen()
        busy = true
        localError = nil
        do {
            let snap: AgentSessionSnapshotDTO = try await CloakFFI.invokeDetached("agent.clear")
            guard opGeneration == gen else { return }
            pendingFolderURL = nil
            draftPrompt = ""
            target = nil
            useBoundless = false
            showExactEdit = false
            expandedSourcePath = nil
            lastSavedFileName = nil
            lastSavedWasSample = false
            applySnapshot(snap)
        } catch {
            guard opGeneration == gen else { return }
            localError = error.localizedDescription
        }
        if opGeneration == gen { busy = false }
    }

    private func applySnapshot(_ snap: AgentSessionSnapshotDTO) {
        if let current = snapshot {
            if snap.generation < current.generation { return }
            if snap.generation == current.generation && snap.revision < current.revision {
                return
            }
        }
        snapshot = snap
        if !snap.isActivePhase { endAccess() }
        if snap.phase == "applied", let apply = snap.lastApply, apply.status == "applied" {
            let fileName = (apply.relativePath as NSString).lastPathComponent
            if !fileName.isEmpty {
                lastSavedFileName = fileName
                lastSavedWasSample = snap.isSampleProject
            }
        }
    }

    private func nextGen() -> UInt64 {
        opGeneration &+= 1
        return opGeneration
    }
}

// MARK: - Main View

struct AgentView: View {
    @Bindable var chat: Chat
    @Bindable var store: CloakAgentStore
    let isVisible: Bool
    let showLlamaSettings: () -> Void

    private var builtInDownloads: [ModelDownload] {
        chat.downloads.filter { !$0.rewords }
    }

    private var installedBuiltIns: [ModelDownload] {
        builtInDownloads.filter { $0.state == .installed }
    }

    private var selectedBuiltIn: ModelDownload? {
        if let active = chat.answerDownload, active.state == .installed, !active.rewords {
            return active
        }
        return installedBuiltIns.first
    }

    private var recommendedToDownload: ModelDownload? {
        if let active = chat.answerDownload, !active.rewords, active.fits { return active }
        return builtInDownloads.first { $0.fits } ?? builtInDownloads.first
    }

    private var hasExternalServer: Bool {
        !store.useBoundless && chat.settings.externalLocalSelection != nil
    }

    private var projectModel: (id: String, label: String, target: Chat.BoundlessTarget?)? {
        if store.useBoundless {
            guard let target = chat.boundlessTarget(), chat.boundlessAgentBlock(target) == nil else { return nil }
            return (target.model, BoundlessMode.modelTitle(target.model), target)
        }
        guard let selectedBuiltIn, !hasExternalServer else { return nil }
        return (selectedBuiltIn.model.name, selectedBuiltIn.model.label, nil)
    }

    private var canStartProject: Bool {
        projectModel != nil && !store.busy
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 18) {
                if let snap = store.snapshot, snap.projectRoot != nil {
                    activeSessionView(snap)
                } else {
                    emptyFirstUseView
                }
            }
            .frame(maxWidth: 740, alignment: .leading)
            .padding(.horizontal, 20)
            .padding(.vertical, 22)
            .frame(maxWidth: .infinity, alignment: .center)
        }
        .background(Color(nsColor: .windowBackgroundColor))
        .task(id: isVisible) {
            if isVisible {
                await store.refreshInitial()
                store.setPollingActive(true)
            } else {
                store.setPollingActive(false)
            }
        }
        .onDisappear {
            store.setPollingActive(false)
        }
    }

    // MARK: - Empty / First-Use Screen

    private var emptyFirstUseView: some View {
        VStack(alignment: .leading, spacing: 16) {
            VStack(alignment: .leading, spacing: 6) {
                Text("Edit files on this Mac")
                    .font(.title2.weight(.semibold))
                    .foregroundStyle(.primary)
                Text("Open a folder or try the sample project. Review each change before applying it.")
                    .font(.callout)
                    .foregroundStyle(.secondary)
            }

            Picker("Model location", selection: $store.useBoundless) {
                Label("On This Mac", systemImage: "laptopcomputer").tag(false)
                Label("Boundless", systemImage: "cloud").tag(true)
            }
            .labelsHidden().pickerStyle(.segmented).fixedSize()
            .disabled(store.busy || store.pendingFolderURL != nil)
            if store.useBoundless {
                boundlessModelSection
            } else {
                localModelSection
            }

            if let workerMissing = store.capabilities, !workerMissing.workerFound {
                statusBanner(
                    icon: "exclamationmark.triangle",
                    tint: .orange,
                    title: "Local agent helper not found",
                    body: "Install or rebuild the Cloak Agent helper before starting a local project session."
                )
            }

            if let pending = store.pendingFolderURL {
                folderScopeConfirmationCard(pending)
            } else {
                VStack(alignment: .leading, spacing: 10) {
                    Button {
                        guard let model = projectModel else { return }
                        if !store.useBoundless, let selected = selectedBuiltIn {
                            chat.chooseLocalModel(selected)
                        }
                        Task {
                            await store.chooseSample(modelID: model.id, modelLabel: model.label, target: model.target)
                        }
                    } label: {
                        HStack(alignment: .center, spacing: 12) {
                            Image(systemName: "doc.text.magnifyingglass")
                                .font(.title3)
                                .foregroundStyle(.secondary)
                                .frame(width: 28)
                                .accessibilityHidden(true)
                            VStack(alignment: .leading, spacing: 2) {
                                Text("Juniper Pottery")
                                    .font(.headline)
                                    .foregroundStyle(.primary)
                                Text("Sample project · 2 files (index.md, workshop.md)")
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                            }
                            Spacer(minLength: 8)
                            Text("Try sample")
                                .font(.callout.weight(.medium))
                                .foregroundStyle(Color.accentColor)
                        }
                        .padding(14)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(
                            RoundedRectangle(cornerRadius: 10, style: .continuous)
                                .fill(Color(nsColor: .controlBackgroundColor))
                        )
                        .overlay(
                            RoundedRectangle(cornerRadius: 10, style: .continuous)
                                .strokeBorder(Color(nsColor: .separatorColor), lineWidth: 1)
                        )
                    }
                    .buttonStyle(.plain)
                    .disabled(!canStartProject)
                    .accessibilityIdentifier("agent.project.sample")

                    HStack(spacing: 10) {
                        Button {
                            store.pickFolder()
                        } label: {
                            Label("Choose my folder", systemImage: "folder")
                        }
                        .buttonStyle(.cloakPush)
                        .disabled(!canStartProject)
                        .accessibilityIdentifier("agent.project.choose")

                        Spacer(minLength: 0)
                    }
                }
            }

            if let err = store.localError {
                errorInlineText(err)
            }

            Text("Quitting clears this conversation. Changes you apply stay in the folder.")
                .font(.caption)
                .foregroundStyle(.secondary)
        }
    }

    private func folderScopeConfirmationCard(_ folder: URL) -> some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 8) {
                Image(systemName: "folder.badge.questionmark")
                    .foregroundStyle(Color.accentColor)
                    .accessibilityHidden(true)
                Text("Confirm folder read access")
                    .font(.headline)
            }
            VStack(alignment: .leading, spacing: 4) {
                Text(folder.lastPathComponent)
                    .font(.body.weight(.semibold))
                Text(folder.path)
                    .font(.caption.monospaced())
                    .foregroundStyle(.secondary)
                    .textSelection(.enabled)
            }
            Text(store.useBoundless
                ? "Review what goes to Boundless. Approve edits before saving."
                : "On this Mac · Read access · Commands off. Approve edits before saving.")
                .font(.caption)
                .foregroundStyle(.secondary)
            HStack(spacing: 10) {
                Button("Cancel") { store.cancelPendingFolder() }
                    .buttonStyle(.cloakPush)
                Button("Use this folder") {
                    guard let model = projectModel else { return }
                    if !store.useBoundless, let selected = selectedBuiltIn {
                        chat.chooseLocalModel(selected)
                    }
                    Task {
                        await store.confirmPendingFolder(modelID: model.id, modelLabel: model.label, target: model.target)
                    }
                }
                .buttonStyle(.cloakProminent)
                .disabled(!canStartProject)
                .accessibilityIdentifier("agent.project.confirm")
            }
        }
        .padding(14)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(
            RoundedRectangle(cornerRadius: 10, style: .continuous)
                .fill(Color(nsColor: .controlBackgroundColor))
        )
        .overlay(
            RoundedRectangle(cornerRadius: 10, style: .continuous)
                .strokeBorder(Color(nsColor: .separatorColor), lineWidth: 1)
        )
    }

    private var boundlessModelSection: some View {
        VStack(alignment: .leading, spacing: 8) {
            if let payments = chat.basePayments {
                BoundlessNetworks(payments: payments)
                    .disabled(store.busy || store.pendingFolderURL != nil)
            }
            HStack {
                if let target = chat.boundlessTarget() {
                    Text(chat.boundlessAgentBlock(target) ?? BoundlessMode.modelTitle(target.model))
                } else {
                    Text("Choose a model in Boundless.")
                }
                Spacer()
                Button("Configure…") { AppDelegate.current?.showPrivateCloudSettings(.boundless) }
            }
            .foregroundStyle(.secondary)
            Label("Review each request before sharing project text.", systemImage: "eye")
                .font(.caption).foregroundStyle(.secondary)
        }
        .task(id: chat.settings.boundlessRail) {
            guard chat.isModeAllowed(.token) else { return }
            switch chat.settings.boundlessRail {
            case .tempo: await chat.wallet.refresh()
            case .base, .sepolia: await chat.basePayments?.refresh()
            case .key: if chat.compatIsReady(.boundlessKey) { await chat.loadCompatModels(for: .boundlessKey) }
            }
        }
    }

    // MARK: - Inline Built-In Local Model Bar

    private func engineBadge(for engine: Manifest.Model.Engine) -> String {
        switch engine {
        case .vmlx: "MLX"
        case .nano: "Nano"
        case .llama: "GGUF"
        }
    }

    @ViewBuilder
    private var localModelSection: some View {
        if hasExternalServer {
            VStack(alignment: .leading, spacing: 8) {
                Text("Choose a built-in model for local tasks.")
                    .font(.callout.weight(.medium))
                Text("External servers can’t access this project.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                HStack(spacing: 10) {
                    if let installed = installedBuiltIns.first {
                        Button("Use \(installed.model.label)") {
                            chat.chooseLocalModel(installed)
                        }
                        .buttonStyle(.cloakProminent)
                    }
                    Button("Open Local Models", action: showLlamaSettings)
                        .buttonStyle(.cloakPush)
                }
            }
            .padding(12)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(
                RoundedRectangle(cornerRadius: 10, style: .continuous)
                    .fill(Color.orange.opacity(0.08))
            )
            .overlay(
                RoundedRectangle(cornerRadius: 10, style: .continuous)
                    .strokeBorder(Color.orange.opacity(0.35), lineWidth: 1)
            )
        } else if let selected = selectedBuiltIn {
            HStack(spacing: 8) {
                Image(systemName: "desktopcomputer")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .accessibilityHidden(true)
                Text("On this device · \(selected.model.label) (\(engineBadge(for: selected.model.engine)))")
                    .font(.caption.weight(.medium))
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                Spacer(minLength: 6)
                Menu("Change model") {
                    ForEach(installedBuiltIns, id: \.model.name) { download in
                        let title = "\(download.model.label) · \(engineBadge(for: download.model.engine))"
                        Button {
                            chat.chooseLocalModel(download)
                        } label: {
                            if download.model.name == selected.model.name {
                                Label(title, systemImage: "checkmark")
                            } else {
                                Text(title)
                            }
                        }
                    }
                    Divider()
                    Button("Manage Local Models…", action: showLlamaSettings)
                }
                .menuStyle(.borderlessButton)
                .fixedSize()
                .font(.caption)
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 8)
            .background(
                RoundedRectangle(cornerRadius: 8, style: .continuous)
                    .fill(Color(nsColor: .controlBackgroundColor))
            )
            .overlay(
                RoundedRectangle(cornerRadius: 8, style: .continuous)
                    .strokeBorder(Color(nsColor: .separatorColor), lineWidth: 1)
            )
        } else if let recommended = recommendedToDownload {
            VStack(alignment: .leading, spacing: 10) {
                Text("This project needs a local model")
                    .font(.callout.weight(.semibold))
                let sizeLabel = ByteCountFormatter.string(
                    fromByteCount: Int64(recommended.total),
                    countStyle: .file
                )
                let hostLabel = recommended.hosts.isEmpty
                    ? "verified source"
                    : recommended.hosts.joined(separator: ", ")
                let recommendedSummary = "Recommended for this Mac: \(recommended.model.label) "
                    + "(\(sizeLabel) from \(hostLabel)). Nothing downloads until you confirm."
                Text(recommendedSummary)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                if recommended.isUnderWay {
                    let fraction = recommended.total > 0
                        ? Double(recommended.done) / Double(recommended.total)
                        : 0
                    HStack(spacing: 10) {
                        ProgressView(value: min(max(fraction, 0), 1))
                            .frame(maxWidth: 240)
                        Button("Pause") { recommended.pause() }
                            .buttonStyle(.cloakPush)
                            .controlSize(.small)
                    }
                } else {
                    HStack(spacing: 10) {
                        Button("Download \(recommended.model.label)") {
                            recommended.start()
                        }
                        .buttonStyle(.cloakProminent)
                        Button("Open Local Models", action: showLlamaSettings)
                            .buttonStyle(.cloakPush)
                    }
                }
            }
            .padding(14)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(
                RoundedRectangle(cornerRadius: 10, style: .continuous)
                    .fill(Color(nsColor: .controlBackgroundColor))
            )
            .overlay(
                RoundedRectangle(cornerRadius: 10, style: .continuous)
                    .strokeBorder(Color(nsColor: .separatorColor), lineWidth: 1)
            )
        } else {
            statusBanner(
                icon: "cpu",
                tint: .secondary,
                title: "No local model installed",
                body: "Open Local Models to install a built-in model that runs offline on this Mac."
            )
        }
    }

    // MARK: - Active Session (Ready / Running / Review / Applied)

    private func activeSessionView(_ snap: AgentSessionSnapshotDTO) -> some View {
        VStack(alignment: .leading, spacing: 16) {
            sessionHeader(snap)

            if snap.phase == "stop_unconfirmed" {
                statusBanner(
                    icon: "exclamationmark.octagon",
                    tint: .red,
                    title: "Stop unconfirmed",
                    body: "Cloak could not confirm that background work stopped. Clear the session before starting another run."
                )
            }

            if let savedFile = store.lastSavedFileName, snap.stagedProposal == nil {
                let savedCopy = store.lastSavedWasSample
                    ? "Saved \(savedFile) on this device. Cloak didn’t publish the site."
                    : "Saved \(savedFile) on this device."
                statusBanner(
                    icon: "checkmark.circle",
                    tint: .green,
                    title: savedCopy,
                    body: "You can ask a follow-up question or clear this session."
                )
            }

            if !snap.messages.isEmpty {
                conversationList(snap)
            }

            if snap.isActivePhase || store.busy {
                liveProgressRow
            }

            if let proposal = snap.stagedProposal {
                reviewCard(snap: snap, proposal: proposal)
            }

            if let err = store.localError ?? snap.lastError,
               snap.lastErrorCode != "stale_file" {
                errorInlineText(err)
            }

            if snap.stagedProposal == nil && snap.phase != "stop_unconfirmed" {
                composerSection(snap)
            }

            trustFooter(snap)
        }
    }

    private func sessionHeader(_ snap: AgentSessionSnapshotDTO) -> some View {
        HStack(alignment: .center, spacing: 10) {
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 6) {
                    Text(snap.projectName ?? "Project")
                        .font(.headline)
                    Text("·")
                        .foregroundStyle(.secondary)
                    Text(store.target.map { "Boundless · \($0.rail.label)" } ?? "On this device")
                        .font(.callout)
                        .foregroundStyle(.secondary)
                }
                let modelText = snap.pinnedModelLabel?.isEmpty == false
                    ? snap.pinnedModelLabel!
                    : (snap.pinnedModel ?? "Built-in local model")
                Text("Project read access · Commands off · \(modelText)")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .lineLimit(2)
            }
            Spacer(minLength: 8)
            Button("Clear") {
                Task { await store.clear() }
            }
            .buttonStyle(.cloakPush)
            .controlSize(.small)
            .accessibilityIdentifier("agent.session.clear")
        }
        .padding(.bottom, 6)
        .overlay(alignment: .bottom) { Divider() }
    }

    private func conversationList(_ snap: AgentSessionSnapshotDTO) -> some View {
        LazyVStack(alignment: .leading, spacing: 10) {
            ForEach(snap.messages) { msg in
                VStack(alignment: .leading, spacing: 6) {
                    Text(msg.role == "user" ? "You" : "Cloak Agent")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(.secondary)
                    Text(msg.text)
                        .font(.body)
                        .foregroundStyle(.primary)
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                    if !msg.sourcesRead.isEmpty {
                        sourceEvidenceStrip(paths: msg.sourcesRead, excerpts: snap.sourceExcerpts)
                    }
                }
                .padding(12)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(
                    RoundedRectangle(cornerRadius: 9, style: .continuous)
                        .fill(
                            msg.role == "user"
                                ? Color(nsColor: .controlBackgroundColor)
                                : Color(nsColor: .textBackgroundColor)
                        )
                )
                .overlay(
                    RoundedRectangle(cornerRadius: 9, style: .continuous)
                        .strokeBorder(Color(nsColor: .separatorColor), lineWidth: 1)
                )
            }
        }
    }

    private func sourceEvidenceStrip(
        paths: [String],
        excerpts: [AgentSourceExcerptDTO]
    ) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 6) {
                Text("Sources read:")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                ForEach(paths, id: \.self) { rel in
                    let hasExcerpt = excerpts.contains { $0.relativePath == rel }
                    let isOpen = store.expandedSourcePath == rel
                    Button {
                        if hasExcerpt {
                            store.expandedSourcePath = isOpen ? nil : rel
                        }
                    } label: {
                        Label(
                            "Read \((rel as NSString).lastPathComponent)",
                            systemImage: isOpen ? "chevron.up" : "doc.text"
                        )
                        .font(.caption.weight(.medium))
                    }
                    .buttonStyle(.link)
                    .disabled(!hasExcerpt)
                }
            }
            if let openPath = store.expandedSourcePath,
               paths.contains(openPath),
               let excerpt = excerpts.first(where: { $0.relativePath == openPath }) {
                VStack(alignment: .leading, spacing: 4) {
                    Text("\(excerpt.relativePath) · \(excerpt.lineCount) lines")
                        .font(.caption2.monospaced())
                        .foregroundStyle(.secondary)
                    Text(excerpt.content)
                        .font(.caption.monospaced())
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                .padding(10)
                .background(
                    RoundedRectangle(cornerRadius: 7, style: .continuous)
                        .fill(Color(nsColor: .controlBackgroundColor))
                )
            }
        }
    }

    private var liveProgressRow: some View {
        HStack(spacing: 10) {
            ProgressView()
                .controlSize(.small)
            Text(store.activeStageLabel)
                .font(.callout.weight(.medium))
                .foregroundStyle(.primary)
            Spacer(minLength: 8)
            if store.phase != "finishing_save" {
                Button("Stop") {
                    Task { await store.stop() }
                }
                .buttonStyle(.cloakPush)
                .controlSize(.small)
                .accessibilityIdentifier("agent.run.stop")
            }
        }
        .padding(12)
        .background(
            RoundedRectangle(cornerRadius: 9, style: .continuous)
                .fill(Color(nsColor: .controlBackgroundColor))
        )
        .overlay(
            RoundedRectangle(cornerRadius: 9, style: .continuous)
                .strokeBorder(Color(nsColor: .separatorColor), lineWidth: 1)
        )
    }

    // MARK: - Review Card (Host-Derived Current vs Proposed + Exact Edit Toggle)

    private func reviewCard(
        snap: AgentSessionSnapshotDTO,
        proposal: AgentStagedProposalDTO
    ) -> some View {
        let isStale = snap.lastErrorCode == "stale_file"
        return VStack(alignment: .leading, spacing: 14) {
            HStack(alignment: .center, spacing: 8) {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Suggested edit · \(proposal.fileName)")
                        .font(.headline)
                    Text("\(proposal.relativePath) · +\(proposal.addedLines) / -\(proposal.removedLines)")
                        .font(.caption.monospaced())
                        .foregroundStyle(.secondary)
                }
                Spacer(minLength: 8)
                Button(store.showExactEdit ? "Hide exact edit" : "Show exact edit") {
                    store.showExactEdit.toggle()
                }
                .buttonStyle(.link)
                .font(.caption.weight(.medium))
                .accessibilityIdentifier("agent.review.diff.toggle")
            }

            if !snap.sourceExcerpts.isEmpty {
                sourceEvidenceStrip(
                    paths: snap.sourceExcerpts.map(\.relativePath),
                    excerpts: snap.sourceExcerpts
                )
            }

            if !proposal.changeRows.isEmpty {
                LazyVStack(alignment: .leading, spacing: 8) {
                    ForEach(proposal.changeRows) { row in
                        VStack(alignment: .leading, spacing: 6) {
                            Text("Line \(row.lineNumber)")
                                .font(.caption2.monospaced())
                                .foregroundStyle(.secondary)
                            HStack(alignment: .top, spacing: 12) {
                                VStack(alignment: .leading, spacing: 2) {
                                    Text("Current")
                                        .font(.caption2.weight(.semibold))
                                        .foregroundStyle(.secondary)
                                    Text(row.currentLine.isEmpty ? "(blank)" : row.currentLine)
                                        .font(.callout.monospaced())
                                        .foregroundStyle(.primary)
                                        .textSelection(.enabled)
                                }
                                .frame(maxWidth: .infinity, alignment: .leading)
                                VStack(alignment: .leading, spacing: 2) {
                                    Text("Proposed")
                                        .font(.caption2.weight(.semibold))
                                        .foregroundStyle(.green)
                                    Text(row.proposedLine.isEmpty ? "(removed)" : row.proposedLine)
                                        .font(.callout.monospaced())
                                        .foregroundStyle(.primary)
                                        .textSelection(.enabled)
                                }
                                .frame(maxWidth: .infinity, alignment: .leading)
                            }
                        }
                        .padding(10)
                        .background(
                            RoundedRectangle(cornerRadius: 7, style: .continuous)
                                .fill(Color(nsColor: .textBackgroundColor))
                        )
                    }
                }
            }

            if store.showExactEdit || proposal.changeRows.isEmpty {
                ScrollView(.horizontal, showsIndicators: true) {
                    Text(proposal.previewDiff)
                        .font(.caption.monospaced())
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(10)
                }
                .background(
                    RoundedRectangle(cornerRadius: 7, style: .continuous)
                        .fill(Color(nsColor: .textBackgroundColor))
                )
                .overlay(
                    RoundedRectangle(cornerRadius: 7, style: .continuous)
                        .strokeBorder(Color(nsColor: .separatorColor), lineWidth: 1)
                )
            }

            if isStale {
                HStack(alignment: .center, spacing: 10) {
                    Image(systemName: "exclamationmark.triangle")
                        .foregroundStyle(.orange)
                        .accessibilityHidden(true)
                    Text("Someone edited \(proposal.fileName). Check it again before saving.")
                        .font(.caption.weight(.medium))
                        .foregroundStyle(.primary)
                    Spacer(minLength: 6)
                    Button("Check again") {
                        Task { await store.recheckProposal(proposal, chat: chat) }
                    }
                    .buttonStyle(.cloakPush)
                    .controlSize(.small)
                    .disabled(store.busy)
                    .accessibilityIdentifier("agent.review.recheck")
                }
                .padding(10)
                .background(
                    RoundedRectangle(cornerRadius: 8, style: .continuous)
                        .fill(Color.orange.opacity(0.10))
                )
            }

            Text("Nothing has changed yet. Saving updates one local file.")
                .font(.caption)
                .foregroundStyle(.secondary)

            HStack(spacing: 10) {
                Button("Discard") {
                    Task { await store.discardProposal(proposal) }
                }
                .buttonStyle(.cloakPush)
                .disabled(store.busy)
                .accessibilityIdentifier("agent.review.discard")

                Spacer(minLength: 0)

                Button("Save to \(proposal.fileName)") {
                    Task { await store.applyProposal(proposal, chat: chat) }
                }
                .buttonStyle(.cloakProminent)
                .disabled(store.busy || isStale)
                .accessibilityIdentifier("agent.review.apply")
            }
        }
        .padding(14)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(
            RoundedRectangle(cornerRadius: 10, style: .continuous)
                .fill(Color(nsColor: .controlBackgroundColor))
        )
        .overlay(
            RoundedRectangle(cornerRadius: 10, style: .continuous)
                .strokeBorder(Color(nsColor: .separatorColor), lineWidth: 1)
        )
    }

    // MARK: - Composer & Trust Footer

    private func composerSection(_ snap: AgentSessionSnapshotDTO) -> some View {
        let primaryLabel = snap.isSampleProject && snap.messages.isEmpty ? "Check times" : "Run"
        let trimmed = store.draftPrompt.trimmingCharacters(in: .whitespacesAndNewlines)
        return VStack(alignment: .leading, spacing: 10) {
            if snap.isSampleProject && !snap.sampleFiles.isEmpty {
                HStack(spacing: 8) {
                    ForEach(snap.sampleFiles, id: \.self) { file in
                        Label(file, systemImage: "doc.text")
                            .font(.caption.monospaced())
                            .foregroundStyle(.secondary)
                            .padding(.horizontal, 8)
                            .padding(.vertical, 4)
                            .background(
                                RoundedRectangle(cornerRadius: 6, style: .continuous)
                                    .fill(Color(nsColor: .controlBackgroundColor))
                            )
                    }
                }
            }

            TextField(
                "Ask Cloak to inspect files or suggest one edit…",
                text: $store.draftPrompt,
                axis: .vertical
            )
            .textFieldStyle(.plain)
            .lineLimit(3...6)
            .padding(10)
            .background(
                RoundedRectangle(cornerRadius: 9, style: .continuous)
                    .fill(Color(nsColor: .textBackgroundColor))
            )
            .overlay(
                RoundedRectangle(cornerRadius: 9, style: .continuous)
                    .strokeBorder(Color(nsColor: .separatorColor), lineWidth: 1)
            )
            .disabled(store.isRunning || store.busy)
            .accessibilityLabel("Agent prompt")

            HStack {
                Spacer(minLength: 0)
                if store.isRunning {
                    Button("Stop") {
                        Task { await store.stop() }
                    }
                    .buttonStyle(.cloakPush)
                    .accessibilityIdentifier("agent.run.stop")
                } else {
                    Button(primaryLabel) {
                        Task { await store.startTurn(chat: chat) }
                    }
                    .buttonStyle(.cloakProminent)
                    .disabled(trimmed.isEmpty || store.busy || hasExternalServer)
                    .accessibilityIdentifier("agent.run.start")
                }
            }
        }
    }

    private func trustFooter(_ snap: AgentSessionSnapshotDTO) -> some View {
        let readNote = snap.isSampleProject
            ? "Cloak can read both sample files. You approve edits before saving."
            : "Cloak can read eligible text files in this folder. You approve edits before saving."
        let footer = store.target == nil
            ? "\(readNote) Conversation isn’t saved."
            : "Review before sharing with Boundless or saving changes."
        return Text(footer)
            .font(.caption)
            .foregroundStyle(.secondary)
    }

    private func statusBanner(
        icon: String,
        tint: Color,
        title: String,
        body: String
    ) -> some View {
        HStack(alignment: .top, spacing: 10) {
            Image(systemName: icon)
                .foregroundStyle(tint)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                Text(title)
                    .font(.callout.weight(.semibold))
                Text(body)
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
        }
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(
            RoundedRectangle(cornerRadius: 9, style: .continuous)
                .fill(tint.opacity(0.08))
        )
        .overlay(
            RoundedRectangle(cornerRadius: 9, style: .continuous)
                .strokeBorder(tint.opacity(0.30), lineWidth: 1)
        )
    }

    private func errorInlineText(_ message: String) -> some View {
        HStack(alignment: .top, spacing: 8) {
            Image(systemName: "exclamationmark.circle")
                .foregroundStyle(.red)
                .accessibilityHidden(true)
            Text(message)
                .font(.caption)
                .foregroundStyle(.red)
                .textSelection(.enabled)
        }
        .padding(10)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(
            RoundedRectangle(cornerRadius: 8, style: .continuous)
                .fill(Color.red.opacity(0.08))
        )
    }
}
