import AppKit
import CloakChat
import CloakControl
import CloakFFI
import CloakSupervisor
import SwiftUI

struct LlamaPane: View {
    @Bindable var settings: AppSettings
    let downloads: [ModelDownload]
    let adapterDownloads: [String: ModelDownload]
    let rewording: Manifest.Model
    enum UpdateCheckState: Equatable { case idle, upToDate, updatesAvailable(Int), incomplete, failed }
    enum ListRefreshState: Equatable { case idle, upToDate, added(Int), notice(String) }
    struct PreviewState {
        var checkingUpdates = false, updateState: UpdateCheckState = .idle
        var refreshingList = false, listRefreshState: ListRefreshState = .idle
        var newModelIDs: [String] = []
    }
    var preview: PreviewState? = nil

    @State private var discovered: [DiscoveredLocalModel] = []
    @State private var scanningServers = false
    @State private var lastScannedAt: Date?
    @State private var showMoreModels = false
    @State private var ggufBadges: [String: [String]] = [:]
    @State private var updatesByModel: [String: PublisherChange] = [:]
    @State private var updateCheck: Task<Void, Never>?
    @State private var updateCheckState: UpdateCheckState = .idle
    @State private var refreshingList = false
    @State private var listRefreshState: ListRefreshState = .idle
    @State private var newlyAddedModelIDs: [String] = []
    @State private var extraMatrixModels: [EvaluatedMatrixModelDTO] = []
    @State private var baselineMatrixModelIDs: Set<String> = []
    @State private var overridesReport: UserModelOverridesReport?
    @State private var trackedVmlxDownload = false
    @State private var requestedModel: String?
    @State private var freeDiskBytes: UInt64? = MacHardwareProfile.availableDiskBytes(at: Launch.layout.support)
    @State private var matrixResolution: MachineMatrixResolutionDTO?
    @ScaledMetric(relativeTo: .body) private var roleSymbolWidth: CGFloat = 16
    private static let featuredAvailableTopID = "qwen4-35b-a3b-ud-q3"

    private static func ranked(_ models: [ModelDownload], prioritizeFeatured: Bool = false) -> [ModelDownload] {
        func statusRank(_ s: TestedModelRecord.QualificationStatus?) -> Int {
            switch s { case .verifiedDefault: 0; case .verifiedAlternative: 1; case .evaluationCandidate: 2; case .experimentalEngine: 3; case nil: 4 }
        }
        func roleRank(_ r: LocalModelRole?) -> Int {
            switch r { case .everyday: 0; case .fastSmall: 1; case .codingTools: 2; case .specialist: 3; case nil: 4 }
        }
        return models.sorted { l, r in
            if l.fits != r.fits { return l.fits }
            if prioritizeFeatured && l.fits && r.fits {
                let lf = l.model.name == featuredAvailableTopID, rf = r.model.name == featuredAvailableTopID
                if lf != rf { return lf }
            }
            let lr = LocalModelCatalog.builtInRecord(for: l.model.name), rr = LocalModelCatalog.builtInRecord(for: r.model.name)
            if statusRank(lr?.status) != statusRank(rr?.status) { return statusRank(lr?.status) < statusRank(rr?.status) }
            if roleRank(lr?.role) != roleRank(rr?.role) { return roleRank(lr?.role) < roleRank(rr?.role) }
            if (lr?.highlightBadge != nil) != (rr?.highlightBadge != nil) { return lr?.highlightBadge != nil }
            return l.model.memory < r.model.memory
        }
    }

    var body: some View {
        let hardware = MacHardwareProfile.current
        let chipTier: LocalChipTier = switch hardware.tier { case .base: .base; case .pro: .pro; case .max: .max; case .ultra: .ultra }
        let guidance = hardware.localModelGuidance
        let chatDownloads = Self.ranked(downloads.filter { !$0.rewords })
        let rewriterDownload = downloads.first(where: \.rewords)
        let bestDownload = chatDownloads.first { $0.fits && $0.model.name == guidance.recommendedBuiltInID }
            ?? chatDownloads.first { $0.fits && $0.model.engine == .vmlx } ?? chatDownloads.first(where: \.fits)
        let externalSelection = settings.externalLocalSelection
        let chosenBuiltIn = settings.answerModel.flatMap { id in chatDownloads.contains { $0.model.name == id } ? id : nil } ?? bestDownload?.model.name
        let chosenDownload = chatDownloads.first { $0.model.name == chosenBuiltIn } ?? bestDownload
        let best = bestDownload?.model.name
        let hosts = downloads.flatMap(\.hosts).reduce(into: [String]()) { if !$0.contains($1) { $0.append($1) } }
        let bullets = [
            "Downloads fetch verified weights straight from \(hosts.joined(separator: " and ")), which sees this Mac's IP address.",
            "Download size, working memory (weights + KV cache + runtime buffers), and tested Cloak context are listed separately.",
            "Inkling 2 Mini JANGH2 measured on M4 Max 48 GB: 74.1 tok/s lean (5.6 GB RSS; ~10.3 GB peak autoregressive, ~12.9 GB peak with DSpark MTP on ≥24 GB).",
            "Prompt rewriting always uses \(rewording.label) separately from your Local chat model.",
        ]

        Form {
            tasksSection(hardware: hardware, chipTier: chipTier, chatDownloads: chatDownloads, externalSelection: externalSelection, chosenBuiltIn: chosenBuiltIn)
            let hasMLXActivity = chatDownloads.contains { $0.model.engine == .vmlx && ($0.state == .installed || $0.isUnderWay) }
            if let vmlxPack = Launch.supervisor.manifest.pack(.vmlx) {
                let vmlxState = Launch.supervisor.runtimePacks.state(for: .vmlx)
                if vmlxState.isBusy || trackedVmlxDownload || (hasMLXActivity && !vmlxState.isReady) {
                    vmlxRuntimeBanner(pack: vmlxPack, state: vmlxState, hasModel: hasMLXActivity)
                }
            }
            let pinnedSet = Set(settings.pinnedLocalModels)
            let installedModels = chatDownloads.filter { $0.state == .installed || ($0.isReplacing && $0.verification != nil) }
            let installedIDs = Set(installedModels.map(\.model.name))
            let availableModels = Self.ranked(chatDownloads.filter { !installedIDs.contains($0.model.name) }, prioritizeFeatured: true)
            let effCheckingUpdates = preview?.checkingUpdates ?? (updateCheck != nil)
            let effUpdateState = preview?.updateState ?? publisherState(for: installedModels)
            let effRefreshingList = preview?.refreshingList ?? refreshingList
            let effListRefreshState = preview?.listRefreshState ?? listRefreshState
            let effNewIDs = preview?.newModelIDs ?? newlyAddedModelIDs
            let newSet = Set(effNewIDs)
            let currentVersion = "v\(Launch.manifest.release)"

            Section {
                if installedModels.isEmpty {
                    Text("No built-in models downloaded yet. Pick a recommended model above or install one below.")
                        .font(.callout).foregroundStyle(.secondary)
                } else {
                    let pinnedInstalled = installedModels.filter { pinnedSet.contains($0.model.name) }
                    let otherInstalled = installedModels.filter { !pinnedSet.contains($0.model.name) }
                    ForEach(pinnedInstalled, id: \.model.name) { modelRow($0, chosenBuiltIn: chosenBuiltIn, externalSelection: externalSelection, best: best, pinned: true, isNew: false) }
                    if !pinnedInstalled.isEmpty && !otherInstalled.isEmpty { Divider().opacity(0.45) }
                    ForEach(otherInstalled, id: \.model.name) { modelRow($0, chosenBuiltIn: chosenBuiltIn, externalSelection: externalSelection, best: best, pinned: false, isNew: false) }
                }
            } header: {
                HStack(spacing: 6) {
                    Text("Installed Models")
                    if !installedModels.isEmpty {
                        Text("\(installedModels.count)").font(.caption2.weight(.semibold).monospacedDigit()).foregroundStyle(.secondary)
                            .padding(.horizontal, 6).padding(.vertical, 1).background(Color.primary.opacity(0.06), in: Capsule())
                    }
                    InfoButton("About Model", hint: bullets.joined(separator: " ")) { BulletNote("Local Models", bullets: bullets) }
                    Spacer(minLength: 6)
                    if effCheckingUpdates {
                        HStack(spacing: 4) { ProgressView().controlSize(.mini); Text("Checking…").font(.caption).foregroundStyle(.secondary) }
                    } else if effUpdateState == .upToDate {
                        HStack(spacing: 3) {
                            Image(systemName: "checkmark.circle.fill").font(.caption2).foregroundStyle(.green)
                            Text("No changes reported").font(.caption).foregroundStyle(.secondary)
                        }
                    } else if case .updatesAvailable(let count) = effUpdateState {
                        HStack(spacing: 3) {
                            Image(systemName: "info.circle").font(.caption2)
                            Text("Publisher changes (\(count))").font(.caption.weight(.medium))
                        }
                    } else if effUpdateState == .incomplete {
                        Text("Check incomplete").font(.caption).foregroundStyle(.orange)
                            .tip("Publisher file hashes were unavailable for some files.")
                    } else if effUpdateState == .failed {
                        Text("Check failed").font(.caption).foregroundStyle(.orange)
                            .tip("Couldn’t check publisher information. Try Check Updates again.")
                    }
                    Text(currentVersion).font(.caption2.monospacedDigit()).foregroundStyle(.tertiary)
                        .tip("Cloak \(currentVersion)\(matrixResolution.map { " · Catalog \($0.matrixRevision)" } ?? "")")
                    if settings.securityProfile == .privateCloud {
                        Button("Check Updates") { checkModelUpdates(manual: true) }
                            .buttonStyle(.borderless).font(.caption).disabled(installedModels.isEmpty || effCheckingUpdates || settings.offlineSessionEnforced)
                            .tip(settings.offlineSessionEnforced ? "Paused while Strict Offline Session is on." : "Compare the publisher’s files on Hugging Face with the versions in this Cloak release.")
                    }
                }
            }.onChange(of: installedIDs) { clearPublisherCheck() }

            if !availableModels.isEmpty || !extraMatrixModels.isEmpty {
                let newlyAddedDownloads = effNewIDs.compactMap { id in availableModels.first { $0.model.name == id } }
                let pinnedAvailable = availableModels.filter { !newSet.contains($0.model.name) && pinnedSet.contains($0.model.name) }
                let otherAvailable = availableModels.filter { !newSet.contains($0.model.name) && !pinnedSet.contains($0.model.name) }
                Section {
                    ForEach(extraMatrixModels) { entry in
                        NewMatrixModelRow(entry: entry).transition(.asymmetric(insertion: .move(edge: .top).combined(with: .opacity), removal: .opacity))
                    }
                    ForEach(newlyAddedDownloads, id: \.model.name) { download in
                        modelRow(download, chosenBuiltIn: chosenBuiltIn, externalSelection: externalSelection, best: best, pinned: pinnedSet.contains(download.model.name), isNew: true)
                            .transition(.asymmetric(insertion: .move(edge: .top).combined(with: .opacity), removal: .opacity))
                    }
                    if (!extraMatrixModels.isEmpty || !newlyAddedDownloads.isEmpty) && (!pinnedAvailable.isEmpty || !otherAvailable.isEmpty) { Divider().opacity(0.45) }
                    ForEach(pinnedAvailable, id: \.model.name) { modelRow($0, chosenBuiltIn: chosenBuiltIn, externalSelection: externalSelection, best: best, pinned: true, isNew: false) }
                    if !pinnedAvailable.isEmpty && !otherAvailable.isEmpty { Divider().opacity(0.45) }
                    ForEach(otherAvailable, id: \.model.name) { modelRow($0, chosenBuiltIn: chosenBuiltIn, externalSelection: externalSelection, best: best, pinned: false, isNew: false) }
                } header: {
                    HStack(spacing: 6) {
                        Text("Available to Install")
                        Text("\(availableModels.count + extraMatrixModels.count)").font(.caption2.weight(.semibold).monospacedDigit()).foregroundStyle(.secondary)
                            .padding(.horizontal, 6).padding(.vertical, 1).background(Color.primary.opacity(0.06), in: Capsule())
                        Button { refreshAvailableList() } label: {
                            HStack(spacing: 4) {
                                if effRefreshingList { ProgressView().controlSize(.mini); Text("Refreshing…") }
                                else { Image(systemName: "arrow.clockwise").font(.caption2); Text("Refresh List") }
                            }
                        }
                        .buttonStyle(.borderless).font(.caption).disabled(effRefreshingList)
                        .tip("Check for newly approved models compatible with this Mac.")
                        if !effRefreshingList {
                            if effListRefreshState == .upToDate {
                                Label("List unchanged", systemImage: "checkmark.circle").font(.caption).foregroundStyle(.secondary)
                            } else if case .added(let count) = effListRefreshState {
                                Text("+\(count) new").font(.caption.weight(.medium)).foregroundStyle(.tint)
                            }
                        }
                        Spacer(minLength: 6)
                        Text("Ranked for \(hardware.summaryBadge)").font(.caption2).foregroundStyle(.secondary).lineLimit(1)
                    }
                    if !effRefreshingList, case .notice(let message) = effListRefreshState {
                        Text(message).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    }
                } footer: {
                    HStack(spacing: 4) {
                        Text("Open-source engines run every model on this Mac.")
                        InfoButton("Engines") {
                            LinkNote(text: "[vmlx-swift](https://github.com/osaurus-ai/vmlx-swift) (pinned 52fdb628 · RAM-only KV cache) · [nanoattention](https://github.com/justrach/nanoattention) (v0.3.4 · Zig + Metal · DFlash 2) · [llama.cpp](https://github.com/ggml-org/llama.cpp) (GGUF & prompt rewriter).")
                        }
                    }
                }
            }

            if hardware.isM5OrNewer || hardware.canRunInkling2Small { smallQuantsSection(hardware: hardware, guidance: guidance) }
            LocalModelStudioSection(settings: settings, discovered: discovered, freeDiskBytes: freeDiskBytes)
            ModelSharingSection(settings: settings, chatDownloads: chatDownloads)
            localServersSection(externalSelection: externalSelection)

            Section {
                LabeledContent("Depth") {
                    Picker("Depth", selection: $settings.localReasoningEffort) {
                        ForEach(LocalReasoningEffort.allCases) { Text($0.title).tag($0) }
                    }.pickerStyle(.segmented).labelsHidden().fixedSize()
                }
            } header: { Text("Thinking") } footer: { Text(settings.localReasoningEffort.detail) }

            testingSection(hardware: hardware, chipTier: chipTier)

            if externalSelection == nil, let adapter = chosenDownload?.model.unfilteredLora, let adapterDownload = adapterDownloads[adapter.name] {
                UnfilteredAdapterSection(settings: settings, adapter: adapter, download: adapterDownload)
            }
            if let rewriterDownload {
                Section {
                    ModelRow(download: rewriterDownload, chosen: false, best: false, selectable: false) {}
                } header: { Text("Prompt Rewriter") } footer: {
                    Text("Rewrites prompts on this Mac before Private Cloud, Anon Inference, Connected Apps and agents send them over Tor.")
                }
            }
            userOverridesSection
        }
        .onAppear { refresh(); refreshMatrix(); scanLocalServers(); inspectInstalledGGUFs(); loadUserOverrides(); if settings.securityProfile == .privateCloud && !settings.offlineSessionEnforced { checkModelUpdates(manual: false) } }
        .onReturn { refresh(); refreshMatrix(); scanLocalServers(); inspectInstalledGGUFs(); loadUserOverrides() }
        .onDisappear { clearPublisherCheck() }
        .onChange(of: settings.securityProfile == .privateCloud && !settings.offlineSessionEnforced) { _, allowed in
            if !allowed { clearPublisherCheck() }
        }
        .onChange(of: downloads.map(\.state)) { refresh(); inspectInstalledGGUFs() }
        .onChange(of: Launch.supervisor.runtimePacks.state(for: .vmlx).isBusy, initial: true) { _, busy in if busy { trackedVmlxDownload = true } }
    }

    private func tasksSection(
        hardware: MacHardwareProfile, chipTier: LocalChipTier, chatDownloads: [ModelDownload],
        externalSelection: AppSettings.ExternalLocalSelection?, chosenBuiltIn: String?
    ) -> some View {
        Section {
            #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
            let effMatrix = BreakUIStore.shared.isActive ? BreakUIStore.shared.matrixResolution : matrixResolution
            let effBadge = BreakUIStore.shared.hardwareBadgeOverride ?? hardware.summaryBadge(freeDiskBytes: freeDiskBytes)
            #else
            let effMatrix = matrixResolution; let effBadge = hardware.summaryBadge(freeDiskBytes: freeDiskBytes)
            #endif
            VStack(alignment: .leading, spacing: 6) {
                HStack(spacing: 6) {
                    Image(systemName: "cpu").foregroundStyle(.tint).accessibilityHidden(true)
                    Text("Recommended").font(.subheadline.weight(.semibold)).lineLimit(1).layoutPriority(1)
                    Spacer(minLength: 6)
                    Text(effBadge).font(.caption2.weight(.medium)).foregroundStyle(.secondary).monospacedDigit()
                        .lineLimit(1).minimumScaleFactor(0.85).truncationMode(.tail)
                        .padding(.horizontal, 7).padding(.vertical, 2).background(Color.primary.opacity(0.06), in: Capsule())
                        .tip(effMatrix.map { "Matrix \($0.matrixRevision) · \($0.matchedTierLabel) · \($0.recommendedModels.count) recommended of \($0.allowedModels.count) allowed\($0.diskConstrainedIds.isEmpty ? "" : " · \($0.diskConstrainedIds.count) constrained by free disk")" } ?? hardware.summaryBadge)
                }
                Text(effMatrix?.guidance ?? LocalModelCatalog.hardwareGuidance(memoryGiB: hardware.memoryGiB, chipTier: chipTier, chipGeneration: hardware.generation))
                    .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }.padding(.vertical, 2)

            ForEach([LocalModelRole.everyday, .fastSmall, .codingTools]) { role in
                ForEach(LocalModelCatalog.recommendedList(for: role, memoryGiB: hardware.memoryGiB, chipTier: chipTier, chipGeneration: hardware.generation)) { rec in
                    let matching = rec.builtInModelName.flatMap { name in chatDownloads.first { $0.model.name == name } }
                    let isSelected = externalSelection == nil && matching?.model.name == chosenBuiltIn
                    let requirement = matching.flatMap { chatRequirement(for: $0, selected: isSelected) }
                    HStack(alignment: .top, spacing: 8) {
                        Image(systemName: role.symbol).foregroundStyle(.tint).frame(width: roleSymbolWidth).padding(.top, 2).accessibilityHidden(true)
                        VStack(alignment: .leading, spacing: 2) {
                            HStack(spacing: 6) {
                                Text(role.title).font(.callout.weight(.semibold))
                                Text("· \(rec.name)").font(.callout).foregroundStyle(.secondary).lineLimit(1)
                                if let highlight = rec.highlightBadge {
                                    Text(highlight).font(.caption2.weight(.semibold)).foregroundStyle(.tint)
                                        .padding(.horizontal, 6).padding(.vertical, 1).background(.tint.opacity(0.14), in: Capsule()).fixedSize()
                                } else { Self.statusPill(rec.status) }
                            }
                            Text(rec.resourceSummary).font(.caption).foregroundStyle(.secondary).monospacedDigit()
                            if let requirement {
                                Text(requirement).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                            } else if let matching, matching.fits, case .stopped = matching.state,
                               let reason = matching.blocked.map(DownloadSection.text) ?? DownloadSection.note(matching) {
                                Text(reason).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                            }
                            if !rec.capabilities.badges.isEmpty {
                                HStack(spacing: 4) {
                                    ForEach(rec.capabilities.badges, id: \.self) { pill in
                                        Text(pill).font(.caption2).foregroundStyle(.secondary).padding(.horizontal, 5).padding(.vertical, 1).background(Color.primary.opacity(0.05), in: Capsule())
                                    }
                                }.padding(.top, 1)
                            }
                        }
                        Spacer(minLength: 6)
                        if let matching, matching.fits {
                            if matching.state == .installed {
                                if case .mismatch = matching.verification {
                                    StatusPill("Repair below", .blocked)
                                } else {
                                    if isSelected {
                                        Image(systemName: "checkmark").foregroundStyle(.tint).accessibilityLabel("Installed and selected")
                                    } else {
                                        Button("Use") { selectModel(matching.model.name) }.controlSize(.small)
                                    }
                                    Button("Chat") {
                                        if isSelected { requestedModel = nil }
                                        else { selectModel(matching.model.name) }
                                        AppDelegate.current?.openNewChat(mode: .llama)
                                    }.controlSize(.small).disabled(requirement != nil)
                                        .tip(requirement ?? "Open Local Chat with \(rec.name).")
                                }
                            } else if matching.isUnderWay {
                                StatusPill(matching.stateWord.text, matching.stateWord.tone)
                            } else {
                                Button(matching.hasTransfer ? matching.resumeTitle : "Install") { installRecommendation(matching) }
                                    .controlSize(.small).buttonStyle(.cloakProminent).disabled(matching.blocked != nil)
                            }
                        } else if let url = rec.repositoryURL {
                            Link(destination: url) { Label("Open on Hugging Face", systemImage: "arrow.up.right.square").labelStyle(.iconOnly) }.help("View \(rec.repo) on Hugging Face")
                        }
                    }.padding(.vertical, 1)
                }
            }
        } header: { Text("Recommended for This Mac") } footer: { Text("Tailored to \(hardware.summaryBadge). Photos and Coding tools tags show only once Cloak has tested them end to end.") }
    }

    private func smallQuantsSection(hardware: MacHardwareProfile, guidance: MacHardwareProfile.ModelGuidance) -> some View {
        Section {
            ForEach(MacHardwareProfile.verifiedInkling2SmallQuants) { quant in
                let fits = hardware.memoryGiB >= quant.minRAMGiB, isTopPick = guidance.recommendedSmallQuant?.id == quant.id
                HStack(alignment: .top, spacing: 8) {
                    Image(systemName: fits ? "checkmark.circle.fill" : "exclamationmark.circle").foregroundStyle(fits ? .green : .secondary).padding(.top, 2).accessibilityLabel(fits ? "Fits" : "Too large")
                    VStack(alignment: .leading, spacing: 2) {
                        HStack(spacing: 6) {
                            Text(quant.title).fontWeight(isTopPick ? .semibold : .regular)
                            if fits && isTopPick { StatusPill("Best fit", .ready) } else if !fits { StatusPill("Needs \(quant.minRAMGiB) GB", .off) }
                        }
                        Text("\(quant.engine) · \(String(format: "%.1f", quant.sizeGB)) GB · \(quant.highlight)").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    }
                    Spacer(minLength: 6)
                    Link(destination: quant.url) { Label("Open on Hugging Face", systemImage: "arrow.up.right.square").labelStyle(.iconOnly) }.help("Open \(quant.repo) on Hugging Face")
                }.opacity(fits ? 1.0 : 0.78)
            }
        } header: { Text("Inkling 2 Small") } footer: {
            HStack(spacing: 4) {
                Text("Needs 192 GB or more. Run it in a server app, then choose it under Local Servers.")
                InfoButton("About Inkling 2 Small", note: "Inkling 2 Small uses 17B of its 594B parameters at a time (384 experts). On 192–512 GB Macs, serve a version above with oMLX, mlx-serve or llama-server on this Mac. On 16–128 GB Macs, use Inkling 2 Mini.")
            }
        }
    }

    private func localServersSection(externalSelection: AppSettings.ExternalLocalSelection?) -> some View {
        Section {
            if let ext = externalSelection, !discovered.contains(where: { $0.baseURL == ext.baseURL && $0.modelID == ext.modelID }) {
                HStack(spacing: 8) {
                    Image(systemName: "largecircle.fill.circle").foregroundStyle(.tint).accessibilityHidden(true)
                    VStack(alignment: .leading, spacing: 2) { Text(ext.displayName).fontWeight(.medium); Text(ext.serverName).font(.caption).foregroundStyle(.secondary) }
                    Spacer(); StatusPill("Not running", .attention)
                }.tip(ext.baseURL.absoluteString)
            }
            if scanningServers && discovered.isEmpty {
                HStack(spacing: 8) { StatusPill("Scanning", .working); Text("Looking for server apps on this Mac…").font(.callout).foregroundStyle(.secondary) }.frame(minHeight: 26, alignment: .leading)
            } else if discovered.isEmpty {
                HStack(spacing: 4) {
                    Text("No server apps running on this Mac.").font(.callout).foregroundStyle(.secondary)
                    InfoButton("Servers Checked", note: "Splash on port 8000, TensorFold on 8080, mlx-serve on 11234, LM Studio on 1234, Ollama on 11434, and Darkbloom Local.")
                }.frame(minHeight: 26, alignment: .leading)
            } else {
                ForEach(discovered) { model in
                    let selected = externalSelection?.baseURL == model.baseURL && externalSelection?.modelID == model.modelID
                    let caps = LocalModelCatalog.externalCapabilities(server: model.server, modelID: model.modelID)
                    Button { settings.selectExternalLocal(model) } label: {
                        HStack(spacing: 8) {
                            Image(systemName: selected ? "largecircle.fill.circle" : "circle").foregroundStyle(selected ? AnyShapeStyle(.tint) : AnyShapeStyle(.secondary)).accessibilityHidden(true)
                            VStack(alignment: .leading, spacing: 2) {
                                Text(model.displayName).fontWeight(selected ? .semibold : .regular)
                                HStack(spacing: 5) {
                                    Text(model.server.rawValue).font(.caption).foregroundStyle(.secondary)
                                    ForEach(caps.badges, id: \.self) { pill in
                                        Text(pill).font(.caption2.weight(.medium)).foregroundStyle(pill == "Photos" ? Color.accentColor : .secondary)
                                            .padding(.horizontal, 5).padding(.vertical, 1).background((pill == "Photos" ? Color.accentColor : Color.primary).opacity(0.08), in: Capsule())
                                    }
                                }
                            }
                            Spacer()
                            if selected { Image(systemName: "checkmark").font(.callout.weight(.semibold)).foregroundStyle(.tint).accessibilityLabel("Selected") }
                        }.contentShape(.rect)
                    }
                    .buttonStyle(.plain).accessibilityAddTraits(selected ? .isSelected : []).tip(model.baseURL.absoluteString)
                }
            }
        } header: {
            HStack(spacing: 6) {
                Text("Local Servers"); Spacer()
                if scanningServers { ProgressView().controlSize(.mini) }
                else if let lastScannedAt { Text("Checked \(lastScannedAt.formatted(date: .omitted, time: .standard))").font(.caption2.monospacedDigit()).foregroundStyle(.secondary) }
                if externalSelection != nil { Button("Use Built-in") { settings.selectExternalLocal(nil) }.buttonStyle(.borderless).font(.caption) }
                Button { scanLocalServers() } label: { Label("Refresh", systemImage: "arrow.clockwise") }
                    .buttonStyle(.borderless).accessibilityLabel("Refresh local server models").disabled(scanningServers).tip("Look for server apps running on this Mac.")
            }
        } footer: { Text("Choose a server app's model for Local chats. Cloak can't check how that app handles your data.") }
    }

    private func testingSection(hardware: MacHardwareProfile, chipTier: LocalChipTier) -> some View {
        let catalogExtras = LocalModelCatalog.records.filter { $0.builtInModelName == nil }
        return Section {
            DisclosureHeader(title: "More Models", isExpanded: $showMoreModels) {
                Text("\(catalogExtras.count) models").font(.caption).foregroundStyle(.secondary).monospacedDigit()
            }
            if showMoreModels {
                ForEach(catalogExtras) { rec in
                    let fits = rec.fits(memoryGiB: hardware.memoryGiB)
                    HStack(alignment: .top, spacing: 8) {
                        Image(systemName: rec.role.symbol).foregroundStyle(fits ? .secondary : .tertiary).frame(width: roleSymbolWidth).padding(.top, 2).accessibilityHidden(true)
                        VStack(alignment: .leading, spacing: 2) {
                            HStack(spacing: 6) {
                                Text(rec.name).font(.callout.weight(.medium))
                                Self.statusPill(rec.status)
                                if !fits { StatusPill("Needs \(rec.minMacRAMGiB) GB", .off) }
                                else if let bwNote = rec.bandwidthNote(chipTier: chipTier) { Text(bwNote).font(.caption2).foregroundStyle(.secondary) }
                            }
                            Text("\(rec.role.title) · \(rec.resourceSummary) · \(rec.engine)").font(.caption).foregroundStyle(.secondary).monospacedDigit()
                            Text(rec.evidence).font(.caption).foregroundStyle(.tertiary).fixedSize(horizontal: false, vertical: true)
                        }
                        Spacer(minLength: 6)
                        if let url = rec.repositoryURL { Link(destination: url) { Label("Open on Hugging Face", systemImage: "arrow.up.right.square").labelStyle(.iconOnly) }.help("View \(rec.repo) on Hugging Face") }
                    }.opacity(fits ? 1.0 : 0.78).padding(.vertical, 3)
                }
            }
        } header: { Text("Testing") } footer: { Text("Each model is tested for speed, memory and reliability before it joins Built-in Models.") }
    }

    private var userOverridesSection: some View {
        Section {
            HStack {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Custom model overrides (`models.user.toml`)").font(.callout)
                    Text("Configure custom local GGUFs, draft models, KV quant, or MoE ratios.").font(.caption).foregroundStyle(.secondary)
                }
                Spacer()
                Button("Reload") { loadUserOverrides() }.controlSize(.small)
                Button("Edit models.user.toml") { openUserOverridesFile() }.controlSize(.small)
            }
            if let rep = overridesReport, !rep.overrides.isEmpty {
                Text("Loaded \(rep.overrides.count) custom override\(rep.overrides.count == 1 ? "" : "s"): \(rep.overrides.map(\.id).joined(separator: ", "))")
                    .font(.caption).foregroundStyle(.secondary)
            }
            if let diags = overridesReport?.diagnostics, !diags.isEmpty {
                ForEach(Array(diags.prefix(6).enumerated()), id: \.offset) { _, d in
                    Label("Line \(d.line) (\(d.key)): \(d.message)", systemImage: d.severity == "error" ? "exclamationmark.triangle.fill" : "info.circle")
                        .font(.caption).foregroundStyle(d.severity == "error" ? .orange : .secondary)
                }
            }
        } header: { Text("Advanced") }
    }

    private func inspectInstalledGGUFs() {
        let targets: [(String, [String])] = downloads.filter { !$0.rewords && $0.state == .installed }.map { m in
            let dir = Launch.layout.model(m.model)
            return (m.model.name, m.model.files.filter { $0.path.lowercased().hasSuffix(".gguf") }.map { dir.appending(path: $0.path).path })
        }
        Task.detached(priority: .utility) {
            var found: [String: [String]] = [:]
            for (name, paths) in targets { for p in paths { if let meta = try? CloakFFI.inspectGGUF(at: p) { for b in meta.displayBadges where !(found[name]?.contains(b) ?? false) { found[name, default: []].append(b) } } } }
            let result = found; await MainActor.run { ggufBadges = result }
        }
    }
    private func installRecommendation(_ download: ModelDownload) {
        let name = download.model.name, previous = settings.answerModel, external = settings.externalLocalSelection
        requestedModel = name
        download.start {
            if requestedModel == name && settings.answerModel == previous && settings.externalLocalSelection == external {
                selectModel(name)
            }
        }
    }

    private func selectModel(_ name: String) {
        requestedModel = nil
        settings.selectExternalLocal(nil)
        settings.answerModel = name
    }

    private func vmlxRuntimeBanner(pack: Manifest.RuntimePack, state: RuntimePackManager.PackState, hasModel: Bool) -> some View {
        let offline = settings.securityProfile == .localOnly
        let sizeText = ByteCountFormatter.string(fromByteCount: Int64(pack.archiveSize), countStyle: .file)
        let isStale: Bool = if case .stalePin = state { true } else { false }
        return Section {
            VStack(alignment: .leading, spacing: 6) {
                HStack(alignment: .center, spacing: 10) {
                    VStack(alignment: .leading, spacing: 2) {
                        if state.isReady {
                            Label("Apple Silicon MLX runtime verified & ready", systemImage: "checkmark.seal.fill")
                                .font(.callout.weight(.medium)).foregroundStyle(.green)
                            Text("SHA-256 verified against this build’s notarized manifest.")
                                .font(.caption).foregroundStyle(.secondary)
                        } else {
                            Label(isStale ? "Apple Silicon MLX runtime update required" : "Apple Silicon MLX runtime required", systemImage: state.isBusy ? "arrow.down.circle" : "cpu")
                                .font(.callout.weight(.medium)).foregroundStyle(state.isBusy ? Color.primary : .orange)
                            Text(isStale ? "Update the MLX engine to match this Cloak release." : "MLX models need the signed vMLX engine (\(sizeText)) to chat.")
                                .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                            if offline && !state.isBusy { Text("Local only blocks engine downloads.").font(.caption) }
                        }
                        DownloadSourceLink(url: pack.archiveURL)
                    }
                    Spacer(minLength: 8)
                    if state.isBusy {
                        Button("Cancel") { Launch.supervisor.runtimePacks.cancel(.vmlx) }.controlSize(.small)
                    } else {
                        if state.isReady || !hasModel { Button("Dismiss") { trackedVmlxDownload = false }.controlSize(.small) }
                        if !state.isReady {
                            let action = if case .failed = state { "Retry" } else { isStale ? "Update" : "Install" }
                            Button("\(action) \(sizeText)") {
                                trackedVmlxDownload = true
                                Launch.supervisor.runtimePacks.startDownload(.vmlx)
                            }.buttonStyle(.cloakProminent).controlSize(.small).disabled(offline)
                        }
                    }
                }
                if case .downloading(let done, let total) = state {
                    if total > 0 {
                        let pct = min(100, Int((Double(done) / Double(total)) * 100.0))
                        HStack(spacing: 8) {
                            ProgressView(value: Double(done), total: Double(total)).controlSize(.small)
                            Text("\(ByteCountFormatter.string(fromByteCount: done, countStyle: .file)) / \(ByteCountFormatter.string(fromByteCount: total, countStyle: .file)) (\(pct)%)").font(.caption2.monospacedDigit()).foregroundStyle(.secondary)
                        }
                    } else {
                        HStack(spacing: 6) { ProgressView().controlSize(.mini); Text("Connecting and downloading vMLX…").font(.caption).foregroundStyle(.secondary) }
                    }
                } else if case .extracting = state {
                    HStack(spacing: 6) { ProgressView().controlSize(.mini); Text("Verifying SHA-256 and unpacking vMLX…").font(.caption).foregroundStyle(.secondary) }
                } else if case .failed(let msg) = state {
                    Text(msg).font(.caption).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
                }
            }.padding(.vertical, 2)
        } header: { Text("Apple Silicon MLX Engine") }
    }

    private func chatRequirement(for download: ModelDownload, selected: Bool) -> String? {
        if !download.fits || download.state != .installed { return nil }
        if case .mismatch = download.verification { return nil }
        if download.model.engine == .vmlx, Launch.supervisor.manifest.pack(.vmlx) != nil,
           !Launch.supervisor.runtimePacks.state(for: .vmlx).isReady {
            return "Finish installing the Apple Silicon MLX engine to chat."
        }
        if settings.unfilteredLocal, let adapter = download.model.unfilteredLora,
           adapterDownloads[adapter.name]?.state != .installed {
            let instruction = "In Behavior, install the adapter or turn off Unfiltered."
            return selected ? instruction : "Select this model first. " + instruction
        }
        return nil
    }

    private func modelRow(_ download: ModelDownload, chosenBuiltIn: String?, externalSelection: AppSettings.ExternalLocalSelection?, best: String?, pinned: Bool, isNew: Bool) -> some View {
        let selected = externalSelection == nil && download.model.name == chosenBuiltIn
        let selectModel = { self.selectModel(download.model.name) }
        return ModelRow(download: download, chosen: selected, best: download.model.name == best,
                        pinned: pinned, onTogglePin: { settings.togglePinnedLocalModel(download.model.name) },
                        ggufBadges: ggufBadges[download.model.name] ?? [], updateInfo: updatesByModel[download.model.name],
                        isNew: isNew, chatRequirement: chatRequirement(for: download, selected: selected), onOpenChat: {
            selectModel()
            AppDelegate.current?.openNewChat(mode: .llama)
        }, choose: selectModel)
    }
    private func publisherState(for installed: [ModelDownload]) -> UpdateCheckState {
        guard !installed.isEmpty, settings.securityProfile == .privateCloud, !settings.offlineSessionEnforced else { return .idle }
        let count = installed.count { updatesByModel[$0.model.name] != nil }
        return count == 0 || updateCheckState == .incomplete ? updateCheckState : .updatesAvailable(count)
    }
    private func clearPublisherCheck() {
        updateCheck?.cancel()
        updateCheck = nil
        updatesByModel = [:]
        updateCheckState = .idle
    }
    private func checkModelUpdates(manual: Bool) {
        guard settings.securityProfile == .privateCloud, !settings.offlineSessionEnforced, updateCheck == nil else { return }
        let profile = settings.securityProfile.rawValue, modelsDir = Launch.layout.support.appending(path: "models").path, started = ContinuousClock.now
        updatesByModel = [:]; updateCheckState = .idle
        updateCheck = Task.detached(priority: .utility) {
            let outcome = Result {
                let reports = try CloakFFI.checkModelUpdates(profile: profile, modelsDir: modelsDir)
                let incomplete = reports.isEmpty || reports.contains { $0.upstreamSha256.isEmpty }
                return (changes: try PublisherChange.group(reports), incomplete: incomplete)
            }
            if manual {
                let elapsed = started.duration(to: .now)
                if elapsed < .milliseconds(450) { try? await Task.sleep(for: .milliseconds(450) - elapsed) }
            }
            await MainActor.run {
                if Task.isCancelled { return }
                updateCheck = nil
                guard settings.securityProfile.rawValue == profile, !settings.offlineSessionEnforced else { return }
                switch outcome {
                case .success(let result):
                    updatesByModel = result.changes
                    updateCheckState = result.incomplete ? .incomplete : .upToDate
                case .failure: updateCheckState = .failed
                }
            }
        }
    }
    private func refreshAvailableList() {
        guard !refreshingList else { return }
        refresh(); loadUserOverrides()
        let hw = MacHardwareProfile.current, tier: UInt8 = switch hw.tier { case .base: 0; case .pro: 1; case .max: 2; case .ultra: 3 }
        let diskGiB = freeDiskBytes.map { UInt32(min($0 / 1_000_000_000, UInt64(UInt32.max))) }, dir = Launch.layout.support.path
        let profile = settings.securityProfile.rawValue, offline = settings.offlineSessionEnforced, started = ContinuousClock.now
        let known = Array(baselineMatrixModelIDs.union(downloads.map(\.model.name)).union(extraMatrixModels.map(\.model.id)))
        let builtInNames = Set(downloads.map(\.model.name))
        refreshingList = true
        Task.detached(priority: .utility) {
            let res = try? CloakFFI.refreshModelMatrix(dataDir: dir, profile: profile, offlineSession: offline, platform: "macos", ramGiB: UInt32(hw.memoryGiB), backend: "metal", chipTier: tier, freeDiskGiB: diskGiB, knownModelIds: known)
            let elapsed = started.duration(to: .now)
            if elapsed < .milliseconds(450) { try? await Task.sleep(for: .milliseconds(450) - elapsed) }
            await MainActor.run {
                if let res {
                    matrixResolution = res.resolution
                    baselineMatrixModelIDs.formUnion(res.resolution.allowedModels.map(\.model.id))
                    let addedSet = Set(res.addedModelIds)
                    let newBuiltIn = res.addedModelIds.filter { builtInNames.contains($0) && !newlyAddedModelIDs.contains($0) }
                    let existingExtra = Set(extraMatrixModels.map(\.model.id))
                    let newExtra = res.resolution.allowedModels.filter { addedSet.contains($0.model.id) && !builtInNames.contains($0.model.id) && ($0.model.builtInModelName.map { !builtInNames.contains($0) } ?? true) && !existingExtra.contains($0.model.id) }
                    let totalNew = newBuiltIn.count + newExtra.count
                    withAnimation(.spring(response: 0.38, dampingFraction: 0.84)) {
                        if !newBuiltIn.isEmpty { newlyAddedModelIDs.insert(contentsOf: newBuiltIn, at: 0) }
                        if !newExtra.isEmpty { extraMatrixModels.insert(contentsOf: newExtra, at: 0) }
                        listRefreshState = switch res.status {
                        case "offline": .notice("Offline · Using local list")
                        case "updated": totalNew > 0 ? .added(totalNew) : .notice("List updated")
                        case "upToDate": .upToDate
                        default: .notice("Refresh unavailable · Using local list")
                        }
                    }
                } else { listRefreshState = .notice("Refresh unavailable · Using local list") }
                refreshingList = false
            }
        }
    }
    private func loadUserOverrides() { overridesReport = try? CloakFFI.loadUserModelOverrides() }
    private func openUserOverridesFile() {
        let rep = try? CloakFFI.loadUserModelOverrides()
        let url = rep?.path.map { URL(filePath: $0) } ?? FileManager.default.homeDirectoryForCurrentUser.appending(path: ".config/regents-cloak/models.user.toml")
        if !FileManager.default.fileExists(atPath: url.path) {
            try? FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
            let tpl = "# Regents Cloak custom local model overrides\n# [models.my-custom-gguf]\n# display_name = \"My Custom Model\"\n# gguf_path = \"/path/to/model.gguf\"\n# ctx_size = 16384\n# cache_type_k = \"q8_0\"\n# cache_type_v = \"q8_0\"\n# pinned = true\n"
            try? Data(tpl.utf8).write(to: url, options: .atomic)
        }
        NSWorkspace.shared.open(url); loadUserOverrides()
    }
    private func refresh() { freeDiskBytes = MacHardwareProfile.availableDiskBytes(at: Launch.layout.support); downloads.forEach { $0.refreshAsync() }; adapterDownloads.values.forEach { $0.refreshAsync() } }
    private func refreshMatrix() {
        let hw = MacHardwareProfile.current, tier: UInt8 = switch hw.tier { case .base: 0; case .pro: 1; case .max: 2; case .ultra: 3 }
        let diskGiB = freeDiskBytes.map { UInt32(min($0 / 1_000_000_000, UInt64(UInt32.max))) }, dir = Launch.layout.support.path
        Task.detached(priority: .utility) { let res = try? CloakFFI.resolveModelMatrix(dataDir: dir, platform: "macos", ramGiB: UInt32(hw.memoryGiB), backend: "metal", chipTier: tier, freeDiskGiB: diskGiB); await MainActor.run { matrixResolution = res; if let res { baselineMatrixModelIDs.formUnion(res.allowedModels.map(\.model.id)) } } }
    }
    private static func statusPill(_ status: TestedModelRecord.QualificationStatus) -> StatusPill {
        let tone: Tone = switch status { case .verifiedDefault, .verifiedAlternative: .ready; case .evaluationCandidate: .off; case .experimentalEngine: .attention }
        return StatusPill(status.badge, tone)
    }
    private func scanLocalServers() {
        guard !scanningServers else { return }; scanningServers = true
        Task { discovered = await LocalServerDiscovery.discover(); lastScannedAt = .now; scanningServers = false }
    }
}

private struct UnfilteredAdapterSection: View {
    @Bindable var settings: AppSettings; let adapter: Manifest.Model.Adapter; let download: ModelDownload
    var body: some View {
        let size = DownloadSection.text(download.total)
        let repoURL = adapter.repositoryURL ?? URL(string: "https://huggingface.co/AtomicChat/Inkling-2-Mini-Uncensored-GGUF")!
        Section {
            Toggle("Unfiltered", isOn: Binding(get: { settings.unfilteredLocal }, set: { on in
                settings.unfilteredLocal = on; if on, download.state != .installed, !download.isUnderWay { download.start() }
            }))
            if settings.unfilteredLocal && download.state != .installed {
                VStack(alignment: .leading, spacing: 6) {
                    HStack(spacing: 8) {
                        if download.isUnderWay {
                            ProgressView(value: Double(download.done), total: Double(max(download.total, 1))).controlSize(.small).accessibilityLabel("Download")
                            Text("\(DownloadSection.status(download.state)) \(DownloadSection.text(download.done)) of \(size)").font(.callout).foregroundStyle(.secondary).monospacedDigit()
                            Spacer(); Button("Pause") { download.pause() }.controlSize(.small)
                        } else {
                            Text(DownloadSection.note(download) ?? "Adapter download required (\(size)).").font(.callout).foregroundStyle(.secondary)
                            Spacer(); Button(download.done > 0 ? "Continue" : "Download") { download.start() }.controlSize(.small).disabled(download.blocked != nil)
                        }
                    }
                    DownloadSourceLink(url: adapter.file.url)
                }
            }
        } header: { Text("Behavior") } footer: {
            Text("An optional \(size) uncensored add-on from [Hugging Face](\(repoURL.absoluteString)). It stops refusals, with about 1.5% lower accuracy.")
        }
    }
}

private struct NewMatrixModelRow: View {
    let entry: EvaluatedMatrixModelDTO
    var body: some View {
        let m = entry.model
        LabeledContent {
            HStack(spacing: 4) {
                Text(String(format: "%.1f GB", m.downloadGB)).monospacedDigit().foregroundStyle(.secondary).padding(.trailing, 4)
                if let url = URL(string: "https://huggingface.co/\(m.repo)") {
                    SymbolButton("Open on Hugging Face", symbol: "arrow.up.right.square") { NSWorkspace.shared.open(url) }.overhanging()
                }
            }
        } label: {
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 6) {
                    Text(m.displayName)
                    Text("NEW").font(.system(size: 9, weight: .bold)).foregroundStyle(.white)
                        .padding(.horizontal, 5).padding(.vertical, 1.5).background(Color.accentColor, in: Capsule()).fixedSize()
                    InfoButton(m.displayName, note: "\(m.runtime) · \(m.license) · rev \(m.revision.prefix(8))\n\n\(m.summary)")
                }
                Text("\(entry.fitNote) · \(m.contextTokens / 1000)K ctx").font(.caption).foregroundStyle(.secondary).monospacedDigit()
            }
        }
        .padding(.horizontal, 8).padding(.vertical, 5)
        .background(Color.accentColor.opacity(0.05), in: RoundedRectangle(cornerRadius: 8))
        .overlay(RoundedRectangle(cornerRadius: 8).stroke(Color.accentColor.opacity(0.65), lineWidth: 1))
    }
}

private struct OpenFaceSelection: Codable, Identifiable {
    let id, mirrorUrl, repoType, repoId, revision, subset: String
    let partIndex, partTotal: Int64
    let archiveOnly: Bool
    let trustPolicyVersion: String
    let infohashV1, infohashV2, manifestSha256, signedPayloadSha256: String

    var title: String {
        [repoType.capitalized, subset, partTotal > 0 ? "Part \(partIndex) of \(partTotal)" : ""]
            .filter { !$0.isEmpty }.joined(separator: " · ")
    }
    var archiveURL: URL? {
        let prefix = repoType == "dataset" ? "datasets/" : ""
        return URL(string: "https://huggingface.co/\(prefix)\(repoId)/tree/\(revision)")
    }
    var torrentURL: URL? { URL(string: "\(mirrorUrl)/api/v1/torrents/\(infohashV2.lowercased()).torrent") }
}

private struct OpenFaceDownloadRequest: Encodable {
    let dataDir, securityProfile: String
    let selection: OpenFaceSelection
    let useP2p, allowDht, offlineSessionEnforced, explicitP2pConsent: Bool
}

private struct ModelShareStatusDTO: Decodable {
    struct Posture: Decodable { let platform, sandboxMode, detail: String; let sandboxEnforced: Bool }
    struct Caps: Decodable { let engineName, engineVersion: String; let disableUploadCompiled: Bool; let hybridV1V2Interop: Bool? }
    struct Install: Decodable, Identifiable {
        let installId, artifactId, groupId, runtimeViewDir: String
        let repoId, licenseSpdx: String?; let totalBytes: UInt64
        var id: String { installId }
        var identity: String { [repoId, installId].compactMap { $0 }.joined(separator: "\n") }
    }
    struct Coord: Decodable { let policyEpoch: UInt64; let installs: [String: Install]? }
    struct Transfer: Decodable, Identifiable {
        let id, kind, repoId, infohashV1, phase: String; let installId, infohashV2, error: String?
        let downloadedBytes, uploadedBytes, totalBytes, downloadSpeedBps, uploadSpeedBps: UInt64; let livePeers: Int
        var selection: OpenFaceSelection?
    }
    let posture: Posture; let capabilities: Caps; let coordinator: Coord; let liveTransfers: [Transfer]?; let workerBinaryAvailable: Bool?
}
private struct OpenFaceBrowseDTO: Decodable {
    struct Stats: Decodable { let verified_repos, endangered_count, active_swarm_seeders: UInt64 }
    struct File: Decodable {
        let path, sha256, url: String
        let size: UInt64
    }
    struct Item: Decodable, Identifiable {
        let repoId, repoType, revision, upstreamUrl, infohashV1, infohashV2, health, trustBadge, summary, torrentUrl: String
        let license, seedingDenialReason: String?; let totalSizeBytes, seederCount, trackerSeeders: UInt64
        let fileCount, locallyVerifiedWitnesses: Int; let formats, pickleWarningFiles: [String]; let hasTorrentBlob, seedingEligible: Bool
        var selection: OpenFaceSelection?
        var files: [File]?
        var downloadIssue: String?
        var validSignatureCount: Int?
        var id: String { selection?.id ?? "\(repoType):\(repoId):\(revision):\(torrentUrl)" }
        var issue: String? {
            if let downloadIssue { return downloadIssue }
            if selection == nil || fileCount == 0 || files?.count != fileCount {
                return "Browse a mirror with complete file details."
            }
            return nil
        }

        // A chat model may use only part of an archive. Every required file must
        // match the built-in source URL (including commit and remote path), size and hash.
        func containsChatFiles(_ required: [Manifest.Model.File]) -> Bool {
            guard issue == nil, repoType == "model", !required.isEmpty, let files else { return false }
            return required.allSatisfy { pin in
                files.contains { $0.url == pin.url.absoluteString && $0.size == pin.size && $0.sha256 == pin.sha256 }
            }
        }
    }
    let mirrorUrl, note: String; let total: UInt64; let stats: Stats?; let items: [Item]
}
private struct LocalTorrentInspectDTO: Decodable {
    struct Tor: Decodable {
        let name, infohashV1, rawInfoSha256, totalBytesDecimal, trustBadge: String
        let infohashV2: String?; let isHybridV2: Bool?; let paddingFileCount: Int?; let fileCount: Int
        let pickleWarningFiles: [String]?; let installPermitted: Bool
    }
    struct Mag: Decodable { let infohashV1, trustBadge, note: String; let infohashV2, displayName: String?; let isHybridV2: Bool? }
    let kind: String; let torrent: Tor?; let magnet: Mag?
}

#if DEBUG || CLOAK_SHIELDED_WALLET_DEV
enum BreakUIFixtureMode: String, CaseIterable, Identifiable {
    case live = "Live", worst = "Worst case", empty = "Empty", one = "One", many = "100+"
    var id: Self { self }
}
#endif

struct ModelSharingSection: View {
    @Bindable var settings: AppSettings
    let chatDownloads: [ModelDownload]
    @State private var expanded: Bool
    @State private var status: ModelShareStatusDTO?
    @State private var statusSeq = 0
    @State private var mirrorURL = "https://openface.co"
    @State private var searchQuery = ""
    @State private var healthFilter = "all"
    @State private var safeOnly = true
    @State private var browseResult: OpenFaceBrowseDTO?
    @State private var browsing = false
    @State private var browseSeq = 0
    @State private var browseLimit = 8
    @State private var installsLimit = 8
    @State private var actionMessage: String?
    @State private var actionError: String?
    @State private var inspectInput = ""
    @State private var inspectResult: LocalTorrentInspectDTO?
    @State private var inspectError: String?
    @State private var inspectSeq = 0
    @State private var pendingP2PItem: OpenFaceSelection?
    @State private var checking: [String: OpenFaceSelection] = [:]
    @State private var dismissed = Set<String>()
    @State private var verifyingChat: String?
    @State private var failedChat: String?
    @State private var pendingSeed: ModelShareStatusDTO.Install?
    #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
    @State private var breakUIMode: BreakUIFixtureMode
    init(settings: AppSettings, chatDownloads: [ModelDownload] = [], initialExpanded: Bool = false, initialBreakUIMode: BreakUIFixtureMode = .live) {
        self._settings = Bindable(wrappedValue: settings)
        self.chatDownloads = chatDownloads
        self._expanded = State(initialValue: initialExpanded)
        self._breakUIMode = State(initialValue: initialBreakUIMode)
    }
    #else
    init(settings: AppSettings, chatDownloads: [ModelDownload]) {
        self._settings = Bindable(wrappedValue: settings)
        self.chatDownloads = chatDownloads
        self._expanded = State(initialValue: false)
    }
    #endif

    private var p2pModeAllowed: Bool { settings.securityProfile == .privateCloud && !settings.offlineSessionEnforced }
    private var httpsModeAllowed: Bool { !settings.offlineSessionEnforced && settings.securityProfile != .anonCloud }
    private var activeStatus: ModelShareStatusDTO? {
        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
        if breakUIMode != .live { return Self.syntheticStatus(mode: breakUIMode) }
        #endif
        return status
    }
    private var activeBrowse: OpenFaceBrowseDTO? {
        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
        if breakUIMode != .live { return Self.syntheticBrowse(mode: breakUIMode) }
        #endif
        return browseResult
    }
    private var activeInspect: LocalTorrentInspectDTO? {
        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
        if breakUIMode == .worst { return Self.syntheticWorstInspect() }
        #endif
        return inspectResult
    }
    private var hasActiveTransfers: Bool {
        !checking.isEmpty || (status?.liveTransfers ?? []).contains { $0.phase == "checking" || $0.phase == "downloading" || $0.phase == "verifying" || $0.phase == "seeding" }
    }

    private func fmtBytes(_ b: UInt64) -> String {
        if b == 0 { return "0 B" }
        return ByteCountFormatter.string(fromByteCount: Int64(min(b, UInt64(Int64.max))), countStyle: .file)
    }
    private func plural(_ n: UInt64, _ s: String, _ p: String) -> String { "\(n.formatted()) \(n == 1 ? s : p)" }
    private func pluralInt(_ n: Int, _ s: String, _ p: String) -> String { "\(n.formatted()) \(n == 1 ? s : p)" }
    private func friendlyKind(_ kind: String) -> String {
        switch kind { case "download-https": "HTTPS"; case "download-p2p": "P2P · No-Upload"; case "seed": "P2P upload · read-only copy"; default: kind }
    }

    private var peerIssue: String? {
        if !p2pModeAllowed { return "P2P requires All modes." }
        if activeStatus?.posture.sandboxEnforced != true || activeStatus?.workerBinaryAvailable != true {
            return "P2P requires the confined transfer helper."
        }
        return nil
    }

    private func inProgress(_ hash: String) -> Bool {
        checking.values.contains { $0.infohashV1 == hash } || (activeStatus?.liveTransfers ?? []).contains {
            $0.infohashV1 == hash && ["checking", "downloading", "verifying"].contains($0.phase)
        }
    }

    @ViewBuilder
    private func chatMatch(_ item: OpenFaceBrowseDTO.Item) -> some View {
        if let match = chatDownloads.first(where: { item.containsChatFiles($0.model.files) }) {
            VStack(alignment: .leading, spacing: 3) {
                Text("Matches \(match.model.label) · \(match.model.engine.rawValue) · \(fmtBytes(UInt64(match.total))) on disk · \(fmtBytes(match.model.memory)) model memory")
                if !match.fits { Text("This Mac does not meet the model requirements.") }
                else if match.state != .installed { Text("Install in Local Models to reuse matching files.") }
                else if settings.externalLocalSelection == nil && settings.answerModel == match.model.name {
                    StatusPill("Selected for chat", .ready)
                } else if verifyingChat == item.id {
                    HStack {
                        ProgressView("Verifying SHA-256…").controlSize(.small)
                        Button("Cancel") { verifyingChat = nil }
                    }.task {
                        let previous = settings.answerModel, external = settings.externalLocalSelection
                        let verified = (try? await match.installedFilesMatchPins()) == true
                        if !Task.isCancelled && verifyingChat == item.id {
                            verifyingChat = nil
                            if !verified { failedChat = item.id }
                            else if match.state == .installed && settings.answerModel == previous && settings.externalLocalSelection == external {
                                settings.selectExternalLocal(nil)
                                settings.answerModel = match.model.name
                            }
                        }
                    }
                } else {
                    if failedChat == item.id { Text("Local files failed verification. Repair the model in Local Models.") }
                    Button(failedChat == item.id ? "Retry verification" : "Use for Chat") {
                        failedChat = nil
                        verifyingChat = item.id
                    }.help("Verify and select the installed copy. This does not download the archive.")
                }
            }.font(.caption).controlSize(.small).fixedSize(horizontal: false, vertical: true)
        } else {
            Text("Archive only · No matching built-in chat model").font(.caption).foregroundStyle(.secondary)
        }
    }

    @ViewBuilder
    private func openFaceItemRow(_ item: OpenFaceBrowseDTO.Item) -> some View {
        let active = inProgress(item.infohashV1)
        let peerReason = item.locallyVerifiedWitnesses == 0 ? "P2P requires an approved OpenFace signature." : peerIssue
        let extraFmts = max(0, item.formats.count - 4)
        VStack(alignment: .leading, spacing: 4) {
            Text(verbatim: item.repoId).font(.caption.weight(.semibold))
                .fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
            HStack(spacing: 6) {
                Text(fmtBytes(item.totalSizeBytes)).font(.caption2.monospacedDigit()).foregroundStyle(.secondary).fixedSize()
                Spacer(minLength: 4)
                if item.issue == nil, let choice = item.selection {
                    Button("HTTPS") { startDownload(choice, useP2P: false) }.disabled(active || !httpsModeAllowed)
                        .accessibilityLabel("Download \(item.repoId) at \(choice.revision) over HTTPS")
                    Button("P2P") { pendingP2PItem = choice }.disabled(active || peerReason != nil)
                        .accessibilityLabel("Review P2P download for \(item.repoId) at \(choice.revision)")
                }
            }.controlSize(.small)
            if let choice = item.selection {
                Text("\(choice.title) · \(choice.revision)").font(.caption.monospaced()).textSelection(.enabled)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if let reason = item.issue {
                Text(reason).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            } else if let choice = item.selection {
                if let url = choice.archiveURL { DownloadSourceLink(url: url) }
                if let url = choice.torrentURL { DownloadSourceLink(url: url) }
                if active { Text("A transfer for these files is in progress.").font(.caption) }
                else if let peerReason { Text(peerReason).font(.caption).foregroundStyle(.secondary) }
                chatMatch(item)
                DisclosureGroup(pluralInt(item.fileCount, "file", "files")) {
                    LazyVStack(alignment: .leading, spacing: 6) {
                        ForEach(item.files ?? [], id: \.path) { file in
                            Text("\(file.path) · \(file.size.formatted()) bytes").textSelection(.enabled)
                            if let url = URL(string: file.url) { DownloadSourceLink(url: url) }
                            Text("SHA-256 \(file.sha256)").font(.caption2.monospaced()).textSelection(.enabled)
                        }
                    }.fixedSize(horizontal: false, vertical: true)
                }.font(.caption)
            }
            TMFlowLayout(spacing: 6) {
                if item.health.isEmpty { Text("Availability unknown").font(.caption2) }
                else { StatusPill(item.health.capitalized, item.health == "endangered" ? .attention : .ready) }
                if !item.pickleWarningFiles.isEmpty { StatusPill("Caution: Pickle (\(item.pickleWarningFiles.count))", .attention) }
                Text("License: \(item.license?.isEmpty == false ? item.license! : "Unspecified (download-only)")")
                    .font(.caption2).foregroundStyle(item.seedingEligible ? AnyShapeStyle(.secondary) : AnyShapeStyle(.orange))
                Text(plural(item.seederCount, "seeder", "seeders")).font(.caption2.monospacedDigit()).foregroundStyle(.secondary)
                Text(item.locallyVerifiedWitnesses > 0 ? "Approved OpenFace signatures · \(item.locallyVerifiedWitnesses)" :
                        (item.validSignatureCount ?? 0) > 0 ? "Valid signature · Unapproved signer" : "No verified signature")
                    .font(.caption2.monospacedDigit()).foregroundStyle(item.locallyVerifiedWitnesses > 0 ? AnyShapeStyle(.secondary) : AnyShapeStyle(.orange))
                if !item.formats.isEmpty {
                    Text(item.formats.prefix(4).joined(separator: ", ") + (extraFmts > 0 ? " +\(extraFmts)" : ""))
                        .font(.caption2.monospaced()).foregroundStyle(.tertiary)
                }
            }
        }.padding(6).background(Color.primary.opacity(0.03), in: RoundedRectangle(cornerRadius: 6))
    }

    @ViewBuilder
    private var openFaceBrowserBlock: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text("OpenFace").font(.caption.weight(.semibold))
            HStack(spacing: 6) {
                TextField("Search OpenFace", text: $searchQuery, prompt: Text("Search models"))
                    .labelsHidden().textFieldStyle(.roundedBorder).font(.caption).multilineTextAlignment(.leading)
                    .onSubmit { if httpsModeAllowed && !browsing { browseOpenFace() } }
                Button(browsing ? "Loading…" : "Browse") { browseOpenFace() }.controlSize(.small).fixedSize().disabled(browsing || !httpsModeAllowed)
            }
            HStack(spacing: 8) {
                Picker("Swarm health", selection: $healthFilter) {
                    Text("All health").tag("all"); Text("Endangered").tag("endangered"); Text("Vulnerable").tag("vulnerable")
                }.labelsHidden().controlSize(.small).frame(width: 112)
                Toggle("Hide pickle files", isOn: $safeOnly).toggleStyle(.checkbox).controlSize(.small).fixedSize()
                    .help("Hide repositories with legacy Python pickle files (.bin/.pt/.pkl)")
                Spacer(minLength: 0)
            }
            HStack(spacing: 6) {
                Text("Mirror:").font(.caption2).foregroundStyle(.secondary).fixedSize()
                TextField("Mirror", text: $mirrorURL, prompt: Text("https://openface.co"))
                    .labelsHidden().textFieldStyle(.roundedBorder).font(.caption2.monospaced()).multilineTextAlignment(.leading)
                    .onSubmit { if httpsModeAllowed && !browsing { browseOpenFace() } }
                if mirrorURL.trimmingCharacters(in: .whitespacesAndNewlines) != "https://openface.co" {
                    Button("Reset") { mirrorURL = "https://openface.co" }.controlSize(.mini).fixedSize()
                }
            }
            if !httpsModeAllowed {
                Text("Browsing and downloads require Local-only or All modes with Offline off.").font(.caption)
            }
            if let res = activeBrowse {
                if let s = res.stats {
                    Text("Mirror reports \(plural(s.verified_repos, "indexed repo", "indexed repos")) · \(plural(s.active_swarm_seeders, "active seeder", "active seeders")) · \(s.endangered_count.formatted()) endangered (0–2 seeders)")
                        .font(.caption2.monospacedDigit()).foregroundStyle(.secondary)
                }
                if res.items.isEmpty {
                    let hint = (safeOnly || healthFilter != "all") ? " Try showing pickle files or switching health to All." : ""
                    Text("No listings on this page matched\(searchQuery.trimmingCharacters(in: .whitespaces).isEmpty ? "" : " \"\(searchQuery.trimmingCharacters(in: .whitespaces))\"").\(hint)")
                        .font(.caption).foregroundStyle(.secondary).padding(8).frame(maxWidth: .infinity, alignment: .leading)
                        .background(Color.primary.opacity(0.03), in: RoundedRectangle(cornerRadius: 6))
                } else {
                    let shown = min(browseLimit, res.items.count)
                    ForEach(res.items.prefix(shown)) { item in openFaceItemRow(item) }
                    HStack(spacing: 8) {
                        Text("Showing \(shown.formatted()) of \(res.items.count.formatted()) on this page")
                            .font(.caption2.monospacedDigit()).foregroundStyle(.secondary)
                        Spacer()
                        if res.items.count > shown {
                            Button("Show more") { browseLimit += 12 }.buttonStyle(.borderless).font(.caption2)
                        } else if browseLimit > 8 && res.items.count > 8 {
                            Button("Show less") { browseLimit = 8 }.buttonStyle(.borderless).font(.caption2)
                        }
                    }
                }
                Text(res.note).font(.caption2).foregroundStyle(.tertiary).fixedSize(horizontal: false, vertical: true)
            }
        }
    }

    @ViewBuilder
    private var activeAndCommittedBlock: some View {
        let transfers = (activeStatus?.liveTransfers ?? []).filter { !dismissed.contains($0.id) }
        let waiting = checking.values.filter { choice in
            !transfers.contains { $0.phase == "checking" && $0.selection?.id == choice.id }
        }
        ForEach(waiting.sorted { $0.id < $1.id }) { choice in
            ProgressView("Checking files for \(choice.repoId)…").controlSize(.small)
            if let url = choice.archiveURL { DownloadSourceLink(url: url) }
            if let url = choice.torrentURL { DownloadSourceLink(url: url) }
        }
        if !transfers.isEmpty {
            VStack(alignment: .leading, spacing: 5) {
                Text("Transfers").font(.caption.weight(.semibold))
                ForEach(transfers) { t in
                    let active = ["checking", "downloading", "verifying", "seeding"].contains(t.phase)
                    let pct = t.totalBytes > 0 ? min(1.0, max(0.0, Double(t.downloadedBytes) / Double(t.totalBytes))) : 0.0
                    VStack(alignment: .leading, spacing: 3) {
                        Text(verbatim: t.repoId).font(.caption.weight(.medium)).fixedSize(horizontal: false, vertical: true)
                        if t.kind == "seed", let id = t.installId, id != t.repoId {
                            Text(verbatim: id).font(.caption2.monospaced()).fixedSize(horizontal: false, vertical: true)
                        }
                        HStack(spacing: 6) {
                            Text(friendlyKind(t.kind)).font(.caption2).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                            Spacer(minLength: 4)
                            StatusPill(t.phase == "verifying" ? "Verifying SHA-256…" : t.phase == "completed" && t.kind != "seed" ? "Verified" : t.phase.capitalized, (t.phase == "failed" || t.phase == "stopped") ? .off : (t.phase == "completed" ? .ready : .working)).fixedSize()
                            if active { Button("Stop") { stopTransfer(id: t.id) }.controlSize(.mini).fixedSize() }
                            if !active { Button("Dismiss") { dismissed.insert(t.id) }.controlSize(.mini) }
                        }
                        if let choice = t.selection {
                            Text("\(choice.title) · \(choice.revision)").font(.caption.monospaced()).textSelection(.enabled)
                                .fixedSize(horizontal: false, vertical: true)
                            if let url = choice.archiveURL { DownloadSourceLink(url: url) }
                            if let url = choice.torrentURL { DownloadSourceLink(url: url) }
                            if t.phase == "checking" { ProgressView("Checking the listing and torrent…").controlSize(.small) }
                            if t.phase == "failed" && httpsModeAllowed && !inProgress(choice.infohashV1) {
                                if t.kind == "download-https" {
                                    Button("Retry HTTPS") { startDownload(choice, useP2P: false) }.controlSize(.small)
                                } else if peerIssue == nil {
                                    Button("Retry P2P") { pendingP2PItem = choice }.controlSize(.small)
                                }
                            }
                        }
                        if t.kind != "seed" && t.totalBytes > 0 && (t.phase == "downloading" || t.phase == "verifying") {
                            ProgressView(value: pct).controlSize(.mini)
                        }
                        let bytes = t.kind == "seed" ? "\(fmtBytes(t.uploadedBytes)) uploaded" : "↓\(fmtBytes(t.downloadedBytes)) / \(fmtBytes(t.totalBytes)) · ↑\(fmtBytes(t.uploadedBytes))"
                        Text("\(bytes) · \(pluralInt(t.livePeers, "peer", "peers"))")
                            .font(.caption2.monospacedDigit()).foregroundStyle(.secondary)
                        if let err = t.error, !err.isEmpty {
                            Text(err).font(.caption2).foregroundStyle(.red).fixedSize(horizontal: false, vertical: true)
                        }
                    }.padding(6).background(Color.primary.opacity(0.03), in: RoundedRectangle(cornerRadius: 6))
                }
            }
        }
        if let installs = activeStatus?.coordinator.installs, !installs.isEmpty {
            let canSeed = p2pModeAllowed && (activeStatus?.posture.sandboxEnforced ?? false)
            let sorted = Array(installs.values).sorted(by: { $0.installId < $1.installId })
            let shown = min(installsLimit, sorted.count)
            VStack(alignment: .leading, spacing: 4) {
                Text("Verified local bundles · \(sorted.count)").font(.caption.weight(.semibold))
                ForEach(sorted.prefix(shown)) { inst in
                    LabeledContent {
                        Button { NSWorkspace.shared.selectFile(nil, inFileViewerRootedAtPath: inst.runtimeViewDir) } label: {
                            Image(systemName: "folder")
                        }.buttonStyle(.borderless).controlSize(.mini).help("Reveal verified runtime folder in Finder")
                        Button("Seed (1 MiB/s)") { pendingSeed = inst }.controlSize(.mini).fixedSize().disabled(!canSeed)
                            .accessibilityLabel("Seed \(inst.identity) at up to 1 MiB/s")
                    } label: {
                        Text(verbatim: inst.identity).font(.caption.weight(.medium)).textSelection(.enabled)
                        Text([inst.licenseSpdx, fmtBytes(inst.totalBytes)].compactMap { $0 }.joined(separator: " · "))
                    }.fixedSize(horizontal: false, vertical: true)
                }
                if sorted.count > shown {
                    Button("Show more bundles (\(sorted.count - shown) remaining)") { installsLimit += 12 }.buttonStyle(.borderless).font(.caption2)
                }
            }
        }
    }

    var body: some View {
        Section {
            DisclosureGroup(isExpanded: $expanded) {
                VStack(alignment: .leading, spacing: 10) {
                    #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
                    HStack(spacing: 6) {
                        Text("Dev UI Test:").font(.caption2.weight(.semibold)).foregroundStyle(.secondary)
                        Picker("Fixture", selection: $breakUIMode) {
                            ForEach(BreakUIFixtureMode.allCases) { Text($0.rawValue).tag($0) }
                        }.pickerStyle(.segmented).labelsHidden().controlSize(.mini)
                    }.padding(5).background(Color.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 6))
                    #endif

                    if let st = activeStatus {
                        HStack(alignment: .top, spacing: 6) {
                            TMFlowLayout(spacing: 6) {
                                StatusPill(st.posture.sandboxEnforced && st.workerBinaryAvailable == true ? "P2P helper available" : "P2P helper unavailable", st.posture.sandboxEnforced && st.workerBinaryAvailable == true ? .ready : .off)
                                StatusPill("\(st.capabilities.engineName) \(st.capabilities.engineVersion)", .off)
                            }
                            Spacer(minLength: 4)
                            if let live = st.liveTransfers, live.contains(where: { ["checking", "downloading", "seeding", "verifying"].contains($0.phase) }) {
                                Button("Stop All") { stopTransfer(id: nil) }.controlSize(.mini).fixedSize().tint(.red)
                            }
                        }
                        Text("HTTPS gets files from the listed Hugging Face revision. P2P exposes your IP to peers and trackers and requires separate consent. Seeding stays off until you choose to share.")
                            .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    } else {
                        Text("Loading confined transfer worker posture…").font(.caption).foregroundStyle(.secondary)
                    }

                    openFaceBrowserBlock
                    activeAndCommittedBlock

                    if let msg = actionMessage { Text(msg).font(.caption).foregroundStyle(.green).fixedSize(horizontal: false, vertical: true) }
                    if let err = actionError { Text(err).font(.caption).foregroundStyle(.red).fixedSize(horizontal: false, vertical: true) }

                    HStack(spacing: 6) {
                        TextField("", text: $inspectInput, prompt: Text("Inspect local .torrent (v1 / OpenFace hybrid v2) or magnet: URI (offline)"))
                            .labelsHidden().textFieldStyle(.roundedBorder).font(.caption).multilineTextAlignment(.leading)
                            .onSubmit { if !inspectInput.trimmingCharacters(in: .whitespaces).isEmpty { runOfflineInspect() } }
                        Button("Inspect") { runOfflineInspect() }.controlSize(.small).fixedSize().disabled(inspectInput.trimmingCharacters(in: .whitespaces).isEmpty)
                    }
                    if let err = inspectError { Text(err).font(.caption).foregroundStyle(.red).fixedSize(horizontal: false, vertical: true) }
                    if let res = activeInspect {
                        VStack(alignment: .leading, spacing: 3) {
                            if let t = res.torrent {
                                let byteCount = UInt64(t.totalBytesDecimal)
                                let sizeStr = byteCount.map { "\(fmtBytes($0)) (\($0.formatted()) bytes)" } ?? "\(t.totalBytesDecimal) B"
                                Text("\(t.name) · \(pluralInt(t.fileCount, "file", "files")) · \(sizeStr) · \(t.isHybridV2 == true ? "Hybrid v1+v2" : "BitTorrent v1") · Inspect Only")
                                    .font(.caption.weight(.medium)).fixedSize(horizontal: false, vertical: true)
                                Text("infohash_v1: \(t.infohashV1)").font(.caption2.monospaced()).foregroundStyle(.secondary).textSelection(.enabled)
                                if let v2 = t.infohashV2 { Text("infohash_v2: \(v2)").font(.caption2.monospaced()).foregroundStyle(.secondary).textSelection(.enabled) }
                                if let p = t.pickleWarningFiles, !p.isEmpty {
                                    let head = p.prefix(3).joined(separator: ", ")
                                    let extra = p.count > 3 ? " +\(p.count - 3) more" : ""
                                    Text("Caution: contains \(pluralInt(p.count, "pickle file", "pickle files")) (\(head)\(extra))")
                                        .font(.caption2).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true).help(p.joined(separator: "\n"))
                                }
                            } else if let m = res.magnet {
                                Text("\(m.displayName ?? "Magnet URI") · \(m.isHybridV2 == true ? "OpenFace Hybrid v1+v2" : "v1") · Inspect Only")
                                    .font(.caption.weight(.medium)).fixedSize(horizontal: false, vertical: true)
                                Text("infohash_v1: \(m.infohashV1)").font(.caption2.monospaced()).foregroundStyle(.secondary).textSelection(.enabled)
                                if let v2 = m.infohashV2 { Text("infohash_v2: \(v2)").font(.caption2.monospaced()).foregroundStyle(.secondary).textSelection(.enabled) }
                                Text(m.note).font(.caption2).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                            }
                        }.padding(8).frame(maxWidth: .infinity, alignment: .leading).background(Color.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 6))
                    }
                    VStack(alignment: .leading, spacing: 2) {
                        Link("https://openface.co", destination: URL(string: "https://openface.co")!).font(.caption2.monospaced()).multilineTextAlignment(.leading)
                        Link("https://github.com/openface-ai/openface", destination: URL(string: "https://github.com/openface-ai/openface")!).font(.caption2.monospaced()).multilineTextAlignment(.leading)
                        Link("https://github.com/TheFreeIntelligenceCompany/modeltorrent", destination: URL(string: "https://github.com/TheFreeIntelligenceCompany/modeltorrent")!).font(.caption2.monospaced()).multilineTextAlignment(.leading)
                        Link("https://github.com/ikatson/rqbit", destination: URL(string: "https://github.com/ikatson/rqbit")!).font(.caption2.monospaced()).multilineTextAlignment(.leading)
                    }
                }.padding(.vertical, 4)
            } label: {
                HStack(spacing: 6) {
                    Text("Model Sharing (OpenFace + ModelTorrent)")
                    Spacer()
                    Text(p2pModeAllowed ? "HTTPS default · P2P opt-in" : "HTTPS / Offline Inspect")
                        .font(.caption2).foregroundStyle(.secondary)
                }
            }
        } header: { Text("Model Sharing — OpenFace & ModelTorrent") }
        .onAppear { loadStatus() }
        .onChange(of: mirrorURL) { invalidateBrowse() }
        .onChange(of: searchQuery) { invalidateBrowse() }
        .onChange(of: healthFilter) { invalidateBrowse() }
        .onChange(of: safeOnly) { invalidateBrowse() }
        .onChange(of: expanded) { _, isOpen in if isOpen { loadStatus() } }
        .onChange(of: p2pModeAllowed) { _, allowed in if !allowed { pendingP2PItem = nil; pendingSeed = nil } }
        .task(id: "\(expanded):\(hasActiveTransfers)") {
            guard expanded && hasActiveTransfers else { return }
            loadStatus()
            while !Task.isCancelled {
                try? await Task.sleep(for: .milliseconds(1500))
                if Task.isCancelled { break }
                loadStatus()
            }
        }
        .alert("Join Public BitTorrent Swarm?", isPresented: Binding(get: { pendingP2PItem != nil }, set: { if !$0 { pendingP2PItem = nil } })) {
            Button("Cancel", role: .cancel) { pendingP2PItem = nil }
            Button("Download via Confined P2P") {
                if let item = pendingP2PItem { startDownload(item, useP2P: true) }
                pendingP2PItem = nil
            }
        } message: {
            Text("Downloading \(pendingP2PItem?.repoId ?? "") at \(pendingP2PItem?.revision ?? "") from \(pendingP2PItem?.mirrorUrl ?? "") over BitTorrent exposes your IP address to public trackers and peers. Cloak runs the worker inside OS confinement with model-payload upload disabled until every file passes full SHA-256 verification. Seeding stays OFF afterward unless you separately enable it.")
        }
        .alert("Upload this verified model?", isPresented: Binding(get: { pendingSeed != nil }, set: { if !$0 { pendingSeed = nil } }), presenting: pendingSeed) { install in
            Button("Cancel", role: .cancel) {}
            Button("Start Seeding (1 MiB/s Cap)") { startSeed(installID: install.installId) }
        } message: { install in
            Text("\(install.identity)\n\nCloak’s confined worker uploads these public model files from a read-only copy at up to 1 MiB/s. Public BitTorrent peers and trackers can see your IP address. Click Stop or leave All modes to stop within 2 seconds.")
        }
    }

    private func loadStatus() {
        statusSeq += 1
        let seq = statusSeq, dir = Launch.layout.support.path
        Task.detached(priority: .utility) {
            struct Req: Encodable { let dataDir: String }
            let res: ModelShareStatusDTO? = try? CloakFFI.invoke("models.share_status", params: Req(dataDir: dir))
            await MainActor.run {
                if seq == statusSeq {
                    if let res { status = res }
                    else { actionError = "Could not refresh transfer status." }
                }
            }
        }
    }

    private func invalidateBrowse() {
        browseSeq += 1
        browsing = false
        browseResult = nil
        pendingP2PItem = nil
        verifyingChat = nil
        failedChat = nil
    }

    private func browseOpenFace() {
        invalidateBrowse()
        let seq = browseSeq
        browsing = true; actionError = nil; browseLimit = 8
        let q = searchQuery, hf = healthFilter == "all" ? nil : healthFilter, m = mirrorURL, so = safeOnly
        let prof = settings.securityProfile.rawValue, off = settings.offlineSessionEnforced
        Task.detached(priority: .userInitiated) {
            struct Req: Encodable { let mirrorUrl: String?; let query: String; let health: String?; let safeOnly: Bool; let limit: Int; let securityProfile: String; let offlineSessionEnforced: Bool }
            do {
                let res: OpenFaceBrowseDTO = try CloakFFI.invoke("models.openface_browse", params: Req(mirrorUrl: m, query: q, health: hf, safeOnly: so, limit: 25, securityProfile: prof, offlineSessionEnforced: off))
                await MainActor.run { if seq == browseSeq { browseResult = res; browsing = false } }
            } catch {
                await MainActor.run { if seq == browseSeq { actionError = error.localizedDescription; browsing = false } }
            }
        }
    }

    private func startDownload(_ choice: OpenFaceSelection, useP2P: Bool) {
        actionError = nil; actionMessage = nil
        checking[choice.id] = choice
        let request = OpenFaceDownloadRequest(
            dataDir: Launch.layout.support.path, securityProfile: settings.securityProfile.rawValue,
            selection: choice, useP2p: useP2P, allowDht: true,
            offlineSessionEnforced: settings.offlineSessionEnforced, explicitP2pConsent: useP2P)
        Task.detached(priority: .userInitiated) {
            do {
                let transfer: ModelShareStatusDTO.Transfer = try CloakFFI.invoke("models.openface_download", params: request)
                await MainActor.run {
                    checking[choice.id] = nil
                    actionMessage = "Started \(useP2P ? "P2P" : "HTTPS") for \(transfer.repoId)."
                    loadStatus()
                }
            } catch {
                await MainActor.run {
                    checking[choice.id] = nil
                    let code = (error as? CloakFFIError)?.code
                    if code == "openface_catalog_changed", browseResult?.items.contains(where: { $0.id == choice.id }) == true {
                        invalidateBrowse()
                    }
                    actionError = code == "openface_stopped" ? nil : "\(choice.repoId) · \(error.localizedDescription)"
                    loadStatus()
                }
            }
        }
    }

    private func startSeed(installID: String) {
        actionError = nil; actionMessage = nil
        let dir = Launch.layout.support.path, prof = settings.securityProfile.rawValue, off = settings.offlineSessionEnforced
        Task.detached(priority: .userInitiated) {
            struct Req: Encodable { let dataDir, installId, securityProfile: String; let uploadCapBps: UInt64; let allowDht, offlineSessionEnforced, explicitSeedConsent: Bool }
            do {
                let _: ModelShareStatusDTO.Transfer = try CloakFFI.invoke("models.share_start_seed", params: Req(dataDir: dir, installId: installID, securityProfile: prof, uploadCapBps: 1_048_576, allowDht: true, offlineSessionEnforced: off, explicitSeedConsent: true))
                await MainActor.run { actionMessage = "Started seeding \(installID). Uploads use a read-only copy (1 MiB/s cap)."; loadStatus() }
            } catch {
                await MainActor.run { actionError = error.localizedDescription }
            }
        }
    }

    private func stopTransfer(id: String?) {
        actionError = nil
        let dir = Launch.layout.support.path
        Task.detached(priority: .userInitiated) {
            struct Req: Encodable { let dataDir: String; let id: String? }
            struct Res: Decodable { let stopped: Int }
            do {
                let result: Res = try CloakFFI.invoke("models.share_stop", params: Req(dataDir: dir, id: id))
                await MainActor.run {
                    actionMessage = result.stopped > 0 ? "Stopped \(pluralInt(result.stopped, "transfer", "transfers"))." : nil
                    if result.stopped == 0 { actionError = "No transfer stopped. A final file check may still be finishing." }
                    loadStatus()
                }
            } catch {
                await MainActor.run { actionMessage = nil; actionError = error.localizedDescription; loadStatus() }
            }
        }
    }

    private func runOfflineInspect() {
        inspectSeq += 1
        let seq = inspectSeq
        inspectError = nil; inspectResult = nil
        let trimmed = inspectInput.trimmingCharacters(in: .whitespacesAndNewlines)
        Task.detached(priority: .userInitiated) {
            struct Req: Encodable { let input: String }
            do {
                let res: LocalTorrentInspectDTO = try CloakFFI.invoke("models.inspect_local_torrent", params: Req(input: trimmed))
                await MainActor.run { if seq == inspectSeq { inspectResult = res } }
            } catch {
                await MainActor.run { if seq == inspectSeq { inspectError = error.localizedDescription } }
            }
        }
    }

    #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
    private static func syntheticBrowse(mode: BreakUIFixtureMode) -> OpenFaceBrowseDTO {
        let note = "Dev fixture (\(mode.rawValue)) — exercises worst-case /break-ui catalog values."
        switch mode {
        case .empty:
            return OpenFaceBrowseDTO(mirrorUrl: "https://mirror.northwind-industries-holdings.example.test", note: note, total: 0, stats: .init(verified_repos: 0, endangered_count: 0, active_swarm_seeders: 0), items: [])
        case .one:
            return OpenFaceBrowseDTO(mirrorUrl: "https://openface.co", note: note, total: 1, stats: .init(verified_repos: 1, endangered_count: 1, active_swarm_seeders: 1), items: [
                .init(repoId: "j/x", repoType: "model", revision: String(repeating: "a", count: 40), upstreamUrl: "https://huggingface.co/j/x", infohashV1: String(repeating: "1", count: 40), infohashV2: String(repeating: "2", count: 64), health: "endangered", trustBadge: "openFaceWitnessAttested", summary: "", torrentUrl: "https://openface.co/api/v1/torrents/2.torrent", license: "MIT", seedingDenialReason: nil, totalSizeBytes: 1, seederCount: 1, trackerSeeders: 1, fileCount: 1, locallyVerifiedWitnesses: 1, formats: ["gguf"], pickleWarningFiles: [], hasTorrentBlob: true, seedingEligible: true)
            ])
        case .worst:
            return OpenFaceBrowseDTO(mirrorUrl: "https://mirror.northwind-industries-holdings.example.test", note: note, total: 1284, stats: .init(verified_repos: 1284, endangered_count: 1001, active_swarm_seeders: 12840), items: [
                .init(repoId: "northwind-ai-research-collective/Qwen3.5-27B-Instruct-LongContext-GGUF-Q4_K_M-Verified-Rev12", repoType: "model", revision: String(repeating: "a", count: 40), upstreamUrl: "https://huggingface.co/example", infohashV1: String(repeating: "a", count: 40), infohashV2: String(repeating: "b", count: 64), health: "endangered", trustBadge: "openFaceWitnessAttested", summary: "", torrentUrl: "https://example.test/t.torrent", license: nil, seedingDenialReason: "missing", totalSizeBytes: 498_474_749_563, seederCount: 1284, trackerSeeders: 1284, fileCount: 72, locallyVerifiedWitnesses: 0, formats: ["gguf", "safetensors", "onnx", "parquet", "bin", "pt", "mlx"], pickleWarningFiles: ["pytorch_model-00001.bin", "pytorch_model-00002.bin", "weights/legacy_head.pt", "checkpoint_v2.ckpt"], hasTorrentBlob: true, seedingEligible: false),
                .init(repoId: "Đặng-Thị-Ngọc-Hân/王秀英-نور-الهدى-model-<script>alert(1)</script>", repoType: "model", revision: String(repeating: "c", count: 40), upstreamUrl: "https://huggingface.co/example2", infohashV1: String(repeating: "c", count: 40), infohashV2: String(repeating: "d", count: 64), health: "immortal", trustBadge: "openFaceWitnessAttested", summary: "", torrentUrl: "https://example.test/t2.torrent", license: "Apache-2.0", seedingDenialReason: nil, totalSizeBytes: 0, seederCount: 1, trackerSeeders: 0, fileCount: 1, locallyVerifiedWitnesses: 1, formats: [], pickleWarningFiles: [], hasTorrentBlob: true, seedingEligible: true),
            ])
        case .many, .live:
            let rev40 = String(repeating: "f", count: 40), h1 = String(repeating: "1", count: 40), h2 = String(repeating: "2", count: 64)
            let items: [OpenFaceBrowseDTO.Item] = (1...120).map { i in
                let num = String(format: "%03d", i)
                let bytes = UInt64(i) * 512_000_000
                return OpenFaceBrowseDTO.Item(
                    repoId: "community-archive/open-model-variant-\(num)", repoType: "model", revision: rev40,
                    upstreamUrl: "https://huggingface.co/example/\(i)", infohashV1: h1, infohashV2: h2,
                    health: i % 3 == 0 ? "endangered" : "vulnerable", trustBadge: "openFaceWitnessAttested",
                    summary: "", torrentUrl: "https://example.test/\(i).torrent", license: "Apache-2.0",
                    seedingDenialReason: nil, totalSizeBytes: bytes, seederCount: UInt64(i), trackerSeeders: UInt64(i),
                    fileCount: 4, locallyVerifiedWitnesses: 2, formats: ["gguf"], pickleWarningFiles: [],
                    hasTorrentBlob: true, seedingEligible: true)
            }
            return OpenFaceBrowseDTO(mirrorUrl: "https://openface.co", note: note, total: 1284, stats: .init(verified_repos: 1284, endangered_count: 420, active_swarm_seeders: 5120), items: items)
        }
    }
    private static func syntheticStatus(mode: BreakUIFixtureMode) -> ModelShareStatusDTO {
        let count = mode == .empty ? 0 : (mode == .one ? 1 : (mode == .many ? 105 : 2))
        let installs: [String: ModelShareStatusDTO.Install] = count == 0 ? [:] : Dictionary(uniqueKeysWithValues: (1...count).map { i in
            let id = "inst-sha256-3d03cee88c0acbe4-\(String(format: "%04d", i))"
            return (id, ModelShareStatusDTO.Install(installId: id, artifactId: "sha256:abc\(i)", groupId: "openface-snapshot", runtimeViewDir: "/tmp", repoId: i == 1 ? "northwind-ai-research-collective/Qwen3.5-27B-Instruct-LongContext-GGUF-Q4_K_M" : "Qwen/Qwen3-0.6B-FP8-\(i)", licenseSpdx: "Apache-2.0", totalBytes: 9_090_000_000))
        })
        let live: [ModelShareStatusDTO.Transfer] = mode == .worst ? [
            .init(id: "t1", kind: "download-p2p", repoId: "northwind-ai-research-collective/Qwen3.5-27B-Instruct-LongContext-GGUF-Q4_K_M", infohashV1: String(repeating: "a", count: 40), phase: "downloading", installId: nil, infohashV2: String(repeating: "b", count: 64), error: nil, downloadedBytes: 14_200_000_000, uploadedBytes: 0, totalBytes: 31_780_000_000, downloadSpeedBps: 18_000_000, uploadSpeedBps: 0, livePeers: 1284),
            .init(id: "t2", kind: "seed", repoId: "Qwen/Qwen3-0.6B-FP8", infohashV1: String(repeating: "c", count: 40), phase: "seeding", installId: "inst-1", infohashV2: nil, error: nil, downloadedBytes: 1_080_000_000, uploadedBytes: 842_000_000, totalBytes: 1_080_000_000, downloadSpeedBps: 0, uploadSpeedBps: 1_048_576, livePeers: 1),
        ] : []
        return ModelShareStatusDTO(
            posture: .init(platform: "macos", sandboxMode: "macos-seatbelt", detail: "macOS Seatbelt SBPL profile active (dev fixture)", sandboxEnforced: true),
            capabilities: .init(engineName: "librqbit", engineVersion: "9.1.0", disableUploadCompiled: true, hybridV1V2Interop: true),
            coordinator: .init(policyEpoch: 4, installs: installs),
            liveTransfers: live, workerBinaryAvailable: true
        )
    }
    private static func syntheticWorstInspect() -> LocalTorrentInspectDTO {
        LocalTorrentInspectDTO(kind: "torrent", torrent: .init(
            name: "northwind-ai-research-collective--Qwen3.5-27B-Instruct-LongContext@3d03cee88c0a",
            infohashV1: String(repeating: "a", count: 40), rawInfoSha256: String(repeating: "b", count: 64),
            totalBytesDecimal: "498474749563", trustBadge: "unknownExternalInspectOnly",
            infohashV2: String(repeating: "b", count: 64), isHybridV2: true, paddingFileCount: 18, fileCount: 72,
            pickleWarningFiles: ["pytorch_model-00001-of-00012.bin", "pytorch_model-00002-of-00012.bin", "tokenizer/legacy_state.pkl", "adapter/extra_weights.pt", "head/classifier.ckpt"],
            installPermitted: false
        ), magnet: nil)
    }
    #endif
}
