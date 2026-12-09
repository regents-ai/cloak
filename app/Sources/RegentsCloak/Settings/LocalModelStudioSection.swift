import AppKit
import CloakChat
import CloakControl
import CloakFFI
import CloakSupervisor
import SwiftUI
import UniformTypeIdentifiers

/// Milestone 1A Local Model Studio: offline local GGUF import, bounded Hugging Face repo inspection & search,
/// side-by-side version pinning, honest resource ranges, and per-check loopback smoke tests.
struct LocalModelStudioSection: View {
    @Bindable var settings: AppSettings
    let discovered: [DiscoveredLocalModel]
    let freeDiskBytes: UInt64?

    @State private var studioFormat: StudioFormat = .gguf
    @State private var repoInput = ""
    @State private var searchQuery = ""
    @State private var inspection: HfRepoInspectionDTO?
    @State private var mlxInspection: HfMlxInspectionDTO?
    @State private var selectedCandidateID: String?
    @State private var searchResults: HfSearchResponseDTO?
    @State private var pinnedStore: PinnedArtifactStoreDTO?
    @State private var busyAction: String?
    @State private var errorText: String?
    @State private var statusText: String?
    @State private var downloadTaskID: String?
    @State private var downloadProgress: ModelDownloadTaskSnapshotDTO?
    @State private var smokeRunningID: String?
    @State private var readinessReport: OfflineReadinessReportDTO?
    @State private var isolationPosture: PlatformIsolationPostureDTO?
    @State private var showCompare = false
    @State private var comparePrompt = "Summarize the key difference between deterministic verification and probabilistic testing in 3 bullet points."
    @State private var compareReport: ProfileComparisonReportDTO?
    @State private var showImportRecipe = false
    @State private var recipeDraft = ""
    @State private var showingDataRecipe = false
    @State private var showingPowerTools = false
    @State private var paretoRanks: [QuantParetoRankDTO] = []
    @State private var showLoraPlan = false

    private enum StudioFormat: String, CaseIterable, Identifiable {
        case gguf = "GGUF"
        case mlx = "Apple Silicon MLX"
        var id: Self { self }
    }

    private var onlineAllowed: Bool {
        !settings.offlineSessionEnforced && settings.securityProfile != .anonCloud
    }

    private var hardwareRamBytes: UInt64 {
        UInt64(max(MacHardwareProfile.current.memoryGiB, 1)) * 1_073_741_824
    }

    private var dataDirPath: String { Launch.layout.support.path }
    private var modelsDirPath: String { Launch.layout.support.appending(path: "models").path }

    var body: some View {
        Section {
            Toggle("Strict Offline Session", isOn: $settings.offlineSessionEnforced)
                .tip("Blocks Hugging Face lookups and downloads while keeping installed models, cached metadata, and local import usable.")

            HStack(spacing: 8) {
                Picker("Format", selection: $studioFormat) {
                    ForEach(StudioFormat.allCases) { Text($0.rawValue).tag($0) }
                }.pickerStyle(.segmented).labelsHidden().fixedSize()
                Button { studioFormat == .gguf ? pickAndInspectLocalGGUF() : pickAndInspectLocalMLX() } label: {
                    Label(studioFormat == .gguf ? "Import GGUF…" : "Import MLX…", systemImage: studioFormat == .gguf ? "doc.badge.plus" : "folder.badge.plus")
                }.controlSize(.small).disabled(busyAction != nil)
                    .tip("Import and verify a local model offline without copying weights.")
                Button("Recipe…") { showImportRecipe.toggle() }.controlSize(.small)
                    .tip("Import a portable model recipe JSON from another Cloak device.")
                Button { showingDataRecipe = true } label: { Label("Datasets…", systemImage: "cylinder.split.1x2") }.controlSize(.small)
                    .tip("Build Privacy-Shield-scrubbed ChatML, ShareGPT, DPO, or GRPO training JSONL from local chats, files, agent sessions, and playbooks.")
                Button { showingPowerTools = true } label: { Label("Power Tools…", systemImage: "wand.and.stars") }.controlSize(.small)
                    .tip("Zero-copy Adopt local weights, Apple Silicon MLX LoRA Train, Draft Speed A/B, and Scheduled Local Routines (also drivable via MCP).")
                Spacer()
                Button("Readiness") { runOfflineReadinessCheck() }.controlSize(.small)
                    .tip("Verify offline readiness across installed model, engine, Library folders, and datasets.")
            }

            if showImportRecipe {
                VStack(alignment: .leading, spacing: 6) {
                    Text("Import Portable Model Recipe (zero weights, zero prompts — from another Cloak Mac/PC)").font(.caption.weight(.semibold))
                    TextEditor(text: $recipeDraft).font(.system(size: 11, design: .monospaced)).frame(height: 64)
                        .overlay(RoundedRectangle(cornerRadius: 6).stroke(Color.primary.opacity(0.15)))
                    HStack {
                        Button("Import Side-by-Side") { importRecipeJSON() }.controlSize(.small).disabled(recipeDraft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                        Button("Cancel") { showImportRecipe = false; recipeDraft = "" }.controlSize(.small)
                    }
                }.padding(8).background(Color.primary.opacity(0.03), in: RoundedRectangle(cornerRadius: 8))
            }

            VStack(alignment: .leading, spacing: 6) {
                HStack(spacing: 6) {
                    TextField(studioFormat == .gguf ? "Inspect HF GGUF repo (e.g. Qwen/Qwen3-8B-GGUF)" : "Inspect HF MLX repo (e.g. mlx-community/Qwen3-8B-4bit)", text: $repoInput)
                        .textFieldStyle(.roundedBorder)
                        .disabled(!onlineAllowed || busyAction != nil)
                        .onSubmit { studioFormat == .gguf ? inspectHFRepo() : inspectHFMLXRepo() }
                    Button(busyAction == "inspect" ? "Inspecting…" : "Inspect") { studioFormat == .gguf ? inspectHFRepo() : inspectHFMLXRepo() }
                        .controlSize(.small)
                        .disabled(!onlineAllowed || busyAction != nil || repoInput.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }
                HStack(spacing: 6) {
                    TextField(studioFormat == .gguf ? "Search supported GGUF repos on Hugging Face" : "Search Apple Silicon MLX repos on Hugging Face", text: $searchQuery)
                        .textFieldStyle(.roundedBorder)
                        .disabled(!onlineAllowed || busyAction != nil)
                        .onSubmit { searchHF() }
                    Button(busyAction == "search" ? "Searching…" : "Search") { searchHF() }
                        .controlSize(.small)
                        .disabled(!onlineAllowed || busyAction != nil || searchQuery.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }
                if settings.offlineSessionEnforced {
                    Label("Offline Session is enabled. Turn it off above to inspect or search Hugging Face; local GGUF import remains available.", systemImage: "airplane.circle")
                        .font(.caption).foregroundStyle(.secondary)
                } else if settings.securityProfile == .anonCloud {
                    Label("Direct Hugging Face lookups are paused under zkAPI only. Switch to Local Mac only or Cloud allowed, or import a local GGUF.", systemImage: "hand.raised")
                        .font(.caption).foregroundStyle(.secondary)
                } else {
                    Text("Direct HTTPS lookup to huggingface.co. Chat prompts are never sent.")
                        .font(.caption2).foregroundStyle(.secondary)
                }
            }

            if let errorText {
                Label(errorText, systemImage: "exclamationmark.triangle.fill")
                    .font(.caption).foregroundStyle(.red).fixedSize(horizontal: false, vertical: true)
            }
            if let statusText {
                Text(statusText).font(.caption).foregroundStyle(.secondary)
            }

            if let searchResults, !searchResults.hits.isEmpty {
                VStack(alignment: .leading, spacing: 6) {
                    Text("Hugging Face \(studioFormat.rawValue) Results (\(searchResults.hits.count))").font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                    ForEach(searchResults.hits.prefix(6)) { hit in
                        HStack(spacing: 8) {
                            VStack(alignment: .leading, spacing: 1) {
                                HStack(spacing: 5) {
                                    Text(hit.repoId).font(.callout.weight(.medium)).lineLimit(1)
                                    if hit.gated { StatusPill("Gated", .attention) }
                                }
                                Text("\(hit.downloads.formatted()) downloads · \(hit.likes.formatted()) likes").font(.caption2).foregroundStyle(.secondary).monospacedDigit()
                            }
                            Spacer()
                            Button("Inspect") { repoInput = hit.repoId; studioFormat == .gguf ? inspectHFRepo() : inspectHFMLXRepo() }
                                .controlSize(.small).disabled(!onlineAllowed || busyAction != nil)
                        }
                    }
                }.padding(.vertical, 2)
            }

            if let insp = inspection { inspectionCard(insp) }
            if let mlx = mlxInspection { mlxInspectionCard(mlx) }
            if let ready = readinessReport { readinessCard(ready) }

            if let snap = downloadProgress, downloadTaskID != nil {
                VStack(alignment: .leading, spacing: 4) {
                    HStack {
                        Text("Installing pinned GGUF (\(snap.status))…").font(.caption.weight(.semibold))
                        Spacer()
                        Button("Cancel") { cancelActiveDownload() }.controlSize(.mini)
                    }
                    if let p = snap.progress, p.overallTotalBytes > 0 {
                        ProgressView(value: Double(p.overallBytesDownloaded), total: Double(p.overallTotalBytes))
                        Text("\(formatBytes(p.overallBytesDownloaded)) of \(formatBytes(p.overallTotalBytes)) · \(p.filePath)")
                            .font(.caption2).foregroundStyle(.secondary).monospacedDigit()
                    }
                }
            }

            if let store = pinnedStore, !store.artifacts.isEmpty {
                VStack(alignment: .leading, spacing: 8) {
                    HStack {
                        Text("Pinned Configurations (\(store.artifacts.count))").font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                        Spacer()
                        Text("Synced to Connected Apps, Taskmarket & paired Regents Mobile").font(.caption2).foregroundStyle(.tertiary)
                    }
                    ForEach(store.artifacts) { art in
                        pinnedArtifactRow(art, store: store)
                    }
                }.padding(.top, 4)

                DisclosureGroup("Compare Baseline vs. Candidate (Side-by-Side)", isExpanded: $showCompare) {
                    VStack(alignment: .leading, spacing: 6) {
                        TextField("Comparison prompt", text: $comparePrompt).textFieldStyle(.roundedBorder)
                        HStack {
                            Button(busyAction == "compare" ? "Comparing…" : "Run Comparison on Loopback") { runComparison() }
                                .controlSize(.small).disabled(busyAction != nil || discovered.isEmpty)
                            Text("Local API fees: $0 · Baseline stays untouched").font(.caption2).foregroundStyle(.secondary)
                        }
                        if let cmp = compareReport {
                            VStack(alignment: .leading, spacing: 4) {
                                HStack(alignment: .top, spacing: 8) {
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text("\(cmp.baseline.label) (\(cmp.baseline.latencyMs) ms)").font(.caption.weight(.semibold))
                                        Text(cmp.baseline.reply.isEmpty ? (cmp.baseline.error ?? cmp.baseline.outcome) : cmp.baseline.reply).font(.caption2).lineLimit(5)
                                    }.frame(maxWidth: .infinity, alignment: .leading)
                                    Divider()
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text("\(cmp.candidate.label) (\(cmp.candidate.latencyMs) ms)").font(.caption.weight(.semibold))
                                        Text(cmp.candidate.reply.isEmpty ? (cmp.candidate.error ?? cmp.candidate.outcome) : cmp.candidate.reply).font(.caption2).lineLimit(5)
                                    }.frame(maxWidth: .infinity, alignment: .leading)
                                }
                                Text(cmp.costNote).font(.caption2).foregroundStyle(.secondary)
                                if let ref = cmp.referenceRateNote { Text(ref).font(.caption2).foregroundStyle(.tertiary) }
                            }.padding(6).background(Color.primary.opacity(0.03), in: RoundedRectangle(cornerRadius: 6))
                        }
                    }.padding(.top, 4)
                }.font(.caption.weight(.semibold))
            }
            if let posture = isolationPosture {
                Text("Workspace isolation: \(posture.mechanism)").font(.caption2).foregroundStyle(.tertiary)
            }
        } header: {
            Text("Import & Pin Local Models (GGUF & MLX)")
        } footer: {
            Text("Pinning installs each revision side-by-side without replacing your working configuration. Verified pins automatically export accurate limits to Connected Apps, Taskmarket, and paired Regents Mobile over E2EE LAN/Tailscale.")
        }
        .onAppear { loadPinnedStore(); isolationPosture = try? CloakFFI.platformIsolationPosture() }
        .sheet(isPresented: $showingDataRecipe) {
            LocalDataRecipeSheet(settings: settings, initialConversations: [], onClose: { showingDataRecipe = false })
        }
        .sheet(isPresented: $showingPowerTools) {
            LocalPowerToolsSheet(settings: settings, discovered: discovered, freeDiskBytes: freeDiskBytes, onAdopted: { loadPinnedStore() }, onClose: { showingPowerTools = false })
        }
    }

    @ViewBuilder
    private func inspectionCard(_ insp: HfRepoInspectionDTO) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 6) {
                Text(insp.repoId).font(.callout.weight(.semibold))
                verdictPill(insp.compatibility)
                if !insp.commitSha.isEmpty {
                    Text("commit \(insp.commitSha.prefix(10))").font(.caption2.monospaced()).foregroundStyle(.secondary)
                }
                Spacer()
                if let url = URL(string: insp.browserUrl) {
                    Link("Open HF", destination: url).font(.caption)
                }
            }
            if let notice = insp.gatedNotice {
                Text(notice).font(.caption).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
            }
            if let reason = insp.compatibility.reason {
                Text(reason).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
            if insp.candidates.count > 1 {
                let rankMap = Dictionary(uniqueKeysWithValues: paretoRanks.map { ($0.candidateId, $0) })
                let bestRank = paretoRanks.first(where: \.recommended)
                let currentID = selectedCandidateID ?? insp.selectedCandidateId ?? insp.candidates[0].id
                if let best = bestRank {
                    HStack(spacing: 6) {
                        StatusPill(best.badge, .ready)
                        Text(best.rationale).font(.caption2).foregroundStyle(.secondary).lineLimit(2)
                        Spacer()
                        if best.candidateId != currentID {
                            Button("Pick \(best.quantLabel)") { selectedCandidateID = best.candidateId; inspectHFRepo(preferredFile: best.candidateId) }
                                .controlSize(.mini).buttonStyle(.bordered)
                        }
                    }
                }
                Picker("GGUF variant", selection: Binding(
                    get: { currentID },
                    set: { next in selectedCandidateID = next; inspectHFRepo(preferredFile: next) }
                )) {
                    ForEach(insp.candidates) { c in
                        let r = rankMap[c.id]
                        let tag = r.map { " [\($0.badge)]" } ?? ""
                        Text("\(c.quantLabel)\(tag) · \(c.filename)\(c.splitShardCount > 1 ? " (\(c.splitShardCount) shards)" : "")").tag(c.id)
                    }
                }.controlSize(.small)
            }
            if let art = insp.selectedArtifact {
                VStack(alignment: .leading, spacing: 2) {
                    if let bytes = art.resourceEstimate.downloadBytesKnown {
                        Text("Download size: \(formatBytes(bytes))\(art.resourceEstimate.hasMissingFileSizes ? " (partial sizes)" : "")\(art.splitShardCount > 1 ? " · \(art.splitShardCount) split shards" : "")\(art.hasMmprojSibling ? " + vision mmproj" : "")")
                            .font(.caption).foregroundStyle(.secondary).monospacedDigit()
                    }
                    Text(art.resourceEstimate.fitSummary).font(.caption).foregroundStyle(.secondary).monospacedDigit()
                    Text("Performance: \(art.resourceEstimate.performanceStatus)").font(.caption2).foregroundStyle(.tertiary)
                    if let stats = insp.inspectStats {
                        Text("Bounded inspection: \(stats.requestsUsed) Range request\(stats.requestsUsed == 1 ? "" : "s") · \(formatBytes(stats.bytesFetched)) read")
                            .font(.caption2).foregroundStyle(.tertiary).monospacedDigit()
                    }
                    appleSiliconLoraPlanDisclosure(weightBytes: art.resourceEstimate.downloadBytesKnown ?? (4 * 1_073_741_824), contextLen: art.ggufMetadata?.contextLength ?? 4096)
                }
                HStack(spacing: 8) {
                    if let cand = insp.candidates.first(where: { $0.id == (selectedCandidateID ?? insp.selectedCandidateId) }), !cand.downloadSpecs.isEmpty, insp.compatibility.isInstallable, !insp.gated {
                        Button("Install & Pin Side-by-Side") { startInstallAndPin(artifact: art, specs: cand.downloadSpecs) }
                            .controlSize(.small).buttonStyle(.borderedProminent)
                            .disabled(downloadTaskID != nil || !onlineAllowed)
                    } else if insp.compatibility.isInstallable {
                        Button("Pin Metadata Side-by-Side") { pinArtifactOnly(art) }
                            .controlSize(.small)
                    }
                }
            }
        }
        .padding(8)
        .background(Color.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 8))
    }

    @ViewBuilder
    private func pinnedArtifactRow(_ art: ModelArtifactDTO, store: PinnedArtifactStoreDTO) -> some View {
        let isActive = store.activeArtifactId == art.artifactId
        let profile = store.profiles.first { $0.artifactId == art.artifactId }
        let validRuns = store.evaluations.filter { $0.artifactId == art.artifactId && (profile == nil || $0.profileFingerprint == profile?.fingerprint) }
        let latestRun = validRuns.last
        VStack(alignment: .leading, spacing: 4) {
            HStack(spacing: 6) {
                Text(art.displayName).font(.callout.weight(isActive ? .semibold : .medium))
                verdictPill(art.compatibility)
                if isActive { StatusPill("Active for Connected Apps", .ready) }
                Spacer()
                if !isActive {
                    Button("Set Active") { setActivePin(art.artifactId) }.controlSize(.mini)
                }
                Button(smokeRunningID == art.artifactId ? "Checking…" : "Quick Smoke Check") { runSmokeCheck(art) }
                    .controlSize(.mini).disabled(smokeRunningID != nil || discovered.isEmpty)
                if let profile {
                    Button("Extended Bench") { runExtendedBench(art, profile: profile) }
                        .controlSize(.mini).disabled(smokeRunningID != nil || discovered.isEmpty)
                }
                Button("Copy Recipe") { copyRecipeToClipboard(art) }.controlSize(.mini)
                Button(role: .destructive) { removePin(art.artifactId) } label: { Image(systemName: "trash") }
                    .controlSize(.mini).buttonStyle(.borderless).help("Remove pinned configuration")
            }
            Text(art.badgeText).font(.caption2.weight(.medium)).foregroundStyle(art.filesVerified ? .green : .secondary)
            Text(art.resourceEstimate.fitSummary).font(.caption2).foregroundStyle(.secondary).monospacedDigit()
            if let run = latestRun {
                HStack(spacing: 6) {
                    ForEach(run.checks) { chk in
                        Text("\(chk.title): \(chk.outcome.capitalized)")
                            .font(.caption2)
                            .padding(.horizontal, 5).padding(.vertical, 1)
                            .background((chk.outcome == "passed" ? Color.green : chk.outcome == "failed" ? Color.red : Color.orange).opacity(0.14), in: Capsule())
                    }
                    if let tps = run.tokPerSec {
                        Text(String(format: "%.1f tok/s", tps)).font(.caption2.monospacedDigit()).foregroundStyle(.secondary)
                    }
                }
            } else {
                Text("Performance: Not measured on this device under current profile · Run Quick Smoke Check when a local server is running.")
                    .font(.caption2).foregroundStyle(.tertiary)
            }
        }
        .padding(8)
        .background(Color.primary.opacity(isActive ? 0.06 : 0.03), in: RoundedRectangle(cornerRadius: 8))
    }

    private func verdictPill(_ verdict: CompatibilityVerdictDTO) -> StatusPill {
        let tone: Tone = switch verdict.status {
        case "supported": .ready
        case "experimental", "metadataIncomplete": .attention
        default: .off
        }
        return StatusPill(verdict.label, tone)
    }

    private func loadPinnedStore() {
        let dir = dataDirPath
        Task.detached(priority: .utility) {
            let store = try? CloakFFI.listPinnedArtifacts(dataDir: dir)
            await MainActor.run { pinnedStore = store }
        }
    }

    private func pickAndInspectLocalGGUF() {
        let panel = NSOpenPanel()
        panel.title = "Import Local GGUF Model"
        panel.allowsMultipleSelection = false
        panel.canChooseDirectories = false
        if let ggufType = UTType(filenameExtension: "gguf") { panel.allowedContentTypes = [ggufType] }
        guard panel.runModal() == .OK, let url = panel.url else { return }
        busyAction = "local"; errorText = nil; statusText = nil
        let ram = hardwareRamBytes, free = freeDiskBytes, dir = dataDirPath
        Task.detached(priority: .userInitiated) {
            do {
                let artifact = try CloakFFI.inspectLocalGGUF(at: url.path, hostRamBytes: ram, hostFreeDiskBytes: free)
                let store = try CloakFFI.pinArtifact(artifact, dataDir: dir)
                await MainActor.run {
                    pinnedStore = store; busyAction = nil
                    statusText = "Pinned \(artifact.displayName) side-by-side (local file verified offline)."
                }
            } catch {
                await MainActor.run { errorText = error.localizedDescription; busyAction = nil }
            }
        }
    }

    private func inspectHFRepo(preferredFile: String? = nil) {
        let ref = repoInput.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !ref.isEmpty, onlineAllowed else { return }
        busyAction = "inspect"; errorText = nil; statusText = nil
        let profile = settings.securityProfile.rawValue, offline = settings.offlineSessionEnforced
        let ram = hardwareRamBytes, free = freeDiskBytes
        Launch.networkMonitor.beginProvisioning()
        Task.detached(priority: .userInitiated) {
            defer { Task { @MainActor in Launch.networkMonitor.endProvisioning() } }
            do {
                let res = try CloakFFI.inspectHFRepo(
                    repoRef: ref, preferredFile: preferredFile, securityProfile: profile,
                    offlineSessionEnforced: offline, hostRamBytes: ram, hostFreeDiskBytes: free
                )
                let ranked = (try? CloakFFI.rankGGUFPareto(candidates: res.candidates, hostRamBytes: ram, hostFreeDiskBytes: free)) ?? []
                await MainActor.run {
                    inspection = res; paretoRanks = ranked; selectedCandidateID = res.selectedCandidateId; busyAction = nil
                }
            } catch {
                await MainActor.run { errorText = error.localizedDescription; busyAction = nil }
            }
        }
    }

    private func searchHF() {
        let q = searchQuery.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !q.isEmpty, onlineAllowed else { return }
        busyAction = "search"; errorText = nil
        let profile = settings.securityProfile.rawValue, offline = settings.offlineSessionEnforced, isMLX = studioFormat == .mlx
        Launch.networkMonitor.beginProvisioning()
        Task.detached(priority: .userInitiated) {
            defer { Task { @MainActor in Launch.networkMonitor.endProvisioning() } }
            do {
                let res = isMLX
                    ? try CloakFFI.searchHFMLX(query: q, limit: 8, securityProfile: profile, offlineSessionEnforced: offline)
                    : try CloakFFI.searchHFGGUF(query: q, limit: 8, securityProfile: profile, offlineSessionEnforced: offline)
                await MainActor.run { searchResults = res; busyAction = nil }
            } catch {
                await MainActor.run { errorText = error.localizedDescription; busyAction = nil }
            }
        }
    }

    @ViewBuilder
    private func mlxInspectionCard(_ insp: HfMlxInspectionDTO) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 6) {
                Text(insp.repoId).font(.callout.weight(.semibold))
                verdictPill(insp.compatibility)
                StatusPill("MLX Snapshot", .off)
                if !insp.commitSha.isEmpty { Text("commit \(insp.commitSha.prefix(10))").font(.caption2.monospaced()).foregroundStyle(.secondary) }
                Spacer()
                if let url = URL(string: insp.browserUrl) { Link("Open HF", destination: url).font(.caption) }
            }
            if let notice = insp.gatedNotice { Text(notice).font(.caption).foregroundStyle(.orange) }
            if let reason = insp.compatibility.reason { Text(reason).font(.caption).foregroundStyle(.secondary) }
            if let art = insp.artifact {
                if let bytes = art.resourceEstimate.downloadBytesKnown {
                    Text("Download size: \(formatBytes(bytes)) · \(art.splitShardCount) shard(s)").font(.caption).foregroundStyle(.secondary).monospacedDigit()
                }
                Text(art.resourceEstimate.fitSummary).font(.caption).foregroundStyle(.secondary).monospacedDigit()
                appleSiliconLoraPlanDisclosure(weightBytes: art.resourceEstimate.downloadBytesKnown ?? (4 * 1_073_741_824), contextLen: art.mlxMetadata?.maxPositionEmbeddings ?? 4096)
                HStack(spacing: 8) {
                    if !insp.downloadSpecs.isEmpty && insp.compatibility.isInstallable && !insp.gated {
                        Button("Install & Pin MLX Side-by-Side") { startInstallAndPin(artifact: art, specs: insp.downloadSpecs) }
                            .controlSize(.small).buttonStyle(.borderedProminent).disabled(downloadTaskID != nil || !onlineAllowed)
                    } else if insp.compatibility.isInstallable {
                        Button("Pin MLX Metadata") { pinArtifactOnly(art) }.controlSize(.small)
                    }
                }
            }
        }.padding(8).background(Color.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 8))
    }

    @ViewBuilder
    private func readinessCard(_ r: OfflineReadinessReportDTO) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack {
                Text(r.summary).font(.caption.weight(.semibold))
                Spacer()
                StatusPill(r.readyOffline ? "Ready Offline" : "Action Needed", r.readyOffline ? .ready : .attention)
            }
            ForEach(r.items) { item in
                Label("\(item.label): \(item.detail)", systemImage: item.ready ? "checkmark.circle.fill" : "exclamationmark.circle")
                    .font(.caption2).foregroundStyle(item.ready ? Color.green : Color.orange)
            }
        }.padding(8).background(Color.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 8))
    }

    private func pickAndInspectLocalMLX() {
        let panel = NSOpenPanel()
        panel.title = "Import Local Apple Silicon MLX Snapshot Folder"
        panel.canChooseFiles = false; panel.canChooseDirectories = true; panel.allowsMultipleSelection = false
        guard panel.runModal() == .OK, let url = panel.url else { return }
        busyAction = "local"; errorText = nil; statusText = nil
        let ram = hardwareRamBytes, free = freeDiskBytes, dir = dataDirPath
        Task.detached(priority: .userInitiated) {
            do {
                let artifact = try CloakFFI.inspectLocalMLX(dir: url.path, hostRamBytes: ram, hostFreeDiskBytes: free)
                let store = try CloakFFI.pinArtifact(artifact, dataDir: dir)
                await MainActor.run { pinnedStore = store; busyAction = nil; statusText = "Pinned MLX snapshot \(artifact.displayName) side-by-side (verified offline)." }
            } catch {
                await MainActor.run { errorText = error.localizedDescription; busyAction = nil }
            }
        }
    }

    private func inspectHFMLXRepo() {
        let ref = repoInput.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !ref.isEmpty, onlineAllowed else { return }
        busyAction = "inspect"; errorText = nil; statusText = nil; inspection = nil
        let profile = settings.securityProfile.rawValue, offline = settings.offlineSessionEnforced, ram = hardwareRamBytes, free = freeDiskBytes
        Launch.networkMonitor.beginProvisioning()
        Task.detached(priority: .userInitiated) {
            defer { Task { @MainActor in Launch.networkMonitor.endProvisioning() } }
            do {
                let res = try CloakFFI.inspectHFMLXRepo(repoRef: ref, securityProfile: profile, offlineSessionEnforced: offline, hostRamBytes: ram, hostFreeDiskBytes: free)
                await MainActor.run { mlxInspection = res; busyAction = nil }
            } catch {
                await MainActor.run { errorText = error.localizedDescription; busyAction = nil }
            }
        }
    }

    private func runExtendedBench(_ art: ModelArtifactDTO, profile: ExecutionProfileDTO) {
        guard let target = discovered.first else { errorText = "Start a local model server first."; return }
        smokeRunningID = art.artifactId; errorText = nil; statusText = nil
        let baseURL = target.baseURL.absoluteString, modelID = target.modelID, hw = MacHardwareProfile.current.summaryBadge, dir = dataDirPath
        Task.detached(priority: .userInitiated) {
            do {
                let res = try CloakFFI.runExtendedEval(baseURL: baseURL, modelID: modelID, artifactID: art.artifactId, profile: profile, hardwareSummary: hw, dataDir: dir)
                let store = try CloakFFI.listPinnedArtifacts(dataDir: dir)
                let passed = res.run.checks.filter { $0.outcome == "passed" }.count
                let tpsText = res.decodeTokPerSecMedian.map { String(format: " · median %.1f tok/s", $0) } ?? ""
                await MainActor.run {
                    pinnedStore = store; smokeRunningID = nil
                    statusText = "Extended bench complete: \(passed)/\(res.run.checks.count) checks passed (\(res.samplesCollected) warm samples\(tpsText))."
                }
            } catch {
                await MainActor.run { errorText = error.localizedDescription; smokeRunningID = nil }
            }
        }
    }

    private func runComparison() {
        guard let first = discovered.first else { errorText = "Start a local model server first to compare."; return }
        let second = discovered.dropFirst().first ?? first
        let baseArt = pinnedStore?.artifacts.first(where: { $0.artifactId == pinnedStore?.activeArtifactId }) ?? pinnedStore?.artifacts.first
        let candArt = pinnedStore?.artifacts.first(where: { $0.artifactId != baseArt?.artifactId }) ?? baseArt
        busyAction = "compare"; errorText = nil
        let prompt = comparePrompt
        Task.detached(priority: .userInitiated) {
            do {
                let rep = try CloakFFI.compareProfiles(
                    prompt: prompt,
                    baselineLabel: baseArt?.displayName ?? first.displayName, baselineArtifactID: baseArt?.artifactId ?? first.modelID,
                    baselineBaseURL: first.baseURL.absoluteString, baselineModelID: first.modelID, baselineFingerprint: "baseline",
                    candidateLabel: candArt?.displayName ?? second.displayName, candidateArtifactID: candArt?.artifactId ?? second.modelID,
                    candidateBaseURL: second.baseURL.absoluteString, candidateModelID: second.modelID, candidateFingerprint: "candidate"
                )
                await MainActor.run { compareReport = rep; busyAction = nil }
            } catch {
                await MainActor.run { errorText = error.localizedDescription; busyAction = nil }
            }
        }
    }

    private func runOfflineReadinessCheck() {
        let active = pinnedStore?.artifacts.first(where: { $0.artifactId == pinnedStore?.activeArtifactId }) ?? pinnedStore?.artifacts.first(where: \.filesVerified)
        let hasModel = active?.filesVerified == true
        readinessReport = try? CloakFFI.checkOfflineReadiness(
            workflowName: "Offline Local Chat & Connected Apps",
            securityProfile: settings.securityProfile.rawValue,
            offlineSessionEnforced: settings.offlineSessionEnforced,
            hasVerifiedLocalModel: hasModel,
            activeModelLabel: active?.displayName,
            localEngineAvailable: true,
            ragFolderCount: settings.localContextOptions.approvedFolders.count,
            requiresRagFolders: false,
            offlineDatasetCount: OfflineDataManager.shared.downloadedLevel.values.filter { $0 > 0 }.count,
            requiresOfflineDataset: false
        )
    }

    private func copyRecipeToClipboard(_ art: ModelArtifactDTO) {
        do {
            let json = try CloakFFI.exportModelRecipeJSON(artifactID: art.artifactId, sourceDeviceLabel: MacHardwareProfile.current.summaryBadge, dataDir: dataDirPath)
            NSPasteboard.general.clearContents()
            NSPasteboard.general.setString(json, forType: .string)
            statusText = "Copied secret-free portable recipe for \(art.displayName) (import on any other Cloak Mac/PC)."
        } catch {
            errorText = error.localizedDescription
        }
    }

    private func importRecipeJSON() {
        let raw = recipeDraft.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !raw.isEmpty else { return }
        do {
            pinnedStore = try CloakFFI.importModelRecipeJSON(raw, dataDir: dataDirPath)
            showImportRecipe = false; recipeDraft = ""
            statusText = "Imported portable model recipe side-by-side."
        } catch {
            errorText = error.localizedDescription
        }
    }

    private func pinArtifactOnly(_ artifact: ModelArtifactDTO) {
        let dir = dataDirPath
        Task.detached(priority: .userInitiated) {
            do {
                let store = try CloakFFI.pinArtifact(artifact, dataDir: dir)
                await MainActor.run { pinnedStore = store; statusText = "Pinned \(artifact.displayName) side-by-side." }
            } catch {
                await MainActor.run { errorText = error.localizedDescription }
            }
        }
    }

    private func startInstallAndPin(artifact: ModelArtifactDTO, specs: [ModelFileSpecDTO]) {
        guard downloadTaskID == nil, onlineAllowed else { return }
        errorText = nil; statusText = nil
        let mdir = modelsDirPath, ddir = dataDirPath
        Launch.networkMonitor.beginProvisioning()
        Task.detached(priority: .userInitiated) {
            defer { Task { @MainActor in Launch.networkMonitor.endProvisioning() } }
            do {
                let started = try CloakFFI.startCustomModelDownload(modelsDir: mdir, modelID: artifact.artifactId, files: specs)
                await MainActor.run { downloadTaskID = started.taskId }
                while true {
                    try await Task.sleep(for: .milliseconds(400))
                    let snap = try CloakFFI.pollCustomModelDownload(taskID: started.taskId)
                    await MainActor.run { downloadProgress = snap }
                    if snap.status == "completed" {
                        let installed = artifact.markedInstalled(
                            localDir: URL(filePath: mdir).appending(path: artifact.artifactId).path,
                            installedAt: ISO8601DateFormatter().string(from: .now)
                        )
                        let store = try CloakFFI.pinArtifact(installed, dataDir: ddir)
                        await MainActor.run {
                            pinnedStore = store; downloadTaskID = nil; downloadProgress = nil
                            statusText = "Installed & verified \(artifact.displayName) side-by-side."
                        }
                        break
                    } else if snap.status == "cancelled" || snap.status == "failed" {
                        await MainActor.run {
                            downloadTaskID = nil; downloadProgress = nil
                            errorText = snap.error ?? (snap.status == "cancelled" ? "Download cancelled." : "Download failed.")
                        }
                        break
                    }
                }
            } catch {
                await MainActor.run { downloadTaskID = nil; downloadProgress = nil; errorText = error.localizedDescription }
            }
        }
    }

    private func cancelActiveDownload() {
        guard let tid = downloadTaskID else { return }
        _ = try? CloakFFI.cancelCustomModelDownload(taskID: tid)
    }

    private func setActivePin(_ id: String) {
        let dir = dataDirPath
        Task.detached(priority: .userInitiated) {
            if let store = try? CloakFFI.setActivePinnedArtifact(id: id, dataDir: dir) {
                await MainActor.run { pinnedStore = store; statusText = "Updated active pinned model for Connected Apps." }
            }
        }
    }

    private func removePin(_ id: String) {
        let dir = dataDirPath
        Task.detached(priority: .userInitiated) {
            if let store = try? CloakFFI.removePinnedArtifact(id: id, dataDir: dir) {
                await MainActor.run { pinnedStore = store }
            }
        }
    }

    private func runSmokeCheck(_ art: ModelArtifactDTO) {
        guard let target = discovered.first else {
            errorText = "Start a local model server first to run Quick Smoke Check."
            return
        }
        smokeRunningID = art.artifactId; errorText = nil; statusText = nil
        let baseURL = target.baseURL.absoluteString, modelID = target.modelID, hw = MacHardwareProfile.current.summaryBadge, dir = dataDirPath
        Task.detached(priority: .userInitiated) {
            do {
                let res = try CloakFFI.smokeCheckLoopback(baseURL: baseURL, modelID: modelID, artifactID: art.artifactId, hardwareSummary: hw, runJSONFixture: true, dataDir: dir)
                let store = try CloakFFI.listPinnedArtifacts(dataDir: dir)
                let passed = res.run.checks.filter { $0.outcome == "passed" }.count
                await MainActor.run {
                    pinnedStore = store; smokeRunningID = nil
                    statusText = "Smoke check complete: \(passed)/\(res.run.checks.count) checks passed under current profile."
                }
            } catch {
                await MainActor.run { errorText = error.localizedDescription; smokeRunningID = nil }
            }
        }
    }

    private func formatBytes(_ bytes: UInt64) -> String {
        ByteCountFormatter.string(fromByteCount: Int64(min(bytes, UInt64(Int64.max))), countStyle: .file)
    }

    @ViewBuilder
    private func appleSiliconLoraPlanDisclosure(weightBytes: UInt64, contextLen: UInt32) -> some View {
        if let plan = try? CloakFFI.estimateAppleSiliconLoraPlan(
            modelWeightBytes: weightBytes, contextLength: contextLen, hostRamBytes: hardwareRamBytes, residentChatBytes: 4 * 1_073_741_824
        ) {
            DisclosureGroup("Apple Silicon MLX QLoRA Fit (\(plan.fits ? "Fits" : "Tight"))", isExpanded: $showLoraPlan) {
                VStack(alignment: .leading, spacing: 4) {
                    Text(plan.summary).font(.caption2).foregroundStyle(plan.fits ? Color.secondary : .orange).fixedSize(horizontal: false, vertical: true)
                    Text("Weights \(formatBytes(plan.baseWeightsBytes)) · LoRA r=\(plan.recommendedRank) \(formatBytes(plan.loraAdaptersBytes)) · AdamW \(formatBytes(plan.optimizerStatesBytes)) · Activations \(formatBytes(plan.activationsKvBytes))")
                        .font(.caption2.monospacedDigit()).foregroundStyle(.tertiary)
                    HStack(spacing: 6) {
                        Text(plan.mlxCommand).font(.caption2.monospaced()).foregroundStyle(.secondary).lineLimit(2).textSelection(.enabled)
                        Spacer(minLength: 4)
                        CopyButton("Copy MLX LoRA Command", side: 20, text: plan.mlxCommand)
                    }
                }.padding(.top, 2)
            }.font(.caption2.weight(.semibold))
        }
    }
}
