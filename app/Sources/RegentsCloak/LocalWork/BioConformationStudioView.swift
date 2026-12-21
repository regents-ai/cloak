import AppKit
import CloakChat
import CloakControl
import CloakSupervisor
import Metal
import SceneKit
import SwiftUI
import UniformTypeIdentifiers

/// Upgrade #4: Apple Silicon Metal Hardware Gauge & Science Runtime Readiness Strip.
struct BioHardwareGaugeStrip: View {
    let store: BioStore
    let openNotebook: @MainActor (String) -> Void
    let onExternalURL: (URL) -> Void
    @State private var showMoreBioModels = false

    private var hardware: MacHardwareProfile { .current }
    private var gpuName: String { MTLCreateSystemDefaultDevice()?.name ?? hardware.brandString }
    private var allScienceModels: [TestedModelRecord] {
        LocalModelCatalog.records(for: .science, memoryGiB: hardware.memoryGiB, chipTier: Self.chipTier(hardware.tier))
    }
    private var scienceModel: TestedModelRecord? {
        allScienceModels.first ?? LocalModelCatalog.recommended(for: .science, memoryGiB: hardware.memoryGiB, chipTier: Self.chipTier(hardware.tier))
    }

    var body: some View {
        let model = scienceModel
        let modelName = model?.name ?? "BioEmu2-MLX"
        AppleSettingsGroup {
            AppleSettingsRow(
                "This Mac",
                subtitle: "\(hardware.memoryGiB.formatted()) GB unified memory · ~2 GB for BioEmu2-MLX"
            ) {
                Text(verbatim: gpuName)
                    .font(.callout)
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                    .truncationMode(.tail)
                    .help(gpuName)
            }
            Divider().padding(.leading, 14)
            HStack(alignment: .top, spacing: 10) {
                BrandLogoView(asset: .bio, size: 20).padding(.top, 11).padding(.leading, 14)
                AppleSettingsRow(
                    modelName,
                    subtitle: "Local protein conformation model · unpublished sequences stay on this Mac"
                ) {
                    HStack(spacing: 10) {
                        if let url = model?.repositoryURL {
                            AppleBlueLink(title: "Hugging Face", external: true) { onExternalURL(url) }
                        }
                        Button("Open Studio") {
                            Task { await store.openBioEmu2Notebook(onOpenNotebook: openNotebook) }
                        }
                        .buttonStyle(.cloakProminent).controlSize(.small).fixedSize()
                        .disabled(store.isBusy)
                    }
                }
                .padding(.leading, -10)
            }
            Divider().padding(.leading, 14)
            localRunner
            Divider().padding(.leading, 14)
            let extraModels = Array(allScienceModels.dropFirst())
            if !extraModels.isEmpty {
                let extraNames = extraModels.map(\.name).joined(separator: ", ")
                Button {
                    showMoreBioModels.toggle()
                } label: {
                    HStack(spacing: 8) {
                        Image(systemName: showMoreBioModels ? "chevron.down" : "chevron.right")
                            .font(.caption.weight(.semibold)).foregroundStyle(.secondary).frame(width: 12)
                        Text("More Local Bio Models")
                            .font(.callout).foregroundStyle(.primary)
                        Spacer(minLength: 8)
                        Text(verbatim: "\(extraModels.count) models · \(extraNames)")
                            .font(.caption).foregroundStyle(.secondary).lineLimit(1).truncationMode(.tail)
                            .help(extraNames)
                    }
                    .padding(.horizontal, 14).padding(.vertical, 10)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                if showMoreBioModels {
                    ForEach(extraModels) { extra in
                        Divider().padding(.leading, 28)
                        AppleSettingsRow(extra.name, subtitle: "\(extra.usedFor) · \(extra.resourceSummary)") {
                            if let url = extra.repositoryURL {
                                AppleBlueLink(title: "Hugging Face", external: true) { onExternalURL(url) }
                            }
                        }
                    }
                }
                Divider().padding(.leading, 14)
            }
            AppleSettingsRow(
                "Research Templates",
                subtitle: "BioEmu2-MLX, Bio Protocol BioDAOs, Bio × AI Meta-Analysis & Local Models"
            ) {
                Menu("Open Template") {
                    ForEach(ScienceUI.scienceTemplates, id: \.id) { tpl in
                        Button(tpl.title) { Task { await store.openScienceTemplate(templateID: tpl.id, onOpenNotebook: openNotebook) } }
                    }
                }
                .controlSize(.small)
                .disabled(store.isBusy)
            }
        }
        .cloakAgentDetails(
            CloakAgentDetailSpec(
                elementID: "bio.explore.runtime",
                tier: .group,
                title: "Apple Silicon & BioEmu2-MLX Runtime",
                summary: "Local hardware profile and local Python/marimo/MLX tool detection.",
                fields: [
                    CloakAgentField("GPU", gpuName),
                    CloakAgentField("Unified Memory", "\(hardware.memoryGiB) GB"),
                    CloakAgentField("Recommended Model", "bios-labs/BioEmu2-MLX (MIT)"),
                    CloakAgentField("Detected Tools", store.localScienceEnvSummary),
                    CloakAgentField("Local Runner", "Install in Bio Workbench. Sampling requires a local alignment."),
                ],
                mcpTools: ["cloak_notebook_create"]
            ),
            settings: store.settings
        )
    }

    @ViewBuilder private var localRunner: some View {
        @Bindable var store = store
        let installed = store.bioEmu2Installed
        let blocker = installed ? nil : store.bioEmu2InstallBlocker
        let selection = store.bioEmu2SequenceURL?.lastPathComponent ?? "Choose a local alignment to sample offline."
        AppleSettingsRow("Local Runner", subtitle: store.bioEmu2Progress ?? blocker ?? (installed ? selection : nil)) {
            TMFlowLayout(spacing: 8) {
                if store.bioEmu2Busy {
                    Button(store.bioEmu2Action == "install" ? "Cancel Install" : "Cancel Run") { store.cancelBioEmu2() }
                } else if !installed {
                    Button("Install BioEmu2-MLX") { store.installBioEmu2() }
                        .disabled(blocker != nil)
                } else {
                    Button("Choose Sequence (.a3m / .fasta)…") {
                        let types = BioEmu2.extensions.compactMap { UTType(filenameExtension: $0) }
                        let panel = CloakFilePanel.open(prompt: "Choose Sequence", types: types)
                        panel.resolvesAliases = false
                        if let url = CloakFilePanel.pickModal(panel) { store.bioEmu2SequenceURL = url }
                    }
                    Picker("Samples", selection: $store.bioEmu2SampleCount) {
                        ForEach([5, 10, 20, 50], id: \.self) { Text(String($0)).tag($0) }
                    }
                    .fixedSize()
                    Button("Run Sampling") { store.runBioEmu2Sampling() }
                        .disabled(store.bioEmu2SequenceURL == nil)
                    if let url = store.bioEmu2OutputPDBURL {
                        Button("Open Sampled PDB in Notebook") {
                            Task {
                                await store.openBioEmu2Notebook(
                                    pdbURL: url, summary: "BioEmu2-MLX sampled trajectory", onOpenNotebook: openNotebook
                                )
                            }
                        }
                    }
                }
            }
            .controlSize(.small)
        }
        if !installed || store.bioEmu2Action == "install" {
            VStack(alignment: .leading, spacing: 4) {
                DownloadSourceLink(url: BioEmu2.modelURL)
                DownloadSourceLink(url: BioEmu2.weightsURL)
            }
            .padding(.horizontal, 14).padding(.bottom, 10)
        }
    }

    private static func chipTier(_ tier: MacHardwareProfile.ChipTier) -> LocalChipTier {
        switch tier {
        case .base: .base
        case .pro: .pro
        case .max: .max
        case .ultra: .ultra
        }
    }
}

enum BioColorMode: String, CaseIterable, Identifiable {
    case structure = "Structure"
    case mobility = "Mobility"
    var id: Self { self }
}

/// Upgrade #1: Native Metal-backed SceneKit 3D Protein Conformation Viewer + Trajectory Scrubber & RMSD Trace.
struct BioConformationStudioView: View {
    @Bindable var store: BioStore
    let settings: AppSettings
    let isLocalOnly: Bool
    let isVisible: Bool
    let openBioEmu2Notebook: (URL?, String?) -> Void
    let onStageToAirlock: (URL) -> Void
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.layoutDirection) private var layoutDirection
    @State private var progress: Double = 0.25
    @State private var isPlaying = false
    @State private var colorMode: BioColorMode = .structure
    @State private var cameraResetNonce: UInt64 = 0
    @State private var isDropTargeted = false
    @State private var loadError: String?
    @State private var pdbLoadGeneration: UInt64 = 0

    private var preset: BioTrajectoryPreset { store.conformationPreset }
    private var loadedPDB: ParsedPDBBackbone? { store.loadedPDB }

    private var canScrub: Bool { loadedPDB?.isTrajectory ?? true }
    private var totalFrames: Int { loadedPDB?.frameCount ?? preset.frameCount }

    private var frameIndex: Int {
        if let pdb = loadedPDB { return pdb.frameIndex(forProgress: progress) }
        let maxIdx = max(1, preset.frameCount - 1)
        return Int((progress * Double(maxIdx)).rounded())
    }

    private var rmsdSeries: [Double] {
        if let pdb = loadedPDB { return pdb.rmsdSeriesAngstrom }
        return (0..<24).map { i in
            let u = Double(i) / 23.0
            return preset == .ubiquitin
                ? 0.65 + 0.95 * sin(u * .pi * 1.8) * sin(u * .pi * 1.8) + 0.25 * u
                : 0.8 + 2.6 * sin(u * .pi) + 0.35 * cos(u * 9.0)
        }
    }

    private var activeSubtitle: String {
        guard let pdb = loadedPDB else { return preset.benchmarkCaption }
        let frameLabel = pdb.isTrajectory
            ? "\(pdb.frameCount.formatted()) conformations\(pdb.truncatedFrames ? "+" : "")"
            : "1 conformation"
        let range = pdb.bFactorRange.map { " · B-factor \($0.min.formatted())–\($0.max.formatted())" } ?? ""
        return "\(ScienceUI.singleLine(pdb.fileName, "structure.pdb")) · \(pdb.coords.count.formatted()) residues · \(frameLabel)\(range)"
    }

    var body: some View {
        let playBtn = Button {
            if !reduceMotion && canScrub { isPlaying.toggle() }
        } label: {
            Image(systemName: isPlaying ? "pause.fill" : "play.fill").frame(width: 16, height: 16)
        }
        .buttonStyle(.cloakPush).controlSize(.small).fixedSize()
        .disabled(reduceMotion || !canScrub)
        .accessibilityLabel(isPlaying ? "Pause trajectory playback" : "Play trajectory preview")
        .help(reduceMotion ? "Reduce Motion is enabled; scrub slider manually." : (canScrub ? "Play conformational trajectory" : "Single-frame PDB (load multi-MODEL .pdb to scrub)"))
        let slider = Slider(value: $progress, in: 0...1).disabled(!canScrub).accessibilityLabel("Conformational trajectory position")
        let readoutText: String = {
            if let pdb = loadedPDB {
                return pdb.isTrajectory ? "Model \((frameIndex + 1).formatted())/\(pdb.frameCount.formatted()) · PDB" : "Static PDB (1 model)"
            }
            let elapsed = (progress * Double(totalFrames)).formatted(.number.precision(.fractionLength(1)))
            return "Frame \((frameIndex + 1).formatted())/\(totalFrames.formatted()) (\(elapsed) \(preset.unitSuffix))"
        }()
        let readout = Text(verbatim: readoutText).font(.caption.monospacedDigit()).foregroundStyle(.secondary)
            .lineLimit(1).minimumScaleFactor(0.85)

        VStack(alignment: .leading, spacing: 10) {
            AdaptiveSplitRow(alignment: .top, spacing: 8, verticalSpacing: 6) {
                VStack(alignment: .leading, spacing: 2) {
                    Text("3D Conformation Studio").font(.headline).accessibilityAddTraits(.isHeader)
                    Text(verbatim: activeSubtitle).font(.caption).foregroundStyle(.secondary).monospacedDigit()
                        .lineLimit(2).truncationMode(.middle).help(activeSubtitle)
                }.frame(minWidth: 0, alignment: .leading)
            } trailing: {
                TMFlowLayout(spacing: 6) {
                    Picker("Preset", selection: $store.conformationPreset) {
                        ForEach(BioTrajectoryPreset.allCases) { Text(verbatim: $0.rawValue).tag($0) }
                    }
                    .labelsHidden().controlSize(.small).frame(maxWidth: 190)
                    .onChange(of: store.conformationPreset) { _, _ in resetLoadedPDB() }
                    Picker("Color Mode", selection: $colorMode) {
                        ForEach(BioColorMode.allCases) { Text(verbatim: $0.rawValue).tag($0) }
                    }
                    .labelsHidden().controlSize(.small).frame(maxWidth: 108)
                    .help("Color residues by secondary structure or per-residue Cα mobility.")
                    Button { pickLocalPDB() } label: { Label("Open .pdb…", systemImage: "cube") }
                        .buttonStyle(.cloakPush).controlSize(.small).fixedSize()
                    Button { cameraResetNonce &+= 1 } label: { Image(systemName: "scope") }
                        .buttonStyle(.cloakPush).controlSize(.small).fixedSize()
                        .accessibilityLabel("Reset 3D camera")
                        .help("Reset 3D camera view")
                    if loadedPDB != nil {
                        Button("Reset") { resetLoadedPDB() }
                            .buttonStyle(.cloakPush).controlSize(.small).fixedSize()
                    }
                }
            }

            if let loadError {
                ScienceUI.wrappedNote(loadError, color: .orange)
            }

            ViewThatFits(in: .horizontal) {
                HStack(alignment: .top, spacing: 14) {
                    viewport3D.frame(minWidth: 300, minHeight: 260, maxHeight: 300)
                    Divider()
                    metricsColumn.frame(minWidth: 240, maxWidth: 280)
                }
                VStack(alignment: .leading, spacing: 12) {
                    viewport3D.frame(height: 250)
                    Divider()
                    metricsColumn
                }
            }

            ViewThatFits(in: .horizontal) {
                HStack(spacing: 10) { playBtn; slider.frame(minWidth: 120); readout.fixedSize() }
                VStack(alignment: .leading, spacing: 6) { HStack(spacing: 10) { playBtn; slider }; readout }
            }
        }
        .bioCard(pad: 14, radius: 10, fill: 0.035)
        .cloakAgentDetails(
            CloakAgentDetailSpec(
                elementID: "bio.explore.studio",
                tier: .group,
                title: "3D Protein Conformation Studio",
                summary: "Local Metal SceneKit viewer for multi-MODEL PDB trajectories with C-alpha RMSD and radius of gyration.",
                fields: [
                    CloakAgentField("Render Engine", "Local Metal (0 B outbound)"),
                    CloakAgentField("Loaded File", loadedPDB?.fileName ?? "Built-in preview (\(preset.rawValue))"),
                    CloakAgentField("Frame Count", "\(totalFrames)"),
                    CloakAgentField("File Safety", "O_NOFOLLOW + O_NONBLOCK bounded async PDB parser"),
                ],
                mcpTools: ["cloak_notebook_create", "cloak_notebook_attach_file"]
            ),
            settings: settings
        )
        .task(id: "\(isPlaying):\(isVisible)") {
            guard isVisible, isPlaying, !reduceMotion, canScrub else { return }
            while !Task.isCancelled && isVisible && isPlaying && canScrub {
                try? await Task.sleep(for: .milliseconds(60))
                progress = (progress + 0.015).truncatingRemainder(dividingBy: 1.0)
            }
        }
        .onChange(of: isVisible) { _, visible in
            if !visible { isPlaying = false }
        }
        .onDisappear { isPlaying = false }
        .onChange(of: store.bioEmu2OutputPDBURL) { _, url in
            guard url != nil else { return }
            pdbLoadGeneration &+= 1
            isPlaying = false
            progress = 0
            loadError = nil
        }
    }

    private var viewport3D: some View {
        ZStack(alignment: .topLeading) {
            ProteinSceneKitView(
                preset: preset,
                progress: progress,
                loadedPDB: loadedPDB,
                colorMode: colorMode,
                isVisible: isVisible,
                cameraResetNonce: cameraResetNonce
            )
                .clipShape(RoundedRectangle(cornerRadius: 9, style: .continuous))
                .overlay(
                    RoundedRectangle(cornerRadius: 9, style: .continuous)
                        .strokeBorder(
                            isDropTargeted ? Color.accentColor : Color.primary.opacity(0.14),
                            lineWidth: isDropTargeted ? 2 : 0.75
                        )
                )
            HStack(spacing: 6) {
                Text(verbatim: isDropTargeted ? "Drop .pdb file to inspect locally…" : "Drag to rotate · Drop a .pdb file")
                    .font(.caption2)
                    .foregroundStyle(Color.white.opacity(0.86))
                    .padding(.horizontal, 8).padding(.vertical, 4)
                    .background(Color.black.opacity(0.52), in: Capsule())
            }
            .padding(8)
        }
        .onDrop(of: [.fileURL], isTargeted: $isDropTargeted) { providers in
            FileDropHelper.handleFileURLs(providers, firstOnly: true) { urls in
                if let url = urls.first, url.isFileURL { loadPDB(from: url) }
            }
        }
    }

    private var metricsColumn: some View {
        let series = rmsdSeries
        let idx = min(max(0, series.count - 1), max(0, Int((progress * Double(max(1, series.count - 1))).rounded())))
        let currentRMSD = series.indices.contains(idx) ? series[idx] : 0.0
        let activeFrame = loadedPDB?.frame(atProgress: progress)
        return VStack(alignment: .leading, spacing: 10) {
            VStack(alignment: .leading, spacing: 2) {
                Text(loadedPDB == nil ? "Backbone RMSD" : "Measured RMSD")
                    .font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                HStack(alignment: .firstTextBaseline, spacing: 4) {
                    Text(verbatim: ScienceUI.finiteAngstrom(currentRMSD, digits: 2)).font(.title3.weight(.semibold)).monospacedDigit()
                    if let frame = activeFrame {
                        Text(verbatim: "· Rg \(ScienceUI.finiteAngstrom(frame.rgAngstrom, digits: 1))")
                            .font(.caption2).foregroundStyle(.secondary).monospacedDigit()
                    } else {
                        Text("preview trace").font(.caption2).foregroundStyle(.secondary)
                    }
                }
            }
            if series.count > 1 {
                GeometryReader { geo in
                    rmsdChart
                        .contentShape(Rectangle())
                        .gesture(DragGesture(minimumDistance: 0).onChanged { g in
                            guard canScrub else { return }
                            let raw = min(1, max(0, g.location.x / max(1, geo.size.width)))
                            progress = layoutDirection == .rightToLeft ? 1 - raw : raw
                        })
                }
                .frame(height: 92)
                .accessibilityLabel("RMSD trajectory curve")
            } else if let frame = activeFrame {
                VStack(alignment: .leading, spacing: 4) {
                    Text("Single Conformation Metrics").font(.caption2.weight(.semibold)).foregroundStyle(.secondary)
                    Text(verbatim: "Cα count: \(frame.coords.count.formatted()) · Radius of gyration: \(frame.rgAngstrom.formatted(.number.precision(.fractionLength(2)))) Å")
                        .font(.caption2.monospacedDigit()).foregroundStyle(.secondary)
                    Text("Load a multi-MODEL BioEmu2-MLX .pdb to plot real per-frame Cα-RMSD.")
                        .font(.caption2).foregroundStyle(.secondary)
                }
                .padding(8)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(Color.primary.opacity(0.03), in: RoundedRectangle(cornerRadius: 6))
            }
            VStack(alignment: .leading, spacing: 4) {
                Text(colorMode == .structure ? "Secondary Structure Key" : "Cα Mobility Key")
                    .font(.caption2.weight(.semibold)).foregroundStyle(.secondary)
                TMFlowLayout(spacing: 10) {
                    if colorMode == .structure {
                        legendDot("α-Helix", color: Color(red: 0.16, green: 0.62, blue: 0.58))
                        legendDot("β-Sheet", color: Color(red: 0.36, green: 0.48, blue: 0.78))
                        legendDot("Loop", color: Color.secondary)
                    } else {
                        legendDot("Rigid core", color: Color(red: 0.22, green: 0.52, blue: 0.84))
                        legendDot("Moderate", color: Color(red: 0.86, green: 0.64, blue: 0.18))
                        legendDot("Mobile loop", color: Color(red: 0.86, green: 0.28, blue: 0.26))
                    }
                }
            }
            Divider()
            ScienceUI.wrappedNote("Keep unpublished sequences private by supplying a local alignment file.")
            if let pdb = loadedPDB, let path = pdb.sourcePath {
                TMFlowLayout(spacing: 6) {
                    Button {
                        openBioEmu2Notebook(URL(fileURLWithPath: path), activeSubtitle)
                    } label: {
                        Text(verbatim: "Open \(pdb.fileName) in Notebook").lineLimit(1).truncationMode(.middle)
                    }
                    .buttonStyle(.cloakPush).controlSize(.small).help(pdb.fileName)
                    Button("Stage to Airlock") {
                        onStageToAirlock(URL(fileURLWithPath: path))
                    }
                    .buttonStyle(.cloakPush).controlSize(.small)
                    .help("Scan this .pdb in Molecule IP X-Ray Airlock before sharing.")
                }
            } else {
                Button("Open in Notebook") { openBioEmu2Notebook(nil, nil) }
                    .buttonStyle(.cloakPush).controlSize(.small)
            }
        }
        .padding(.vertical, 2)
    }

    private func legendDot(_ label: String, color: Color) -> some View {
        HStack(spacing: 4) {
            Circle().fill(color).frame(width: 7, height: 7)
            Text(verbatim: label).font(.caption2).foregroundStyle(.secondary)
        }
    }

    private var rmsdChart: some View {
        let series = rmsdSeries
        let prog = progress
        let isRTL = layoutDirection == .rightToLeft
        return Canvas { ctx, size in
            guard series.count > 1, size.width > 4, size.height > 4 else { return }
            let minV = (series.min() ?? 0) * 0.85
            let maxV = max(minV + 0.5, (series.max() ?? 3.5) * 1.05)
            var line = Path()
            var fill = Path()
            for (i, val) in series.enumerated() {
                let t = CGFloat(i) / CGFloat(series.count - 1)
                let x = size.width * (isRTL ? 1 - t : t)
                let y = size.height * (1.0 - CGFloat((val - minV) / (maxV - minV)))
                if i == 0 {
                    line.move(to: CGPoint(x: x, y: y))
                    fill.move(to: CGPoint(x: x, y: size.height))
                    fill.addLine(to: CGPoint(x: x, y: y))
                } else {
                    line.addLine(to: CGPoint(x: x, y: y))
                    fill.addLine(to: CGPoint(x: x, y: y))
                }
            }
            fill.addLine(to: CGPoint(x: isRTL ? 0 : size.width, y: size.height))
            fill.closeSubpath()
            ctx.fill(fill, with: .color(Color.accentColor.opacity(0.14)))
            ctx.stroke(line, with: .color(Color.accentColor), lineWidth: 1.75)
            let playX = size.width * CGFloat(isRTL ? 1 - prog : prog)
            var cursor = Path()
            cursor.move(to: CGPoint(x: playX, y: 0))
            cursor.addLine(to: CGPoint(x: playX, y: size.height))
            ctx.stroke(cursor, with: .color(Color.primary.opacity(0.45)), style: StrokeStyle(lineWidth: 1, dash: [3, 2]))
        }
    }

    private func resetLoadedPDB() {
        pdbLoadGeneration &+= 1
        isPlaying = false
        progress = 0.25
        store.loadedPDB = nil
        loadError = nil
    }

    private func pickLocalPDB() {
        guard let url = CloakFilePanel.pickModal(CloakFilePanel.open(
            prompt: "Load Local PDB",
            types: [UTType(filenameExtension: "pdb") ?? .plainText, .plainText]
        )) else { return }
        loadPDB(from: url)
    }

    private func loadPDB(from url: URL) {
        pdbLoadGeneration &+= 1
        let gen = pdbLoadGeneration
        loadError = nil
        Task {
            let result = await Task.detached(priority: .userInitiated) {
                ParsedPDBBackbone.parse(url: url)
            }.value
            guard gen == pdbLoadGeneration else { return }
            switch result {
            case .success(let parsed):
                isPlaying = false
                progress = 0.0
                store.loadedPDB = parsed
                loadError = nil
            case .failure(let err):
                loadError = err.message(fileName: url.lastPathComponent)
            }
        }
    }
}

private struct ProteinSceneKitView: NSViewRepresentable {
    let preset: BioTrajectoryPreset
    let progress: Double
    let loadedPDB: ParsedPDBBackbone?
    let colorMode: BioColorMode
    let isVisible: Bool
    let cameraResetNonce: UInt64

    final class Coordinator {
        let rootNode = SCNNode()
        let camNode = SCNNode()
        private let sphereGeoms: [SCNGeometry]
        private let cylGeoms: [SCNGeometry]
        private var jointNodes: [SCNNode] = []
        private var bondNodes: [SCNNode] = []
        var lastKey = ""
        var lastCameraReset: UInt64 = 0

        init() {
            let palette: [NSColor] = [
                NSColor(calibratedWhite: 0.68, alpha: 1.0),
                NSColor(calibratedRed: 0.16, green: 0.62, blue: 0.58, alpha: 1.0),
                NSColor(calibratedRed: 0.36, green: 0.48, blue: 0.78, alpha: 1.0),
                NSColor(calibratedRed: 0.22, green: 0.52, blue: 0.84, alpha: 1.0),
                NSColor(calibratedRed: 0.86, green: 0.64, blue: 0.18, alpha: 1.0),
                NSColor(calibratedRed: 0.86, green: 0.28, blue: 0.26, alpha: 1.0),
            ]
            let mats: [SCNMaterial] = palette.map { col in
                let m = SCNMaterial()
                m.diffuse.contents = col
                m.roughness.contents = 0.4
                m.lightingModel = .physicallyBased
                return m
            }
            sphereGeoms = mats.map { mat in
                let s = SCNSphere(radius: 0.36)
                s.segmentCount = 12
                s.firstMaterial = mat
                return s
            }
            cylGeoms = mats.map { mat in
                let c = SCNCylinder(radius: 0.24, height: 1.0)
                c.radialSegmentCount = 10
                c.firstMaterial = mat
                return c
            }
        }

        /// Zero-allocation frame update pooling SCNNodes & shared geometries inside an instant SCNTransaction.
        func updatePool(coords: [SIMD3<Float>], materialIndices: [Int]) {
            SCNTransaction.begin()
            SCNTransaction.disableActions = true
            defer { SCNTransaction.commit() }
            let n = coords.count
            guard n >= 2 else {
                jointNodes.forEach { $0.isHidden = true }
                bondNodes.forEach { $0.isHidden = true }
                return
            }
            while jointNodes.count < n {
                let node = SCNNode(geometry: sphereGeoms[0])
                rootNode.addChildNode(node)
                jointNodes.append(node)
            }
            let bondCount = n - 1
            while bondNodes.count < bondCount {
                let node = SCNNode(geometry: cylGeoms[0])
                rootNode.addChildNode(node)
                bondNodes.append(node)
            }
            let up = SIMD3<Float>(0, 1, 0)
            for i in 0..<jointNodes.count {
                if i >= n {
                    jointNodes[i].isHidden = true
                    continue
                }
                let matIdx = min(sphereGeoms.count - 1, max(0, materialIndices[i]))
                let joint = jointNodes[i]
                joint.isHidden = false
                if joint.geometry !== sphereGeoms[matIdx] { joint.geometry = sphereGeoms[matIdx] }
                joint.position = SCNVector3(coords[i].x, coords[i].y, coords[i].z)
            }
            for i in 0..<bondNodes.count {
                if i >= bondCount {
                    bondNodes[i].isHidden = true
                    continue
                }
                let a = coords[i]
                let b = coords[i + 1]
                let diff = b - a
                let len = simd_length(diff)
                let bond = bondNodes[i]
                guard len > 0.01 else {
                    bond.isHidden = true
                    continue
                }
                let matIdx = min(cylGeoms.count - 1, max(0, materialIndices[i]))
                bond.isHidden = false
                if bond.geometry !== cylGeoms[matIdx] { bond.geometry = cylGeoms[matIdx] }
                let mid = (a + b) * 0.5
                bond.position = SCNVector3(mid.x, mid.y, mid.z)
                bond.scale = SCNVector3(1, CGFloat(len), 1)
                let dir = simd_normalize(diff)
                let axis = simd_cross(up, dir)
                let angle = acos(max(-1, min(1, simd_dot(up, dir))))
                if simd_length(axis) > 0.001 {
                    bond.rotation = SCNVector4(axis.x, axis.y, axis.z, angle)
                } else {
                    bond.rotation = SCNVector4(0, 1, 0, 0)
                }
            }
        }
    }

    func makeCoordinator() -> Coordinator { Coordinator() }

    func makeNSView(context: Context) -> SCNView {
        let view = SCNView()
        let scene = SCNScene()
        scene.background.contents = NSColor(calibratedRed: 0.075, green: 0.095, blue: 0.13, alpha: 1.0)
        let cam = context.coordinator.camNode
        cam.camera = SCNCamera()
        cam.camera?.fieldOfView = 38
        cam.position = SCNVector3(0, 0, 24)
        scene.rootNode.addChildNode(cam)
        let key = SCNNode()
        key.light = SCNLight()
        key.light?.type = .omni
        key.light?.intensity = 1100
        key.position = SCNVector3(14, 16, 20)
        scene.rootNode.addChildNode(key)
        let amb = SCNNode()
        amb.light = SCNLight()
        amb.light?.type = .ambient
        amb.light?.intensity = 420
        scene.rootNode.addChildNode(amb)
        scene.rootNode.addChildNode(context.coordinator.rootNode)
        view.scene = scene
        view.pointOfView = cam
        view.allowsCameraControl = true
        view.autoenablesDefaultLighting = false
        view.antialiasingMode = .multisampling2X
        view.isPlaying = isVisible
        updateGeometry(in: context.coordinator)
        return view
    }

    func updateNSView(_ nsView: SCNView, context: Context) {
        nsView.isPlaying = isVisible
        if cameraResetNonce != context.coordinator.lastCameraReset {
            context.coordinator.lastCameraReset = cameraResetNonce
            let cam = context.coordinator.camNode
            cam.position = SCNVector3(0, 0, 24)
            cam.eulerAngles = SCNVector3Zero
            nsView.pointOfView = cam
        }
        updateGeometry(in: context.coordinator)
    }

    private func materialIndices(
        coords: [SIMD3<Float>],
        refCoords: [SIMD3<Float>]?,
        kinds: [UInt8],
        bFactors: [Float]? = nil,
        bFactorRange: (min: Float, max: Float)? = nil
    ) -> [Int] {
        if colorMode == .structure {
            return kinds.map { $0 == 1 ? 1 : ($0 == 2 ? 2 : 0) }
        }
        if let bFactors, let range = bFactorRange, bFactors.count == coords.count,
           zip(coords, refCoords ?? []).allSatisfy({ simd_length($0.0 - $0.1) < 1e-4 }) {
            let span = max(1e-3, range.max - range.min)
            return bFactors.map { b in
                let normalized = (b - range.min) / span
                return normalized >= 0.66 ? 5 : (normalized >= 0.33 ? 4 : 3)
            }
        }
        return coords.enumerated().map { idx, pt in
            let disp: Float
            if let ref = refCoords, ref.indices.contains(idx) {
                disp = simd_length(pt - ref[idx])
            } else {
                let u = Float(idx) / Float(max(1, coords.count - 1))
                disp = kinds[idx] == 0 ? (0.9 + 0.6 * abs(sin(u * 9.0))) : 0.25
            }
            if disp >= 1.1 { return 5 }
            if disp >= 0.45 { return 4 }
            return 3
        }
    }

    private func updateGeometry(in coord: Coordinator) {
        if let pdb = loadedPDB {
            let frame = pdb.frame(atProgress: progress)
            let key = "pdb:\(pdb.sourcePath ?? pdb.fileName):\(frame.index):\(frame.coords.count):\(colorMode.rawValue)"
            guard key != coord.lastKey else { return }
            coord.lastKey = key
            let mats = materialIndices(
                coords: frame.coords, refCoords: pdb.coords, kinds: frame.kinds,
                bFactors: pdb.bFactors(atFrameIndex: frame.index), bFactorRange: pdb.bFactorRange
            )
            coord.updatePool(coords: frame.coords, materialIndices: mats)
        } else {
            let bucket = Int((progress * 60).rounded())
            let key = "\(preset.rawValue):\(bucket):\(colorMode.rawValue)"
            guard key != coord.lastKey else { return }
            coord.lastKey = key
            let (pts, kinds) = ParsedPDBBackbone.synthetic(preset: preset, progress: progress)
            let (refPts, _) = ParsedPDBBackbone.synthetic(preset: preset, progress: 0.0)
            let mats = materialIndices(coords: pts, refCoords: refPts, kinds: kinds)
            coord.updatePool(coords: pts, materialIndices: mats)
        }
    }
}
