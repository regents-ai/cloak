import AppKit
import CloakChat
import CloakControl
import CloakFFI
import CloakSupervisor
import Observation
import SwiftUI

/// Persistent staging controller so tab switches or view re-renders never lose in-flight
/// downloads, verification state, or Cancel controls. All async state commits check a
/// monotonic generation token.
@MainActor
@Observable
final class StagedDecisionModelController {
    static let shared = StagedDecisionModelController()

    private(set) var modelID = "nvidia-nemotron-3.5-decision-8b-nvfp4"
    private(set) var installed = false
    private(set) var verified = false
    private(set) var mismatch = false
    private(set) var hasPartials = false
    private(set) var activeTaskID: String?
    private(set) var downloadedBytes: UInt64 = 0
    private(set) var totalBytes: UInt64 = 7_107_401_161
    private(set) var statusError: String?
    private(set) var verifying = false

    @ObservationIgnored private var generation: UInt64 = 0
    @ObservationIgnored private var pollTask: Task<Void, Never>?
    @ObservationIgnored private var activeModelsDir: String?

    var isDownloading: Bool { activeTaskID != nil }

    private func runRefresh(modelsDir: String, modelID: String, verifySha256: Bool, gen: UInt64) async {
        verifying = verifySha256
        let result = await Task.detached(priority: .utility) {
            Result {
                try CloakFFI.inspectCuratedModelStatus(
                    modelsDir: modelsDir,
                    modelID: modelID,
                    verifySha256: verifySha256
                )
            }
        }.value
        guard generation == gen else { return }
        verifying = false
        switch result {
        case .failure(let err):
            installed = false
            verified = false
            mismatch = false
            statusError = err.localizedDescription
        case .success(let status):
            installed = status.installed
            verified = status.verified
            mismatch = status.mismatch
            hasPartials = status.hasPartials
            totalBytes = max(1, status.totalBytes)
            downloadedBytes = status.installedBytes + status.partialBytes
            if let active = status.activeTask, active.status == "running" {
                activeTaskID = active.taskId
                if let prog = active.progress {
                    downloadedBytes = prog.overallBytesDownloaded
                    totalBytes = max(1, prog.overallTotalBytes)
                }
                attachPolling(taskID: active.taskId, modelsDir: modelsDir, modelID: modelID, gen: gen)
            }
        }
    }

    func refresh(modelsDir: String, modelID: String, verifySha256: Bool = true) {
        self.modelID = modelID
        self.activeModelsDir = modelsDir
        guard activeTaskID == nil else { return }
        generation &+= 1
        let gen = generation
        Task {
            await runRefresh(modelsDir: modelsDir, modelID: modelID, verifySha256: verifySha256, gen: gen)
        }
    }

    func start(
        modelsDir: String,
        modelID: String,
        effectiveProfile: SecurityProfile,
        offlineSessionEnforced: Bool
    ) {
        self.modelID = modelID
        self.activeModelsDir = modelsDir
        guard effectiveProfile == .privateCloud, !offlineSessionEnforced else {
            statusError = offlineSessionEnforced
                ? "Strict Offline Session blocks model downloads."
                : "Connections must be All modes to download models."
            return
        }
        statusError = nil
        mismatch = false
        pollTask?.cancel()
        pollTask = nil
        generation &+= 1
        let gen = generation
        let profileRaw = effectiveProfile.rawValue
        pollTask = Task {
            defer {
                if generation == gen {
                    pollTask = nil
                }
            }
            let started = await Task.detached(priority: .utility) {
                Result {
                    try CloakFFI.startCuratedModelDownload(
                        modelsDir: modelsDir,
                        modelID: modelID,
                        securityProfile: profileRaw,
                        offlineSessionEnforced: offlineSessionEnforced
                    )
                }
            }.value
            guard generation == gen, !Task.isCancelled else {
                if case .success(let orphaned) = started {
                    let tid = orphaned.taskId
                    Task.detached(priority: .utility) {
                        _ = try? CloakFFI.cancelCustomModelDownload(taskID: tid)
                    }
                }
                return
            }
            switch started {
            case .failure(let err):
                statusError = err.localizedDescription
            case .success(let res):
                activeTaskID = res.taskId
                totalBytes = max(1, res.totalBytes)
                if !hasPartials { downloadedBytes = 0 }
                await pollLoop(taskID: res.taskId, modelsDir: modelsDir, modelID: modelID, gen: gen)
            }
        }
    }

    func cancel(reason: String? = nil) {
        generation &+= 1
        let gen = generation
        let tid = activeTaskID
        pollTask?.cancel()
        pollTask = nil
        activeTaskID = nil
        if let reason {
            statusError = reason
        }
        let dir = activeModelsDir
        let id = modelID
        Task {
            if let tid {
                _ = await Task.detached(priority: .utility) {
                    try? CloakFFI.cancelCustomModelDownload(taskID: tid)
                }.value
            }
            guard generation == gen, let dir else { return }
            await runRefresh(modelsDir: dir, modelID: id, verifySha256: true, gen: gen)
        }
    }

    func enforcePolicy(effectiveProfile: SecurityProfile, offlineSessionEnforced: Bool) {
        guard effectiveProfile != .privateCloud || offlineSessionEnforced else { return }
        guard activeTaskID != nil || pollTask != nil else { return }
        let note = offlineSessionEnforced
            ? "Download cancelled because Strict Offline Session was enabled."
            : "Download cancelled because connection posture switched to \(effectiveProfile.title)."
        cancel(reason: note)
    }

    func remove(modelsDir: String, modelID: String) {
        self.modelID = modelID
        self.activeModelsDir = modelsDir
        statusError = nil
        let tid = activeTaskID
        pollTask?.cancel()
        pollTask = nil
        activeTaskID = nil
        generation &+= 1
        let gen = generation
        Task {
            if let tid {
                _ = await Task.detached(priority: .utility) {
                    try? CloakFFI.cancelCustomModelDownload(taskID: tid)
                }.value
            }
            guard generation == gen else { return }
            let outcome = await Task.detached(priority: .utility) {
                Result { try CloakFFI.deleteCuratedModel(modelsDir: modelsDir, modelID: modelID) }
            }.value
            guard generation == gen else { return }
            if case .failure(let err) = outcome {
                statusError = err.localizedDescription
            } else {
                installed = false
                verified = false
                mismatch = false
                hasPartials = false
                downloadedBytes = 0
            }
            await runRefresh(modelsDir: modelsDir, modelID: modelID, verifySha256: true, gen: gen)
        }
    }

    private func attachPolling(taskID: String, modelsDir: String, modelID: String, gen: UInt64) {
        pollTask?.cancel()
        pollTask = Task {
            await pollLoop(taskID: taskID, modelsDir: modelsDir, modelID: modelID, gen: gen)
        }
    }

    private func pollLoop(taskID: String, modelsDir: String, modelID: String, gen: UInt64) async {
        while !Task.isCancelled, generation == gen {
            try? await Task.sleep(for: .milliseconds(350))
            guard !Task.isCancelled, generation == gen else { return }
            let snap = await Task.detached(priority: .utility) {
                try? CloakFFI.pollCustomModelDownload(taskID: taskID)
            }.value
            guard !Task.isCancelled, generation == gen else { return }
            guard let snap else {
                activeTaskID = nil
                refresh(modelsDir: modelsDir, modelID: modelID, verifySha256: true)
                return
            }
            if let prog = snap.progress {
                downloadedBytes = prog.overallBytesDownloaded
                totalBytes = max(1, prog.overallTotalBytes)
            }
            if snap.status == "completed" {
                activeTaskID = nil
                pollTask = nil
                refresh(modelsDir: modelsDir, modelID: modelID, verifySha256: true)
                return
            }
            if snap.status == "failed" || snap.status == "cancelled" {
                activeTaskID = nil
                pollTask = nil
                if snap.status == "failed" {
                    statusError = snap.error ?? "Download failed."
                }
                refresh(modelsDir: modelsDir, modelID: modelID, verifySha256: false)
                return
            }
        }
    }
}

struct StagedDecisionModelRow: View {
    let record: TestedModelRecord
    let settings: AppSettings
    let onGuardDownload: (String, @escaping () -> Void) -> Void

    @State private var copiedCommand = false
    @State private var copyResetTask: Task<Void, Never>?
    @State private var confirmRemove = false
    @State private var confirmExternalURL: URL?

    private var controller: StagedDecisionModelController { StagedDecisionModelController.shared }
    private var modelsDir: URL { Launch.layout.support.appending(path: "models") }
    private var modelFolder: URL { modelsDir.appending(path: record.id) }
    private var launchTarget: String {
        guard controller.installed && controller.verified else { return record.repo }
        let path = modelFolder.path
        return path.contains(" ") ? "\"\(path)\"" : path
    }
    private var vllmCommand: String { "vllm serve \(launchTarget) --port 8000" }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(alignment: .top, spacing: 6) {
                Text(verbatim: record.name)
                    .font(.callout.weight(.semibold))
                    .lineLimit(2)
                    .truncationMode(.middle)
                InfoButton(
                    record.name,
                    note: "\(record.engine) · \(record.license) · rev \(record.revision.prefix(8))\n\n\(record.evidence)"
                )
                Spacer(minLength: 0)
                if let repoURL = record.repositoryURL {
                    SymbolButton("Open on Hugging Face", symbol: "arrow.up.right.square") {
                        confirmExternalURL = repoURL
                    }.overhanging()
                }
            }
            Text(verbatim: "Fast Decisions · \(record.resourceSummary)")
                .font(.caption)
                .foregroundStyle(.secondary)
                .monospacedDigit()
                .fixedSize(horizontal: false, vertical: true)
            Text(
                "NVFP4 · Requires NVIDIA Blackwell via vLLM/SGLang — download to stage/share "
                    + "or connect Cloak to a Blackwell /v1/systemone host."
            )
                .font(.caption)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)

            let statusGroup = HStack(spacing: 8) {
                if controller.isDownloading {
                    StatusPill("Downloading", .working).fixedSize()
                } else if controller.verifying {
                    StatusPill("Verifying SHA-256…", .working).fixedSize()
                } else if controller.installed && controller.verified {
                    StatusPill("Staged · SHA-256 verified", .ready).fixedSize()
                } else if controller.mismatch {
                    StatusPill("Verification failed", .blocked).fixedSize()
                } else if controller.hasPartials {
                    StatusPill("Partial download", .attention).fixedSize()
                } else {
                    StatusPill("External · Blackwell", .off).fixedSize()
                }
                Text(verbatim: record.license)
                    .font(.caption.monospaced())
                    .foregroundStyle(.secondary)
                    .fixedSize()
                    .textSelection(.enabled)
            }
            let actionButtons = HStack(spacing: 8) {
                if controller.isDownloading {
                    Button("Cancel") { controller.cancel() }.fixedSize()
                } else if controller.verifying {
                    HStack(spacing: 6) {
                        ProgressView().controlSize(.small)
                        Text("Verifying…").font(.caption).foregroundStyle(.secondary)
                    }.fixedSize()
                } else if controller.installed && controller.verified {
                    Button("Reveal") {
                        NSWorkspace.shared.selectFile(nil, inFileViewerRootedAtPath: modelFolder.path)
                    }.fixedSize()
                    SymbolButton("Remove \(record.name)", symbol: "trash") {
                        confirmRemove = true
                    }.overhanging()
                } else {
                    let buttonTitle = controller.mismatch
                        ? "Repair"
                        : (controller.hasPartials ? "Resume" : "Download to Stage")
                    Button(buttonTitle) {
                        onGuardDownload(record.name) {
                            controller.start(
                                modelsDir: modelsDir.path,
                                modelID: record.id,
                                effectiveProfile: settings.effectiveSecurityProfile,
                                offlineSessionEnforced: settings.offlineSessionEnforced
                            )
                        }
                    }.fixedSize()
                    if controller.mismatch || controller.hasPartials {
                        SymbolButton("Remove \(record.name)", symbol: "trash") {
                            confirmRemove = true
                        }.overhanging()
                    }
                }
            }
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 8) {
                    statusGroup
                    Spacer(minLength: 4)
                    actionButtons
                }
                VStack(alignment: .leading, spacing: 6) {
                    statusGroup
                    HStack {
                        Spacer(minLength: 0)
                        actionButtons
                    }
                }
            }
            .buttonStyle(.cloakPush)
            .controlSize(.small)

            if controller.isDownloading {
                let pct = controller.totalBytes > 0
                    ? min(1.0, Double(controller.downloadedBytes) / Double(controller.totalBytes))
                    : 0
                VStack(alignment: .leading, spacing: 3) {
                    ProgressView(value: pct)
                    let doneText = CloakByteFormat.string(controller.downloadedBytes)
                    let totalText = CloakByteFormat.string(controller.totalBytes)
                    Text(verbatim: "\(doneText) of \(totalText) · Verifying SHA-256 on completion")
                    .font(.caption2.monospacedDigit())
                    .foregroundStyle(.secondary)
                }
            }
            if let repoURL = record.repositoryURL {
                HStack(alignment: .firstTextBaseline, spacing: 5) {
                    Image(systemName: "link")
                        .font(.caption2)
                        .foregroundStyle(.secondary)
                        .accessibilityHidden(true)
                    Button {
                        confirmExternalURL = repoURL
                    } label: {
                        Text(verbatim: repoURL.absoluteString)
                            .font(.caption2.monospaced())
                            .foregroundStyle(.tint)
                            .multilineTextAlignment(.leading)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    .buttonStyle(.plain)
                    .textSelection(.enabled)
                    .help("Open \(repoURL.absoluteString)")
                }
            }
            if controller.mismatch {
                Text("One or more staged files failed SHA-256 verification. Repair or remove and re-download.")
                    .font(.caption)
                    .foregroundStyle(.orange)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if let statusError = controller.statusError {
                Text(verbatim: statusError)
                    .font(.caption)
                    .foregroundStyle(.orange)
                    .fixedSize(horizontal: false, vertical: true)
            }
            HStack(spacing: 6) {
                Text(verbatim: vllmCommand)
                    .font(.caption2.monospaced())
                    .foregroundStyle(.secondary)
                    .lineLimit(2)
                    .truncationMode(.middle)
                    .textSelection(.enabled)
                    .frame(maxWidth: .infinity, alignment: .leading)
                Button(copiedCommand ? "Copied" : "Copy") {
                    Clipboard.copy(vllmCommand)
                    copiedCommand = true
                    copyResetTask?.cancel()
                    copyResetTask = Task {
                        try? await Task.sleep(for: .seconds(2))
                        if !Task.isCancelled {
                            copiedCommand = false
                        }
                    }
                }
                .buttonStyle(.borderless)
                .font(.caption)
                .fixedSize()
            }
            .padding(.horizontal, 8)
            .padding(.vertical, 5)
            .background(Color.primary.opacity(0.05), in: RoundedRectangle(cornerRadius: 6))
        }
        .fixedSize(horizontal: false, vertical: true)
        .onAppear {
            controller.refresh(modelsDir: modelsDir.path, modelID: record.id, verifySha256: true)
        }
        .onDisappear {
            copyResetTask?.cancel()
            copyResetTask = nil
        }
        .onChange(of: settings.effectiveSecurityProfile) { _, profile in
            controller.enforcePolicy(
                effectiveProfile: profile,
                offlineSessionEnforced: settings.offlineSessionEnforced
            )
        }
        .onChange(of: settings.offlineSessionEnforced) { _, offline in
            controller.enforcePolicy(
                effectiveProfile: settings.effectiveSecurityProfile,
                offlineSessionEnforced: offline
            )
        }
        .alert("Remove \(record.name)", isPresented: $confirmRemove) {
            Button("Remove", role: .destructive) {
                controller.remove(modelsDir: modelsDir.path, modelID: record.id)
            }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("Its staged files are deleted from this Mac. You can download it again.")
        }
        .cloakExternalBrowserSheet($confirmExternalURL)
    }
}
