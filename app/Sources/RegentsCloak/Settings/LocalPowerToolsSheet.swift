import AppKit
import CloakChat
import CloakControl
import CloakFFI
import CloakSupervisor
import SwiftUI

// A dismissed sheet may still be waiting for its trainer to exit.
@MainActor @Observable private final class LoraTrainer {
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

    @State private var tab: Tab = .adopt; @State private var adoptables: [AdoptableWeightCandidateDTO] = []; @State private var busy = false
    @State private var statusText: String?; @State private var errorText: String?; @State private var loraBase = "mlx-community/Qwen3.5-4B-MLX-4bit"
    @State private var loraDataDir = ""; @State private var loraIters = 100; @State private var loraMetrics: [LoraMetricsPointDTO] = []
    @State private var routines: [LocalRoutineSpecDTO] = []
    @State private var sheetID = UUID()
    @State private var loraTotal: Int?
    @State private var thermal = ProcessInfo.processInfo.thermalState
    private let trainer = LoraTrainer.shared
    private var loraRunning: Bool { trainer.run?.owner == sheetID }
    @State private var newRoutineTitle = ""; @State private var newRoutineCron = "0 8 * * *"; @State private var newRoutinePrompt = ""
    @State private var newRoutineWeb = false; @State private var lastPlan: RoutineExecutionPlanDTO?; @State private var adoptLimit = 12
    @State private var routinesLimit = 20; @State private var routineFilter = ""; @State private var draftModelID = ""
    @State private var specReport: SpeculativeQualificationReportDTO?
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
    private var effLastPlan: RoutineExecutionPlanDTO? { BreakUIStore.shared.powerToolsOverlay?.plan ?? lastPlan }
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
                ViewThatFits(in: .horizontal) {
                    Picker("Tool", selection: $tab) { ForEach(Tab.allCases) { Text($0.rawValue).tag($0) } }
                        .pickerStyle(.segmented).labelsHidden().fixedSize()
                    Picker("Tool", selection: $tab) { ForEach(Tab.allCases) { Text($0.rawValue).tag($0) } }
                        .pickerStyle(.menu)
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
                    if let errorText { Section { Label(errorText, systemImage: "exclamationmark.triangle.fill").font(.caption).foregroundStyle(.red).fixedSize(horizontal: false, vertical: true).textSelection(.enabled) } }
                    if let statusText { Section { Text(statusText).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) } }
                }.formStyle(.grouped)
            }
        } footer: {
            let doneBtn = Button("Done") { if !isCloseBlocked { onClose() } }
                .keyboardShortcut(.cancelAction).disabled(isCloseBlocked).fixedSize()
                .help(loraRunning ? (trainer.stopping ? "Waiting for LoRA to stop." : "Stop the active LoRA run before closing.") : "Close Local AI Tools")
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 10) {
                    Text("Agent-drivable via Cloak Context MCP").font(.caption2).foregroundStyle(.tertiary).fixedSize()
                        .tip("Hermes, Claude Code, Codex, and Pi can invoke these tools via POST /v1/context/mcp.")
                    Spacer(minLength: 8)
                    doneBtn
                }
                HStack(spacing: 8) {
                    Text("Cloak Context MCP").font(.caption2).foregroundStyle(.tertiary).lineLimit(1)
                        .tip("Hermes, Claude Code, Codex, and Pi can invoke these tools via POST /v1/context/mcp.")
                    Spacer(minLength: 4)
                    doneBtn
                }
            }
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
            scanAdoptables(); loadRoutines()
        }
        .onReceive(NotificationCenter.default.publisher(for: ProcessInfo.thermalStateDidChangeNotification).receive(on: RunLoop.main)) { _ in
            thermal = ProcessInfo.processInfo.thermalState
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
                            Text(item.displayName).font(.callout).lineLimit(1).truncationMode(.middle)
                            Text(metaParts.joined(separator: " · "))
                                .font(.caption2).foregroundStyle(.secondary).monospacedDigit().lineLimit(1).truncationMode(.middle)
                        }.tip("\(item.displayName)\n\(item.path)")
                        Spacer(minLength: 6)
                        if item.alreadyPinned { StatusPill("Pinned", .ready).fixedSize() }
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
            let thermalPill = StatusPill(hot ? "High thermal pressure" : "Thermal OK", hot ? .attention : .ready)
                .fixedSize().tip("macOS reports thermal pressure. Cloak doesn’t pause training automatically.")
            let trainAction = Group {
                if trainer.stopping { Text("Stopping…") }
                else if loraRunning { Button("Stop") { trainer.stop(sheetID) }.controlSize(.small).fixedSize() }
                else if trainer.run != nil { Text("Training in another window").fixedSize(horizontal: false, vertical: true) }
                else {
                    Button("Train on This Mac") { startLoraRun() }.buttonStyle(.cloakProminent).controlSize(.small).fixedSize()
                        .disabled(busy || loraDataDir.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                        .tip("Requires python3 with mlx_lm installed. Always use Privacy-Shield-scrubbed JSONL from Data Recipes.")
                }
            }
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 8) { thermalPill; Spacer(minLength: 8); trainAction }
                VStack(alignment: .leading, spacing: 6) { thermalPill; HStack { Spacer(minLength: 0); trainAction } }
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
        Section {
            if let target = effDiscovered.first {
                LabeledContent("Target server") {
                    Text(target.modelID).font(.caption.monospaced()).foregroundStyle(.secondary)
                        .lineLimit(1).truncationMode(.middle).help(target.modelID).textSelection(.enabled)
                }
                TextField("Draft model ID", text: $draftModelID, prompt: Text("e.g. qwen3-0.6b-draft")).textFieldStyle(.roundedBorder)
                HStack {
                    Spacer()
                    Button(busy ? "Benchmarking…" : "Qualify A/B Speed") { runSpecQualify(target) }.buttonStyle(.cloakProminent).controlSize(.small).fixedSize()
                        .disabled(busy || draftModelID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                        .tip("Measures baseline vs. draft tok/s on this Mac and only keeps speculative decoding enabled if speedup ≥ 1.05×.")
                }
                if let r = effSpecReport {
                    let ratioText = r.speedupRatio.isFinite ? " (\(r.speedupRatio.formatted(.number.precision(.fractionLength(2))))x)" : ""
                    HStack(alignment: .top, spacing: 8) {
                        StatusPill(r.keepEnabled ? "Enabled\(ratioText)" : "Auto-Disabled", r.keepEnabled ? .ready : .off).fixedSize()
                        Text(r.summary).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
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
    private static func isValidCron(_ raw: String) -> Bool {
        let parts = raw.split(whereSeparator: \.isWhitespace)
        return parts.count == 5 && parts.allSatisfy { $0.allSatisfy { $0.isNumber || "*/,-".contains($0) } }
    }

    @ViewBuilder private var routinesTab: some View {
        Section {
            let titleField = TextField("Routine title", text: $newRoutineTitle, prompt: Text("Title (e.g. Morning Brief)")).labelsHidden().textFieldStyle(.roundedBorder)
            let cronField = TextField("Cron schedule", text: $newRoutineCron, prompt: Text("0 8 * * *")).labelsHidden().textFieldStyle(.roundedBorder).font(.caption.monospaced())
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 6) {
                    titleField.frame(minWidth: 150)
                    cronField.frame(minWidth: 115, maxWidth: 150)
                }
                VStack(alignment: .leading, spacing: 6) { titleField; cronField }
            }
            TextField("Prompt", text: $newRoutinePrompt, prompt: Text("What this routine should check or summarize…"), axis: .vertical)
                .lineLimit(2...5).textFieldStyle(.roundedBorder)
            let trimTitle = newRoutineTitle.trimmingCharacters(in: .whitespacesAndNewlines)
            let trimPrompt = newRoutinePrompt.trimmingCharacters(in: .whitespacesAndNewlines)
            let cronValid = Self.isValidCron(newRoutineCron)
            let canAdd = !busy && !loadingRoutines && routineLoadError == nil
                && !trimTitle.isEmpty && trimTitle.count <= 120 && !trimPrompt.isEmpty && trimPrompt.count <= 8000 && cronValid
            if !newRoutineCron.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && !cronValid {
                Text("Cron must have 5 fields (minute hour day month weekday), e.g. 0 8 * * *.").font(.caption2).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
            } else if trimTitle.count > 120 {
                Text("Title must be 120 characters or fewer (\(trimTitle.count.formatted()) / 120).").font(.caption2).foregroundStyle(.orange).monospacedDigit().fixedSize(horizontal: false, vertical: true)
            } else if trimPrompt.count > 8000 {
                Text("Prompt must be 8,000 characters or fewer (\(trimPrompt.count.formatted()) / 8,000).").font(.caption2).foregroundStyle(.orange).monospacedDigit().fixedSize(horizontal: false, vertical: true)
            }
            HStack {
                Toggle("Allow redacted web", isOn: $newRoutineWeb)
                    .tip("Disabled in Local Only mode. In Anon Only, scrubs PII/secrets and routes over Tor.")
                Spacer()
                Button("Add") { addRoutine() }.controlSize(.small).fixedSize().disabled(!canAdd)
                    .tip("Requires title (≤120 chars), 5-field cron (e.g. 0 8 * * *), and prompt (≤8,000 chars).")
            }
            if loadingRoutines {
                ProgressView("Loading routines…").controlSize(.small)
            } else if let routineLoadError {
                Label(routineLoadError, systemImage: "exclamationmark.triangle.fill")
                    .font(.caption).fixedSize(horizontal: false, vertical: true)
                HStack {
                    Button("Reload routines") { loadRoutines() }.disabled(busy).fixedSize()
                    if hasRoutineDraft {
                        Text("Reload before adding. Your draft stays here.")
                            .font(.caption).fixedSize(horizontal: false, vertical: true)
                    }
                }
            } else if effRoutines.isEmpty {
                Text("No scheduled routines yet. Add a title, 5-field cron schedule, and prompt above.").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            } else {
                let q = effRoutines.count > 20 ? routineFilter.trimmingCharacters(in: .whitespacesAndNewlines) : ""
                let qLower = q.lowercased()
                let visible = qLower.isEmpty ? effRoutines : effRoutines.filter { $0.title.lowercased().contains(qLower) }
                if effRoutines.count > 20 {
                    TextField("Filter routines", text: $routineFilter, prompt: Text("Filter \(effRoutines.count.formatted()) routines…"))
                        .labelsHidden().textFieldStyle(.roundedBorder).controlSize(.small)
                }
                if visible.isEmpty {
                    Text("No routines match “\(q)”.").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                } else {
                    ForEach(visible.prefix(routinesLimit)) { r in
                        let cron = r.scheduleCron.trimmingCharacters(in: .whitespacesAndNewlines)
                        let modeStr = r.allowWebResearch ? "Redacted web" : "Offline"
                        HStack(alignment: .top, spacing: 8) {
                            VStack(alignment: .leading, spacing: 1) {
                                Text(r.title).font(.callout.weight(.medium)).lineLimit(2).tip("\(r.title)\n\(r.prompt)")
                                HStack(spacing: 4) {
                                    if !cron.isEmpty {
                                        Text(cron).font(.caption2.monospaced()).foregroundStyle(.secondary)
                                        Text("·").font(.caption2).foregroundStyle(.secondary)
                                    }
                                    Text(modeStr).font(.caption2).foregroundStyle(.secondary)
                                }
                            }
                            Spacer(minLength: 6)
                            Button("Plan") { previewRoutine(r.id) }.controlSize(.mini).fixedSize().disabled(busy).tip("Dry-run SecurityProfile & Privacy Shield query redaction.")
                            Button(role: .destructive) { removeRoutine(r.id) } label: { Image(systemName: "trash") }
                                .buttonStyle(.borderless).controlSize(.mini).fixedSize().disabled(busy)
                                .accessibilityLabel("Delete \(r.title)").help("Delete routine")
                        }
                    }
                    if visible.count > routinesLimit {
                        Button("Show more (\((visible.count - routinesLimit).formatted()) remaining)") { routinesLimit += 20 }.buttonStyle(.link).font(.caption).monospacedDigit()
                    }
                }
            }
            if let p = effLastPlan {
                let mode = Self.routineModeLabel(p.networkMode).trimmingCharacters(in: .whitespacesAndNewlines)
                let countPart = "\(p.redactedEntities.formatted()) \(p.redactedEntities == 1 ? "item" : "items") redacted"
                let prefix = mode.isEmpty ? countPart : "\(mode) · \(countPart)"
                let note = p.note.trimmingCharacters(in: .whitespacesAndNewlines)
                Text(note.isEmpty ? prefix : "\(prefix) — \(note)")
                    .font(.caption2.monospacedDigit()).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
        }
    }

    private func scanAdoptables() {
        busy = true; errorText = nil; let h = homeDir, d = dataDir, r = ramBytes
        Task.detached(priority: .userInitiated) { let list = (try? CloakFFI.scanAdoptableWeights(homeDir: h, dataDir: d, hostRamBytes: r)) ?? []; await MainActor.run { adoptables = list; busy = false } }
    }
    private func adopt(_ item: AdoptableWeightCandidateDTO) {
        busy = true; errorText = nil; let d = dataDir, r = ramBytes, fd = freeDiskBytes
        Task.detached(priority: .userInitiated) {
            do { let art = try CloakFFI.adoptWeightZeroCopy(sourcePath: item.path, dataDir: d, hostRamBytes: r, freeDiskBytes: fd); await MainActor.run { statusText = "Adopted \(art.displayName) (0 bytes duplicated)."; busy = false; onAdopted(); scanAdoptables() } }
            catch { await MainActor.run { errorText = error.localizedDescription; busy = false } }
        }
    }
    private func startLoraRun() {
        let outDir = URL(fileURLWithPath: dataDir).appending(path: "adapters/\(UUID().uuidString.prefix(8))").path
        let p = Process(); p.executableURL = URL(fileURLWithPath: "/usr/bin/env")
        p.arguments = ["python3", "-u", "-m", "mlx_lm.lora", "--model", loraBase, "--train", "--data", loraDataDir, "--adapter-path", outDir, "--iters", "\(loraIters)", "--grad-checkpoint"]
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
        loraTotal = loraIters
        statusText = "Started MLX LoRA → \(outDir)"
        let total = UInt32(loraIters)
        Task.detached {
            var step1Ms: UInt64?
            do {
                for try await line in pipe.fileHandleForReading.bytes.lines {
                    let now = UInt64(Date().timeIntervalSince1970 * 1000)
                    if let pt = try? CloakFFI.parseLoraMetricLine(line, totalIters: total, step1StartedMs: step1Ms, nowMs: now) {
                        if pt.iter == 1, step1Ms == nil { step1Ms = now }
                        await MainActor.run { if trainer.run?.process === p { loraMetrics = [pt] } }
                    }
                }
            } catch {
                await MainActor.run { if trainer.run?.process === p { errorText = "Couldn’t read all training progress." } }
            }
            for await status in exits {
                await MainActor.run {
                    if trainer.run?.process !== p { return }
                    if trainer.stopping { statusText = "LoRA stopped." }
                    else if status == 0 { statusText = "LoRA finished: \(outDir)" }
                    else { statusText = "LoRA exited (\(status))." }
                    trainer.finish(p)
                }
            }
        }
    }
    private func runSpecQualify(_ target: DiscoveredLocalModel) {
        busy = true; errorText = nil; let base = target.baseURL.absoluteString, m = target.modelID, d = draftModelID
        Task.detached(priority: .userInitiated) {
            do { let rep = try CloakFFI.qualifySpeculativeLoopback(baseURL: base, targetModel: m, draftModel: d); await MainActor.run { specReport = rep; busy = false } }
            catch { await MainActor.run { errorText = error.localizedDescription; busy = false } }
        }
    }
    private func dispatchRoutinesMCP(_ args: [String: Any]) async -> Result<Data, Error> {
        let raw: Data
        do { raw = try JSONSerialization.data(withJSONObject: args) }
        catch { return .failure(error) }
        let d = dataDir, h = homeDir, profile = settings.securityProfile.rawValue
        return await Task.detached(priority: .userInitiated) {
            Result { try CloakFFI.localAIMcpDispatch(dataDir: d, homeDir: h, name: "cloak_routines_manage", argumentsJSON: raw, profile: profile) }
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
            if let lastPlan, !routines.contains(where: { $0.id == lastPlan.routineId }) { self.lastPlan = nil }
        } catch {
            routineLoadError = error.localizedDescription
            lastPlan = nil
        }
    }
    private func addRoutine() {
        let draft = (newRoutineTitle, newRoutineCron, newRoutinePrompt, newRoutineWeb)
        let r: [String: Any] = ["id": UUID().uuidString, "title": newRoutineTitle, "scheduleCron": newRoutineCron,
                                "prompt": newRoutinePrompt, "allowWebResearch": newRoutineWeb, "enabled": true]
        busy = true; errorText = nil; statusText = nil
        Task { @MainActor in
            defer { busy = false }
            let result = await dispatchRoutinesMCP(["action": "upsert", "routine": r])
            if case .success = result, draft == (newRoutineTitle, newRoutineCron, newRoutinePrompt, newRoutineWeb) {
                newRoutineTitle = ""; newRoutinePrompt = ""
            }
            await refreshRoutines()
            if case .failure(let err) = result, routineLoadError == nil { errorText = err.localizedDescription }
        }
    }
    private func removeRoutine(_ id: String) {
        busy = true; errorText = nil
        Task { @MainActor in
            defer { busy = false }
            switch await dispatchRoutinesMCP(["action": "remove", "id": id]) {
            case .success:
                await refreshRoutines()
            case .failure(let err):
                errorText = err.localizedDescription
            }
        }
    }
    private func previewRoutine(_ id: String) {
        busy = true; errorText = nil
        Task { @MainActor in
            defer { busy = false }
            switch await dispatchRoutinesMCP(["action": "plan", "id": id]) {
            case .success(let d):
                do { lastPlan = try JSONDecoder().decode(RoutineExecutionPlanDTO.self, from: d) }
                catch { errorText = error.localizedDescription }
            case .failure(let err):
                errorText = err.localizedDescription
            }
        }
    }
    private func pickFolder(_ done: (String) -> Void) { let p = NSOpenPanel(); p.canChooseFiles = false; p.canChooseDirectories = true; if p.runModal() == .OK, let u = p.url { done(u.path) } }
}
