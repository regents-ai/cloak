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
    var onOpenSwarm: (() -> Void)? = nil

    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var discovered: [DiscoveredLocalModel] = []
    @State private var scanningServers = false
    @State private var scanServersTask: Task<Void, Never>?
    @State private var lastScannedAt: Date?
    @State private var customEndpointDraft = ""
    @State private var customEndpointError: String?
    @State private var showMoreModels = false
    @State private var selectedCategory: LocalModelCategory = .everydayAgentic
    @State private var confirmExternalURL: URL?
    @State private var ggufBadges: [String: [String]] = [:]
    @State private var updatesByModel: [String: PublisherChange] = [:]
    @State private var updateCheck: Task<Void, Never>?
    @State private var updateCheckState: UpdateCheckState = .idle
    @State private var refreshingList = false
    @State private var refreshListTask: Task<Void, Never>?
    @State private var refreshMatrixTask: Task<Void, Never>?
    @State private var listRefreshState: ListRefreshState = .idle
    @State private var newlyAddedModelIDs: [String] = []
    @State private var extraMatrixModels: [EvaluatedMatrixModelDTO] = []
    @State private var baselineMatrixModelIDs: Set<String> = []
    @State private var overridesReport: UserModelOverridesReport?
    @State private var trackedVmlxDownload = false
    @State private var requestedModel: String?
    @State private var freeDiskBytes: UInt64? = MacHardwareProfile.availableDiskBytes(at: Launch.layout.support)
    @State private var matrixResolution: MachineMatrixResolutionDTO?
    @State private var blockedDownload: BlockedDownload?
    @ScaledMetric(relativeTo: .body) private var roleSymbolWidth: CGFloat = 16
    private static let featuredAvailableTopID = "qwen4-35b-a3b-ud-q3"

    private enum DownloadSectionAnchor: Equatable {
        case recommended, installed, available, rewriter
    }

    private struct BlockedDownload {
        let anchor: DownloadSectionAnchor
        let label: String
        let resume: () -> Void
    }

    private static func ranked(_ models: [ModelDownload], prioritizeFeatured: Bool = false) -> [ModelDownload] {
        func statusRank(_ s: TestedModelRecord.QualificationStatus?) -> Int {
            switch s { case .verifiedDefault: 0; case .verifiedAlternative: 1; case .evaluationCandidate: 2; case .experimentalEngine: 3; case nil: 4 }
        }
        func roleRank(_ r: LocalModelRole?) -> Int {
            switch r { case .everyday: 0; case .fastSmall: 1; case .codingTools: 2; case .science: 3; case .specialist: 4; case nil: 5 }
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
            let managedMlxReady = MacHardwareProfile.supportsManagedMlxServe
                && Launch.supervisor.manifest.pack(.mlxServe) != nil
                && Launch.supervisor.runtimePacks.state(for: .mlxServe).isReady
            if let vmlxPack = Launch.supervisor.manifest.pack(.vmlx) {
                let vmlxState = Launch.supervisor.runtimePacks.state(for: .vmlx)
                let needsVmlx = hasMLXActivity && !vmlxState.isReady && !(settings.preferredMlxEngine == .managedMlxServe && managedMlxReady)
                if vmlxState.isBusy || trackedVmlxDownload || needsVmlx {
                    vmlxRuntimeBanner(pack: vmlxPack, state: vmlxState, hasModel: hasMLXActivity)
                }
            }
            if MacHardwareProfile.supportsManagedMlxServe,
               let mlxServePack = Launch.supervisor.manifest.pack(.mlxServe) {
                let mlxState = Launch.supervisor.runtimePacks.state(for: .mlxServe)
                let isStale: Bool = if case .stalePin = mlxState { true } else { false }
                if hasMLXActivity || mlxState.isBusy || isStale || mlxState.isReady || settings.preferredMlxEngine == .managedMlxServe {
                    mlxServeRuntimeBanner(pack: mlxServePack, state: mlxState)
                }
            } else if settings.preferredMlxEngine == .managedMlxServe {
                Section {
                    HStack(alignment: .center, spacing: 10) {
                        VStack(alignment: .leading, spacing: 2) {
                            Label("Managed mlx-serve is unavailable on this Mac", systemImage: "exclamationmark.triangle.fill")
                                .font(.callout.weight(.medium)).foregroundStyle(.orange)
                            Text("Managed mlx-serve requires Apple Silicon, macOS 26.2 or later, and a signed mlx-serve runtime pack. Cloak will not silently switch engines.")
                                .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        }
                        Spacer(minLength: 8)
                        Button("Switch to vmlx-worker") {
                            settings.preferredMlxEngine = .vmlxWorker
                            Launch.supervisor.unloadLocalModels()
                        }.controlSize(.small)
                    }.padding(.vertical, 2)
                } header: { Text("Apple Silicon MLX Engine") }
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
                downloadModeBar(for: .installed)
                if installedModels.isEmpty {
                    Text("No built-in models downloaded yet. Pick a recommended model above or install one below.")
                        .font(.callout).foregroundStyle(.secondary)
                } else {
                    let pinnedInstalled = installedModels.filter { pinnedSet.contains($0.model.name) }
                    let otherInstalled = installedModels.filter { !pinnedSet.contains($0.model.name) }
                    ForEach(pinnedInstalled, id: \.model.name) { modelRow($0, anchor: .installed, chosenBuiltIn: chosenBuiltIn, externalSelection: externalSelection, best: best, pinned: true, isNew: false) }
                    if !pinnedInstalled.isEmpty && !otherInstalled.isEmpty { Divider().opacity(0.45) }
                    ForEach(otherInstalled, id: \.model.name) { modelRow($0, anchor: .installed, chosenBuiltIn: chosenBuiltIn, externalSelection: externalSelection, best: best, pinned: false, isNew: false) }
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

            let builtInNames = Set(downloads.map(\.model.name))
            let catalogExtrasFor: (LocalModelCategory) -> [TestedModelRecord] = { cat in
                LocalModelCatalog.records(for: cat).filter { rec in
                    rec.builtInModelName.map { !builtInNames.contains($0) } ?? false
                }
            }
            let everydayExtras = catalogExtrasFor(.everydayAgentic)
            let smarterExtras = catalogExtrasFor(.smarterSlower)
            let scientificRecords = LocalModelCatalog.records(for: .scientific)
            let bestAbliteratedRecordID: String? = hardware.memoryGiB >= 512
                ? "deepseek-v41-flash-1214-abliterated-mlx-4bit"
                : (hardware.memoryGiB >= 256 ? "deepseek-v41-flash-1214-abliterated-mlx-2bit" : nil)
            let uncensoredRecords = LocalModelCatalog.records(for: .uncensoredAbliterated).sorted { lhs, rhs in
                let lf = lhs.fits(memoryGiB: hardware.memoryGiB), rf = rhs.fits(memoryGiB: hardware.memoryGiB)
                if lf != rf { return lf }
                let lb = lhs.id == bestAbliteratedRecordID, rb = rhs.id == bestAbliteratedRecordID
                if lb != rb { return lb }
                return lhs.workingMemoryGB > rhs.workingMemoryGB
            }
            let externalDecision = LocalModelCatalog.externalDecisionRecord
            let extraDecisionCount = externalDecision != nil ? 1 : 0
            let totalAvailableCount = availableModels.count
                + extraMatrixModels.count
                + everydayExtras.count
                + smarterExtras.count
                + scientificRecords.count
                + uncensoredRecords.count
                + extraDecisionCount
            if totalAvailableCount > 0 {
                let newlyAddedDownloads = effNewIDs.compactMap { id in availableModels.first { $0.model.name == id } }
                let matchesCategory: (ModelDownload, LocalModelCategory) -> Bool = { dl, cat in
                    if cat == .uncensoredAbliterated {
                        return LocalModelCatalog.category(forBuiltInModelName: dl.model.name) == .uncensoredAbliterated
                            || dl.model.unfilteredLora != nil
                    }
                    return LocalModelCatalog.category(forBuiltInModelName: dl.model.name) == cat
                }
                let categoryAvailable = availableModels.filter {
                    !newSet.contains($0.model.name) && matchesCategory($0, selectedCategory)
                }
                let pinnedAvailable = categoryAvailable.filter { pinnedSet.contains($0.model.name) }
                let otherAvailable = categoryAvailable.filter { !pinnedSet.contains($0.model.name) }
                let countFor: (LocalModelCategory) -> Int = { cat in
                    let builtInCount = availableModels.count { matchesCategory($0, cat) }
                    return switch cat {
                    case .fastDecisions: builtInCount + (externalDecision != nil ? 1 : 0)
                    case .scientific: builtInCount + scientificRecords.count
                    case .uncensoredAbliterated: builtInCount + uncensoredRecords.count
                    case .everydayAgentic: builtInCount + everydayExtras.count
                    case .smarterSlower: builtInCount + smarterExtras.count
                    }
                }
                Section {
                    downloadModeBar(for: .available)
                    VStack(alignment: .leading, spacing: 6) {
                        TMFlowLayout(spacing: 6) {
                            ForEach(LocalModelCategory.allCases) { category in
                                let active = selectedCategory == category
                                let count = countFor(category)
                                Button {
                                    if reduceMotion { selectedCategory = category }
                                    else { withAnimation(Motion.settle) { selectedCategory = category } }
                                } label: {
                                    HStack(spacing: 5) {
                                        Image(systemName: category.symbol).font(.caption2).accessibilityHidden(true)
                                        Text(category.title).font(.caption.weight(.medium))
                                        Text("\(count)")
                                            .font(.caption2.weight(.semibold).monospacedDigit())
                                            .padding(.horizontal, 5).padding(.vertical, 1)
                                            .background(active ? Color.white.opacity(0.22) : Color.primary.opacity(0.08), in: Capsule())
                                    }
                                    .foregroundStyle(active ? Color.white : Color.primary)
                                    .padding(.horizontal, 9).padding(.vertical, 5)
                                    .background(
                                        active ? AnyShapeStyle(.tint) : AnyShapeStyle(Color.primary.opacity(0.06)),
                                        in: RoundedRectangle(cornerRadius: 7)
                                    )
                                    .overlay {
                                        if !active {
                                            RoundedRectangle(cornerRadius: 7).stroke(Color.primary.opacity(0.14), lineWidth: 1)
                                        }
                                    }
                                }
                                .buttonStyle(.plain)
                                .accessibilityAddTraits(active ? .isSelected : [])
                                .accessibilityLabel("\(category.title), \(count) \(count == 1 ? "model" : "models")")
                            }
                        }
                        Text(selectedCategory.subtitle)
                            .font(.caption).foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                        if selectedCategory != .fastDecisions,
                           StagedDecisionModelController.shared.isDownloading,
                           let nemotron = externalDecision {
                            HStack(spacing: 8) {
                                ProgressView().controlSize(.mini)
                                Text(verbatim: "Downloading \(nemotron.name)…")
                                    .font(.caption).foregroundStyle(.secondary)
                                    .lineLimit(1).truncationMode(.tail)
                                Spacer(minLength: 4)
                                Button("Show") { selectedCategory = .fastDecisions }
                                    .buttonStyle(.borderless).font(.caption).fixedSize()
                                Button("Cancel") { StagedDecisionModelController.shared.cancel() }
                                    .buttonStyle(.borderless).font(.caption).fixedSize()
                            }
                            .padding(.horizontal, 8).padding(.vertical, 5)
                            .background(Color.primary.opacity(0.05), in: RoundedRectangle(cornerRadius: 6))
                        }
                    }
                    .padding(.vertical, 2)
                    let rowTransition: AnyTransition = reduceMotion ? .identity : .asymmetric(insertion: .move(edge: .top).combined(with: .opacity), removal: .opacity)
                    ForEach(extraMatrixModels) { entry in
                        NewMatrixModelRow(entry: entry).transition(rowTransition)
                    }
                    ForEach(newlyAddedDownloads, id: \.model.name) { download in
                        modelRow(download, anchor: .available, chosenBuiltIn: chosenBuiltIn, externalSelection: externalSelection, best: best, pinned: pinnedSet.contains(download.model.name), isNew: true)
                            .transition(rowTransition)
                    }
                    let hasTopEntries = !extraMatrixModels.isEmpty || !newlyAddedDownloads.isEmpty
                    let hasCategoryBody = !pinnedAvailable.isEmpty
                        || !otherAvailable.isEmpty
                        || (selectedCategory == .fastDecisions && externalDecision != nil)
                        || (selectedCategory == .everydayAgentic && !everydayExtras.isEmpty)
                        || (selectedCategory == .smarterSlower && !smarterExtras.isEmpty)
                        || (selectedCategory == .scientific && !scientificRecords.isEmpty)
                        || (selectedCategory == .uncensoredAbliterated && !uncensoredRecords.isEmpty)
                    if hasTopEntries && hasCategoryBody {
                        Divider().opacity(0.45)
                    }
                    ForEach(pinnedAvailable, id: \.model.name) { modelRow($0, anchor: .available, chosenBuiltIn: chosenBuiltIn, externalSelection: externalSelection, best: best, pinned: true, isNew: false) }
                    if !pinnedAvailable.isEmpty && !otherAvailable.isEmpty { Divider().opacity(0.45) }
                    ForEach(otherAvailable, id: \.model.name) { modelRow($0, anchor: .available, chosenBuiltIn: chosenBuiltIn, externalSelection: externalSelection, best: best, pinned: false, isNew: false) }
                    if selectedCategory == .fastDecisions, let nemotron = externalDecision {
                        if !pinnedAvailable.isEmpty || !otherAvailable.isEmpty { Divider().opacity(0.45) }
                        StagedDecisionModelRow(
                            record: nemotron,
                            settings: settings,
                            onGuardDownload: { label, action in guardDownload(label: label, anchor: .available, action: action) }
                        )
                    }
                    if selectedCategory == .everydayAgentic && !everydayExtras.isEmpty {
                        if !pinnedAvailable.isEmpty || !otherAvailable.isEmpty { Divider().opacity(0.45) }
                        ForEach(everydayExtras) { rec in
                            catalogCandidateRow(rec, hardware: hardware)
                        }
                    }
                    if selectedCategory == .smarterSlower && !smarterExtras.isEmpty {
                        if !pinnedAvailable.isEmpty || !otherAvailable.isEmpty { Divider().opacity(0.45) }
                        ForEach(smarterExtras) { rec in
                            catalogCandidateRow(rec, hardware: hardware)
                        }
                    }
                    if selectedCategory == .scientific {
                        ForEach(scientificRecords) { rec in
                            catalogCandidateRow(rec, hardware: hardware)
                        }
                    }
                    if selectedCategory == .uncensoredAbliterated {
                        if !pinnedAvailable.isEmpty || !otherAvailable.isEmpty { Divider().opacity(0.45) }
                        ForEach(uncensoredRecords) { rec in
                            catalogCandidateRow(rec, hardware: hardware, isBestFit: rec.id == bestAbliteratedRecordID)
                        }
                    }
                    if !hasCategoryBody {
                        Text("All built-in \(selectedCategory.title) models are already installed above.")
                            .font(.callout).foregroundStyle(.secondary)
                    }
                } header: {
                    let countBadge = Text("\(totalAvailableCount)")
                        .font(.caption2.weight(.semibold).monospacedDigit())
                        .foregroundStyle(.secondary)
                        .padding(.horizontal, 6).padding(.vertical, 1).background(Color.primary.opacity(0.06), in: Capsule()).fixedSize()
                    let refreshBtn = Button { refreshAvailableList() } label: {
                        HStack(spacing: 4) {
                            if effRefreshingList { ProgressView().controlSize(.mini); Text("Refreshing…") }
                            else { Image(systemName: "arrow.clockwise").font(.caption2); Text("Refresh List") }
                        }
                    }
                    .buttonStyle(.borderless).font(.caption).fixedSize().disabled(effRefreshingList)
                    .tip("Check for newly approved models compatible with this Mac.")
                    let statusBadge = Group {
                        if !effRefreshingList {
                            if effListRefreshState == .upToDate {
                                Label("List unchanged", systemImage: "checkmark.circle").font(.caption).foregroundStyle(.secondary).fixedSize()
                            } else if case .added(let count) = effListRefreshState {
                                Text("+\(count) new").font(.caption.weight(.medium)).foregroundStyle(.tint).fixedSize()
                            }
                        }
                    }
                    let rankedLabel = Text(verbatim: "Ranked for \(hardware.summaryBadge)").font(.caption2).foregroundStyle(.secondary).lineLimit(1).truncationMode(.tail)
                    ViewThatFits(in: .horizontal) {
                        HStack(spacing: 6) {
                            Text("Available to Install").fixedSize()
                            countBadge; refreshBtn; statusBadge
                            Spacer(minLength: 6)
                            rankedLabel
                        }
                        VStack(alignment: .leading, spacing: 4) {
                            HStack(spacing: 6) { Text("Available to Install").fixedSize(); countBadge; Spacer(minLength: 4); refreshBtn; statusBadge }
                            rankedLabel
                        }
                    }
                    if !effRefreshingList, case .notice(let message) = effListRefreshState {
                        Text(verbatim: message).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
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
            if hardware.canRunDeepSeekV41AbliteratedMLX { deepSeekAbliteratedMLXSection(hardware: hardware) }
            LocalModelStudioSection(settings: settings, discovered: discovered, freeDiskBytes: freeDiskBytes)
            if let onOpenSwarm {
                Section {
                    VStack(alignment: .leading, spacing: 6) {
                        HStack(alignment: .firstTextBaseline, spacing: 8) {
                            Label("OpenFace Model Hub", systemImage: "arrow.trianglehead.branch").font(.callout.weight(.semibold))
                            Spacer(minLength: 6)
                            Button("Open Swarm") { onOpenSwarm() }.controlSize(.small).fixedSize()
                        }
                        Text("Search the Ed25519-verified OpenFace catalog offline via SQLite FTS5, preview verified model cards, download with 8× parallel HTTPS or confined P2P, adopt any bundle for Local Chat, and deduplicate local AI caches.")
                            .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    }.padding(.vertical, 2)
                } header: { Text("Swarm & Seeding") }
            } else {
                Section {
                    Text("Open Local → Swarm to browse OpenFace & Pirate Face models, manage transfers, and configure seeding.").font(.caption).foregroundStyle(.secondary)
                } header: { Text("Swarm & Seeding") }
            }
            localServersSection(externalSelection: externalSelection)

            Section {
                AdaptiveSplitRow(spacing: 8, verticalSpacing: 6, minSpacer: 6, trailingWrap: .leading) {
                    Text("Depth")
                } trailing: {
                    AdaptiveSegmentedPicker(title: "Depth", selection: $settings.localReasoningEffort, fixedSegmented: false) {
                        ForEach(LocalReasoningEffort.allCases) { Text($0.title).tag($0) }
                    }
                }
                SettingsMenuRow(
                    "Speculative decoding",
                    value: settings.localSpeculativeStrategy.title,
                    selection: $settings.localSpeculativeStrategy,
                    note: "\(settings.localSpeculativeStrategy.summary) Automatically rolls back to Off on >10% live speed regression."
                ) {
                    ForEach(LocalSpeculativeStrategy.selectableCases) { Text($0.title).tag($0) }
                }
                .onChange(of: settings.localSpeculativeStrategy) { _, _ in
                    Launch.supervisor.unloadLocalModels()
                }
            } header: { Text("Thinking & Speed") } footer: { Text(settings.localReasoningEffort.detail) }

            testingSection(hardware: hardware, chipTier: chipTier)

            if externalSelection == nil, let adapter = chosenDownload?.model.unfilteredLora, let adapterDownload = adapterDownloads[adapter.name] {
                UnfilteredAdapterSection(settings: settings, adapter: adapter, download: adapterDownload)
            }
            if let rewriterDownload {
                Section {
                    downloadModeBar(for: .rewriter)
                    ModelRow(
                        download: rewriterDownload,
                        chosen: false,
                        best: false,
                        selectable: false,
                        onStartDownload: {
                            guardDownload(label: rewriterDownload.model.label, anchor: .rewriter) { rewriterDownload.start() }
                        },
                        onStartRepair: {
                            guardDownload(label: rewriterDownload.model.label, anchor: .rewriter) { rewriterDownload.repair() }
                        }
                    ) {}
                } header: { Text("Prompt Rewriter") } footer: {
                    Text("Rewrites prompts on this Mac before Private Cloud, Anon Inference, Connected Apps and agents send them over Tor.")
                }
            }
            userOverridesSection
        }
        .onAppear { refresh(); refreshMatrix(); scanLocalServers(); inspectInstalledGGUFs(); loadUserOverrides(); if settings.securityProfile == .privateCloud && !settings.offlineSessionEnforced { checkModelUpdates(manual: false) } }
        .onReturn { refresh(); refreshMatrix(); scanLocalServers(); inspectInstalledGGUFs(); loadUserOverrides() }
        .onDisappear {
            clearPublisherCheck()
            refreshListTask?.cancel(); refreshListTask = nil; refreshingList = false
            refreshMatrixTask?.cancel(); refreshMatrixTask = nil
            scanServersTask?.cancel(); scanServersTask = nil; scanningServers = false
        }
        .onChange(of: settings.securityProfile == .privateCloud && !settings.offlineSessionEnforced) { _, allowed in
            if !allowed {
                clearPublisherCheck()
                refreshListTask?.cancel(); refreshListTask = nil; refreshingList = false
            }
        }
        .onChange(of: settings.effectiveSecurityProfile) { _, profile in
            StagedDecisionModelController.shared.enforcePolicy(
                effectiveProfile: profile,
                offlineSessionEnforced: settings.offlineSessionEnforced
            )
        }
        .onChange(of: settings.offlineSessionEnforced) { _, offline in
            StagedDecisionModelController.shared.enforcePolicy(
                effectiveProfile: settings.effectiveSecurityProfile,
                offlineSessionEnforced: offline
            )
        }
        .cloakExternalBrowserSheet($confirmExternalURL)
        .onChange(of: downloads.map(\.state)) { refresh(); inspectInstalledGGUFs() }
        .onChange(of: Launch.supervisor.runtimePacks.state(for: .vmlx).isBusy, initial: true) { _, busy in if busy { trackedVmlxDownload = true } }
    }

    private func tasksSection(
        hardware: MacHardwareProfile, chipTier: LocalChipTier, chatDownloads: [ModelDownload],
        externalSelection: AppSettings.ExternalLocalSelection?, chosenBuiltIn: String?
    ) -> some View {
        Section {
            downloadModeBar(for: .recommended)
            #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
            let effMatrix = BreakUIStore.shared.isActive ? BreakUIStore.shared.matrixResolution : matrixResolution
            let effBadge = BreakUIStore.shared.hardwareBadgeOverride ?? hardware.summaryBadge(freeDiskBytes: freeDiskBytes)
            #else
            let effMatrix = matrixResolution; let effBadge = hardware.summaryBadge(freeDiskBytes: freeDiskBytes)
            #endif
            VStack(alignment: .leading, spacing: 6) {
                AdaptiveSplitRow(spacing: 6, verticalSpacing: 4, minSpacer: 6, trailingWrap: .leading) {
                    HStack(spacing: 6) {
                        Image(systemName: "cpu").foregroundStyle(.tint).accessibilityHidden(true)
                        Text("Recommended").font(.subheadline.weight(.semibold)).lineLimit(1).layoutPriority(1)
                    }
                } trailing: {
                    Text(effBadge).font(.caption2.weight(.medium)).foregroundStyle(.secondary).monospacedDigit()
                        .lineLimit(1).minimumScaleFactor(0.85).truncationMode(.tail)
                        .padding(.horizontal, 7).padding(.vertical, 2).background(Color.primary.opacity(0.06), in: Capsule())
                        .frame(minWidth: 0, maxWidth: .infinity, alignment: .trailing)
                        .tip(effMatrix.map { "Matrix \($0.matrixRevision) · \($0.matchedTierLabel) · \($0.recommendedModels.count) recommended of \($0.allowedModels.count) allowed\($0.diskConstrainedIds.isEmpty ? "" : " · \($0.diskConstrainedIds.count) constrained by free disk")" } ?? hardware.summaryBadge)
                }
                Text(effMatrix?.guidance ?? LocalModelCatalog.hardwareGuidance(memoryGiB: hardware.memoryGiB, chipTier: chipTier, chipGeneration: hardware.generation))
                    .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }.padding(.vertical, 2)

            ForEach([LocalModelRole.everyday, .fastSmall, .codingTools, .science]) { role in
                ForEach(LocalModelCatalog.recommendedList(for: role, memoryGiB: hardware.memoryGiB, chipTier: chipTier, chipGeneration: hardware.generation)) { rec in
                    let matching = rec.builtInModelName.flatMap { name in chatDownloads.first { $0.model.name == name } }
                    let isSelected = externalSelection == nil && matching?.model.name == chosenBuiltIn
                    let requirement = matching.flatMap { chatRequirement(for: $0, selected: isSelected) }
                    AdaptiveSplitRow(alignment: .top, spacing: 8, verticalSpacing: 6, minSpacer: 6, trailingWrap: .trailing) {
                        HStack(alignment: .top, spacing: 8) {
                            Image(systemName: role.symbol).foregroundStyle(.tint).frame(width: roleSymbolWidth).padding(.top, 2).accessibilityHidden(true)
                            VStack(alignment: .leading, spacing: 3) {
                                TMFlowLayout(spacing: 6) {
                                    Text(verbatim: role.title).font(.callout.weight(.semibold))
                                    Text(verbatim: "· \(rec.name)").font(.callout).foregroundStyle(.secondary).lineLimit(1).truncationMode(.tail)
                                    if let highlight = rec.highlightBadge {
                                        Text(verbatim: highlight).font(.caption2.weight(.semibold)).foregroundStyle(.tint)
                                            .padding(.horizontal, 6).padding(.vertical, 1).background(.tint.opacity(0.14), in: Capsule()).fixedSize()
                                    } else { Self.statusPill(rec.status) }
                                }
                                Text(verbatim: rec.resourceSummary).font(.caption).foregroundStyle(.secondary).monospacedDigit().fixedSize(horizontal: false, vertical: true)
                                if role == .science {
                                    Text(verbatim: rec.usedFor).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                                }
                                if let requirement {
                                    Text(requirement).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                                } else if let matching, matching.fits, case .stopped = matching.state,
                                   let reason = matching.blocked.map(DownloadSection.text) ?? DownloadSection.note(matching) {
                                    Text(reason).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                                }
                                if !rec.capabilities.badges.isEmpty {
                                    TMFlowLayout(spacing: 4) {
                                        ForEach(rec.capabilities.badges, id: \.self) { pill in
                                            Text(pill).font(.caption2).foregroundStyle(.secondary).padding(.horizontal, 5).padding(.vertical, 1).background(Color.primary.opacity(0.05), in: Capsule()).fixedSize()
                                        }
                                    }.padding(.top, 1)
                                }
                            }
                            .frame(minWidth: 0, maxWidth: .infinity, alignment: .leading)
                        }
                        .frame(minWidth: 0, maxWidth: .infinity, alignment: .leading)
                    } trailing: {
                        HStack(spacing: 6) {
                            if let matching, matching.fits {
                                if matching.state == .installed {
                                    if case .mismatch = matching.verification {
                                        CalmStatusLabel("Repair below", .blocked)
                                    } else {
                                        if isSelected {
                                            Image(systemName: "checkmark").foregroundStyle(.tint).accessibilityLabel("Installed and selected")
                                        } else {
                                            Button("Use") { selectModel(matching.model.name) }.controlSize(.small).fixedSize()
                                        }
                                        Button("Chat") {
                                            if isSelected { requestedModel = nil }
                                            else { selectModel(matching.model.name) }
                                            AppDelegate.current?.openNewChat(mode: .llama)
                                        }.controlSize(.small).fixedSize().disabled(requirement != nil)
                                            .tip(requirement ?? "Open Local Chat with \(rec.name).")
                                    }
                                } else if matching.isUnderWay {
                                    CalmStatusLabel(matching.stateWord.text, matching.stateWord.tone)
                                } else {
                                    Button(matching.hasTransfer ? matching.resumeTitle : "Install") {
                                        guardDownload(label: matching.model.label, anchor: .recommended) {
                                            installRecommendation(matching)
                                        }
                                    }
                                    .controlSize(.small).fixedSize().buttonStyle(.cloakProminent).disabled(matching.blocked != nil)
                                }
                            } else {
                                if matching == nil && role == .science {
                                    Button("Open in Bio Workbench") { AppDelegate.current?.showLocalWork(tab: .bio) }
                                        .controlSize(.small).fixedSize()
                                }
                                if let url = rec.repositoryURL {
                                    Link(destination: url) {
                                        Label("Open on Hugging Face", systemImage: "arrow.up.right.square").labelStyle(.iconOnly)
                                    }
                                    .help("View \(rec.repo) on Hugging Face")
                                }
                            }
                        }
                    }.padding(.vertical, 1)
                }
            }
        } header: { Text("Recommended for This Mac") } footer: { Text("Tailored to \(hardware.summaryBadge). Photos and Coding tools tags show only once Cloak has tested them end to end.") }
    }

    private func catalogCandidateRow(_ rec: TestedModelRecord, hardware: MacHardwareProfile, isBestFit: Bool = false) -> some View {
        let fits = rec.fits(memoryGiB: hardware.memoryGiB)
        return HStack(alignment: .top, spacing: 8) {
            Image(systemName: rec.catalogCategory == .uncensoredAbliterated ? "shield.slash" : rec.role.symbol)
                .foregroundStyle(fits ? .secondary : .tertiary)
                .frame(width: roleSymbolWidth)
                .padding(.top, 2)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 3) {
                TMFlowLayout(spacing: 6) {
                    Text(rec.name).font(.callout.weight(.medium))
                    if fits && isBestFit {
                        CalmStatusLabel("Best fit", .ready)
                    } else if let badge = rec.highlightBadge {
                        Text(verbatim: badge)
                            .font(.caption2.weight(.semibold))
                            .foregroundStyle(.tint)
                            .padding(.horizontal, 6)
                            .padding(.vertical, 1)
                            .background(.tint.opacity(0.14), in: Capsule())
                            .fixedSize()
                    }
                    if !fits { StatusPill("Needs \(rec.minMacRAMGiB) GB", .off) }
                }
                Text("\(rec.resourceSummary) · \(rec.engine)")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .monospacedDigit()
                    .fixedSize(horizontal: false, vertical: true)
                Text(rec.evidence)
                    .font(.caption)
                    .foregroundStyle(.tertiary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Spacer(minLength: 6)
            if let url = rec.repositoryURL {
                SymbolButton("Open on Hugging Face", symbol: "arrow.up.right.square") {
                    confirmExternalURL = url
                }
                .overhanging()
                .help("View \(rec.repo) on Hugging Face")
            }
        }
        .opacity(fits ? 1.0 : 0.78)
        .padding(.vertical, 3)
    }

    private func deepSeekAbliteratedMLXSection(hardware: MacHardwareProfile) -> some View {
        let topPickID = hardware.bestFittingDeepSeekV41AbliteratedMLXQuant?.id
        return Section {
            ForEach(MacHardwareProfile.verifiedDeepSeekV41AbliteratedMLXQuants) { quant in
                let fits = hardware.memoryGiB >= quant.minRAMGiB
                let isTopPick = topPickID == quant.id
                HStack(alignment: .top, spacing: 8) {
                    Image(systemName: fits ? "checkmark.circle.fill" : "exclamationmark.circle")
                        .foregroundStyle(fits ? .green : .secondary)
                        .padding(.top, 2)
                        .accessibilityLabel(fits ? "Fits" : "Too large")
                    VStack(alignment: .leading, spacing: 2) {
                        HStack(spacing: 6) {
                            Text(quant.title).fontWeight(isTopPick ? .semibold : .regular)
                            if fits && isTopPick { CalmStatusLabel("Best fit", .ready) }
                            else if !fits { CalmStatusLabel("Needs \(quant.minRAMGiB) GB", .off) }
                        }
                        Text("\(quant.engine) · \(String(format: "%.1f", quant.sizeGB)) GB · \(quant.highlight)")
                            .font(.caption).foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    Spacer(minLength: 6)
                    SymbolButton("Open on Hugging Face", symbol: "arrow.up.right.square") {
                        confirmExternalURL = quant.url
                    }
                    .overhanging()
                    .help("Open \(quant.repo) on Hugging Face")
                }
                .opacity(fits ? 1.0 : 0.78)
            }
        } header: {
            Text("DeepSeek V4.1 Flash 1214 Abliterated (MLX)")
        } footer: {
            HStack(spacing: 4) {
                Text(
                    "Opt-in abliterated 763B MLX for 256 GB+ Macs (MIT · gated Hugging Face access). "
                        + "Serve via the mlx-vlm deepseek_v41 fork and select under Local Servers."
                )
                InfoButton(
                    "About DeepSeek V4.1 Flash 1214 Abliterated MLX",
                    note: "OrcaRouter's MIT-licensed abliterated MLX release of DeepSeek V4.1 Flash (763.2B MoE). "
                        + "4-bit (458.7 GB) and 3-bit (364.3 GB) use OrcaSAQ mixed-precision for 512 GB Macs; "
                        + "2-bit (212.2 GB) is a format-floor fit for 256 GB Macs with DSpark blocks dropped. "
                        + "Requires accepting Hugging Face access and running "
                        + "Lazarus-931/mlx-vlm@wip/deepseek-v41-support; refusal guardrails are reduced."
                )
            }
        }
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
                            if fits && isTopPick { CalmStatusLabel("Best fit", .ready) } else if !fits { CalmStatusLabel("Needs \(quant.minRAMGiB) GB", .off) }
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
                    VStack(alignment: .leading, spacing: 2) {
                        Text(verbatim: ext.displayName).fontWeight(.medium).lineLimit(2).truncationMode(.middle).tip(ext.modelID)
                        Text(verbatim: ext.serverName).font(.caption).foregroundStyle(.secondary)
                    }
                    Spacer(); CalmStatusLabel("Not running", .attention).fixedSize()
                }.tip(ext.baseURL.absoluteString)
            }
            if scanningServers && discovered.isEmpty {
                HStack(spacing: 8) { CalmStatusLabel("Scanning", .working); Text("Looking for server apps on this Mac…").font(.callout).foregroundStyle(.secondary) }.frame(minHeight: 26, alignment: .leading)
            } else if discovered.isEmpty {
                HStack(spacing: 4) {
                    Text("No server apps running on this Mac.").font(.callout).foregroundStyle(.secondary)
                    InfoButton("Servers Checked", note: "Splash on port 8000, TensorFold on 8080, mlx-serve on 11234, LM Studio on 1234, Ollama on 11434, oMLX, mlx-exl3, and Darkbloom Local.")
                }.frame(minHeight: 26, alignment: .leading)
            } else {
                ForEach(discovered) { model in
                    let selected = externalSelection?.baseURL == model.baseURL && externalSelection?.modelID == model.modelID
                    let caps = LocalModelCatalog.externalCapabilities(
                        server: model.server,
                        modelID: model.modelID,
                        discoveredSupportsVideo: model.supportsVideo
                    )
                    let serverTitle = model.serverVersion.map { "\(model.server.rawValue) \($0)" } ?? model.server.rawValue
                    Button { settings.selectExternalLocal(model) } label: {
                        HStack(alignment: .top, spacing: 8) {
                            Image(systemName: selected ? "largecircle.fill.circle" : "circle")
                                .foregroundStyle(selected ? AnyShapeStyle(.tint) : AnyShapeStyle(.secondary))
                                .padding(.top, 2).accessibilityHidden(true)
                            VStack(alignment: .leading, spacing: 3) {
                                Text(verbatim: model.displayName)
                                    .fontWeight(selected ? .semibold : .regular)
                                    .lineLimit(2).truncationMode(.middle).tip(model.modelID)
                                TMFlowLayout(spacing: 5) {
                                    Text(verbatim: serverTitle).font(.caption).foregroundStyle(.secondary).fixedSize()
                                    if let health = model.healthStatus?.lowercased(), health.contains("warm") || health.contains("load") {
                                        CalmStatusLabel(health.contains("load") ? "Loading…" : "Warming…", .attention).fixedSize()
                                    }
                                    // Always render security/trust/caveat badges first and never hide behind overflow.
                                    ForEach(model.caveatBadges, id: \.self) { caveat in
                                        let isWarning = caveat.localizedCaseInsensitiveContains("upgrade")
                                            || caveat.localizedCaseInsensitiveContains("unverified")
                                            || caveat.localizedCaseInsensitiveContains("greedy")
                                            || caveat.localizedCaseInsensitiveContains("disk")
                                            || caveat.localizedCaseInsensitiveContains("lossy")
                                        Text(verbatim: caveat)
                                            .font(.caption2.weight(.medium))
                                            .foregroundStyle(isWarning ? Color.orange : .secondary)
                                            .padding(.horizontal, 5).padding(.vertical, 1)
                                            .background((isWarning ? Color.orange : Color.primary).opacity(0.10), in: Capsule())
                                            .fixedSize()
                                    }
                                    ForEach(caps.badges, id: \.self) { pill in
                                        Text(verbatim: pill).font(.caption2.weight(.medium)).foregroundStyle(pill == "Photos" ? Color.accentColor : .secondary)
                                            .padding(.horizontal, 5).padding(.vertical, 1).background((pill == "Photos" ? Color.accentColor : Color.primary).opacity(0.08), in: Capsule()).fixedSize()
                                    }
                                }
                            }
                            Spacer(minLength: 4)
                            if selected { Image(systemName: "checkmark").font(.callout.weight(.semibold)).foregroundStyle(.tint).accessibilityLabel("Selected") }
                        }.contentShape(.rect)
                    }
                    .buttonStyle(.plain).accessibilityAddTraits(selected ? .isSelected : []).tip(model.baseURL.absoluteString)
                }
            }
            VStack(alignment: .leading, spacing: 6) {
                HStack(spacing: 6) {
                    TextField(
                        "Custom loopback server",
                        text: $customEndpointDraft,
                        prompt: Text("Add loopback server (e.g. 127.0.0.1:8000 for muse-inference / oMLX)")
                    )
                        .labelsHidden().textFieldStyle(.roundedBorder).controlSize(.small)
                        .onSubmit { addCustomLoopbackEndpoint() }
                    Button("Add") { addCustomLoopbackEndpoint() }
                        .controlSize(.small).fixedSize()
                        .disabled(customEndpointDraft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || settings.customLocalServerEndpoints.count >= 8)
                }
                if let customEndpointError {
                    Text(verbatim: customEndpointError).font(.caption2).foregroundStyle(.red).fixedSize(horizontal: false, vertical: true)
                }
                if !settings.customLocalServerEndpoints.isEmpty {
                    TMFlowLayout(spacing: 5) {
                        ForEach(settings.customLocalServerEndpoints, id: \.self) { endpoint in
                            HStack(spacing: 4) {
                                Text(verbatim: endpoint).font(.caption2.monospaced()).foregroundStyle(.secondary)
                                Button {
                                    settings.removeCustomLocalServerEndpoint(endpoint)
                                    scanLocalServers()
                                } label: {
                                    Image(systemName: "xmark.circle.fill").font(.caption2)
                                }
                                .buttonStyle(.plain).foregroundStyle(.secondary)
                                .accessibilityLabel("Remove \(endpoint)")
                            }
                            .padding(.horizontal, 6).padding(.vertical, 2)
                            .background(Color.primary.opacity(0.06), in: Capsule()).fixedSize()
                        }
                    }
                }
            }.padding(.top, 2)
        } header: {
            HStack(spacing: 6) {
                Text("Local Servers"); Spacer()
                if scanningServers { ProgressView().controlSize(.mini) }
                else if let lastScannedAt { Text("Checked \(lastScannedAt.formatted(date: .omitted, time: .standard))").font(.caption2.monospacedDigit()).foregroundStyle(.secondary) }
                if externalSelection != nil { Button("Use Built-in") { settings.selectExternalLocal(nil) }.buttonStyle(.borderless).font(.caption).fixedSize() }
                Button { scanLocalServers() } label: { Label("Refresh", systemImage: "arrow.clockwise") }
                    .buttonStyle(.borderless).accessibilityLabel("Refresh local server models").disabled(scanningServers).tip("Look for server apps running on this Mac.")
            }
        } footer: { Text("Choose a server app's model for Local chats. Cloak can't check how that app handles your data.") }
    }

    private func testingSection(hardware: MacHardwareProfile, chipTier: LocalChipTier) -> some View {
        let catalogExtras = LocalModelCatalog.records.filter {
            $0.builtInModelName == nil
                && $0.catalogCategory != .scientific
                && $0.catalogCategory != .uncensoredAbliterated
                && !$0.isExternalDecisionRuntime
        }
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
                                if !fits { CalmStatusLabel("Needs \(rec.minMacRAMGiB) GB", .off) }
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
            VStack(alignment: .leading, spacing: 6) {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Custom model overrides (`models.user.toml`)").font(.callout).fixedSize(horizontal: false, vertical: true)
                    Text("Configure custom local GGUFs, draft models, KV quant, or MoE ratios.").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                }
                TMFlowLayout(spacing: 6) {
                    Button("Reload") { loadUserOverrides() }.controlSize(.small).fixedSize()
                    Button("Edit models.user.toml") { openUserOverridesFile() }.controlSize(.small).fixedSize()
                }
            }
            if let rep = overridesReport, !rep.overrides.isEmpty {
                Text(verbatim: "Loaded \(rep.overrides.count) custom override\(rep.overrides.count == 1 ? "" : "s"): \(rep.overrides.map(\.id).joined(separator: ", "))")
                    .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
            if let diags = overridesReport?.diagnostics, !diags.isEmpty {
                ForEach(Array(diags.prefix(6).enumerated()), id: \.offset) { _, d in
                    Label {
                        Text(verbatim: "Line \(d.line) (\(d.key)): \(d.message)")
                    } icon: {
                        Image(systemName: d.severity == "error" ? "exclamationmark.triangle.fill" : "info.circle")
                    }
                        .font(.caption).foregroundStyle(d.severity == "error" ? .orange : .secondary).fixedSize(horizontal: false, vertical: true)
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
        let offline = settings.effectiveSecurityProfile == .localOnly
        let sizeText = CloakByteFormat.string(pack.archiveSize)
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
                            if offline && !state.isBusy { Text(settings.offlineSessionEnforced ? "Strict Offline Session blocks engine downloads." : "Local only blocks engine downloads.").font(.caption) }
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
                RuntimePackStateDetail(state: state, subject: "vMLX")
            }.padding(.vertical, 2)
        } header: { Text("Apple Silicon MLX Engine") }
    }

    private func mlxServeRuntimeBanner(pack: Manifest.RuntimePack, state: RuntimePackManager.PackState) -> some View {
        let offline = settings.effectiveSecurityProfile == .localOnly
        let sizeText = CloakByteFormat.string(pack.archiveSize)
        let isStale: Bool = if case .stalePin = state { true } else { false }
        let engineBinding = Binding<ManagedMlxEnginePreference>(
            get: { settings.preferredMlxEngine },
            set: { next in
                guard settings.preferredMlxEngine != next else { return }
                settings.preferredMlxEngine = next
                Launch.supervisor.unloadLocalModels()
            }
        )
        return Section {
            VStack(alignment: .leading, spacing: 8) {
                HStack(alignment: .center, spacing: 10) {
                    VStack(alignment: .leading, spacing: 2) {
                        if state.isReady {
                            Label("Managed mlx-serve runtime verified (macOS 26.2+)", systemImage: "checkmark.seal.fill")
                                .font(.callout.weight(.medium)).foregroundStyle(.green)
                            Text("SHA-256 verified against this build’s notarized manifest (Seatbelt-confined, RAM-only).")
                                .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        } else {
                            Label(isStale ? "Managed mlx-serve update required" : "Optional managed mlx-serve runtime", systemImage: state.isBusy ? "arrow.down.circle" : "cpu")
                                .font(.callout.weight(.medium)).foregroundStyle(state.isBusy ? Color.primary : .orange)
                            Text("Optional Apple Silicon macOS 26.2+ engine (\(sizeText)). Default stays vmlx-worker until selected.")
                                .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                            if offline && !state.isBusy {
                                Text(settings.offlineSessionEnforced ? "Strict Offline Session blocks engine downloads." : "Local only blocks engine downloads.")
                                    .font(.caption)
                            }
                        }
                        DownloadSourceLink(url: pack.archiveURL)
                    }
                    Spacer(minLength: 8)
                    if state.isBusy {
                        Button("Cancel") { Launch.supervisor.runtimePacks.cancel(.mlxServe) }.controlSize(.small)
                    } else if !state.isReady {
                        let action = if case .failed = state { "Retry" } else { isStale ? "Update" : "Install" }
                        Button("\(action) \(sizeText)") {
                            Launch.supervisor.runtimePacks.startDownload(.mlxServe)
                        }.buttonStyle(.cloakProminent).controlSize(.small).disabled(offline)
                    }
                }
                if state.isReady || settings.preferredMlxEngine == .managedMlxServe {
                    Divider().opacity(0.45)
                    Picker("MLX engine", selection: engineBinding) {
                        ForEach(ManagedMlxEnginePreference.allCases) { option in
                            Text(option.title).tag(option)
                        }
                    }
                    .pickerStyle(.menu)
                    .accessibilityLabel("Preferred Apple Silicon MLX engine")
                    if settings.preferredMlxEngine == .managedMlxServe {
                        Text("Opt-in Seatbelt-confined engine · RAM-only (no SSD cache) · strict model ID verification · Unfiltered LoRA requires vmlx-worker.")
                            .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    }
                }
                RuntimePackStateDetail(state: state, subject: "mlx-serve")
            }.padding(.vertical, 2)
        } header: { Text("Managed mlx-serve (Optional · macOS 26.2+)") }
    }

    private func chatRequirement(for download: ModelDownload, selected: Bool) -> String? {
        if !download.fits || download.state != .installed { return nil }
        if case .mismatch = download.verification { return nil }
        let activeLora = settings.unfilteredLocal ? download.model.unfilteredLora : nil
        if download.model.engine == .vmlx {
            if settings.preferredMlxEngine == .managedMlxServe {
                if let reason = Launch.supervisor.managedMlxServeBlockReason(for: download.model, lora: activeLora) {
                    return reason
                }
            } else if Launch.supervisor.manifest.pack(.vmlx) != nil,
                      !Launch.supervisor.runtimePacks.state(for: .vmlx).isReady {
                return "Finish installing the Apple Silicon MLX engine to chat."
            }
        }
        if let adapter = activeLora,
           adapterDownloads[adapter.name]?.state != .installed {
            let instruction = "In Behavior, install the adapter or turn off Unfiltered."
            return selected ? instruction : "Select this model first. " + instruction
        }
        return nil
    }

    @ViewBuilder
    private func downloadModeBar(for anchor: DownloadSectionAnchor) -> some View {
        if let blocked = blockedDownload, blocked.anchor == anchor {
            InlineDownloadModeBar(
                settings: settings,
                targetLabel: blocked.label,
                onContinue: {
                    let resume = blocked.resume
                    blockedDownload = nil
                    resume()
                },
                onDismiss: { blockedDownload = nil }
            )
        }
    }

    private func guardDownload(label: String, anchor: DownloadSectionAnchor, action: @escaping () -> Void) {
        if DownloadModeBlockReason.evaluate(
            profile: settings.securityProfile,
            offlineSessionEnforced: settings.offlineSessionEnforced
        ) != nil {
            let show = { blockedDownload = BlockedDownload(anchor: anchor, label: label, resume: action) }
            if reduceMotion { show() } else { withAnimation(Motion.settle, show) }
            return
        }
        blockedDownload = nil
        action()
    }

    private func modelRow(_ download: ModelDownload, anchor: DownloadSectionAnchor, chosenBuiltIn: String?, externalSelection: AppSettings.ExternalLocalSelection?, best: String?, pinned: Bool, isNew: Bool) -> some View {
        let selected = externalSelection == nil && download.model.name == chosenBuiltIn
        let selectModel = { self.selectModel(download.model.name) }
        return ModelRow(download: download, chosen: selected, best: download.model.name == best,
                        pinned: pinned, onTogglePin: { settings.togglePinnedLocalModel(download.model.name) },
                        ggufBadges: ggufBadges[download.model.name] ?? [], updateInfo: updatesByModel[download.model.name],
                        isNew: isNew, chatRequirement: chatRequirement(for: download, selected: selected), onOpenChat: {
            selectModel()
            AppDelegate.current?.openNewChat(mode: .llama)
        }, onStartDownload: {
            guardDownload(label: download.model.label, anchor: anchor) { download.start() }
        }, onStartRepair: {
            guardDownload(label: download.model.label, anchor: anchor) { download.repair() }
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
    private func hardwareMatrixContext() -> (ramGiB: UInt32, tier: UInt8, diskGiB: UInt32?, dir: String) {
        let hw = MacHardwareProfile.current
        let tier: UInt8 = switch hw.tier { case .base: 0; case .pro: 1; case .max: 2; case .ultra: 3 }
        let diskGiB = freeDiskBytes.map { UInt32(min($0 / 1_000_000_000, UInt64(UInt32.max))) }
        return (UInt32(hw.memoryGiB), tier, diskGiB, Launch.layout.support.path)
    }
    private func refreshAvailableList() {
        guard !refreshingList else { return }
        refresh(); loadUserOverrides()
        let ctx = hardwareMatrixContext(), profile = settings.securityProfile.rawValue, offline = settings.offlineSessionEnforced, started = ContinuousClock.now
        let known = Array(baselineMatrixModelIDs.union(downloads.map(\.model.name)).union(extraMatrixModels.map(\.model.id)))
        let builtInNames = Set(downloads.map(\.model.name))
        let reduce = reduceMotion
        refreshingList = true
        refreshListTask?.cancel()
        refreshListTask = Task.detached(priority: .utility) {
            let res = try? CloakFFI.refreshModelMatrix(dataDir: ctx.dir, profile: profile, offlineSession: offline, platform: "macos", ramGiB: ctx.ramGiB, backend: "metal", chipTier: ctx.tier, freeDiskGiB: ctx.diskGiB, knownModelIds: known)
            let elapsed = started.duration(to: .now)
            if elapsed < .milliseconds(450) { try? await Task.sleep(for: .milliseconds(450) - elapsed) }
            await MainActor.run {
                refreshingList = false
                refreshListTask = nil
                guard !Task.isCancelled,
                      settings.securityProfile.rawValue == profile,
                      settings.offlineSessionEnforced == offline else { return }
                if let res {
                    matrixResolution = res.resolution
                    baselineMatrixModelIDs.formUnion(res.resolution.allowedModels.map(\.model.id))
                    let addedSet = Set(res.addedModelIds)
                    let newBuiltIn = res.addedModelIds.filter { builtInNames.contains($0) && !newlyAddedModelIDs.contains($0) }
                    let existingExtra = Set(extraMatrixModels.map(\.model.id))
                    let newExtra = res.resolution.allowedModels.filter { addedSet.contains($0.model.id) && !builtInNames.contains($0.model.id) && ($0.model.builtInModelName.map { !builtInNames.contains($0) } ?? true) && !existingExtra.contains($0.model.id) }
                    let totalNew = newBuiltIn.count + newExtra.count
                    let apply = {
                        if !newBuiltIn.isEmpty { newlyAddedModelIDs.insert(contentsOf: newBuiltIn, at: 0) }
                        if !newExtra.isEmpty { extraMatrixModels.insert(contentsOf: newExtra, at: 0) }
                        listRefreshState = switch res.status {
                        case "offline": .notice("Offline · Using local list")
                        case "updated": totalNew > 0 ? .added(totalNew) : .notice("List updated")
                        case "upToDate": .upToDate
                        default: .notice("Refresh unavailable · Using local list")
                        }
                    }
                    if reduce { apply() } else { withAnimation(.spring(response: 0.38, dampingFraction: 0.84), apply) }
                } else { listRefreshState = .notice("Refresh unavailable · Using local list") }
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
        let ctx = hardwareMatrixContext()
        refreshMatrixTask?.cancel()
        refreshMatrixTask = Task.detached(priority: .utility) {
            let res = try? CloakFFI.resolveModelMatrix(dataDir: ctx.dir, platform: "macos", ramGiB: ctx.ramGiB, backend: "metal", chipTier: ctx.tier, freeDiskGiB: ctx.diskGiB)
            await MainActor.run {
                guard !Task.isCancelled else { return }
                matrixResolution = res
                if let res { baselineMatrixModelIDs.formUnion(res.allowedModels.map(\.model.id)) }
            }
        }
    }
    private static func statusPill(_ status: TestedModelRecord.QualificationStatus) -> CalmStatusLabel {
        let tone: Tone = switch status { case .verifiedDefault, .verifiedAlternative: .ready; case .evaluationCandidate: .off; case .experimentalEngine: .attention }
        return CalmStatusLabel(status.badge, tone)
    }
    private func addCustomLoopbackEndpoint() {
        let raw = customEndpointDraft.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !raw.isEmpty else { return }
        if settings.addCustomLocalServerEndpoint(raw) {
            customEndpointDraft = ""
            customEndpointError = nil
            scanLocalServers()
        } else {
            customEndpointError = "Only numeric local http://127.0.0.1:<port> or http://[::1]:<port> servers are allowed (up to 8)."
        }
    }
    private func scanLocalServers() {
        guard !scanningServers else { return }
        let custom = settings.customLocalServerEndpoints
        scanningServers = true
        scanServersTask?.cancel()
        scanServersTask = Task {
            let found = await LocalServerDiscovery.discover(customEndpoints: custom)
            guard !Task.isCancelled else { return }
            discovered = found
            lastScannedAt = .now
            scanningServers = false
            scanServersTask = nil
        }
    }
}

private struct UnfilteredAdapterSection: View {
    @Bindable var settings: AppSettings; let adapter: Manifest.Model.Adapter; let download: ModelDownload
    @State private var showModeBar = false

    private func startAdapterDownload() {
        guard settings.effectiveSecurityProfile.allowsDirectModelDownloads else {
            showModeBar = true
            return
        }
        showModeBar = false
        download.start()
    }

    var body: some View {
        let size = DownloadSection.text(download.total)
        let repoURL = adapter.repositoryURL ?? URL(string: "https://huggingface.co/AtomicChat/Inkling-2-Mini-Uncensored-GGUF")!
        Section {
            Toggle("Unfiltered", isOn: Binding(get: { settings.unfilteredLocal }, set: { on in
                settings.unfilteredLocal = on
                if on, download.state != .installed, !download.isUnderWay { startAdapterDownload() }
                if !on { showModeBar = false }
            }))
            if showModeBar && download.state != .installed && !download.isUnderWay {
                InlineDownloadModeBar(
                    settings: settings,
                    targetLabel: download.model.label,
                    onContinue: {
                        showModeBar = false
                        download.start()
                    },
                    onDismiss: { showModeBar = false }
                )
            }
            if settings.unfilteredLocal && download.state != .installed {
                VStack(alignment: .leading, spacing: 6) {
                    HStack(spacing: 8) {
                        if download.isUnderWay {
                            ModelProgress(download: download, showStatus: true).controlSize(.small)
                            Spacer(); Button("Pause") { download.pause() }.controlSize(.small)
                        } else {
                            Text(DownloadSection.note(download) ?? "Adapter download required (\(size)).").font(.callout).foregroundStyle(.secondary)
                            Spacer(); Button(download.done > 0 ? "Continue" : "Download") { startAdapterDownload() }.controlSize(.small).disabled(download.blocked != nil)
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
                    Text(verbatim: m.displayName).lineLimit(2).truncationMode(.middle)
                    Text("NEW").font(.system(size: 9, weight: .bold)).foregroundStyle(.white)
                        .padding(.horizontal, 5).padding(.vertical, 1.5).background(Color.accentColor, in: Capsule()).fixedSize()
                    InfoButton(m.displayName, note: "\(m.runtime) · \(m.license) · rev \(m.revision.prefix(8))\n\n\(m.summary)")
                }
                Text(verbatim: "\(entry.fitNote) · \(m.contextTokens / 1000)K ctx").font(.caption).foregroundStyle(.secondary).monospacedDigit()
            }
        }
        .padding(.horizontal, 8).padding(.vertical, 5)
        .background(Color.accentColor.opacity(0.05), in: RoundedRectangle(cornerRadius: 8))
        .overlay(RoundedRectangle(cornerRadius: 8).stroke(Color.accentColor.opacity(0.65), lineWidth: 1))
    }
}
