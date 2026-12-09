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

    @State private var repoInput = ""
    @State private var searchQuery = ""
    @State private var inspection: HfRepoInspectionDTO?
    @State private var selectedCandidateID: String?
    @State private var searchResults: HfSearchResponseDTO?
    @State private var pinnedStore: PinnedArtifactStoreDTO?
    @State private var busyAction: String?
    @State private var errorText: String?
    @State private var statusText: String?
    @State private var downloadTaskID: String?
    @State private var downloadProgress: ModelDownloadTaskSnapshotDTO?
    @State private var smokeRunningID: String?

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
            Toggle(isOn: $settings.offlineSessionEnforced) {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Strict Offline Session")
                    Text("Blocks Hugging Face lookup and downloads while keeping installed models, cached metadata, and local GGUF import usable.")
                        .font(.caption).foregroundStyle(.secondary)
                }
            }

            HStack(spacing: 8) {
                Button { pickAndInspectLocalGGUF() } label: {
                    Label("Import Local GGUF…", systemImage: "doc.badge.plus")
                }
                .controlSize(.small)
                .disabled(busyAction != nil)
                Spacer()
                Text("Works 100% offline").font(.caption2).foregroundStyle(.secondary)
            }

            VStack(alignment: .leading, spacing: 6) {
                HStack(spacing: 6) {
                    TextField("Inspect Hugging Face repo (e.g. Qwen/Qwen3-8B-GGUF)", text: $repoInput)
                        .textFieldStyle(.roundedBorder)
                        .disabled(!onlineAllowed || busyAction != nil)
                        .onSubmit { inspectHFRepo() }
                    Button(busyAction == "inspect" ? "Inspecting…" : "Inspect") { inspectHFRepo() }
                        .controlSize(.small)
                        .disabled(!onlineAllowed || busyAction != nil || repoInput.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }
                HStack(spacing: 6) {
                    TextField("Search supported GGUF repos on Hugging Face", text: $searchQuery)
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
                    Text("Hugging Face GGUF Results (\(searchResults.hits.count))").font(.caption.weight(.semibold)).foregroundStyle(.secondary)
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
                            Button("Inspect") { repoInput = hit.repoId; inspectHFRepo() }
                                .controlSize(.small).disabled(!onlineAllowed || busyAction != nil)
                        }
                    }
                }.padding(.vertical, 2)
            }

            if let insp = inspection { inspectionCard(insp) }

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
                    Text("Pinned Configurations (\(store.artifacts.count))").font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                    ForEach(store.artifacts) { art in
                        pinnedArtifactRow(art, store: store)
                    }
                }.padding(.top, 4)
            }
        } header: {
            Text("Import & Pin GGUF Models")
        } footer: {
            Text("Pinning installs each version side-by-side without replacing your current working configuration. Active pins export accurate context limits and modalities to Connected Apps (Prime Agent, Pi, fx).")
        }
        .onAppear { loadPinnedStore() }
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
                Picker("GGUF variant", selection: Binding(
                    get: { selectedCandidateID ?? insp.selectedCandidateId ?? insp.candidates[0].id },
                    set: { next in selectedCandidateID = next; inspectHFRepo(preferredFile: next) }
                )) {
                    ForEach(insp.candidates) { c in
                        Text("\(c.quantLabel) · \(c.filename)\(c.splitShardCount > 1 ? " (\(c.splitShardCount) shards)" : "")").tag(c.id)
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
                await MainActor.run {
                    inspection = res; selectedCandidateID = res.selectedCandidateId; busyAction = nil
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
        let profile = settings.securityProfile.rawValue, offline = settings.offlineSessionEnforced
        Launch.networkMonitor.beginProvisioning()
        Task.detached(priority: .userInitiated) {
            defer { Task { @MainActor in Launch.networkMonitor.endProvisioning() } }
            do {
                let res = try CloakFFI.searchHFGGUF(query: q, limit: 8, securityProfile: profile, offlineSessionEnforced: offline)
                await MainActor.run { searchResults = res; busyAction = nil }
            } catch {
                await MainActor.run { errorText = error.localizedDescription; busyAction = nil }
            }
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
}
