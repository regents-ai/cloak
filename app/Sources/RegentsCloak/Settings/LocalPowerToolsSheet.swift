import AppKit
import CloakChat
import CloakControl
import CloakFFI
import CloakSupervisor
import SwiftUI

// A dismissed sheet may still be waiting for its trainer to exit.
@MainActor @Observable final class LoraTrainer {
    static let shared = LoraTrainer()
    private(set) var run: (owner: UUID, process: Process)?
    private(set) var stopping = false

    func start(_ process: Process, owner: UUID) throws -> Bool {
        if run != nil { return false }
        try process.run()
        run = (owner, process)
        return true
    }

    func stop(_ owner: UUID) {
        if let run, run.owner == owner, !stopping, run.process.isRunning {
            stopping = true
            let proc = run.process
            proc.terminate()
            // SM-16: Escalate SIGTERM -> SIGKILL after 5s so a hung trainer never blocks sheet close forever.
            Task { @MainActor [weak self] in
                try? await Task.sleep(for: .seconds(5))
                if proc.isRunning {
                    kill(proc.processIdentifier, SIGKILL)
                }
                try? await Task.sleep(for: .milliseconds(500))
                if let self, self.run?.process === proc, !proc.isRunning {
                    self.finish(proc)
                }
            }
        }
    }

    func stopActive() {
        if let run, !stopping, run.process.isRunning {
            stopping = true
            run.process.terminate()
        }
    }

    func finish(_ process: Process) {
        if run?.process === process {
            run = nil
            stopping = false
        }
    }
}

/// Minimal Apple-like Local AI Power Tools sheet (#7 Adopt, #9 MLX LoRA Train, #10 Routines, #11 Draft Speed).
/// Function over text: tooltips carry technical explanations; every tool is also MCP-drivable via Cloak Incognito.
struct LocalPowerToolsSheet: View {
    @Bindable var settings: AppSettings
    let discovered: [DiscoveredLocalModel]
    let freeDiskBytes: UInt64?
    let onAdopted: () -> Void
    let onClose: () -> Void
    var initialTab: Tab = .adopt

    @State private var tab: Tab = .adopt; @State private var adoptables: [AdoptableWeightCandidateDTO] = []; @State private var activeOps = 0
    private var busy: Bool { activeOps > 0 }
    @State private var statusText: String?; @State private var errorText: String?; @State private var loraBase = "mlx-community/Qwen3.5-4B-MLX-4bit"
    @State private var loraDataDir = ""; @State private var loraIters = 100; @State private var loraMetrics: [LoraMetricsPointDTO] = []
    @State private var routines: [LocalRoutineSpecDTO] = []
    @State private var sheetID = UUID()
    @State private var loraTotal: Int?
    @State private var thermal = ProcessInfo.processInfo.thermalState
    private let trainer = LoraTrainer.shared
    private var loraRunning: Bool { trainer.run?.owner == sheetID }
    @State private var newRoutineTitle = ""; @State private var newRoutineCron = "0 8 * * *"; @State private var newRoutinePrompt = ""
    @State private var cronValid = true
    @State private var newRoutineWeb = false; @State private var lastPlan: RoutineExecutionPlanDTO?; @State private var adoptLimit = 12
    @State private var routinesLimit = 20; @State private var routineFilter = ""; @State private var draftModelID = ""
    @State private var specReport: SpeculativeQualificationReportDTO?
    @State private var specCacheEntries: [SpecLaunchCacheEntryDTO] = []
    @State private var specCacheGen: UInt64 = 0
    @State private var loadingRoutines = false
    @State private var routineLoadError: String?

    enum Tab: String, CaseIterable, Identifiable {
        case adopt = "Adopt", lora = "LoRA Train", draft = "Draft Speed", routines = "Routines"
        var id: Self { self }
    }

    private var ramBytes: UInt64 { UInt64(max(MacHardwareProfile.current.memoryGiB, 8)) * 1_073_741_824 }
    private var dataDir: String { Launch.layout.support.path }
    private var homeDir: String { FileManager.default.homeDirectoryForCurrentUser.path }

    #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
    private var effAdoptables: [AdoptableWeightCandidateDTO] { BreakUIStore.shared.powerToolsOverlay?.adoptables ?? adoptables }
    private var effLoraMetrics: [LoraMetricsPointDTO] { BreakUIStore.shared.powerToolsOverlay?.loraMetrics ?? loraMetrics }
    private var effRoutines: [LocalRoutineSpecDTO] { BreakUIStore.shared.powerToolsOverlay?.routines ?? routines }
    private var effLastPlan: RoutineExecutionPlanDTO? { BreakUIStore.shared.isActive ? BreakUIStore.shared.powerToolsOverlay?.plan : lastPlan }
    private var effSpecReport: SpeculativeQualificationReportDTO? { BreakUIStore.shared.powerToolsOverlay?.spec ?? specReport }
    private var effDiscovered: [DiscoveredLocalModel] { BreakUIStore.shared.powerToolsOverlay?.discovered ?? discovered }
    #else
    private var effAdoptables: [AdoptableWeightCandidateDTO] { adoptables }; private var effLoraMetrics: [LoraMetricsPointDTO] { loraMetrics }
    private var effRoutines: [LocalRoutineSpecDTO] { routines }; private var effLastPlan: RoutineExecutionPlanDTO? { lastPlan }
    private var effSpecReport: SpeculativeQualificationReportDTO? { specReport }; private var effDiscovered: [DiscoveredLocalModel] { discovered }
    #endif

    private var isCloseBlocked: Bool { busy || loraRunning }
    private var hasRoutineDraft: Bool {
        !newRoutineTitle.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ||
        !newRoutinePrompt.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    var body: some View {
        ActionSheetChrome(
            title: "Local AI Tools",
            width: 560, minWidth: 320, minHeight: 440, height: 520,
            onDismissRequest: { if !isCloseBlocked { onClose() } }
        ) {
            VStack(spacing: 0) {
                AdaptiveSegmentedPicker(title: "Tool", selection: $tab) {
                    ForEach(Tab.allCases) { Text($0.rawValue).tag($0) }
                }
                .frame(maxWidth: .infinity)
                .padding(.horizontal, 18).padding(.vertical, 8)
                Divider()
                Form {
                    switch tab {
                    case .adopt: adoptTab
                    case .lora: loraTab
                    case .draft: draftTab
                    case .routines: routinesTab
                    }
                    if let errorText { Section { Label { Text(verbatim: errorText) } icon: { Image(systemName: "exclamationmark.triangle.fill") }.font(.caption).foregroundStyle(.red).fixedSize(horizontal: false, vertical: true).textSelection(.enabled) } }
                    if let statusText { Section { Text(verbatim: statusText).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) } }
                }.formStyle(.grouped)
            }
        } footer: {
            ViewThatFits(in: .horizontal) {
                Text("Agent-drivable via Cloak Context MCP").fixedSize()
                Text("Cloak Context MCP").lineLimit(1)
            }
            .font(.caption2).foregroundStyle(.tertiary)
            .tip("Hermes, Claude Code, Codex, and Pi can invoke these tools via POST /v1/context/mcp.")
            Spacer(minLength: 4)
            Button("Done") { if !isCloseBlocked { onClose() } }
                .keyboardShortcut(.cancelAction).disabled(isCloseBlocked).fixedSize()
                .help(loraRunning ? (trainer.stopping ? "Waiting for LoRA to stop." : "Stop the active LoRA run before closing.") : "Close Local AI Tools")
        }
        .modalEditingGuard(isCloseBlocked || hasRoutineDraft)
        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
        .environment(\.layoutDirection, BreakUIStore.shared.layoutDirection)
        #endif
        .onAppear {
            tab = initialTab
            #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
            if BreakUIStore.shared.powerToolsOverlay != nil { return }
            #endif
            scanAdoptables()
            loadRoutines()
            loadSpecLaunchCache()
        }
        .onReceive(NotificationCenter.default.publisher(for: ProcessInfo.thermalStateDidChangeNotification).receive(on: RunLoop.main)) { _ in
            thermal = ProcessInfo.processInfo.thermalState
        }
        .task(id: newRoutineCron) {
            let schedule = newRoutineCron
            let ok = await Task.detached(priority: .userInitiated) {
                (try? CloakFFI.invoke("local_ai.valid_routine_schedule", params: ["schedule": schedule])) ?? false
            }.value
            if !Task.isCancelled, newRoutineCron == schedule { cronValid = ok }
        }
        .onDisappear { trainer.stop(sheetID) }
    }

    @ViewBuilder private var adoptTab: some View {
        Section {
            HStack {
                Text(effAdoptables.isEmpty ? "Existing local weights" : "Existing local weights (\(effAdoptables.count.formatted()))").font(.callout.weight(.medium)).monospacedDigit().fixedSize(horizontal: false, vertical: true)
                Spacer()
                Button(busy ? "Scanning…" : "Rescan") { scanAdoptables() }.controlSize(.small).fixedSize().disabled(busy)
                    .tip("Scans Ollama, LM Studio, Hugging Face cache, and Jan for GGUF/MLX weights to pin with zero duplicate bytes.")
            }
            if effAdoptables.isEmpty {
                Text("No unpinned weights found in Ollama, LM Studio, HF cache, or Jan.").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            } else {
                ForEach(effAdoptables.prefix(adoptLimit)) { item in
                    let metaParts = [item.source.trimmingCharacters(in: .whitespacesAndNewlines), item.format.trimmingCharacters(in: .whitespacesAndNewlines).uppercased(), CloakByteFormat.string(item.sizeBytes)].filter { !$0.isEmpty }
                    HStack(spacing: 8) {
                        Circle().fill(item.fitsRam ? Color.green : Color.orange).frame(width: 7, height: 7)
                            .tip(item.fitsRam ? "Fits this Mac's RAM" : "May exceed comfortable RAM")
                        VStack(alignment: .leading, spacing: 1) {
                            Text(verbatim: item.displayName).font(.callout).lineLimit(1).truncationMode(.middle)
                            Text(verbatim: metaParts.joined(separator: " · "))
                                .font(.caption2).foregroundStyle(.secondary).monospacedDigit().lineLimit(1).truncationMode(.middle)
                        }.tip("\(item.displayName)\n\(item.path)")
                        Spacer(minLength: 6)
                        if item.alreadyPinned { CalmStatusLabel("Pinned", .ready, truncatable: false) }
                        else { Button("Adopt") { adopt(item) }.controlSize(.small).fixedSize().disabled(busy).tip("Zero-copy pin without duplicating gigabytes on SSD.") }
                    }
                }
                if effAdoptables.count > adoptLimit {
                    let rem = effAdoptables.count - adoptLimit
                    Button("+\(rem.formatted()) more local \(rem == 1 ? "weight" : "weights")") { adoptLimit += 24 }.buttonStyle(.link).font(.caption).monospacedDigit()
                }
            }
        }
    }

    @ViewBuilder private var loraTab: some View {
        Section {
            TextField("Base MLX model", text: $loraBase, prompt: Text("mlx-community/Qwen3.5-4B-MLX-4bit")).textFieldStyle(.roundedBorder).disabled(loraRunning)
            LabeledContent("Scrubbed JSONL folder") {
                HStack(spacing: 6) {
                    TextField("Scrubbed JSONL folder", text: $loraDataDir, prompt: Text("/path/to/jsonl")).labelsHidden().textFieldStyle(.roundedBorder)
                    Button("Choose…") { pickFolder { loraDataDir = $0 } }.controlSize(.small).fixedSize()
                }
            }.disabled(loraRunning)
            Stepper("Iterations: \(loraIters.formatted())", value: $loraIters, in: 20...1000, step: 20).monospacedDigit()
                .disabled(loraRunning).tip("Trains with mlx_lm.lora and gradient checkpointing.")
            let hot = thermal == .serious || thermal == .critical
            let thermalStatus = CalmStatusLabel(hot ? "High thermal pressure" : "Thermal OK", hot ? .attention : .ready, truncatable: false)
                .tip("macOS reports thermal pressure. Cloak doesn’t pause training automatically.")
            let trainAction = Group {
                if trainer.stopping { Text("Stopping…") }
                else if loraRunning { Button("Stop") { trainer.stop(sheetID) }.controlSize(.small).fixedSize() }
                else if trainer.run != nil { Text("Training in another window").fixedSize(horizontal: false, vertical: true) }
                else {
                    Button("Train on This Mac") { startLoraRun() }.buttonStyle(.cloakProminent).controlSize(.small).fixedSize()
                        .disabled(busy || loraBase.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || loraDataDir.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                        .tip("Requires python3 with mlx_lm installed. Always use Privacy-Shield-scrubbed JSONL from Data Recipes.")
                }
            }
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 8) { thermalStatus; Spacer(minLength: 8); trainAction }
                VStack(alignment: .leading, spacing: 6) { thermalStatus; HStack { Spacer(minLength: 0); trainAction } }
            }
            if let latest = effLoraMetrics.last {
                let total = max(loraTotal ?? loraIters, Int(latest.iter))
                TMFlowLayout(spacing: 10) {
                    Text("Iter \(latest.iter.formatted())/\(total.formatted())").font(.caption.monospacedDigit())
                    if let l = latest.trainLoss, l.isFinite { Text("Loss \(l.formatted(.number.precision(.fractionLength(3))))").font(.caption.monospacedDigit()).foregroundStyle(.secondary) }
                    if let eta = latest.etaSeconds, !trainer.stopping && (loraRunning || loraTotal == nil) { Text("ETA \(Duration.seconds(eta).formatted(.units(allowed: [.days, .hours, .minutes, .seconds], width: .abbreviated)))").font(.caption.monospacedDigit()).foregroundStyle(.secondary) }
                }
            }
        }
    }

    @ViewBuilder private var draftTab: some View {
        Section("Built-in Speculative Decoding") {
            Picker("Strategy", selection: $settings.localSpeculativeStrategy) {
                ForEach(LocalSpeculativeStrategy.selectableCases) { strategy in
                    Text(strategy.title).tag(strategy)
                }
            }
            .onChange(of: settings.localSpeculativeStrategy) { _, _ in
                Launch.supervisor.unloadLocalModels()
            }
            Text("\(settings.localSpeculativeStrategy.summary) Auto-rolls back to Off if live speed drops >10% below baseline.")
                .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            HStack {
                Text("Runtime speed guard cache").font(.caption.weight(.medium)).foregroundStyle(.secondary)
                Spacer()
                Button("Refresh") { loadSpecLaunchCache() }.controlSize(.mini).fixedSize()
            }
            if specCacheEntries.isEmpty {
                Text("No local decode speed records yet. Run a Local chat turn to capture baseline and speculative tok/s.")
                    .font(.caption2).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            } else {
                ForEach(specCacheEntries.prefix(6)) { entry in
                    HStack(spacing: 8) {
                        VStack(alignment: .leading, spacing: 1) {
                            Text(verbatim: entry.key.modelSha256).font(.caption.weight(.medium)).lineLimit(1).truncationMode(.middle)
                            let baseStr = entry.baselineTps.map { String(format: "Base %.1f tok/s", $0) } ?? "Base —"
                            let actStr = entry.activeTps.map { String(format: "Spec %.1f tok/s", $0) } ?? "Spec —"
                            Text(verbatim: "\(baseStr) · \(actStr)").font(.caption2.monospacedDigit()).foregroundStyle(.secondary)
                            if let reason = entry.rollbackReason, !reason.isEmpty {
                                Text(verbatim: reason).font(.caption2).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
                            }
                        }
                        Spacer(minLength: 4)
                        CalmStatusLabel(
                            entry.rolledBack ? "Rolled back" : (entry.enabled ? "Active" : "Off"),
                            entry.rolledBack ? .attention : (entry.enabled ? .ready : .off),
                            truncatable: false
                        )
                    }
                }
            }
        }
        Section("External Server A/B Qualification") {
            if let target = effDiscovered.first {
                LabeledContent("Target server") {
                    Text(verbatim: target.modelID).font(.caption.monospaced()).foregroundStyle(.secondary)
                        .lineLimit(1).truncationMode(.middle).help(target.modelID).textSelection(.enabled)
                }
                TextField("Draft model ID", text: $draftModelID, prompt: Text("e.g. qwen3-0.6b-draft")).textFieldStyle(.roundedBorder)
                HStack {
                    Spacer()
                    Button(busy ? "Benchmarking…" : "Qualify A/B Speed") { runSpecQualify(target) }.buttonStyle(.cloakProminent).controlSize(.small).fixedSize()
                        .disabled(busy || draftModelID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                        .tip("Measures baseline vs. draft tok/s on this Mac and recommends speculative decoding when speedup ≥ 1.05×. Does not change your server’s live runtime config.")
                }
                if let r = effSpecReport {
                    let ratioText = r.speedupRatio.isFinite ? " (\(r.speedupRatio.formatted(.number.precision(.fractionLength(2))))x)" : ""
                    HStack(alignment: .top, spacing: 8) {
                        CalmStatusLabel(r.keepEnabled ? "Recommended\(ratioText)" : "Not recommended", r.keepEnabled ? .ready : .off, truncatable: false)
                        Text(verbatim: r.summary).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    }
                }
            } else {
                Text("Start a local model server to run A/B speculative qualification.").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
        }
    }

    private static func routineModeLabel(_ mode: String) -> String {
        switch mode { case "local_only": "Offline only"; case "tor_redacted_web": "Tor redacted web"; case "clearnet_redacted_web": "Redacted web"; default: mode }
    }

    @ViewBuilder private var routinesTab: some View {
        Section {
            Text("Save and preview plans. Routines don’t run automatically.").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            let titleField = TextField("Routine title", text: $newRoutineTitle, prompt: Text("Title (e.g. Morning Brief)")).labelsHidden().textFieldStyle(.roundedBorder)
            let cronField = TextField("Cron schedule", text: $newRoutineCron, prompt: Text("Cron schedule")).labelsHidden().textFieldStyle(.roundedBorder).font(.caption.monospaced())
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 6) {
                    titleField.frame(minWidth: 150)
                    cronField.frame(minWidth: 115, maxWidth: 150)
                }
                VStack(alignment: .leading, spacing: 6) { titleField; cronField }
            }
            VStack(alignment: .leading, spacing: 4) {
                Text("Prompt").font(.caption).foregroundStyle(.secondary)
                TextField("Prompt", text: $newRoutinePrompt, prompt: Text("Check or summarize…"), axis: .vertical)
                    .labelsHidden().lineLimit(2...5).textFieldStyle(.roundedBorder).multilineTextAlignment(.leading)
            }
            let trimTitle = newRoutineTitle.trimmingCharacters(in: .whitespacesAndNewlines)
            let trimPrompt = newRoutinePrompt.trimmingCharacters(in: .whitespacesAndNewlines)
            let canAdd = !busy && !loadingRoutines && routineLoadError == nil
                && !trimTitle.isEmpty && trimTitle.count <= 120 && !trimPrompt.isEmpty && trimPrompt.count <= 8000 && cronValid
            if newRoutineCron.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                Text("Enter a schedule, such as 0 8 * * * for 8 AM daily.").font(.caption2).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
            } else if !cronValid {
                Text("Use five fields (minute 0–59, hour 0–23, day 1–31, month 1–12, weekday 0–7). Steps must be positive.").font(.caption2).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
            } else if trimTitle.count > 120 {
                Text("Title must be 120 characters or fewer (\(trimTitle.count.formatted()) / 120).").font(.caption2).foregroundStyle(.orange).monospacedDigit().fixedSize(horizontal: false, vertical: true)
            } else if trimPrompt.count > 8000 {
                Text("Prompt must be 8,000 characters or fewer (\(trimPrompt.count.formatted()) / 8,000).").font(.caption2).foregroundStyle(.orange).monospacedDigit().fixedSize(horizontal: false, vertical: true)
            }
            HStack {
                Toggle("Allow redacted web", isOn: $newRoutineWeb)
                    .tip("Disabled in Local Only mode. In Anon Only, scrubs PII/secrets and routes over Tor.")
                Spacer()
                Button("Save") { addRoutine() }.controlSize(.small).fixedSize().disabled(!canAdd)
                    .tip("Requires title (≤120 chars), 5-field cron (e.g. 0 8 * * *), and prompt (≤8,000 chars).")
            }
            if loadingRoutines {
                ProgressView("Loading routines…").controlSize(.small)
            } else if let routineLoadError {
                let message = hasRoutineDraft ? "\(routineLoadError) Your draft stays here." : routineLoadError
                VStack(alignment: .leading, spacing: 4) {
                    Label(message, systemImage: "exclamationmark.triangle.fill")
                        .font(.caption).fixedSize(horizontal: false, vertical: true)
                    Button("Reload routines") { loadRoutines() }.controlSize(.small).disabled(busy)
                }
            } else {
                let q = effRoutines.count > 20 ? routineFilter.trimmingCharacters(in: .whitespacesAndNewlines) : ""
                let qLower = q.lowercased()
                let visible = qLower.isEmpty ? effRoutines : effRoutines.filter { $0.title.lowercased().contains(qLower) }
                if effRoutines.count > 20 {
                    TextField("Filter routines", text: $routineFilter, prompt: Text("Filter \(effRoutines.count.formatted()) routines…"))
                        .labelsHidden().textFieldStyle(.roundedBorder).controlSize(.small)
                }
                if visible.isEmpty {
                    Text(q.isEmpty ? "No saved routines yet. All three fields are required." : "No routines match “\(q)”.").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                } else {
                    ForEach(visible.prefix(routinesLimit)) { r in
                        let cron = r.scheduleCron.trimmingCharacters(in: .whitespacesAndNewlines)
                        let modeStr = r.allowWebResearch ? "Redacted web" : "Offline"
                        HStack(alignment: .top, spacing: 8) {
                            VStack(alignment: .leading, spacing: 1) {
                                Text(verbatim: r.title).font(.callout.weight(.medium)).lineLimit(2).tip("\(r.title)\n\(r.prompt)")
                                HStack(spacing: 4) {
                                    Text(verbatim: cron.isEmpty ? "No schedule" : cron).monospaced()
                                    Text("·")
                                    Text(verbatim: modeStr)
                                }.font(.caption2).foregroundStyle(.secondary)
                            }
                            Spacer(minLength: 6)
                            Button("Preview") { previewRoutine(r.id) }.controlSize(.mini).fixedSize().disabled(busy).tip("Preview privacy settings and redactions without running the routine.")
                            Button(role: .destructive) { removeRoutine(r.id) } label: { Image(systemName: "trash") }
                                .buttonStyle(.borderless).controlSize(.mini).fixedSize().disabled(busy)
                                .accessibilityLabel("Delete \(r.title)").help("Delete routine")
                        }
                    }
                    PagedListFooter(total: visible.count, visible: $routinesLimit, step: 20, style: .link)
                }
            }
            if let p = effLastPlan {
                let mode = Self.routineModeLabel(p.networkMode).trimmingCharacters(in: .whitespacesAndNewlines)
                let countPart = "\(p.redactedEntities.formatted()) \(p.redactedEntities == 1 ? "item" : "items") redacted"
                let prefix = mode.isEmpty ? countPart : "\(mode) · \(countPart)"
                let note = p.note.trimmingCharacters(in: .whitespacesAndNewlines)
                Text(verbatim: note.isEmpty ? prefix : "\(prefix) — \(note)")
                    .font(.caption2.monospacedDigit()).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
        }
    }

    private func fetchAdoptables() async -> [AdoptableWeightCandidateDTO] {
        let h = homeDir, d = dataDir, r = ramBytes
        return await Task.detached(priority: .userInitiated) {
            (try? CloakFFI.scanAdoptableWeights(homeDir: h, dataDir: d, hostRamBytes: r)) ?? []
        }.value
    }
    private func scanAdoptables() {
        runBusy { adoptables = await fetchAdoptables() }
    }
    private func adopt(_ item: AdoptableWeightCandidateDTO) {
        let d = dataDir, r = ramBytes, fd = freeDiskBytes
        runBusy {
            let art = try await Task.detached(priority: .userInitiated) {
                try CloakFFI.adoptWeightZeroCopy(sourcePath: item.path, dataDir: d, hostRamBytes: r, freeDiskBytes: fd)
            }.value
            statusText = "Adopted \(art.displayName) (0 bytes duplicated)."
            onAdopted()
            adoptables = await fetchAdoptables()
        }
    }
    private func validatedLoraInputs() -> (base: String, dataPath: String)? {
        let base = loraBase.trimmingCharacters(in: .whitespacesAndNewlines)
        let dataPath = loraDataDir.trimmingCharacters(in: .whitespacesAndNewlines)
        let bad: (String) -> Bool = {
            $0.isEmpty || $0.hasPrefix("-") || $0.unicodeScalars.contains { $0 == "\0" || $0 == "\n" || $0 == "\r" }
                || $0.split { $0 == "/" || $0 == "\\" }.contains("..")
        }
        var isDir: ObjCBool = false
        let isLink = ((try? FileManager.default.attributesOfItem(atPath: dataPath))?[.type] as? FileAttributeType) == .typeSymbolicLink
        let err: String? = if bad(base) || bad(dataPath) {
            "Model and dataset folder must be non-empty without leading '-', control chars, or '..'."
        } else if isLink || !FileManager.default.fileExists(atPath: dataPath, isDirectory: &isDir) || !isDir.boolValue {
            "Dataset folder must be an existing non-symlink directory."
        } else { nil }
        if let err { loraMetrics = []; statusText = nil; errorText = err; return nil }
        return (base, dataPath)
    }

    private func startLoraRun() {
        guard let (base, dataPath) = validatedLoraInputs() else { return }
        let launchPlan: LocalLoraLaunchPolicy.LaunchPlan
        switch LocalLoraLaunchPolicy.prepare(modelRef: base, effectiveProfile: settings.effectiveSecurityProfile) {
        case .success(let plan): launchPlan = plan
        case .failure(let refusal):
            loraMetrics = []; statusText = nil; errorText = refusal.localizedDescription
            return
        }
        let iters = max(1, min(loraIters, 10_000))
        let outDir = URL(fileURLWithPath: dataDir).appending(path: "adapters/\(UUID().uuidString.prefix(8))").path
        let p = Process(); p.executableURL = URL(fileURLWithPath: "/usr/bin/env")
        p.environment = launchPlan.environment
        p.arguments = ["python3", "-u", "-m", "mlx_lm.lora", "--model", launchPlan.modelArgument, "--train", "--data", dataPath, "--adapter-path", outDir, "--iters", "\(iters)", "--grad-checkpoint"]
        let pipe = Pipe(); p.standardOutput = pipe; p.standardError = pipe
        let (exits, exit) = AsyncStream.makeStream(of: Int32.self)
        p.terminationHandler = { exit.yield($0.terminationStatus); exit.finish() }
        do {
            if try !trainer.start(p, owner: sheetID) { return }
        } catch {
            loraMetrics = []; statusText = nil; errorText = error.localizedDescription
            return
        }
        loraMetrics = []; errorText = nil
        loraTotal = iters
        statusText = "Started MLX LoRA → \(outDir)"
        let total = UInt32(iters)
        Task.detached {
            // SM-16: Run stdout reader and process-exit waiter concurrently so grandchild FD
            // inheritance cannot hang `bytes.lines` and wedge `LoraTrainer.shared` forever.
            let readerTask = Task.detached {
                var step1Ms: UInt64?
                do {
                    for try await line in pipe.fileHandleForReading.bytes.lines {
                        if Task.isCancelled { break }
                        let now = UInt64(Date().timeIntervalSince1970 * 1000)
                        if let pt = try? CloakFFI.parseLoraMetricLine(line, totalIters: total, step1StartedMs: step1Ms, nowMs: now) {
                            if pt.iter == 1, step1Ms == nil { step1Ms = now }
                            await MainActor.run { if trainer.run?.process === p { loraMetrics = [pt] } }
                        }
                    }
                } catch {
                    if !Task.isCancelled {
                        await MainActor.run { if trainer.run?.process === p { errorText = "Couldn’t read all training progress." } }
                    }
                }
            }
            var finalStatus: Int32 = -1
            for await status in exits { finalStatus = status }
            readerTask.cancel()
            try? pipe.fileHandleForReading.close()
            let exitCode = finalStatus
            await MainActor.run {
                if trainer.run?.process !== p { return }
                if trainer.stopping { statusText = "LoRA stopped." }
                else if exitCode == 0 { statusText = "LoRA finished: \(outDir)" }
                else { statusText = "LoRA exited (\(exitCode))." }
                trainer.finish(p)
            }
        }
    }
    private func runBusy(clearStatus: Bool = false, _ work: @escaping @MainActor () async throws -> Void) {
        activeOps += 1
        errorText = nil
        if clearStatus { statusText = nil }
        Task { @MainActor in
            defer { activeOps = max(0, activeOps - 1) }
            do { try await work() }
            catch { errorText = error.localizedDescription }
        }
    }

    private func loadSpecLaunchCache() {
        specCacheGen &+= 1
        let gen = specCacheGen
        let dir = dataDir
        Task.detached(priority: .utility) {
            let list = (try? CloakFFI.listSpecLaunchCache(dataDir: dir)) ?? []
            await MainActor.run {
                guard gen == specCacheGen else { return }
                specCacheEntries = list
            }
        }
    }

    private func runSpecQualify(_ target: DiscoveredLocalModel) {
        let base = target.baseURL.absoluteString, model = target.modelID, draft = draftModelID
        runBusy {
            specReport = try await Task.detached(priority: .userInitiated) {
                try CloakFFI.qualifySpeculativeLoopback(baseURL: base, targetModel: model, draftModel: draft)
            }.value
        }
    }

    private func dispatchRoutinesMCP(_ args: [String: Any]) async -> Result<Data, Error> {
        guard let raw = try? JSONSerialization.data(withJSONObject: args) else {
            return .failure(CloakFFIError(code: "encode_error", message: "Could not encode routine arguments."))
        }
        let d = dataDir
        let h = homeDir
        let profile = settings.effectiveSecurityProfile.rawValue
        return await Task.detached(priority: .userInitiated) {
            Result {
                try CloakFFI.localAIMcpDispatch(
                    dataDir: d,
                    homeDir: h,
                    name: "cloak_routines_manage",
                    argumentsJSON: raw,
                    profile: profile
                )
            }
        }.value
    }

    private func loadRoutines() {
        Task { await refreshRoutines() }
    }

    private func refreshRoutines() async {
        loadingRoutines = true
        defer { loadingRoutines = false }
        do {
            let data = try await dispatchRoutinesMCP(["action": "list"]).get()
            routines = try JSONDecoder().decode([LocalRoutineSpecDTO].self, from: data)
            routineLoadError = nil
            if let lastPlan, !routines.contains(where: { $0.id == lastPlan.routineId }) {
                self.lastPlan = nil
            }
        } catch {
            routineLoadError = error.localizedDescription
            lastPlan = nil
        }
    }

    private func addRoutine() {
        let draft = (newRoutineTitle, newRoutineCron, newRoutinePrompt, newRoutineWeb)
        let routine: [String: Any] = [
            "id": UUID().uuidString,
            "title": newRoutineTitle.trimmingCharacters(in: .whitespacesAndNewlines),
            "scheduleCron": newRoutineCron.trimmingCharacters(in: .whitespacesAndNewlines),
            "prompt": newRoutinePrompt.trimmingCharacters(in: .whitespacesAndNewlines),
            "allowWebResearch": newRoutineWeb,
            "enabled": true,
        ]
        runBusy(clearStatus: true) {
            let result = await dispatchRoutinesMCP(["action": "upsert", "routine": routine])
            if case .success = result, draft == (newRoutineTitle, newRoutineCron, newRoutinePrompt, newRoutineWeb) {
                newRoutineTitle = ""
                newRoutinePrompt = ""
            }
            await refreshRoutines()
            if case .failure(let err) = result, routineLoadError == nil {
                errorText = err.localizedDescription
            }
        }
    }

    private func removeRoutine(_ id: String) {
        runBusy {
            _ = try await dispatchRoutinesMCP(["action": "remove", "id": id]).get()
            await refreshRoutines()
        }
    }

    private func previewRoutine(_ id: String) {
        runBusy {
            let data = try await dispatchRoutinesMCP(["action": "plan", "id": id]).get()
            lastPlan = try JSONDecoder().decode(RoutineExecutionPlanDTO.self, from: data)
        }
    }

    private func pickFolder(_ done: (String) -> Void) {
        if let url = CloakFilePanel.pickModal(CloakFilePanel.open(directories: true)) {
            done(url.path)
        }
    }
}
