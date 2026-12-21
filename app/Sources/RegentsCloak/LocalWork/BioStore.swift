import AppKit
import CloakChat
import CloakControl
import CloakDoor
import CloakFFI
import CloakSupervisor
import Combine
import CryptoKit
import Darwin
import Foundation
import Observation
import SwiftUI

extension Notification.Name {
    static let cloakScienceDomainUpdated = Notification.Name("sh.regents.cloak.scienceDomainUpdated")
}

struct BioAgentWorkflowSpec: Identifiable, Sendable {
    let id: String
    let title: String
    let summary: String
    let prompt: String
}

enum ScienceFFI {
    @MainActor
    static func call<R: Decodable & Sendable>(_ op: String, _ params: [String: Any]) async throws -> R {
        let rawData = try JSONSerialization.data(withJSONObject: params, options: [])
        let rawJSON = String(data: rawData, encoding: .utf8) ?? "{}"
        let outData = try await Task.detached(priority: .userInitiated) {
            try CloakFFI.invokeRawJSONData(op, rawParamsJSON: rawJSON)
        }.value
        return try JSONDecoder().decode(R.self, from: outData)
    }
}

enum ScienceUI {
    static func nonEmpty(_ raw: String, _ fallback: String) -> String {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? fallback : trimmed
    }

    /// Collapses embedded newlines/tabs and repeated spaces for single-line headings and table rows.
    static func singleLine(_ raw: String, _ fallback: String) -> String {
        let collapsed = raw
            .components(separatedBy: .whitespacesAndNewlines)
            .filter { !$0.isEmpty }
            .joined(separator: " ")
        return collapsed.isEmpty ? fallback : collapsed
    }

    /// Joins non-empty segments cleanly without orphaned separators.
    static func joinedNonEmpty(_ parts: [String], separator: String = " · ") -> String {
        parts
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { !$0.isEmpty }
            .joined(separator: separator)
    }

    static func plural(_ count: Int, _ singular: String, _ pluralWord: String) -> String {
        "\(count.formatted()) \(count == 1 ? singular : pluralWord)"
    }

    /// Compact count formatter for headers/cards (`1.3M`, `12.8K`) while keeping `0..9,999` exact.
    static func compactCount(_ count: Int) -> String {
        let absVal = abs(count)
        let sign = count < 0 ? "-" : ""
        if absVal >= 1_000_000 {
            return "\(sign)\((Double(absVal) / 1_000_000.0).formatted(.number.precision(.fractionLength(0...1))))M"
        }
        if absVal >= 10_000 {
            return "\(sign)\((Double(absVal) / 1_000.0).formatted(.number.precision(.fractionLength(0...1))))K"
        }
        return count.formatted()
    }

    static func compactPlural(_ count: Int, _ singular: String, _ pluralWord: String) -> String {
        "\(compactCount(count)) \(count == 1 ? singular : pluralWord)"
    }

    /// Formats finite Ångström measurements and guards against NaN/Infinity.
    static func finiteAngstrom(_ value: Double, digits: Int = 2) -> String {
        guard value.isFinite else { return "—" }
        return "\(value.formatted(.number.precision(.fractionLength(digits)))) Å"
    }

    static func fileSize(_ bytes: UInt64) -> String {
        ByteCountFormatter.string(fromByteCount: Int64(clamping: bytes), countStyle: .file)
    }

    static func wrappedNote(_ text: String, color: Color = .secondary, lineLimit: Int? = nil) -> some View {
        Text(verbatim: text)
            .font(.caption)
            .foregroundStyle(color)
            .lineLimit(lineLimit)
            .fixedSize(horizontal: false, vertical: true)
    }

    static func evidenceStatus(_ raw: String, readOnlySuffix: Bool = false) -> (title: String, tone: Tone) {
        switch raw {
        case "liveVerified":
            ("Live-verified", .ready)
        case "sourceObserved":
            (readOnlySuffix ? "Source-observed (Read-Only)" : "Source-observed", .attention)
        default:
            ("Documented", .off)
        }
    }

    static func opPhaseStatus(_ raw: String) -> (title: String, tone: Tone) {
        switch raw {
        case "prepared", "awaitingApproval": ("Needs Approval", .attention)
        case "approved": ("Approved", .working)
        case "completed": ("Completed", .ready)
        case "reconciling": ("Reconciling", .attention)
        case "cancelled": ("Cancelled", .off)
        case "failed": ("Failed", .blocked)
        default: (raw.capitalized, .off)
        }
    }

    static func roleLabel(_ raw: String) -> String {
        switch raw {
        case "owner": "Owner"
        case "contributor": "Contributor"
        case "viewer": "Viewer"
        case "agentContributor": "Agent Contributor"
        default: raw
        }
    }

    static func bibtexEntry(id: String, title: String, author: String, citations: [String]) -> String {
        let key = id.unicodeScalars.map { CharacterSet.alphanumerics.contains($0) ? Character($0) : "_" }
        let safeKey = String(key).trimmingCharacters(in: CharacterSet(charactersIn: "_"))
        let citeKey = safeKey.isEmpty ? "cloak_bio_note" : safeKey
        let cleanTitle = title.replacingOccurrences(of: "{", with: "(").replacingOccurrences(of: "}", with: ")")
        let cleanAuthor = author.replacingOccurrences(of: "{", with: "(").replacingOccurrences(of: "}", with: ")")
        let note = citations.joined(separator: "; ").replacingOccurrences(of: "{", with: "(").replacingOccurrences(of: "}", with: ")")
        return """
        @misc{\(citeKey),
          title = {\(cleanTitle)},
          author = {\(cleanAuthor)},
          note = {\(note)}
        }
        """
    }

    static let scienceTemplates: [(id: String, title: String, subtitle: String)] = [
        (
            "bioemu2-mlx",
            "BioEmu2-MLX · Conformational Studio",
            "Boltzmann free-energy basins, RMSD trajectory, Cα contact map & local PDB parser"
        ),
        (
            "biodao-portfolio",
            "Bio Protocol BioDAOs · Research Portfolio",
            "Filterable VitaDAO, AthenaDAO, CerebrumDAO, CryoDAO, HairDAO & OpenLabs table + BibTeX"
        ),
        (
            "bio-ai-evidence",
            "Bio × AI · Evidence & Meta-Analysis",
            "PRISMA study filter, pure-Python forest plot, pooled SMD & I² heterogeneity"
        ),
        (
            "local-bio-models",
            "Local Apple Silicon Bio Models",
            "Compare BioEmu2-MLX, ESMC-300M, ESM-2 650M, BioMistral 7B & MedGemma 4B fit"
        ),
    ]

    static let agentWorkflows: [BioAgentWorkflowSpec] = [
        BioAgentWorkflowSpec(
            id: "literature-review",
            title: "Literature & Evidence Synthesis",
            summary: "Search OpenLabs and build a cited local marimo notebook.",
            prompt: "Use Cloak MCP tools cloak_bio_search_research, cloak_notebook_create, and "
                + "cloak_notebook_propose_cell_edit to build a cited local literature synthesis "
                + "with BibTeX references. Stay strictly within published literature and benign analysis."
        ),
        BioAgentWorkflowSpec(
            id: "bioemu2-pdb",
            title: "BioEmu2 / PDB Conformation Analysis",
            summary: "Analyze a local .pdb trajectory in an offline marimo notebook.",
            prompt: "Use cloak_notebook_create and cloak_notebook_propose_cell_edit to scaffold a local "
                + "offline marimo notebook computing C-alpha RMSD, radius of gyration, and Boltzmann "
                + "cluster occupancy from a read-only granted .pdb trajectory file."
        ),
        BioAgentWorkflowSpec(
            id: "molecule-airlock",
            title: "Molecule Lab Airlock Submission",
            summary: "Run IP X-Ray and queue a local confidential upload for Touch ID approval.",
            prompt: "Use cloak_mol_list_labs to find a writable localDraft lab, scan my summary via "
                + "cloak_mol_stage_upload, and queue a localConfidential upload via "
                + "cloak_mol_propose_upload for my Touch ID approval."
        ),
    ]

    static func filterMatches(_ query: String, in fields: [String]) -> Bool {
        let q = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !q.isEmpty else { return true }
        return fields.contains { $0.localizedCaseInsensitiveContains(q) }
    }

    nonisolated static func marimoCandidatePaths(supportPath: String, homeDir: String) -> [String] {
        [
            URL(fileURLWithPath: supportPath).appendingPathComponent("runtime-packs/python-notebook/bin/marimo").path,
            URL(fileURLWithPath: supportPath).appendingPathComponent("packs/notebooks/.venv/bin/marimo").path,
            homeDir + "/.local/bin/marimo",
            homeDir + "/.local/share/uv/tools/marimo/bin/marimo",
            "/opt/homebrew/bin/marimo",
            "/usr/local/bin/marimo",
        ]
    }

    @MainActor
    static func authenticateOwner(reason: String, onError: (String) -> Void) async -> Bool {
        do {
            try await OwnerAuth.authenticateForSigning(reason: reason, bypassGrace: true)
            return true
        } catch {
            if error != .cancelled { onError(error.localizedDescription) }
            return false
        }
    }

    static let bioReturnLink = CloakReturnLink(
        sphere: .localWork,
        localWorkTabRaw: LocalWorkTab.bio.rawValue,
        label: "Bio & Molecule"
    )

    @MainActor
    static func globalNetworkSummary(settings: AppSettings) -> String {
        if settings.offlineSessionEnforced { return "Offline session" }
        switch settings.effectiveSecurityProfile {
        case .localOnly: return "Local only"
        case .anonCloud: return "Tor"
        case .privateCloud: return "Allow all"
        }
    }

    @MainActor
    static func buildDisclosureContext(
        settings: AppSettings,
        extraTerms: [String] = [],
        probeText: String,
        sourcePath: String? = nil
    ) async -> (terms: [String], corpus: [[String]]) {
        let project = settings.activeProjectProfile
        let mergedRaw = ProjectProfileResolver.mergedPrivateTermsRaw(
            active: project, globalTermsRaw: settings.doorPrivateTerms
        )
        var terms = PrivacyShieldPolicy.parsePrivateTerms(mergedRaw)
        for extra in extraTerms where !terms.contains(where: { $0.caseInsensitiveCompare(extra) == .orderedSame }) {
            terms.append(extra)
        }
        let folders = ProjectProfileResolver.effectiveApprovedFolders(
            active: project, globalFolders: settings.localApprovedFolders
        )
        let useMemory = settings.localUseMemory
        let syncHermes = settings.localSyncHermesMemory
        let (projectName, projectNotes) = (project?.name, project?.localNotes)
        let corpus: [[String]] = await Task.detached(priority: .userInitiated) {
            let diskText: String = {
                guard let path = sourcePath, !path.isEmpty,
                      case .success(let text) = SafeLocalFileReader.readUTF8(url: URL(fileURLWithPath: path), maxBytes: 16_384)
                else { return "" }
                return text
            }()
            let probe = String((diskText.isEmpty ? probeText : diskText).prefix(8_000))
            let mem = useMemory ? LocalMemoryStore().load(syncHermes: syncHermes) : .init()
            return LocalFolderRAGIndex.shared.buildPrivateCorpus(
                probeText: probe,
                userMarkdown: mem.user,
                memoryMarkdown: mem.memory,
                projectName: projectName,
                projectNotes: projectNotes,
                folders: folders
            )
        }.value
        return (terms, corpus)
    }

    @MainActor
    static func externalLinkButton(
        _ title: String,
        url: URL,
        controlSize: ControlSize = .small,
        onExternalURL: @escaping (URL) -> Void
    ) -> some View {
        AppleBlueLink(title: title, external: true) {
            onExternalURL(url)
        }
        .font(controlSize == .mini ? .caption : .callout)
        .help("Open \(url.host ?? url.absoluteString) in your default browser")
    }
}

struct BioEmu2: Sendable {
    static let extensions = ["a3m", "fasta", "fa"]
    static let modelURL = URL(string: "https://huggingface.co/bios-labs/BioEmu2-MLX")!
    static let revision = "798fe717fd5e7592d4fe4b2e6f77c6169927e73f"
    static let weights = "bioemu2-preview-float32.safetensors"
    static let weightsSHA256 = "bdd559d0976546c78418940ccd02d4a87070573f761c3db62ee94008c28ca9d0"
    static let weightsURL = modelURL.appending(path: "resolve/\(revision)/\(weights)")
    let support: URL
    let process: NotebookProcessGuard
    let token: UInt64
    let progress: @Sendable (String) -> Void
    let id = UUID().uuidString
    private var pack: URL { support.appending(path: "packs/bioemu2-mlx") }
    private var repo: URL { pack.appending(path: "repo") }
    private var temp: URL { pack.appending(path: "tmp-\(id)") }
    private var bin: URL { pack.appending(path: ".venv/bin") }

    static func installed(at support: URL) -> Bool {
        #if arch(arm64)
        let root = support.appending(path: "packs/bioemu2-mlx")
        let marker = SafeLocalFileReader.readUTF8(url: root.appending(path: "revision"), maxBytes: 64)
        return (try? marker.get()) == revision && [".venv/bin/bioemu2-mlx", ".venv/bin/mdconvert", "repo/\(weights)"].allSatisfy {
            let url = root.appending(path: $0)
            var info = stat()
            guard url.resolvingSymlinksInPath().path == url.path, lstat(url.path, &info) == 0,
                  info.st_mode & S_IFMT == S_IFREG else { return false }
            return access(url.path, $0.hasPrefix("repo/") ? R_OK : X_OK) == 0
        }
        #else
        return false
        #endif
    }

    private func checkCancellation() throws {
        if process.isCancelled(token: token) { throw CancellationError() }
    }

    private func run(_ phase: String, _ command: String, _ arguments: [String], offline: Bool = false) throws {
        try checkCancellation()
        progress(phase)
        let p = Process()
        p.currentDirectoryURL = offline ? repo : temp
        p.executableURL = URL(fileURLWithPath: offline ? "/usr/bin/sandbox-exec" : command)
        p.arguments = offline ? ["-p", "(version 1)(allow default)(deny network*)", command] + arguments : arguments
        p.environment = [
            "HOME": temp.path, "TMPDIR": temp.path, "PATH": "/usr/bin:/bin:/opt/homebrew/bin:/usr/local/bin",
            "GIT_TERMINAL_PROMPT": "0", "GIT_CONFIG_NOSYSTEM": "1", "GIT_CONFIG_GLOBAL": "/dev/null", "GIT_LFS_SKIP_SMUDGE": "1",
            "UV_NO_CONFIG": "1", "UV_PYTHON_INSTALL_DIR": pack.appending(path: "python").path,
            "PIP_CONFIG_FILE": "/dev/null", "PIP_DISABLE_PIP_VERSION_CHECK": "1", "HF_HUB_DISABLE_TELEMETRY": "1",
            "HF_HUB_OFFLINE": offline ? "1" : "0", "NO_COLOR": "1"
        ]
        p.standardInput = FileHandle.nullDevice
        p.standardError = FileHandle.nullDevice
        let help = arguments.last == "--help" ? Pipe() : nil
        p.standardOutput = help as Any? ?? FileHandle.nullDevice
        try process.start(p, token: token)
        defer { process.clearIfSame(p) }
        let output = help?.fileHandleForReading.readDataToEndOfFile()
        if command == "/usr/bin/curl" {
            while p.isRunning {
                let size = try? temp.appending(path: Self.weights).resourceValues(forKeys: [.fileSizeKey]).fileSize
                progress("\(phase) \(ScienceUI.fileSize(UInt64(size ?? 0)))")
                Thread.sleep(forTimeInterval: 0.5)
            }
        }
        p.waitUntilExit()
        try checkCancellation()
        guard p.terminationStatus == 0 else { throw WorkspaceStop("BioEmu2-MLX stopped during this step — \(phase)") }
        if let output {
            let flags = String(decoding: output, as: UTF8.self).split { $0.isWhitespace || "[],=".contains($0) }
            guard flags.contains("--msa") else { throw WorkspaceStop("This version cannot use a local alignment.") }
        }
    }

    private func verify(_ file: URL) throws {
        progress("Verifying SHA-256…")
        let fd = open(file.path, O_RDONLY | O_NOFOLLOW | O_NONBLOCK)
        guard fd >= 0 else { throw WorkspaceStop("Cannot open the model weights.") }
        let handle = FileHandle(fileDescriptor: fd, closeOnDealloc: true)
        var info = stat()
        guard fstat(fd, &info) == 0, info.st_mode & S_IFMT == S_IFREG else { throw WorkspaceStop("Invalid weights file.") }
        var hash = SHA256()
        while let chunk = try handle.read(upToCount: 1_048_576), !chunk.isEmpty {
            try checkCancellation()
            hash.update(data: chunk)
        }
        guard hash.finalize().map({ String(format: "%02x", $0) }).joined() == Self.weightsSHA256 else {
            unlink(pack.appending(path: "revision").path)
            throw WorkspaceStop("Model weights did not match. Reinstall BioEmu2-MLX.")
        }
    }

    func perform(input: URL?, count: Int) throws -> (url: URL, pdb: ParsedPDBBackbone)? {
        for dir in [pack.deletingLastPathComponent(), pack, pack.appending(path: "python"), pack.appending(path: ".venv")] {
            try VerifiedScriptEnvelope.ensureOwnerOnlyDirectory(dir)
        }
        try Places.makeOwnerOnly(temp)
        defer { try? FileManager.default.removeItem(at: temp) }
        if let input { return try sample(input, count: count) }
        let fm = FileManager.default
        let clone = temp.appending(path: "repo")
        try run("Downloading BioEmu2-MLX…", "/usr/bin/git", ["clone", "--no-checkout", Self.modelURL.absoluteString, clone.path])
        try run("Checking out the pinned version…", "/usr/bin/git",
                ["-C", clone.path, "-c", "core.symlinks=false", "checkout", "--detach", Self.revision])
        if fm.fileExists(atPath: repo.path) {
            let head = SafeLocalFileReader.readUTF8(url: repo.appending(path: ".git/HEAD"), maxBytes: 64)
            guard repo.resolvingSymlinksInPath().path == repo.path, (try? head.get()) == Self.revision + "\n" else {
                throw WorkspaceStop("The BioEmu2-MLX folder contains an unexpected checkout. Move it aside before installing.")
            }
            try fm.moveItem(at: repo, to: temp.appending(path: "previous"))
        }
        let marker = pack.appending(path: "revision")
        unlink(marker.path)
        try fm.moveItem(at: clone, to: repo)
        try NotebookStore.installPythonPackages(in: pack.appending(path: ".venv"), packages: ["mdtraj", "-e", repo.path]) {
            phase, executable, args in try run(phase, executable, args)
        }
        try run("Checking local alignment support…", bin.appending(path: "bioemu2-mlx").path, ["sample", "--help"], offline: true)
        let download = temp.appending(path: Self.weights)
        try run("Downloading weights…", "/usr/bin/curl", [
            "--disable", "--fail", "--location", "--proto", "=https", "--proto-redir", "=https",
            "--output", download.path, Self.weightsURL.absoluteString
        ])
        try verify(download)
        try checkCancellation()
        let target = repo.appending(path: Self.weights)
        if fm.fileExists(atPath: target.path) { try fm.removeItem(at: target) }
        try fm.moveItem(at: download, to: target)
        try Places.writeOwnerOnlyAtomically(Data(Self.revision.utf8), to: marker)
        guard Self.installed(at: support) else { throw WorkspaceStop("BioEmu2-MLX setup is incomplete. Retry installation.") }
        return nil
    }

    private func sample(_ input: URL, count: Int) throws -> (URL, ParsedPDBBackbone) {
        guard Self.installed(at: support) else { throw WorkspaceStop("Reinstall BioEmu2-MLX before sampling.") }
        guard input.isFileURL, Self.extensions.contains(input.pathExtension.lowercased()),
              try input.resourceValues(forKeys: [.volumeIsLocalKey]).volumeIsLocal == true,
              case .success(let raw) = SafeLocalFileReader.readUTF8(url: input) else {
            throw WorkspaceStop("Choose a regular local .a3m, .fasta or .fa file up to 16 MB.")
        }
        let lines = raw.split(whereSeparator: \.isNewline)
        let query = lines.dropFirst().prefix { !$0.hasPrefix(">") }.joined(separator: "")
        guard let header = lines.first, header.hasPrefix(">"), !header.dropFirst().allSatisfy(\.isWhitespace), !query.isEmpty,
              query.allSatisfy({ $0.isASCII && $0.isLetter }) else {
            throw WorkspaceStop("The first FASTA entry needs a header and an ungapped protein sequence.")
        }
        try verify(repo.appending(path: Self.weights))
        let msa = temp.appending(path: "input.a3m")
        try Places.writeOwnerOnlyAtomically(Data(raw.utf8), to: msa)
        let out = temp.appending(path: "out")
        try run("Sampling offline…", bin.appending(path: "bioemu2-mlx").path, [
            "sample", "--sequence", query.uppercased(), "--msa", msa.path,
            "--num-samples", String(count), "--no-server", "--out", out.path
        ], offline: true)
        let pdb = out.appending(path: "samples.pdb")
        if !FileManager.default.fileExists(atPath: pdb.path) {
            try run("Converting trajectory…", bin.appending(path: "mdconvert").path, [
                "-t", out.appending(path: "topology.cif").path, "-o", pdb.path, out.appending(path: "samples.xtc").path
            ], offline: true)
        }
        guard case .success(let data) = SafeLocalFileReader.readUTF8(url: pdb),
              case .success = ParsedPDBBackbone.parseText(data, fileName: "samples.pdb") else {
            throw WorkspaceStop("The run did not produce a readable PDB under 16 MiB. Try fewer samples.")
        }
        let runs = support.appending(path: "science/bioemu2-runs")
        let dir = runs.appending(path: Date.ISO8601FormatStyle(includingFractionalSeconds: true).format(Date()))
        for folder in [runs.deletingLastPathComponent(), runs, dir] { try VerifiedScriptEnvelope.ensureOwnerOnlyDirectory(folder) }
        try checkCancellation()
        let finalURL = dir.appending(path: "samples.pdb")
        try Places.writeOwnerOnlyAtomically(Data(data.utf8), to: finalURL)
        return (finalURL, try ParsedPDBBackbone.parse(url: finalURL).get())
    }
}

struct BioEnvCheckItem: Sendable, Identifiable {
    var id: String { name }
    let name: String
    let ready: Bool
    let detail: String
}

@MainActor @Observable
final class BioStore {
    let settings: AppSettings
    let supervisor: Supervisor
    private var syncGeneration: UInt64 = 0
    private var committedSyncRevision: UInt64 = 0
    private var envCheckGeneration: UInt64 = 0
    private var stageGeneration: UInt64 = 0
    private var openLabsDraftGeneration: UInt64 = 0
    private var researchPreviewGeneration: UInt64 = 0
    private var inFlightCount = 0
    var isBusy: Bool { inFlightCount > 0 }

    var selectedSubTab: BioSubTab = .explore
    var conformationPreset: BioTrajectoryPreset = .ubiquitin
    var loadedPDB: ParsedPDBBackbone?
    private let bioProcess = NotebookProcessGuard()
    private var bioEmu2Generation: UInt64 = 0
    private var policyObserver: AnyCancellable?
    private(set) var bioEmu2Installed = false
    private(set) var bioEmu2Action: String?
    var bioEmu2Busy: Bool { bioEmu2Action != nil }
    private(set) var bioEmu2Progress: String?
    var bioEmu2SequenceURL: URL? {
        didSet { if oldValue != bioEmu2SequenceURL { bioEmu2OutputPDBURL = nil } }
    }
    var bioEmu2SampleCount = 10
    private(set) var bioEmu2OutputPDBURL: URL?
    var snap: ScienceWorkspaceSnapshotDTO?
    var selectedLabID = "mol-local-draft-lab" {
        didSet {
            if oldValue != selectedLabID {
                stageGeneration &+= 1
                stagedPayload = nil
            }
        }
    }
    var labFiles: [LabFileEntryDTO] = []
    var labRoles: [LabRoleAssignmentDTO] = []
    var labProvenance: [LabProvenanceRecordDTO] = []

    /// Derived strictly from Cloak's single global Security Profile (Local / Tor / Allow All) — never a per-app selector.
    var globalNetworkSummary: String { ScienceUI.globalNetworkSummary(settings: settings) }

    var researchQuestion = "" {
        didSet {
            if oldValue != researchQuestion {
                researchPreviewGeneration &+= 1
                researchPreview = nil
            }
        }
    }
    var researchQueryKind = "papers" {
        didSet {
            if oldValue != researchQueryKind {
                researchPreviewGeneration &+= 1
                researchPreview = nil
            }
        }
    }
    var researchPreview: BioResearchPreviewResponseDTO?
    var noteSynthesisDraft = ""
    var noteCitationsDraft = ""
    var openLabsDraftTitle = "" {
        didSet {
            if oldValue != openLabsDraftTitle {
                openLabsDraftGeneration &+= 1
                stagedOpenLabsDraft = nil
            }
        }
    }
    var openLabsDraftBody = "" {
        didSet {
            if oldValue != openLabsDraftBody {
                openLabsDraftGeneration &+= 1
                stagedOpenLabsDraft = nil
            }
        }
    }
    var openLabsDraftCitations = "" {
        didSet {
            if oldValue != openLabsDraftCitations {
                openLabsDraftGeneration &+= 1
                stagedOpenLabsDraft = nil
            }
        }
    }
    var stagedOpenLabsDraft: OpenLabsPostDraftDTO?
    var stagedPayload: StagedSciencePayloadDTO?
    var customPrivateTerms = "" {
        didSet {
            if oldValue != customPrivateTerms {
                stageGeneration &+= 1
                stagedPayload = nil
                openLabsDraftGeneration &+= 1
                stagedOpenLabsDraft = nil
            }
        }
    }
    var inlineDraftName = "assay-note.md"
    var inlineDraftText = ""
    var stageVisibility = "localConfidential"
    var envChecks: [BioEnvCheckItem] = [
        BioEnvCheckItem(name: "Python 3", ready: false, detail: "Checking…"),
        BioEnvCheckItem(name: "uv", ready: false, detail: "Checking…"),
        BioEnvCheckItem(name: "marimo", ready: false, detail: "Checking…"),
        BioEnvCheckItem(name: "MLX", ready: false, detail: "Checking…"),
        BioEnvCheckItem(name: "BioEmu2", ready: false, detail: "Checking…"),
    ]
    var errorText: String? {
        didSet { if errorText != nil { noticeText = nil } }
    }
    var noticeText: String? {
        didSet { if noticeText != nil { errorText = nil } }
    }

    private func setError(_ message: String) { errorText = message }
    func setNotice(_ message: String) { noticeText = message }

    init(settings: AppSettings, supervisor: Supervisor) {
        self.settings = settings
        self.supervisor = supervisor
        policyObserver = NotificationCenter.default.publisher(for: .cloakSecurityProfileChanged).sink { [weak self] _ in
            guard let self, self.bioEmu2Action == "install", self.bioEmu2InstallBlocker != nil else { return }
            self.cancelBioEmu2()
        }
    }

    deinit { bioProcess.cancelAndTerminate(synchronous: true) }

    var bioEmu2InstallBlocker: String? {
        #if arch(arm64)
        guard !settings.offlineSessionEnforced, settings.effectiveSecurityProfile == .privateCloud else {
            return "Turn off Offline Session and allow Private Cloud to download BioEmu2-MLX."
        }
        guard let session = CGSessionCopyCurrentDictionary() as? [String: Any],
              session[kCGSessionOnConsoleKey as String] as? Bool == true,
              session["CGSSessionScreenIsLocked"] as? Bool != true else { return "Unlock this Mac to install." }
        return nil
        #else
        return "BioEmu2-MLX requires Apple silicon."
        #endif
    }

    func installBioEmu2() {
        if let reason = bioEmu2InstallBlocker { return setError(reason) }
        if !bioEmu2Installed { startBioEmu2(input: nil) }
    }

    func runBioEmu2Sampling() {
        guard bioEmu2Installed, let input = bioEmu2SequenceURL else { return }
        startBioEmu2(input: input)
    }

    func cancelBioEmu2() {
        guard bioEmu2Busy else { return }
        bioEmu2Generation &+= 1
        bioProcess.cancelAndTerminate()
        bioEmu2Action = nil
        bioEmu2Progress = nil
        setNotice("BioEmu2-MLX cancelled.")
    }

    private func startBioEmu2(input: URL?) {
        guard !bioEmu2Busy else { return }
        bioEmu2Generation &+= 1
        let gen = bioEmu2Generation
        let count = bioEmu2SampleCount
        bioEmu2Action = input == nil ? "install" : "sample"
        bioEmu2Progress = "Preparing BioEmu2-MLX…"
        errorText = nil
        noticeText = nil
        let runner = BioEmu2(support: Launch.layout.support, process: bioProcess, token: bioProcess.beginRun()) { [weak self] note in
            Task { @MainActor [weak self] in
                guard let self, gen == self.bioEmu2Generation, self.bioEmu2Busy else { return }
                self.bioEmu2Progress = note
            }
        }
        Task { [weak self] in
            let result = await Task.detached(priority: .userInitiated) {
                Result { try runner.perform(input: input, count: count) }
            }.value
            guard let self, gen == self.bioEmu2Generation else { return }
            bioEmu2Action = nil
            bioEmu2Progress = nil
            refreshLocalEnvChecks()
            switch result {
            case .success(let output?):
                bioEmu2OutputPDBURL = output.url
                loadedPDB = output.pdb
                setNotice("Sampled \(output.pdb.frameCount) conformations offline. Opened samples.pdb in the 3D viewer.")
            case .success(nil):
                bioEmu2Installed = true
                setNotice("BioEmu2-MLX installed and verified. Choose a local alignment to start.")
            case .failure(let error): setError(error.localizedDescription)
            }
        }
    }

    var dataDir: String { Launch.layout.support.path }

    func refreshLocalEnvChecks() {
        envCheckGeneration &+= 1
        let gen = envCheckGeneration
        let supportPath = Launch.layout.support.path
        let homeDir = NSHomeDirectory()
        Task {
            let results = await Task.detached(priority: .utility) {
                Self.probeLocalScienceEnv(supportPath: supportPath, homeDir: homeDir)
            }.value
            guard gen == envCheckGeneration else { return }
            envChecks = results
            bioEmu2Installed = results.contains { $0.name == "BioEmu2" && $0.ready }
        }
    }

    private nonisolated static func probeLocalScienceEnv(supportPath: String, homeDir: String) -> [BioEnvCheckItem] {
        let fm = FileManager.default
        let has = { (paths: [String]) in paths.contains { fm.isExecutableFile(atPath: $0) } }
        let packDir = URL(fileURLWithPath: supportPath).appendingPathComponent("runtime-packs/python-notebook")
        let pyOK = has([packDir.appendingPathComponent("bin/python3").path, "/opt/homebrew/bin/python3", "/usr/bin/python3"])
        let uvOK = has([packDir.appendingPathComponent("bin/uv").path, "/opt/homebrew/bin/uv", "/usr/local/bin/uv", homeDir + "/.local/bin/uv"])
        let paths = ScienceUI.marimoCandidatePaths(supportPath: supportPath, homeDir: homeDir)
        let marimoOK = has(paths)
        let packOK = has(Array(paths.prefix(2)))
        let bioOK = BioEmu2.installed(at: URL(fileURLWithPath: supportPath))
        let siteCandidates = [
            packDir.appendingPathComponent("lib/python3.12/site-packages"),
            URL(fileURLWithPath: "/opt/homebrew/lib/python3.12/site-packages"),
            URL(fileURLWithPath: "/opt/homebrew/lib/python3.13/site-packages"),
        ]
        let hasPkg = { (pkg: String) in
            siteCandidates.contains { fm.fileExists(atPath: $0.appendingPathComponent(pkg).path) }
        }
        return [
            BioEnvCheckItem(name: "Python 3", ready: pyOK, detail: pyOK ? "Executable found" : "Install via Runtime Pack"),
            BioEnvCheckItem(name: "uv", ready: uvOK, detail: uvOK ? "PEP 723 ready" : "Optional fast resolver"),
            BioEnvCheckItem(name: "marimo", ready: marimoOK, detail: packOK ? "Pack ready" : (marimoOK ? "CLI ready" : "Install pack")),
            BioEnvCheckItem(name: "MLX", ready: hasPkg("mlx"), detail: hasPkg("mlx") ? "Apple Silicon array ops" : "Auto-resolved via uv"),
            BioEnvCheckItem(name: "BioEmu2", ready: bioOK, detail: bioOK ? "Local sampler ready" : "Install in Bio Workbench"),
        ]
    }

    var localScienceEnvSummary: String {
        envChecks.map { "\($0.name): \($0.ready ? "ready" : "setup")" }.joined(separator: " · ")
    }

    private func gateParams() -> [String: Any] {
        let profile = settings.effectiveSecurityProfile
        let offline = settings.offlineSessionEnforced
        let derivedPrivacy = (offline || profile == .localOnly) ? "localOnly" : "researchNetwork"
        let requireTor = (profile != .privateCloud) || offline || settings.tokenTor
        let allowAnonPublicReads = !offline && profile != .localOnly
        var params: [String: Any] = [
            "dataDir": dataDir,
            "securityProfile": profile.rawValue,
            "privacyProfile": derivedPrivacy,
            "offlineSessionEnforced": offline,
            "requireTor": requireTor,
            "allowAnonPublicReads": allowAnonPublicReads,
        ]
        if let tor = supervisor.torSocket { params["torSocksUnixPath"] = tor }
        return params
    }

    private func tracked<T>(
        preserveError: Bool = false,
        stillCurrent: (() -> Bool)? = nil,
        _ op: () async throws -> T
    ) async -> T? {
        inFlightCount += 1
        if !preserveError { errorText = nil }
        defer { inFlightCount = max(0, inFlightCount - 1) }
        do {
            return try await op()
        } catch {
            if stillCurrent?() ?? true { setError(error.localizedDescription) }
            return nil
        }
    }

    func syncAndLoad(clearError: Bool = false) async {
        syncGeneration &+= 1
        let gen = syncGeneration
        let targetRevision = committedSyncRevision &+ 1
        let cfg = gateParams()
        let labID = selectedLabID
        struct LabBundleRes: Decodable, Sendable {
            let files: [LabFileEntryDTO]
            let roles: [LabRoleAssignmentDTO]?
            let provenance: [LabProvenanceRecordDTO]?
        }
        let res: (ScienceWorkspaceSnapshotDTO, LabBundleRes)? = await tracked(
            preserveError: !clearError,
            stillCurrent: { [weak self] in self?.syncGeneration == gen }
        ) {
            let workspace: ScienceWorkspaceSnapshotDTO = try await ScienceFFI.call("science.update_config", cfg)
            let resolved = workspace.labs.first(where: { $0.labId == labID })?.labId
                ?? workspace.labs.first?.labId ?? labID
            let bundle: LabBundleRes = try await ScienceFFI.call("molecule.list_files", ["dataDir": dataDir, "labId": resolved])
            return (workspace, bundle)
        }
        guard gen == syncGeneration,
              targetRevision > committedSyncRevision,
              let (workspace, bundle) = res else { return }
        committedSyncRevision = targetRevision
        snap = workspace
        labFiles = bundle.files
        labRoles = bundle.roles ?? []
        labProvenance = bundle.provenance ?? []
        if !workspace.networkGate.allowed {
            researchPreviewGeneration &+= 1
            researchPreview = nil
        }
        if let first = workspace.labs.first?.labId,
           !workspace.labs.contains(where: { $0.labId == selectedLabID }) {
            selectedLabID = first
        }
    }

    func selectLab(_ labID: String) async {
        selectedLabID = labID
        await syncAndLoad()
    }

    func previewLiteratureResearch() async {
        let q = researchQuestion.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !q.isEmpty else { return }
        researchPreviewGeneration &+= 1
        let gen = researchPreviewGeneration
        researchPreview = nil
        let kind = researchQueryKind
        var args = gateParams()
        args["question"] = q
        args["queryKind"] = kind
        if let preview: BioResearchPreviewResponseDTO = await tracked(
            stillCurrent: { [weak self] in self?.researchPreviewGeneration == gen },
            { try await ScienceFFI.call("bio.preview_research", args) }
        ), gen == researchPreviewGeneration,
           researchQuestion.trimmingCharacters(in: .whitespacesAndNewlines) == q,
           researchQueryKind == kind {
            researchPreview = preview
        }
    }

    private func parsedPrivateTerms() -> [String] {
        customPrivateTerms
            .split(whereSeparator: { $0 == "," || $0 == "\n" })
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { !$0.isEmpty }
    }

    private func buildDisclosureContext(probeText: String, sourcePath: String? = nil) async -> (terms: [String], corpus: [[String]]) {
        await ScienceUI.buildDisclosureContext(
            settings: settings, extraTerms: parsedPrivateTerms(), probeText: probeText, sourcePath: sourcePath
        )
    }

    func pickAndStageLabFile() async {
        guard let url = CloakFilePanel.pickModal(CloakFilePanel.open(prompt: "Choose File")) else { return }
        await stageLabFile(at: url)
    }

    private func performStageUpload(args baseArgs: [String: Any], targetLab: String, probeText: String, sourcePath: String?, draftLabel: Bool) async {
        stageGeneration &+= 1
        let gen = stageGeneration
        let ctx = await buildDisclosureContext(probeText: probeText, sourcePath: sourcePath)
        guard gen == stageGeneration, selectedLabID == targetLab else { return }
        var args = baseArgs
        if !ctx.terms.isEmpty { args["privateTerms"] = ctx.terms }
        if !ctx.corpus.isEmpty { args["privateCorpus"] = ctx.corpus }
        if let staged: StagedSciencePayloadDTO = await tracked(
            stillCurrent: { [weak self] in self?.stageGeneration == gen },
            { try await ScienceFFI.call("molecule.stage_upload", args) }
        ), gen == stageGeneration, selectedLabID == targetLab {
            stagedPayload = staged
            let size = ScienceUI.fileSize(UInt64(max(0, staged.sizeBytes)))
            if staged.readyForReview {
                setNotice(draftLabel
                    ? "Draft ‘\(staged.fileName)’ passed privacy check and is ready for review."
                    : "‘\(staged.fileName)’ (\(size)) passed privacy check and is ready for review.")
            } else {
                setNotice("Held back ‘\(staged.fileName)’: found secrets, local file overlap, or private terms.")
            }
        }
    }

    func stageLabFile(at url: URL) async {
        let targetLab = selectedLabID
        let ext = url.pathExtension.lowercased()
        let mime = switch ext {
        case "md": "text/markdown"
        case "csv": "text/csv"
        case "pdf": "application/pdf"
        case "png": "image/png"
        case "jpg", "jpeg": "image/jpeg"
        case "pdb", "fasta", "fa", "a3m", "py", "txt": "text/plain"
        default: "application/octet-stream"
        }
        await performStageUpload(
            args: [
                "dataDir": dataDir, "labId": targetLab,
                "fileName": url.lastPathComponent, "mimeType": mime, "sourcePath": url.path,
            ],
            targetLab: targetLab,
            probeText: url.lastPathComponent,
            sourcePath: url.path,
            draftLabel: false
        )
    }

    func stageInlineDraft() async {
        let text = inlineDraftText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty else { return }
        let targetLab = selectedLabID
        let name = ScienceUI.nonEmpty(inlineDraftName, "assay-note.md")
        await performStageUpload(
            args: [
                "dataDir": dataDir, "labId": targetLab,
                "fileName": name, "mimeType": "text/markdown", "inlineContent": text,
            ],
            targetLab: targetLab,
            probeText: "\(name)\n\(text)",
            sourcePath: nil,
            draftLabel: true
        )
    }

    private func callFFI<R: Decodable & Sendable>(
        _ op: String,
        _ extra: [String: Any] = [:]
    ) async -> R? {
        var args = extra
        args["dataDir"] = dataDir
        return await tracked { try await ScienceFFI.call(op, args) }
    }

    @discardableResult
    private func mutateAndSync<R: Decodable & Sendable>(
        _ op: String,
        _ extra: [String: Any] = [:],
        authReason: String? = nil,
        onSuccess: (R) -> String?
    ) async -> Bool {
        if let authReason {
            guard await authenticateOwner(reason: authReason) else { return false }
        }
        guard let res: R = await callFFI(op, extra) else { return false }
        if let note = onSuccess(res) { setNotice(note) }
        await syncAndLoad()
        return true
    }

    private func openNotebookOp(
        _ op: String,
        _ extra: [String: Any],
        notice: String? = nil,
        onOpenNotebook: @MainActor (String) -> Void
    ) async {
        struct Created: Decodable, Sendable { let documentId: String }
        guard let doc: Created = await callFFI(op, extra) else { return }
        if let notice { noticeText = notice }
        onOpenNotebook(doc.documentId)
    }

    private func splitCommaOrNewline(_ raw: String) -> [String] {
        raw.split(whereSeparator: { $0 == "\n" || $0 == "," })
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { !$0.isEmpty }
    }

    func saveLocalResearchNote() async {
        let rawQ = researchQuestion.trimmingCharacters(in: .whitespacesAndNewlines)
        let rawSynth = noteSynthesisDraft.trimmingCharacters(in: .whitespacesAndNewlines)
        let fallbackTitle = rawSynth
            .components(separatedBy: .newlines)
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .first(where: { !$0.isEmpty })
            .map { String($0.prefix(120)) } ?? ""
        let q = rawQ.isEmpty ? fallbackTitle : rawQ
        guard !q.isEmpty else { return }
        await mutateAndSync("bio.save_research_note", [
            "question": q,
            "queryKind": researchQueryKind,
            "synthesisMarkdown": rawSynth,
            "citations": splitCommaOrNewline(noteCitationsDraft),
        ]) { (saved: BiosResearchResultDTO) in
            noteSynthesisDraft = ""
            noteCitationsDraft = ""
            return "Saved '\(saved.question.prefix(64))' to your local research notebook."
        }
    }

    func deleteLocalResearchNote(id: String) async {
        struct DelRes: Decodable, Sendable { let deleted: Bool }
        guard let res: DelRes = await callFFI("bio.delete_research_note", ["researchId": id]), res.deleted else { return }
        setNotice("Removed local research note.")
        await syncAndLoad()
    }

    func stageOpenLabsDraft() async {
        let title = openLabsDraftTitle.trimmingCharacters(in: .whitespacesAndNewlines)
        let body = openLabsDraftBody.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !title.isEmpty, !body.isEmpty else { return }
        openLabsDraftGeneration &+= 1
        let gen = openLabsDraftGeneration
        let cites = splitCommaOrNewline(openLabsDraftCitations)
        let ctx = await buildDisclosureContext(probeText: "\(title)\n\(body)")
        guard gen == openLabsDraftGeneration else { return }
        var args: [String: Any] = ["title": title, "body": body, "citations": cites]
        if !ctx.terms.isEmpty { args["privateTerms"] = ctx.terms }
        if !ctx.corpus.isEmpty { args["privateCorpus"] = ctx.corpus }
        if let draft: OpenLabsPostDraftDTO = await callFFI("bio.stage_openlabs_post", args),
           gen == openLabsDraftGeneration {
            stagedOpenLabsDraft = draft
            setNotice(draft.readyForReview
                ? "OpenLabs draft passed privacy check."
                : "OpenLabs draft held back — review the highlighted items below.")
            await syncAndLoad()
        }
    }

    func proposeOpenLabsDraft(_ draft: OpenLabsPostDraftDTO) async {
        await mutateAndSync("bio.propose_openlabs_post", ["draftId": draft.draftId]) { (op: ScienceOperationDTO) in
            stagedOpenLabsDraft = nil
            return "Queued '\(op.summary)' for human review before browser handoff."
        }
    }

    func createLocalLab(name: String, summary: String) async {
        let clean = name.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !clean.isEmpty else { return }
        await mutateAndSync("molecule.create_local_lab", [
            "name": clean,
            "summary": summary.trimmingCharacters(in: .whitespacesAndNewlines),
        ]) { (created: MoleculeLabDTO) in
            selectedLabID = created.labId
            return "Created local confidential data room '\(created.name)'."
        }
    }

    func toggleLaunchWatchlist(launchID: String) async {
        struct WatchRes: Decodable, Sendable { let launches: [BioLaunchListingDTO] }
        await mutateAndSync("bio.toggle_launch_watchlist", ["launchId": launchID]) { (_: WatchRes) in nil }
    }

    private func authenticateOwner(reason: String) async -> Bool {
        inFlightCount += 1
        defer { inFlightCount = max(0, inFlightCount - 1) }
        return await ScienceUI.authenticateOwner(reason: reason) { setError($0) }
    }

    func configureIdentity(kind: String, secret: String) async -> Bool {
        let trimmed = secret.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return false }
        return await mutateAndSync(
            "science.configure_identity",
            ["kind": kind, "secret": trimmed],
            authReason: "Save isolated Bio/Molecule credential (\(kind))"
        ) { (updated: ScienceIdentityStatusDTO) in
            "Saved isolated credential for \(updated.label) (owner-only 0600, never exposed to agents)."
        }
    }

    func clearIdentity(kind: String) async {
        await mutateAndSync(
            "science.clear_identity",
            ["kind": kind],
            authReason: "Clear isolated Bio/Molecule credential (\(kind))"
        ) { (updated: ScienceIdentityStatusDTO) in
            "Cleared local credential for \(updated.label)."
        }
    }

    func proposeStagedUpload() async {
        guard let staged = stagedPayload else { return }
        await mutateAndSync(
            "molecule.propose_upload",
            ["labId": selectedLabID, "stageId": staged.stageId, "visibility": stageVisibility]
        ) { (op: ScienceOperationDTO) in
            stagedPayload = nil
            return "Prepared ‘\(op.summary)’ — approve in Pending Approval above."
        }
    }

    func proposeRoleChange(memberID: String, role: String) async {
        let trimmed = memberID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        await mutateAndSync(
            "molecule.propose_role_change",
            ["labId": selectedLabID, "memberId": trimmed, "role": role]
        ) { (op: ScienceOperationDTO) in
            "Prepared role request ‘\(op.summary)’ — approve in Pending Approval above."
        }
    }

    func approveOperation(_ op: ScienceOperationDTO) async {
        await mutateAndSync(
            "science.approve_op",
            ["opId": op.opId, "expectedPayloadSha256": op.payloadSha256, "humanConfirmed": true],
            authReason: "Approve \(op.summary) (sha256:\(op.payloadSha256.prefix(12)))"
        ) { (updated: ScienceOperationDTO) in
            "Approved ‘\(updated.summary)’."
        }
    }

    func reconcileOperation(_ op: ScienceOperationDTO, remoteCompleted: Bool) async {
        await mutateAndSync(
            "science.reconcile_op",
            ["opId": op.opId, "remoteCompleted": remoteCompleted],
            authReason: "Reconcile \(op.summary)"
        ) { (updated: ScienceOperationDTO) in
            remoteCompleted ? "Confirmed ‘\(updated.summary)’." : "Marked ‘\(updated.summary)’ as failed."
        }
    }

    func cancelOperation(opID: String) async {
        await mutateAndSync("science.cancel_op", ["opId": opID]) { (op: ScienceOperationDTO) in
            "Cancelled operation '\(op.summary)' cleanly."
        }
    }

    func analyzeInNotebook(title: String, summary: String, citations: [String], onOpenNotebook: @MainActor (String) -> Void) async {
        await openNotebookOp(
            "notebooks.create_bio_analysis",
            ["title": title, "contextSummary": summary, "citations": citations],
            onOpenNotebook: onOpenNotebook
        )
    }

    func analyzeOpenLabsProject(_ proj: OpenLabsProjectDTO, onOpenNotebook: @MainActor (String) -> Void) async {
        await analyzeInNotebook(
            title: ScienceUI.nonEmpty(proj.title, "Bio Analysis"),
            summary: proj.hypothesisSummary,
            citations: ["OpenLabs: \(proj.projectId) (\(proj.browserUrl))"],
            onOpenNotebook: onOpenNotebook
        )
    }

    func openScienceTemplate(templateID: String, onOpenNotebook: @MainActor (String) -> Void) async {
        await openNotebookOp(
            "notebooks.create_from_template",
            ["templateId": templateID],
            onOpenNotebook: onOpenNotebook
        )
    }

    func openBioEmu2Notebook(pdbURL: URL? = nil, summary: String? = nil, onOpenNotebook: @MainActor (String) -> Void) async {
        var args: [String: Any] = [:]
        if let pdbURL {
            args["title"] = "BioEmu2-MLX: \(pdbURL.lastPathComponent)"
            args["pdbPath"] = pdbURL.path
            args["pdbLabel"] = summary ?? pdbURL.lastPathComponent
        }
        await openNotebookOp(
            "notebooks.create_bioemu2_analysis",
            args,
            notice: pdbURL.map { "Opened BioEmu2-MLX notebook with read-only grant to \($0.lastPathComponent)." },
            onOpenNotebook: onOpenNotebook
        )
    }
}
