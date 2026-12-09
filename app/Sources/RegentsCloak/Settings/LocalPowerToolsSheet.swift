import AppKit
import CloakChat
import CloakControl
import CloakFFI
import CloakSupervisor
import SwiftUI
import Synchronization

/// Minimal Apple-like Local AI Power Tools sheet (#7 Adopt, #9 MLX LoRA Train, #10 Routines, #11 Draft Speed).
/// Function over text: tooltips carry technical explanations; every tool is also MCP-drivable via CloakDoor.
struct LocalPowerToolsSheet: View {
    @Bindable var settings: AppSettings
    let discovered: [DiscoveredLocalModel]
    let freeDiskBytes: UInt64?
    let onAdopted: () -> Void
    let onClose: () -> Void
    var initialTab: Tab = .adopt

    @State private var tab: Tab = .adopt
    @State private var adoptables: [AdoptableWeightCandidateDTO] = []
    @State private var busy = false
    @State private var statusText: String?
    @State private var errorText: String?
    // #9 LoRA Train
    @State private var loraBase = "mlx-community/Qwen3.5-4B-MLX-4bit"
    @State private var loraDataDir = ""
    @State private var loraIters = 100
    @State private var loraMetrics: [LoraMetricsPointDTO] = []
    @State private var loraRunning = false
    @State private var loraProc: Process?
    // #10 Routines
    @State private var routines: [LocalRoutineSpecDTO] = []
    @State private var newRoutineTitle = ""
    @State private var newRoutineCron = "0 8 * * *"
    @State private var newRoutinePrompt = ""
    @State private var newRoutineWeb = false
    @State private var lastPlan: RoutineExecutionPlanDTO?
    // #11 Speculative Draft Speed
    @State private var draftModelID = ""
    @State private var specReport: SpeculativeQualificationReportDTO?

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

    var body: some View {
        VStack(spacing: 0) {
            HStack {
                Text("Local AI Tools").font(.headline)
                Spacer()
                Picker("Tool", selection: $tab) { ForEach(Tab.allCases) { Text($0.rawValue).tag($0) } }
                    .pickerStyle(.segmented).labelsHidden().fixedSize()
            }.padding(.horizontal, 18).padding(.vertical, 12)
            Divider()
            Form {
                switch tab {
                case .adopt: adoptTab
                case .lora: loraTab
                case .draft: draftTab
                case .routines: routinesTab
                }
                if let errorText { Section { Label(errorText, systemImage: "exclamationmark.triangle.fill").font(.caption).foregroundStyle(.red) } }
                if let statusText { Section { Text(statusText).font(.caption).foregroundStyle(.secondary) } }
            }.formStyle(.grouped)
            Divider()
            HStack {
                Text("Agent-drivable via Cloak Context MCP").font(.caption2).foregroundStyle(.tertiary)
                    .tip("Hermes, Claude Code, Codex, and Pi can invoke these tools via POST /v1/context/mcp.")
                Spacer()
                Button("Done", action: onClose).keyboardShortcut(.cancelAction)
            }.padding(.horizontal, 18).padding(.vertical, 10)
        }
        .frame(width: 560, height: 480)
        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
        .environment(\.layoutDirection, BreakUIStore.shared.layoutDirection)
        #endif
        .onAppear { tab = initialTab; scanAdoptables(); loadRoutines() }
    }

    @ViewBuilder private var adoptTab: some View {
        Section {
            HStack {
                Text("Existing local weights").font(.callout.weight(.medium))
                Spacer()
                Button(busy ? "Scanning…" : "Rescan") { scanAdoptables() }.controlSize(.small).disabled(busy)
                    .tip("Scans Ollama, LM Studio, Hugging Face cache, and Jan for GGUF/MLX weights to pin with zero duplicate bytes.")
            }
            if effAdoptables.isEmpty {
                Text("No unpinned weights found in Ollama, LM Studio, HF cache, or Jan.").font(.caption).foregroundStyle(.secondary)
            } else {
                ForEach(effAdoptables.prefix(12)) { item in
                    HStack(spacing: 8) {
                        Circle().fill(item.fitsRam ? Color.green : Color.orange).frame(width: 7, height: 7)
                            .tip(item.fitsRam ? "Fits this Mac's RAM" : "May exceed comfortable RAM")
                        VStack(alignment: .leading, spacing: 1) {
                            Text(item.displayName).font(.callout).lineLimit(1)
                            Text("\(item.source) · \(item.format.uppercased()) · \(ByteCountFormatter.string(fromByteCount: Int64(item.sizeBytes), countStyle: .file))")
                                .font(.caption2).foregroundStyle(.secondary).monospacedDigit()
                        }.tip(item.path)
                        Spacer()
                        if item.alreadyPinned { StatusPill("Pinned", .ready) }
                        else { Button("Adopt") { adopt(item) }.controlSize(.small).disabled(busy).tip("Zero-copy pin without duplicating gigabytes on SSD.") }
                    }
                }
            }
        }
    }

    @ViewBuilder private var loraTab: some View {
        Section {
            TextField("Base MLX model", text: $loraBase).textFieldStyle(.roundedBorder)
            HStack(spacing: 6) {
                TextField("Scrubbed JSONL folder", text: $loraDataDir).textFieldStyle(.roundedBorder)
                Button("Choose…") { pickFolder { loraDataDir = $0 } }.controlSize(.small)
            }
            Stepper("Iterations: \(loraIters)", value: $loraIters, in: 20...1000, step: 20)
                .tip("Trains via supervised mlx_lm.lora with gradient checkpointing; pauses automatically under high thermal pressure.")
            HStack {
                let thermal = ProcessInfo.processInfo.thermalState
                StatusPill(thermal.rawValue >= ProcessInfo.ThermalState.serious.rawValue ? "Thermal Pause" : "Thermal OK",
                           thermal.rawValue >= ProcessInfo.ThermalState.serious.rawValue ? .attention : .ready)
                    .tip("Respects macOS thermal state so your Mac stays responsive.")
                Spacer()
                if loraRunning { Button("Stop") { loraProc?.terminate(); loraRunning = false }.controlSize(.small) }
                else {
                    Button("Train on This Mac") { startLoraRun() }.buttonStyle(.borderedProminent).controlSize(.small)
                        .disabled(loraDataDir.trimmingCharacters(in: .whitespaces).isEmpty)
                        .tip("Requires python3 with mlx_lm installed. Always use Privacy-Shield-scrubbed JSONL from Data Recipes.")
                }
            }
            if !effLoraMetrics.isEmpty {
                let latest = effLoraMetrics.last!
                HStack(spacing: 10) {
                    Text("Iter \(latest.iter)/\(loraIters)").font(.caption.monospacedDigit())
                    if let l = latest.trainLoss { Text(String(format: "Loss %.3f", l)).font(.caption.monospacedDigit()).foregroundStyle(.secondary) }
                    if let eta = latest.etaSeconds { Text("ETA \(eta)s").font(.caption.monospacedDigit()).foregroundStyle(.secondary) }
                }
            }
        }
    }

    @ViewBuilder private var draftTab: some View {
        Section {
            if let target = effDiscovered.first {
                LabeledContent("Target server") { Text(target.modelID).font(.caption.monospaced()).foregroundStyle(.secondary) }
                TextField("Draft model ID", text: $draftModelID, prompt: Text("e.g. qwen3-0.6b-draft")).textFieldStyle(.roundedBorder)
                HStack {
                    Spacer()
                    Button(busy ? "Benchmarking…" : "Qualify A/B Speed") { runSpecQualify(target) }.buttonStyle(.borderedProminent).controlSize(.small)
                        .disabled(busy || draftModelID.trimmingCharacters(in: .whitespaces).isEmpty)
                        .tip("Measures baseline vs. draft tok/s on this Mac and only keeps speculative decoding enabled if speedup ≥ 1.05×.")
                }
                if let r = effSpecReport {
                    HStack(spacing: 8) {
                        StatusPill(r.keepEnabled ? "Enabled (\(String(format: "%.2fx", r.speedupRatio)))" : "Auto-Disabled", r.keepEnabled ? .ready : .off)
                        Text(r.summary).font(.caption).foregroundStyle(.secondary)
                    }
                }
            } else {
                Text("Start a local model server to run A/B speculative qualification.").font(.caption).foregroundStyle(.secondary)
            }
        }
    }

    @ViewBuilder private var routinesTab: some View {
        Section {
            HStack(spacing: 6) {
                TextField("Title", text: $newRoutineTitle).textFieldStyle(.roundedBorder)
                TextField("Cron", text: $newRoutineCron).textFieldStyle(.roundedBorder).frame(width: 95).font(.caption.monospaced())
            }
            TextField("Prompt", text: $newRoutinePrompt).textFieldStyle(.roundedBorder)
            HStack {
                Toggle("Allow redacted web", isOn: $newRoutineWeb)
                    .tip("Disabled in Local Only mode. In Anon Only, scrubs PII/secrets and routes over Tor.")
                Spacer()
                Button("Add") { addRoutine() }.controlSize(.small)
                    .disabled(newRoutineTitle.trimmingCharacters(in: .whitespaces).isEmpty || newRoutinePrompt.trimmingCharacters(in: .whitespaces).isEmpty)
            }
            ForEach(effRoutines) { r in
                HStack {
                    VStack(alignment: .leading, spacing: 1) {
                        Text(r.title).font(.callout.weight(.medium))
                        Text("\(r.scheduleCron) · \(r.allowWebResearch ? "Redacted web" : "Offline")").font(.caption2).foregroundStyle(.secondary)
                    }.tip(r.prompt)
                    Spacer()
                    Button("Plan") { previewRoutine(r.id) }.controlSize(.mini).tip("Dry-run SecurityProfile & Privacy Shield query redaction.")
                    Button(role: .destructive) { removeRoutine(r.id) } label: { Image(systemName: "trash") }.buttonStyle(.borderless).controlSize(.mini)
                }
            }
            if let p = effLastPlan {
                Text("\(p.networkMode) · \(p.redactedEntities) redacted — \(p.note)").font(.caption2).foregroundStyle(.secondary)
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
        p.arguments = ["python3", "-m", "mlx_lm.lora", "--model", loraBase, "--train", "--data", loraDataDir, "--adapter-path", outDir, "--iters", "\(loraIters)", "--grad-checkpoint"]
        let pipe = Pipe(); p.standardOutput = pipe; p.standardError = pipe
        loraMetrics = []; loraRunning = true; loraProc = p; errorText = nil; statusText = "Started MLX LoRA -> \(outDir)"
        let total = UInt32(loraIters); let step1Ms = Mutex<UInt64?>(nil)
        pipe.fileHandleForReading.readabilityHandler = { fh in
            guard let chunk = String(data: fh.availableData, encoding: .utf8), !chunk.isEmpty else { return }
            let now = UInt64(Date().timeIntervalSince1970 * 1000)
            for line in chunk.split(separator: "\n") {
                if let pt = try? CloakFFI.parseLoraMetricLine(String(line), totalIters: total, step1StartedMs: step1Ms.withLock { $0 }, nowMs: now) {
                    if pt.iter == 1 { step1Ms.withLock { if $0 == nil { $0 = now } } }
                    Task { @MainActor in loraMetrics.append(pt) }
                }
            }
        }
        p.terminationHandler = { proc in pipe.fileHandleForReading.readabilityHandler = nil; Task { @MainActor in loraRunning = false; statusText = proc.terminationStatus == 0 ? "LoRA finished: \(outDir)" : "LoRA exited (\(proc.terminationStatus))." } }
        do { try p.run() } catch { loraRunning = false; errorText = error.localizedDescription }
    }
    private func runSpecQualify(_ target: DiscoveredLocalModel) {
        busy = true; errorText = nil; let base = target.baseURL.absoluteString, m = target.modelID, d = draftModelID
        Task.detached(priority: .userInitiated) {
            do { let rep = try CloakFFI.qualifySpeculativeLoopback(baseURL: base, targetModel: m, draftModel: d); await MainActor.run { specReport = rep; busy = false } }
            catch { await MainActor.run { errorText = error.localizedDescription; busy = false } }
        }
    }
    private func callRoutinesMCP(_ args: [String: Any]) -> Data? {
        guard let raw = try? JSONSerialization.data(withJSONObject: args) else { return nil }
        return try? CloakFFI.localAIMcpDispatch(dataDir: dataDir, homeDir: homeDir, name: "cloak_routines_manage", argumentsJSON: raw, profile: settings.securityProfile.rawValue)
    }
    private func loadRoutines() { if let d = callRoutinesMCP(["action": "list"]), let list = try? JSONDecoder().decode([LocalRoutineSpecDTO].self, from: d) { routines = list } }
    private func addRoutine() {
        let r: [String: Any] = ["id": UUID().uuidString, "title": newRoutineTitle, "scheduleCron": newRoutineCron, "prompt": newRoutinePrompt, "allowWebResearch": newRoutineWeb, "enabled": true]
        _ = callRoutinesMCP(["action": "upsert", "routine": r]); newRoutineTitle = ""; newRoutinePrompt = ""; loadRoutines()
    }
    private func removeRoutine(_ id: String) { _ = callRoutinesMCP(["action": "remove", "id": id]); loadRoutines() }
    private func previewRoutine(_ id: String) { if let d = callRoutinesMCP(["action": "plan", "id": id]), let p = try? JSONDecoder().decode(RoutineExecutionPlanDTO.self, from: d) { lastPlan = p } }
    private func pickFolder(_ done: (String) -> Void) { let p = NSOpenPanel(); p.canChooseFiles = false; p.canChooseDirectories = true; if p.runModal() == .OK, let u = p.url { done(u.path) } }
}
