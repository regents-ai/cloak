import AppKit
import CloakChat
import CloakControl
import CloakDoor
import CloakFFI
import Darwin
import Foundation
import Observation
import UniformTypeIdentifiers

final class NotebookProcessGuard: @unchecked Sendable {
    private let lock = NSLock()
    private var proc: Process?
    private var cancelled = false
    private var activeToken: UInt64 = 0
    private var observer: NSObjectProtocol?
    init() {
        observer = NotificationCenter.default.addObserver(
            forName: NSApplication.willTerminateNotification, object: nil, queue: nil
        ) { [weak self] _ in self?.cancelAndTerminate(synchronous: true) }
    }
    deinit {
        if let obs = observer { NotificationCenter.default.removeObserver(obs) }
        cancelAndTerminate(synchronous: true)
    }
    func beginRun() -> UInt64 {
        lock.withLock {
            activeToken &+= 1
            cancelled = false
            return activeToken
        }
    }
    func isCancelled(token: UInt64) -> Bool {
        lock.withLock { cancelled || token != activeToken }
    }
    func start(_ child: Process, token: UInt64) throws {
        try lock.withLock {
            guard !cancelled, token == activeToken else { throw CancellationError() }
            try child.run()
            proc = child
        }
    }
    func registerOrKill(_ p: Process, token: UInt64) -> Bool {
        let shouldKill: Bool = lock.withLock {
            if cancelled || token != activeToken { return true }
            proc = p
            return false
        }
        if shouldKill {
            Self.terminateTree(p, synchronous: false)
            return false
        }
        return true
    }
    func set(_ p: Process?) { lock.withLock { proc = p } }
    func isSame(_ p: Process) -> Bool { lock.withLock { proc === p } }
    func clearIfSame(_ p: Process) { lock.withLock { if proc === p { proc = nil } } }
    func cancelAndTerminate(synchronous: Bool = false) {
        let p: Process? = lock.withLock {
            cancelled = true
            activeToken &+= 1
            defer { proc = nil }
            return proc
        }
        if let p { Self.terminateTree(p, synchronous: synchronous) }
    }
    func terminate() { cancelAndTerminate(synchronous: false) }

    private static func descendantPIDs(of rootPID: pid_t) -> [pid_t] {
        guard rootPID > 0 else { return [] }
        var mib: [Int32] = [CTL_KERN, KERN_PROC, KERN_PROC_ALL, 0]
        var size: Int = 0
        guard Darwin.sysctl(&mib, u_int(mib.count), nil, &size, nil, 0) == 0, size > 0 else { return [] }
        let stride = MemoryLayout<kinfo_proc>.stride
        let count = size / stride + 16
        var procs = [kinfo_proc](repeating: kinfo_proc(), count: count)
        var actualSize = count * stride
        guard Darwin.sysctl(&mib, u_int(mib.count), &procs, &actualSize, nil, 0) == 0 else { return [] }
        let n = min(count, actualSize / stride)
        var childrenByParent: [pid_t: [pid_t]] = [:]
        for i in 0..<n {
            let pid = procs[i].kp_proc.p_pid
            let ppid = procs[i].kp_eproc.e_ppid
            if pid > 0 && ppid > 0 { childrenByParent[ppid, default: []].append(pid) }
        }
        var visited: Set<pid_t> = [rootPID]
        var queue: [pid_t] = [rootPID]
        var descendants: [pid_t] = []
        while !queue.isEmpty {
            let cur = queue.removeFirst()
            for child in childrenByParent[cur] ?? [] where visited.insert(child).inserted {
                descendants.append(child)
                queue.append(child)
            }
        }
        return descendants
    }

    private static func terminateTree(_ p: Process, synchronous: Bool) {
        let rootPID = p.processIdentifier
        let ownsGroup = rootPID > 0 && getpgid(rootPID) == rootPID
        let descendants = rootPID > 0 ? descendantPIDs(of: rootPID) : []
        if ownsGroup { _ = Darwin.kill(-rootPID, SIGTERM) }
        for child in descendants.reversed() { _ = Darwin.kill(child, SIGTERM) }
        if p.isRunning { p.terminate() } else if rootPID > 0 { _ = Darwin.kill(rootPID, SIGTERM) }
        let escalate: @Sendable () -> Void = {
            for _ in 0..<10 {
                let rootAlive = rootPID > 0 && Darwin.kill(rootPID, 0) == 0
                let anyChildAlive = descendants.contains { Darwin.kill($0, 0) == 0 }
                let groupAlive = ownsGroup && Darwin.kill(-rootPID, 0) == 0
                if !rootAlive && !anyChildAlive && !groupAlive { return }
                Darwin.usleep(25_000)
            }
            if ownsGroup { _ = Darwin.kill(-rootPID, SIGKILL) }
            for child in descendants.reversed() {
                if Darwin.kill(child, 0) == 0 { _ = Darwin.kill(child, SIGKILL) }
            }
            if rootPID > 0 && Darwin.kill(rootPID, 0) == 0 { _ = Darwin.kill(rootPID, SIGKILL) }
        }
        if synchronous {
            escalate()
        } else {
            DispatchQueue.global(qos: .utility).async(execute: escalate)
        }
    }
}

enum NotebookRuntimeInstallState: Equatable, Sendable {
    case idle
    case installing(phase: String)
    case failed(message: String)
    case installed(version: String)

    var isInstalling: Bool {
        if case .installing = self { return true }
        return false
    }
}

@MainActor @Observable
final class NotebookStore {
    let settings: AppSettings
    private let procGuard = NotebookProcessGuard()
    private let installProcGuard = NotebookProcessGuard()
    private var launchGeneration: UInt64 = 0
    private var loadGeneration: UInt64 = 0
    private var committedLoadRevision: UInt64 = 0
    private var importGeneration: UInt64 = 0
    private var installGeneration: UInt64 = 0
    private var hubPreviewGeneration: UInt64 = 0
    private var wasmCheckGeneration: UInt64 = 0
    private var airlockStageGeneration: UInt64 = 0
    private var inFlightCount = 0
    var isBusy: Bool { inFlightCount > 0 }

    var snapshot: NotebookLibrarySnapshotDTO?
    var selectedNotebookID: String? {
        didSet {
            if oldValue != selectedNotebookID {
                wasmCheckGeneration &+= 1
                airlockStageGeneration &+= 1
                invalidateHubPreview()
                wasmReport = nil
                lastExport = nil
                lastAirlockStage = nil
                errorText = nil
                runtimeSetupSpec = nil
            }
        }
    }
    var inspectorTab: NotebookInspectorTab = .runtime
    var showInspector = false
    var newNotebookTitle = ""
    var newDependencySpec = ""
    var hubURLDraft = "" {
        didSet { if oldValue != hubURLDraft { invalidateHubPreview() } }
    }
    var hubProjectDraft = "" {
        didSet { if oldValue != hubProjectDraft { invalidateHubPreview() } }
    }
    var hubKeychainTokenSaved = false
    var hubDisclosurePreview: HubDisclosurePreviewDTO?

    var activeLaunchSpec: MarimoLaunchSpecDTO?
    var activeEditorURL: URL?
    var runtimeSetupSpec: MarimoLaunchSpecDTO?
    var runtimeInstallState: NotebookRuntimeInstallState = .idle
    var wasmReport: WasmCompatibilityReportDTO?
    var lastExport: NotebookExportOutcomeDTO?
    var lastAirlockStage: StagedSciencePayloadDTO?
    var errorText: String? {
        didSet { if errorText != nil { noticeText = nil } }
    }
    var noticeText: String? {
        didSet { if noticeText != nil { errorText = nil } }
    }

    private func setError(_ message: String) { errorText = message }
    func setNotice(_ message: String) { noticeText = message }

    private func invalidateHubPreview() {
        hubPreviewGeneration &+= 1
        hubDisclosurePreview = nil
    }

    init(settings: AppSettings) { self.settings = settings }

    var pinnedMarimoVersion: String {
        NotebookLaunchDefaults.sanitizedVersion(snapshot?.pinnedMarimoVersion)
    }

    var marimoInstallCommand: String {
        Self.locateUVBinary() != nil
            ? "uv tool install marimo==\(pinnedMarimoVersion)"
            : "python3 -m pip install marimo==\(pinnedMarimoVersion)"
    }

    var marimoSourceURL: URL {
        URL(string: "https://pypi.org/project/marimo/\(pinnedMarimoVersion)/")
            ?? URL(string: "https://pypi.org/project/marimo/")!
    }

    private var isPrivateCloudBlocked: Bool {
        settings.offlineSessionEnforced || settings.effectiveSecurityProfile != .privateCloud
    }

    var runtimeInstallBlockedReason: String? {
        if isPrivateCloudBlocked {
            return "Offline, Local-only, and Anon-only modes block direct package downloads. "
                + "Allow Private Cloud in Settings to install automatically, or copy the command below."
        }
        if Self.locateUVBinary() == nil && Self.locatePythonBinary() == nil {
            return "Python 3 or uv is required to install the Notebook Runtime automatically. "
                + "Copy the command below after installing uv or Python."
        }
        return nil
    }

    var globalNetworkSummary: String { ScienceUI.globalNetworkSummary(settings: settings) }

    func isStarting(docID: String) -> Bool {
        activeLaunchSpec?.documentId == docID && activeEditorURL == nil
    }

    func isRunning(docID: String) -> Bool {
        activeLaunchSpec?.documentId == docID && activeEditorURL != nil
    }

    func hubPublishBlockedReason(
        for doc: NotebookDocumentDTO,
        hubCfg: MarimoHubConfigDTO?
    ) -> (message: String, needsSettings: Bool)? {
        if isPrivateCloudBlocked {
            return ("marimoHub sync requires Allow all in Security Settings (currently \(globalNetworkSummary)).", true)
        }
        let hasURL = !hubURLDraft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            || !(doc.remoteHubUrl?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ?? true)
            || hubCfg?.configured == true
        if !hasURL {
            return ("Enter and save your self-hosted marimoHub URL above first.", false)
        }
        return nil
    }

    static func preferredRunMode(for doc: NotebookDocumentDTO) -> (NotebookTrustOption, NotebookRuntimeOption) {
        let pair = NotebookLaunchDefaults.defaultMode(
            origin: doc.provenance.origin,
            trustState: doc.trustState,
            runtimeKind: doc.runtimeKind,
            dependencies: doc.dependencies
        )
        return (
            NotebookTrustOption(rawValue: pair.trust) ?? .wasm,
            NotebookRuntimeOption(rawValue: pair.runtime) ?? .wasm
        )
    }

    func handlePolicyChange() {
        invalidateHubPreview()
        guard isPrivateCloudBlocked else { return }
        cancelRuntimeInstall()
        guard let spec = activeLaunchSpec else { return }
        let activeDoc = snapshot?.notebooks.first { $0.documentId == spec.documentId }
        if activeDoc == nil || activeDoc?.networkPolicy != .off {
            stopActiveSession()
            setNotice("Stopped notebook session because offline or local-only mode was turned on.")
        }
    }
    var dataDir: String { Launch.layout.support.path }

    private func call<R: Decodable & Sendable>(
        _ op: String,
        _ params: [String: Any],
        preserveError: Bool = false
    ) async -> R? {
        inFlightCount += 1
        if !preserveError { errorText = nil }
        defer { inFlightCount = max(0, inFlightCount - 1) }
        do {
            var withDir = params
            withDir["dataDir"] = dataDir
            return try await ScienceFFI.call(op, withDir)
        } catch {
            setError(error.localizedDescription)
            return nil
        }
    }

    @discardableResult
    private func mutateAndReload<R: Decodable & Sendable>(
        _ op: String,
        _ params: [String: Any],
        selecting docID: String? = nil,
        notice: String? = nil
    ) async -> R? {
        guard let result: R = await call(op, params) else { return nil }
        if let notice { setNotice(notice) }
        await loadSnapshot(selecting: docID)
        return result
    }

    private func syncInterrupt(docID: String) async {
        let _: NotebookDocumentDTO? = await call("notebooks.interrupt", ["documentId": docID], preserveError: true)
        await loadSnapshot(selecting: selectedNotebookID)
    }

    func loadSnapshot(selecting preferredID: String? = nil) async {
        loadGeneration &+= 1
        let gen = loadGeneration
        let targetRev = committedLoadRevision &+ 1
        guard let snap: NotebookLibrarySnapshotDTO = await call("notebooks.snapshot", [:], preserveError: true),
              gen == loadGeneration,
              targetRev > committedLoadRevision else { return }
        committedLoadRevision = targetRev
        snapshot = snap
        hubKeychainTokenSaved = ProviderKeychain.marimoHub.hasSync()
        if let hub = snap.hubConfig, hub.configured {
            if hubURLDraft.isEmpty { hubURLDraft = hub.hubUrl }
            if hubProjectDraft.isEmpty { hubProjectDraft = hub.defaultProject }
        }
        if let preferredID {
            selectedNotebookID = preferredID
        } else if selectedNotebookID == nil || !snap.notebooks.contains(where: { $0.documentId == selectedNotebookID }) {
            selectedNotebookID = snap.notebooks.first?.documentId
        }
    }

    func createNotebook(title: String? = nil) async {
        let chosen = (title ?? newNotebookTitle).trimmingCharacters(in: .whitespacesAndNewlines)
        let args: [String: Any] = ["title": chosen.isEmpty ? "Local Analysis Notebook" : chosen, "origin": "library"]
        if let doc: NotebookDocumentDTO = await call("notebooks.create", args) {
            newNotebookTitle = ""
            setNotice("Created '\(doc.title)'.")
            await loadSnapshot(selecting: doc.documentId)
        }
    }

    var hasLocalMarimoBinary: Bool { locateMarimoBinary() != nil }

    func createFromTemplate(_ templateID: String, title: String? = nil) async {
        var args: [String: Any] = ["templateId": templateID]
        if let title, !title.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            args["title"] = title
        }
        if let doc: NotebookDocumentDTO = await call("notebooks.create_from_template", args) {
            setNotice("Opened ‘\(doc.title)’.")
            await loadSnapshot(selecting: doc.documentId)
            if hasLocalMarimoBinary && selectedNotebookID == doc.documentId {
                await runNotebook(doc)
            }
        }
    }

    func importNotebookFromPanel() async {
        guard let url = CloakFilePanel.pickModal(CloakFilePanel.open(
            prompt: "Import Notebook",
            types: [UTType(filenameExtension: "ipynb") ?? .json, UTType.pythonScript]
        )) else { return }
        importGeneration &+= 1
        let gen = importGeneration
        let isPython = url.pathExtension.lowercased() == "py"
        let readResult = await Task.detached(priority: .userInitiated) {
            SafeLocalFileReader.readUTF8(url: url, maxBytes: SafeLocalFileReader.defaultMaxBytes)
        }.value
        guard gen == importGeneration else { return }
        let raw: String
        switch readResult {
        case .success(let text): raw = text
        case .failure(let err):
            errorText = err.message(fileName: url.lastPathComponent, kindLabel: isPython ? ".py import" : ".ipynb import")
            return
        }
        let op = isPython ? "notebooks.import_py" : "notebooks.import_ipynb"
        let key = isPython ? "pythonSource" : "ipynbJson"
        let args: [String: Any] = ["title": url.deletingPathExtension().lastPathComponent, key: raw]
        if let doc: NotebookDocumentDTO = await call(op, args) {
            noticeText = doc.conversionWarnings.isEmpty
                ? "Imported '\(doc.title)'."
                : "Imported '\(doc.title)' (\(ScienceUI.plural(doc.conversionWarnings.count, "warning", "warnings")))."
            await loadSnapshot(selecting: doc.documentId)
        }
    }

    @discardableResult
    func updateTrustAndRuntime(
        docID: String,
        trust: NotebookTrustOption,
        runtime: NotebookRuntimeOption,
        network: NotebookNetworkPolicyDTO = .off
    ) async -> Bool {
        if activeLaunchSpec?.documentId == docID {
            let cur = snapshot?.notebooks.first(where: { $0.documentId == docID })
            let changed = cur == nil
                || cur?.trustState != trust.rawValue
                || cur?.runtimeKind != runtime.rawValue
                || cur?.networkPolicy != network
            if trust == .sourceOnly || changed {
                await stopActiveSessionAndSync()
            }
        }
        let netVal: Any = switch network {
        case .off: "off"
        case .userApproved: "userApproved"
        case .approvedDomains(let d): ["approvedDomains": d]
        }
        let args: [String: Any] = [
            "documentId": docID, "trustState": trust.rawValue, "runtimeKind": runtime.rawValue,
            "securityProfile": settings.effectiveSecurityProfile.rawValue,
            "offlineSessionEnforced": settings.offlineSessionEnforced, "networkPolicy": netVal,
        ]
        if let _: NotebookDocumentDTO = await call("notebooks.set_trust_and_runtime", args) {
            await loadSnapshot(selecting: docID)
            return true
        }
        return false
    }

    /// Single-click privacy-first Run CTA: selects the safest compatible runtime automatically and starts the notebook.
    func runNotebook(_ doc: NotebookDocumentDTO) async {
        if doc.trustState == "sourceOnly" {
            let (trust, runtime) = Self.preferredRunMode(for: doc)
            let updated = await updateTrustAndRuntime(docID: doc.documentId, trust: trust, runtime: runtime, network: doc.networkPolicy)
            guard updated else { return }
        }
        await launchEmbeddedEditor(docID: doc.documentId)
    }

    func applyAgentPreset(docID: String, preset: String) async {
        let isSuggest = preset == "suggest", isDrive = preset == "drive"
        let perm: [String: Any] = [
            "readSource": true, "proposeEdits": isSuggest || isDrive, "commitEdits": isDrive,
            "runCells": isDrive, "installPackages": false, "readGrantedFiles": isDrive, "publish": false,
        ]
        let _: NotebookDocumentDTO? = await mutateAndReload(
            "notebooks.set_agent_permission", ["documentId": docID, "permission": perm],
            selecting: docID, notice: "Agent access set to \(preset.capitalized)."
        )
    }

    private func authenticateOwner(reason: String) async -> Bool {
        inFlightCount += 1
        defer { inFlightCount = max(0, inFlightCount - 1) }
        return await ScienceUI.authenticateOwner(reason: reason) { setError($0) }
    }

    func saveHubConfiguration(token: String?) async -> Bool {
        let url = hubURLDraft.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !url.isEmpty else { return false }
        let cleanTok = token?.trimmingCharacters(in: .whitespacesAndNewlines)
        guard await authenticateOwner(reason: "Save self-hosted marimoHub connection (\(url))") else {
            return false
        }
        let args: [String: Any] = [
            "hubUrl": url,
            "defaultProject": ScienceUI.nonEmpty(hubProjectDraft, "default"),
            "tokenTtlSecs": 3600,
        ]
        if let cfg: MarimoHubConfigDTO = await call("notebooks.hub_configure", args) {
            if let cleanTok, !cleanTok.isEmpty {
                do {
                    try await ProviderKeychain.marimoHub.store(cleanTok)
                    hubKeychainTokenSaved = true
                } catch {
                    errorText = "Saved Hub URL, but failed to store token in macOS Keychain (\(error))."
                    return false
                }
            }
            hubURLDraft = cfg.hubUrl
            hubProjectDraft = cfg.defaultProject
            noticeText = cleanTok?.isEmpty == false
                ? "Saved self-hosted marimoHub config for \(cfg.hubUrl) (token encrypted in macOS Keychain)."
                : "Saved self-hosted marimoHub config for \(cfg.hubUrl)."
            await loadSnapshot(selecting: selectedNotebookID)
            return true
        }
        return false
    }

    func clearHubToken() async {
        guard await authenticateOwner(reason: "Clear saved marimoHub credential") else { return }
        do {
            try await ProviderKeychain.marimoHub.remove()
            hubKeychainTokenSaved = false
        } catch {
            errorText = "Failed to remove marimoHub token from macOS Keychain (\(error))."
            return
        }
        let _: MarimoHubConfigDTO? = await mutateAndReload(
            "notebooks.hub_clear_token", [:], selecting: selectedNotebookID, notice: "Cleared saved marimoHub token."
        )
    }

    private func buildHubDisclosureContext(docID: String) async -> (terms: [String], corpus: [[String]]) {
        let doc = snapshot?.notebooks.first { $0.documentId == docID }
        let fallbackProbe = [
            doc?.title ?? "",
            hubProjectDraft,
            (doc?.cells.map(\.code).joined(separator: "\n") ?? ""),
        ].joined(separator: "\n")
        return await ScienceUI.buildDisclosureContext(
            settings: settings, probeText: fallbackProbe, sourcePath: doc?.sourcePath
        )
    }

    private func hubPolicyArgs(
        docID: String,
        ctx: (terms: [String], corpus: [[String]]),
        extra: [String: Any] = [:]
    ) -> [String: Any] {
        var args: [String: Any] = [
            "documentId": docID,
            "securityProfile": settings.effectiveSecurityProfile.rawValue,
            "offlineSessionEnforced": settings.offlineSessionEnforced,
            "privateTerms": ctx.terms,
            "privateCorpus": ctx.corpus,
        ]
        for (k, v) in extra { args[k] = v }
        return args
    }

    func previewHubPublish(docID: String) async {
        hubPreviewGeneration &+= 1
        let gen = hubPreviewGeneration
        let ctx = await buildHubDisclosureContext(docID: docID)
        guard gen == hubPreviewGeneration, selectedNotebookID == docID else { return }
        var extra: [String: Any] = [:]
        let u = hubURLDraft.trimmingCharacters(in: .whitespacesAndNewlines)
        if !u.isEmpty { extra["hubUrl"] = u }
        let p = hubProjectDraft.trimmingCharacters(in: .whitespacesAndNewlines)
        if !p.isEmpty { extra["remoteProject"] = p }
        let args = hubPolicyArgs(docID: docID, ctx: ctx, extra: extra)
        if let prev: HubDisclosurePreviewDTO = await call("notebooks.hub_preview_publish", args),
           gen == hubPreviewGeneration,
           selectedNotebookID == docID {
            hubDisclosurePreview = prev
        }
    }

    func proposeHubPublish(docID: String) async {
        guard let reviewedPreview = hubDisclosurePreview, reviewedPreview.readyForPublish else {
            setError("Run Review What Leaves Mac first so Cloak can bind your proposal to the exact reviewed payload.")
            return
        }
        let ctx = await buildHubDisclosureContext(docID: docID)
        let args = hubPolicyArgs(docID: docID, ctx: ctx, extra: [
            "hubUrl": reviewedPreview.hubUrl,
            "remoteProject": reviewedPreview.remoteProject,
            "expectedPayloadSha256": reviewedPreview.payloadSha256,
        ])
        if let prop: NotebookPublishProposalDTO = await call("notebooks.hub_propose_publish", args) {
            invalidateHubPreview()
            setNotice("Queued marimoHub publish proposal (sha256 \(prop.payloadSha256.prefix(12))…) for approval.")
            await loadSnapshot(selecting: docID)
        }
    }

    func approvePublishProposal(docID: String, proposal: NotebookPublishProposalDTO) async {
        guard await authenticateOwner(
            reason: "Approve publishing notebook to \(proposal.hubUrl) (sha256:\(proposal.payloadSha256.prefix(12)))"
        ) else { return }
        let ctx = await buildHubDisclosureContext(docID: docID)
        let args = hubPolicyArgs(docID: docID, ctx: ctx, extra: [
            "proposalId": proposal.proposalId,
            "expectedPayloadSha256": proposal.payloadSha256,
        ])
        if let updated: NotebookPublishProposalDTO = await call("notebooks.hub_approve_publish", args) {
            noticeText = updated.transportNote
            await loadSnapshot(selecting: docID)
        }
    }

    func dismissPublishProposal(docID: String, proposalID: String) async {
        let _: NotebookDocumentDTO? = await mutateAndReload(
            "notebooks.hub_dismiss_publish", ["documentId": docID, "proposalId": proposalID],
            selecting: docID, notice: "Dismissed marimoHub publish proposal."
        )
    }

    func addDependency(docID: String) async {
        let pkg = newDependencySpec.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !pkg.isEmpty else { return }
        wasmCheckGeneration &+= 1
        wasmReport = nil
        invalidateHubPreview()
        if let _: NotebookDocumentDTO = await mutateAndReload(
            "notebooks.add_dependency", ["documentId": docID, "packageSpec": pkg],
            selecting: docID, notice: "Added package '\(pkg)'."
        ) {
            newDependencySpec = ""
        }
    }

    func attachReadOnlyFile(docID: String) async {
        guard let url = CloakFilePanel.pickModal(CloakFilePanel.open(prompt: "Grant Read-Only Access")) else { return }
        invalidateHubPreview()
        let args: [String: Any] = ["documentId": docID, "sourcePath": url.path, "label": url.lastPathComponent, "readOnly": true]
        let _: NotebookFileGrantDTO? = await mutateAndReload(
            "notebooks.attach_file", args, selecting: docID, notice: "Granted read-only access to '\(url.lastPathComponent)'."
        )
    }

    func launchEmbeddedEditor(docID: String, readOnlyApp: Bool = false) async {
        await stopActiveSessionAndSync()
        runtimeSetupSpec = nil
        noticeText = nil
        launchGeneration &+= 1
        let myGen = launchGeneration
        let runToken = procGuard.beginRun()
        let docTitle = snapshot?.notebooks.first(where: { $0.documentId == docID })?.title ?? "Notebook"
        let args: [String: Any] = [
            "documentId": docID, "securityProfile": settings.effectiveSecurityProfile.rawValue,
            "offlineSessionEnforced": settings.offlineSessionEnforced, "readOnlyApp": readOnlyApp, "port": 0,
        ]
        guard let spec: MarimoLaunchSpecDTO = await call("notebooks.prepare_launch", args),
              myGen == launchGeneration,
              !procGuard.isCancelled(token: runToken) else { return }
        guard let bin = locateMarimoBinary() else {
            if selectedNotebookID == docID {
                runtimeSetupSpec = spec
            }
            return
        }
        let proc = Process()
        proc.executableURL = bin
        proc.arguments = spec.args
        proc.currentDirectoryURL = URL(fileURLWithPath: spec.workspaceDir)
        var env = spec.env
        let binDir = bin.deletingLastPathComponent().path
        let basePath = env["PATH"] ?? "/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin"
        if !basePath.split(separator: ":").contains(Substring(binDir)) { env["PATH"] = "\(binDir):\(basePath)" }
        proc.environment = env
        proc.standardInput = FileHandle.nullDevice
        proc.standardOutput = FileHandle.nullDevice
        proc.standardError = FileHandle.nullDevice
        let guardRef = procGuard
        proc.terminationHandler = { [weak self] finished in
            let status = finished.terminationStatus
            let wasActive = guardRef.isSame(finished)
            guardRef.clearIfSame(finished)
            guard wasActive else { return }
            Task { @MainActor [weak self] in
                guard let self else { return }
                let stoppedDocID = self.activeLaunchSpec?.documentId
                self.activeEditorURL = nil
                self.activeLaunchSpec = nil
                if let stoppedDocID {
                    await self.syncInterrupt(docID: stoppedDocID)
                }
                if status != 0 {
                    let cleanName = ScienceUI.singleLine(docTitle, "Notebook")
                    self.setNotice("‘\(cleanName)’ stopped (exit code \(status)). Your file is saved.")
                }
            }
        }
        do {
            try proc.run()
            guard procGuard.registerOrKill(proc, token: runToken) else { return }
            activeLaunchSpec = spec
            setNotice("Starting notebook at 127.0.0.1:\(spec.port)…")
            let ready = await Self.waitForLoopbackPort(UInt16(clamping: spec.port), process: proc)
            guard myGen == launchGeneration, procGuard.isSame(proc) else { return }
            if ready && proc.isRunning {
                activeEditorURL = URL(string: spec.loopbackUrl)
                runtimeSetupSpec = nil
                noticeText = nil
                let _: NotebookExecutionRecordDTO? = await call("notebooks.record_session_start", [
                    "documentId": docID,
                    "securityProfile": settings.effectiveSecurityProfile.rawValue,
                    "offlineSessionEnforced": settings.offlineSessionEnforced,
                ], preserveError: true)
                await loadSnapshot(selecting: selectedNotebookID)
            } else if proc.isRunning {
                await stopActiveSessionAndSync()
                setError("Notebook took too long to start locally on 127.0.0.1:\(spec.port). Try clicking Run again.")
            } else {
                activeLaunchSpec = nil
                activeEditorURL = nil
            }
        } catch {
            activeLaunchSpec = nil
            activeEditorURL = nil
            setError(error.localizedDescription)
        }
    }

    func openLoopbackInBrowser(spec: MarimoLaunchSpecDTO) {
        guard let url = NotebookLaunchDefaults.validatedLoopbackURL(
            loopbackURL: spec.loopbackUrl,
            port: spec.port,
            isRunning: activeEditorURL != nil
        ) else { return }
        NSWorkspace.shared.open(url)
    }

    func installNotebookRuntime(autoLaunchDocID: String? = nil) async {
        if let blocked = runtimeInstallBlockedReason {
            runtimeInstallState = .failed(message: blocked)
            return
        }
        cancelRuntimeInstall()
        installGeneration &+= 1
        let gen = installGeneration
        let runToken = installProcGuard.beginRun()
        let version = pinnedMarimoVersion
        let packDir = Launch.layout.support.appendingPathComponent("runtime-packs/python-notebook")
        let installGuard = installProcGuard

        runtimeInstallState = .installing(phase: "Creating isolated Notebook Runtime…")
        let outcome = await Task.detached(priority: .userInitiated) {
            Result { try Self.runPackInstall(packDir: packDir, version: version, procGuard: installGuard, token: runToken) }
        }.value

        guard gen == installGeneration, !installProcGuard.isCancelled(token: runToken) else { return }
        switch outcome {
        case .success:
            runtimeInstallState = .installed(version: version)
            runtimeSetupSpec = nil
            if let docID = autoLaunchDocID, selectedNotebookID == docID {
                await launchEmbeddedEditor(docID: docID)
            }
        case .failure(let err):
            runtimeInstallState = .failed(message: err.localizedDescription)
        }
    }

    func cancelRuntimeInstall() {
        installGeneration &+= 1
        installProcGuard.cancelAndTerminate()
        if runtimeInstallState.isInstalling {
            runtimeInstallState = .idle
        }
    }

    nonisolated static func installPythonPackages(
        in dir: URL, packages: [String], run: (String, String, [String]) throws -> Void
    ) throws {
        let python = dir.appending(path: "bin/python").path
        if let uv = locateUVBinary() {
            try run("Preparing Python…", uv.path, ["venv", "--allow-existing", dir.path])
            try run("Installing dependencies…", uv.path, ["pip", "install", "--python", python] + packages)
        } else if let py = locatePythonBinary() {
            try run("Preparing Python…", py.path, ["-I", "-m", "venv", "--copies", dir.path])
            try run("Installing dependencies…", python, ["-I", "-m", "pip", "install"] + packages)
        } else {
            throw WorkspaceStop("Install uv or Python 3 to continue.")
        }
    }

    private nonisolated static func runPackInstall(
        packDir: URL,
        version: String,
        procGuard: NotebookProcessGuard,
        token: UInt64
    ) throws {
        if procGuard.isCancelled(token: token) { throw CancellationError() }
        let fm = FileManager.default
        let tmpDir = packDir.appendingPathComponent("tmp-\(UUID().uuidString)")
        let pythonDir = packDir.appendingPathComponent("uv-python")
        for folder in [packDir.deletingLastPathComponent(), packDir, pythonDir, tmpDir] {
            try VerifiedScriptEnvelope.ensureOwnerOnlyDirectory(folder)
        }
        let installedMarimo = packDir.appendingPathComponent("bin/marimo").path
        defer { try? fm.removeItem(at: tmpDir) }

        let cleanEnv: [String: String] = [
            "HOME": packDir.path,
            "TMPDIR": tmpDir.path,
            "UV_NO_CONFIG": "1",
            "UV_PYTHON_INSTALL_DIR": pythonDir.path,
            "PIP_CONFIG_FILE": "/dev/null",
            "PIP_DISABLE_PIP_VERSION_CHECK": "1",
            "UV_CACHE_DIR": tmpDir.appendingPathComponent("uv-cache").path,
            "PIP_CACHE_DIR": tmpDir.appendingPathComponent("pip-cache").path,
            "PATH": "/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:\(NSHomeDirectory())/.local/bin",
            "LANG": "en_US.UTF-8",
        ]

        try installPythonPackages(in: packDir, packages: ["marimo==\(version)"]) { _, command, args in
            try runStep(executable: URL(fileURLWithPath: command), args: args, env: cleanEnv, procGuard: procGuard, token: token)
        }
        guard fm.isExecutableFile(atPath: installedMarimo) else {
            throw WorkspaceStop("Install finished, but marimo was not found in the runtime pack.")
        }
    }

    private nonisolated static func runStep(
        executable: URL,
        args: [String],
        env: [String: String],
        procGuard: NotebookProcessGuard,
        token: UInt64
    ) throws {
        let proc = Process()
        proc.executableURL = executable
        proc.arguments = args
        proc.environment = env
        proc.standardInput = FileHandle.nullDevice
        proc.standardOutput = FileHandle.nullDevice
        let errPipe = Pipe()
        proc.standardError = errPipe
        try procGuard.start(proc, token: token)
        // Drain stderr with a strict 64 KiB rolling cap so large output cannot bloat RAM or block the child.
        let maxStderrBytes = 64 * 1024
        var errTail = Data()
        let reader = errPipe.fileHandleForReading
        while let chunk = try? reader.read(upToCount: 4096), !chunk.isEmpty {
            if errTail.count + chunk.count <= maxStderrBytes {
                errTail.append(chunk)
            } else if chunk.count >= maxStderrBytes {
                errTail = Data(chunk.suffix(maxStderrBytes))
            } else {
                let drop = errTail.count + chunk.count - maxStderrBytes
                errTail.removeFirst(drop)
                errTail.append(chunk)
            }
        }
        proc.waitUntilExit()
        procGuard.clearIfSame(proc)
        if procGuard.isCancelled(token: token) { throw CancellationError() }
        guard proc.terminationStatus == 0 else {
            let tail = String(data: errTail.suffix(400), encoding: .utf8)?
                .trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            let detail = tail.isEmpty ? "exit code \(proc.terminationStatus)" : tail
            throw WorkspaceStop("Runtime install failed: \(detail)")
        }
    }

    func interruptActiveRun(docID: String) async {
        stopActiveSession(markInterrupted: false)
        let _: NotebookDocumentDTO? = await mutateAndReload(
            "notebooks.interrupt", ["documentId": docID], selecting: docID, notice: "Stopped notebook. Your file is saved."
        )
    }

    func stopActiveSession(markInterrupted: Bool = true) {
        let stoppedDocID = activeLaunchSpec?.documentId
        launchGeneration &+= 1
        activeEditorURL = nil
        activeLaunchSpec = nil
        procGuard.terminate()
        if markInterrupted, let stoppedDocID {
            Task { @MainActor [weak self] in await self?.syncInterrupt(docID: stoppedDocID) }
        }
    }

    private func stopActiveSessionAndSync(markInterrupted: Bool = true) async {
        let stoppedDocID = activeLaunchSpec?.documentId
        stopActiveSession(markInterrupted: false)
        if markInterrupted, let stoppedDocID {
            await syncInterrupt(docID: stoppedDocID)
        }
    }

    func handleWebViewRecovery(docID: String, reason: String) {
        setError(reason)
        if activeLaunchSpec?.documentId == docID {
            stopActiveSession()
        }
    }

    private static func waitForLoopbackPort(_ port: UInt16, process: Process) async -> Bool {
        guard port > 0 else { return false }
        for _ in 0..<100 {
            if Task.isCancelled || !process.isRunning { return false }
            let open = await Task.detached(priority: .userInitiated) { isLoopbackPortOpen(port) }.value
            if open && process.isRunning { return true }
            try? await Task.sleep(for: .milliseconds(100))
        }
        return false
    }

    private nonisolated static func isLoopbackPortOpen(_ port: UInt16) -> Bool {
        let fd = Darwin.socket(AF_INET, SOCK_STREAM, 0)
        guard fd >= 0 else { return false }
        defer { Darwin.close(fd) }
        var tv = timeval(tv_sec: 0, tv_usec: 150_000)
        _ = withUnsafePointer(to: &tv) { ptr in
            setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, ptr, socklen_t(MemoryLayout<timeval>.size))
        }
        var addr = sockaddr_in()
        addr.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
        addr.sin_family = sa_family_t(AF_INET)
        addr.sin_port = port.bigEndian
        addr.sin_addr = in_addr(s_addr: inet_addr("127.0.0.1"))
        return withUnsafePointer(to: &addr) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                Darwin.connect(fd, $0, socklen_t(MemoryLayout<sockaddr_in>.size))
            }
        } == 0
    }

    func checkWasm(docID: String) async {
        wasmCheckGeneration &+= 1
        let gen = wasmCheckGeneration
        if let report: WasmCompatibilityReportDTO = await call("notebooks.check_wasm", ["documentId": docID]),
           gen == wasmCheckGeneration,
           selectedNotebookID == docID {
            wasmReport = report
        }
    }

    func exportNotebook(docID: String, format: String) async {
        if let out: NotebookExportOutcomeDTO = await call("notebooks.export", ["documentId": docID, "format": format]) {
            if selectedNotebookID == docID {
                lastExport = out
            }
            setNotice("Exported \(format) (\(ScienceUI.fileSize(UInt64(max(0, out.byteLen))))) to \(out.outputPath).")
        }
    }

    func proposeSampleAgentEdit(doc: NotebookDocumentDTO) async {
        let targetCell = doc.cells.first(where: { $0.cellType == "python" }) ?? doc.cells.last
        let cellID = targetCell?.cellId ?? "cell-2"
        let base = targetCell?.code ?? "import marimo as mo"
        let proposed = base + "\n# Agent suggestion: log ensemble RMSD quantile summary locally\n_rmsd_summary = {\"median_A\": 1.42, \"p95_A\": 2.18, \"network\": \"off\"}\nmo.md(f\"**Local RMSD Summary:** median `{_rmsd_summary['median_A']} Å` · p95 `{_rmsd_summary['p95_A']} Å`\")"
        let args: [String: Any] = [
            "documentId": doc.documentId,
            "cellId": cellID,
            "code": proposed,
            "rationale": "Add reproducible local RMSD summary readout (zero outbound network).",
            "proposedBy": "Claude Code (via Cloak MCP)",
        ]
        let _: ProposedCellEditDTO? = await mutateAndReload(
            "notebooks.propose_edit", args, selecting: doc.documentId, notice: "Queued agent edit on '\(cellID)' for your review."
        )
    }

    func commitProposal(docID: String, proposalID: String) async {
        wasmCheckGeneration &+= 1
        invalidateHubPreview()
        if let doc: NotebookDocumentDTO = await call("notebooks.commit_edit", ["documentId": docID, "proposalId": proposalID]) {
            setNotice("Applied edit (rev \(doc.localDocumentRevision)).")
            await loadSnapshot(selecting: docID)
        }
    }

    func dismissProposal(docID: String, proposalID: String) async {
        let _: NotebookDocumentDTO? = await mutateAndReload(
            "notebooks.dismiss_edit", ["documentId": docID, "proposalId": proposalID],
            selecting: docID, notice: "Dismissed suggested edit."
        )
    }

    func commitAllProposals(docID: String) async {
        wasmCheckGeneration &+= 1
        invalidateHubPreview()
        if let doc: NotebookDocumentDTO = await call("notebooks.commit_all_edits", ["documentId": docID]) {
            setNotice("Applied all suggested edits (rev \(doc.localDocumentRevision)).")
            await loadSnapshot(selecting: docID)
        }
    }

    func dismissAllProposals(docID: String) async {
        let _: NotebookDocumentDTO? = await mutateAndReload(
            "notebooks.dismiss_all_edits", ["documentId": docID],
            selecting: docID, notice: "Dismissed all suggested edits."
        )
    }

    func stageNotebookToMoleculeAirlock(doc: NotebookDocumentDTO, labID: String = "mol-local-draft-lab") async {
        guard let sourcePath = doc.sourcePath, !sourcePath.isEmpty else {
            setError("Notebook durable .py path is unavailable in preview mode.")
            return
        }
        airlockStageGeneration &+= 1
        let gen = airlockStageGeneration
        let ctx = await buildHubDisclosureContext(docID: doc.documentId)
        guard gen == airlockStageGeneration, selectedNotebookID == doc.documentId else { return }
        let fileName = URL(fileURLWithPath: sourcePath).lastPathComponent
        var args: [String: Any] = [
            "labId": labID,
            "fileName": fileName.isEmpty ? "\(doc.documentId).py" : fileName,
            "mimeType": "text/plain",
            "sourcePath": sourcePath,
        ]
        if !ctx.terms.isEmpty { args["privateTerms"] = ctx.terms }
        if !ctx.corpus.isEmpty { args["privateCorpus"] = ctx.corpus }
        if let staged: StagedSciencePayloadDTO = await call("molecule.stage_upload", args),
           gen == airlockStageGeneration,
           selectedNotebookID == doc.documentId {
            lastAirlockStage = staged
            let scan = staged.disclosure?.leakScan
            let secrets = scan?.secretCount ?? 0
            let pii = scan?.piiCount ?? 0
            let terms = scan?.privateTermHits.count ?? 0
            let corpus = scan?.corpusOverlapHits.count ?? 0
            setNotice(staged.readyForReview
                ? "Ready for Molecule Lab: \(staged.fileName) passed IP X-Ray. Open Work → Bio → Labs to approve."
                : "Held back \(staged.fileName): \(secrets) secret(s), \(pii) PII, \(terms) private-term, \(corpus) corpus match(es).")
        }
    }

    private nonisolated static func firstExecutable(in paths: [String]) -> URL? {
        paths.first(where: { FileManager.default.isExecutableFile(atPath: $0) }).map { URL(fileURLWithPath: $0) }
    }

    private func locateMarimoBinary() -> URL? {
        Self.firstExecutable(in: ScienceUI.marimoCandidatePaths(supportPath: dataDir, homeDir: NSHomeDirectory()))
    }

    /// Bootstrap binaries MUST live outside `runtime-packs/python-notebook` so retries never overwrite their own interpreter.
    private nonisolated static func locateUVBinary() -> URL? {
        firstExecutable(in: ["\(NSHomeDirectory())/.local/bin/uv", "/opt/homebrew/bin/uv", "/usr/local/bin/uv"])
    }

    private nonisolated static func locatePythonBinary() -> URL? {
        firstExecutable(in: ["/opt/homebrew/bin/python3", "/usr/local/bin/python3", "/usr/bin/python3"])
    }
}
