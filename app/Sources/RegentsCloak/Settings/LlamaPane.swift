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
    @State private var discovered: [DiscoveredLocalModel] = []
    @State private var scanningServers = false
    @State private var lastScannedAt: Date?
    @State private var showMoreModels = false
    @State private var ggufBadges: [String: [String]] = [:]
    @State private var updatesByModel: [String: ModelUpdateInfo] = [:]
    @State private var checkingUpdates = false
    @State private var overridesReport: UserModelOverridesReport?
    @State private var freeDiskBytes: UInt64? = MacHardwareProfile.availableDiskBytes(at: Launch.layout.support)
    @State private var matrixResolution: MachineMatrixResolutionDTO?
    @ScaledMetric(relativeTo: .body) private var roleSymbolWidth: CGFloat = 16

    private static func ranked(_ models: [ModelDownload]) -> [ModelDownload] {
        func statusRank(_ s: TestedModelRecord.QualificationStatus?) -> Int {
            switch s { case .verifiedDefault: 0; case .verifiedAlternative: 1; case .evaluationCandidate: 2; case .experimentalEngine: 3; case nil: 4 }
        }
        func roleRank(_ r: LocalModelRole?) -> Int {
            switch r { case .everyday: 0; case .fastSmall: 1; case .codingTools: 2; case .specialist: 3; case nil: 4 }
        }
        return models.sorted { l, r in
            if l.fits != r.fits { return l.fits }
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
            let pinnedSet = Set(settings.pinnedLocalModels)
            let installedModels = chatDownloads.filter { $0.state == .installed }
            let availableModels = chatDownloads.filter { $0.state != .installed }

            Section {
                if installedModels.isEmpty {
                    Text("No built-in models downloaded yet. Pick a recommended model above or install one below.")
                        .font(.callout).foregroundStyle(.secondary)
                } else {
                    let pinnedInstalled = installedModels.filter { pinnedSet.contains($0.model.name) }
                    let otherInstalled = installedModels.filter { !pinnedSet.contains($0.model.name) }
                    ForEach(pinnedInstalled, id: \.model.name) { download in
                        ModelRow(download: download, chosen: externalSelection == nil && download.model.name == chosenBuiltIn, best: download.model.name == best, selectable: true, pinned: true, onTogglePin: { settings.togglePinnedLocalModel(download.model.name) }, ggufBadges: ggufBadges[download.model.name] ?? [], updateInfo: updatesByModel[download.model.name]) {
                            settings.selectExternalLocal(nil); settings.answerModel = download.model.name
                        }
                    }
                    if !pinnedInstalled.isEmpty && !otherInstalled.isEmpty { Divider().opacity(0.45) }
                    ForEach(otherInstalled, id: \.model.name) { download in
                        ModelRow(download: download, chosen: externalSelection == nil && download.model.name == chosenBuiltIn, best: download.model.name == best, selectable: true, pinned: false, onTogglePin: { settings.togglePinnedLocalModel(download.model.name) }, ggufBadges: ggufBadges[download.model.name] ?? [], updateInfo: updatesByModel[download.model.name]) {
                            settings.selectExternalLocal(nil); settings.answerModel = download.model.name
                        }
                    }
                }
            } header: {
                HStack(spacing: 6) {
                    Text("Installed Models")
                    if !installedModels.isEmpty {
                        Text("\(installedModels.count)").font(.caption2.weight(.semibold).monospacedDigit()).foregroundStyle(.secondary)
                            .padding(.horizontal, 6).padding(.vertical, 1).background(Color.primary.opacity(0.06), in: Capsule())
                    }
                    InfoButton("About Model", hint: bullets.joined(separator: " ")) { BulletNote("Local Models", bullets: bullets) }
                    Spacer()
                    if settings.securityProfile != .localOnly {
                        Button(checkingUpdates ? "Checking…" : "Check Updates") { checkModelUpdates() }.buttonStyle(.borderless).font(.caption).disabled(checkingUpdates)
                    }
                }
            }

            if !availableModels.isEmpty {
                Section {
                    let pinnedAvailable = availableModels.filter { pinnedSet.contains($0.model.name) }
                    let otherAvailable = availableModels.filter { !pinnedSet.contains($0.model.name) }
                    ForEach(pinnedAvailable, id: \.model.name) { download in
                        ModelRow(download: download, chosen: externalSelection == nil && download.model.name == chosenBuiltIn, best: download.model.name == best, selectable: true, pinned: true, onTogglePin: { settings.togglePinnedLocalModel(download.model.name) }, ggufBadges: ggufBadges[download.model.name] ?? [], updateInfo: updatesByModel[download.model.name]) {
                            settings.selectExternalLocal(nil); settings.answerModel = download.model.name
                        }
                    }
                    if !pinnedAvailable.isEmpty && !otherAvailable.isEmpty { Divider().opacity(0.45) }
                    ForEach(otherAvailable, id: \.model.name) { download in
                        ModelRow(download: download, chosen: externalSelection == nil && download.model.name == chosenBuiltIn, best: download.model.name == best, selectable: true, pinned: false, onTogglePin: { settings.togglePinnedLocalModel(download.model.name) }, ggufBadges: ggufBadges[download.model.name] ?? [], updateInfo: updatesByModel[download.model.name]) {
                            settings.selectExternalLocal(nil); settings.answerModel = download.model.name
                        }
                    }
                } header: {
                    HStack(spacing: 6) {
                        Text("Available to Install")
                        Text("\(availableModels.count)").font(.caption2.weight(.semibold).monospacedDigit()).foregroundStyle(.secondary)
                            .padding(.horizontal, 6).padding(.vertical, 1).background(Color.primary.opacity(0.06), in: Capsule())
                        Spacer()
                        Text("Ranked for \(hardware.summaryBadge)").font(.caption2).foregroundStyle(.secondary)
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
            LocalModelStudioSection(settings: settings, discovered: discovered, freeDiskBytes: freeDiskBytes)
            localServersSection(externalSelection: externalSelection)

            Section {
                LabeledContent("Depth") {
                    Picker("Depth", selection: $settings.localReasoningEffort) {
                        ForEach(LocalReasoningEffort.allCases) { Text($0.title).tag($0) }
                    }.pickerStyle(.segmented).labelsHidden().fixedSize()
                }
            } header: { Text("Thinking") } footer: { Text(settings.localReasoningEffort.detail) }

            testingSection(hardware: hardware, chipTier: chipTier)

            if externalSelection == nil, let adapter = chosenDownload?.model.unfilteredLora, let adapterDownload = adapterDownloads[adapter.name] {
                UnfilteredAdapterSection(settings: settings, adapter: adapter, download: adapterDownload)
            }
            if let rewriterDownload {
                Section {
                    ModelRow(download: rewriterDownload, chosen: false, best: false, selectable: false) {}
                } header: { Text("Prompt Rewriter") } footer: {
                    Text("Rewrites prompts on this Mac before Private Cloud, Anon Inference, Connected Apps and agents send them over Tor.")
                }
            }
            userOverridesSection
        }
        .onAppear { refresh(); refreshMatrix(); scanLocalServers(); inspectInstalledGGUFs(); loadUserOverrides(); if settings.securityProfile != .localOnly { checkModelUpdates() } }
        .onReturn { refresh(); refreshMatrix(); scanLocalServers(); inspectInstalledGGUFs(); loadUserOverrides() }
        .onChange(of: downloads.map(\.state)) { refresh(); inspectInstalledGGUFs() }
    }

    private func tasksSection(
        hardware: MacHardwareProfile, chipTier: LocalChipTier, chatDownloads: [ModelDownload],
        externalSelection: AppSettings.ExternalLocalSelection?, chosenBuiltIn: String?
    ) -> some View {
        Section {
            #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
            let effMatrix = BreakUIStore.shared.isActive ? BreakUIStore.shared.matrixResolution : matrixResolution
            let effBadge = BreakUIStore.shared.hardwareBadgeOverride ?? hardware.summaryBadge(freeDiskBytes: freeDiskBytes)
            #else
            let effMatrix = matrixResolution; let effBadge = hardware.summaryBadge(freeDiskBytes: freeDiskBytes)
            #endif
            VStack(alignment: .leading, spacing: 6) {
                HStack(spacing: 6) {
                    Image(systemName: "cpu").foregroundStyle(.tint).accessibilityHidden(true)
                    Text("Recommended").font(.subheadline.weight(.semibold)).lineLimit(1).layoutPriority(1)
                    Spacer(minLength: 6)
                    Text(effBadge).font(.caption2.weight(.medium)).foregroundStyle(.secondary).monospacedDigit()
                        .lineLimit(1).minimumScaleFactor(0.85).truncationMode(.tail)
                        .padding(.horizontal, 7).padding(.vertical, 2).background(Color.primary.opacity(0.06), in: Capsule())
                        .tip(effMatrix.map { "Matrix \($0.matrixRevision) · \($0.matchedTierLabel) · \($0.recommendedModels.count) recommended of \($0.allowedModels.count) allowed\($0.diskConstrainedIds.isEmpty ? "" : " · \($0.diskConstrainedIds.count) constrained by free disk")" } ?? hardware.summaryBadge)
                }
                Text(effMatrix?.guidance ?? LocalModelCatalog.hardwareGuidance(memoryGiB: hardware.memoryGiB, chipTier: chipTier, chipGeneration: hardware.generation))
                    .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }.padding(.vertical, 2)

            ForEach([LocalModelRole.everyday, .fastSmall, .codingTools]) { role in
                if let rec = LocalModelCatalog.recommended(for: role, memoryGiB: hardware.memoryGiB, chipTier: chipTier, chipGeneration: hardware.generation) {
                    let matching = rec.builtInModelName.flatMap { name in chatDownloads.first { $0.model.name == name } }
                    let isSelected = externalSelection == nil && matching?.model.name == chosenBuiltIn
                    HStack(alignment: .top, spacing: 8) {
                        Image(systemName: role.symbol).foregroundStyle(.tint).frame(width: roleSymbolWidth).padding(.top, 2).accessibilityHidden(true)
                        VStack(alignment: .leading, spacing: 2) {
                            HStack(spacing: 6) {
                                Text(role.title).font(.callout.weight(.semibold))
                                Text("· \(rec.name)").font(.callout).foregroundStyle(.secondary).lineLimit(1)
                                if let highlight = rec.highlightBadge {
                                    Text(highlight).font(.caption2.weight(.semibold)).foregroundStyle(.tint)
                                        .padding(.horizontal, 6).padding(.vertical, 1).background(.tint.opacity(0.14), in: Capsule()).fixedSize()
                                } else { Self.statusPill(rec.status) }
                            }
                            Text(rec.resourceSummary).font(.caption).foregroundStyle(.secondary).monospacedDigit()
                            if !rec.capabilities.badges.isEmpty {
                                HStack(spacing: 4) {
                                    ForEach(rec.capabilities.badges, id: \.self) { pill in
                                        Text(pill).font(.caption2).foregroundStyle(.secondary).padding(.horizontal, 5).padding(.vertical, 1).background(Color.primary.opacity(0.05), in: Capsule())
                                    }
                                }.padding(.top, 1)
                            }
                        }
                        Spacer(minLength: 6)
                        if let matching, matching.fits {
                            if isSelected && matching.state == .installed {
                                Image(systemName: "checkmark").font(.callout.weight(.semibold)).foregroundStyle(.tint).accessibilityLabel("Installed and selected")
                            } else if matching.state == .installed {
                                Button("Use") { settings.selectExternalLocal(nil); settings.answerModel = matching.model.name }.controlSize(.small)
                            } else if matching.isUnderWay {
                                StatusPill("Downloading", .working)
                            } else {
                                Button("Install") {
                                    settings.selectExternalLocal(nil); settings.answerModel = matching.model.name
                                    matching.start()
                                }.controlSize(.small).buttonStyle(.cloakProminent).disabled(matching.blocked != nil)
                            }
                        } else if let url = rec.repositoryURL {
                            Link(destination: url) { Label("Open on Hugging Face", systemImage: "arrow.up.right.square").labelStyle(.iconOnly) }.help("View \(rec.repo) on Hugging Face")
                        }
                    }.padding(.vertical, 1)
                }
            }
        } header: { Text("Recommended for This Mac") } footer: { Text("Tailored to \(hardware.summaryBadge). Photos and Coding tools tags show only once Cloak has tested them end to end.") }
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
                            if fits && isTopPick { StatusPill("Best fit", .ready) } else if !fits { StatusPill("Needs \(quant.minRAMGiB) GB", .off) }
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
                    VStack(alignment: .leading, spacing: 2) { Text(ext.displayName).fontWeight(.medium); Text(ext.serverName).font(.caption).foregroundStyle(.secondary) }
                    Spacer(); StatusPill("Not running", .attention)
                }.tip(ext.baseURL.absoluteString)
            }
            if scanningServers && discovered.isEmpty {
                HStack(spacing: 8) { StatusPill("Scanning", .working); Text("Looking for server apps on this Mac…").font(.callout).foregroundStyle(.secondary) }.frame(minHeight: 26, alignment: .leading)
            } else if discovered.isEmpty {
                HStack(spacing: 4) {
                    Text("No server apps running on this Mac.").font(.callout).foregroundStyle(.secondary)
                    InfoButton("Servers Checked", note: "Splash on port 8000, TensorFold on 8080, mlx-serve on 11234, LM Studio on 1234, Ollama on 11434, and Darkbloom Local.")
                }.frame(minHeight: 26, alignment: .leading)
            } else {
                ForEach(discovered) { model in
                    let selected = externalSelection?.baseURL == model.baseURL && externalSelection?.modelID == model.modelID
                    let caps = LocalModelCatalog.externalCapabilities(server: model.server, modelID: model.modelID)
                    Button { settings.selectExternalLocal(model) } label: {
                        HStack(spacing: 8) {
                            Image(systemName: selected ? "largecircle.fill.circle" : "circle").foregroundStyle(selected ? AnyShapeStyle(.tint) : AnyShapeStyle(.secondary)).accessibilityHidden(true)
                            VStack(alignment: .leading, spacing: 2) {
                                Text(model.displayName).fontWeight(selected ? .semibold : .regular)
                                HStack(spacing: 5) {
                                    Text(model.server.rawValue).font(.caption).foregroundStyle(.secondary)
                                    ForEach(caps.badges, id: \.self) { pill in
                                        Text(pill).font(.caption2.weight(.medium)).foregroundStyle(pill == "Photos" ? Color.accentColor : .secondary)
                                            .padding(.horizontal, 5).padding(.vertical, 1).background((pill == "Photos" ? Color.accentColor : Color.primary).opacity(0.08), in: Capsule())
                                    }
                                }
                            }
                            Spacer()
                            if selected { Image(systemName: "checkmark").font(.callout.weight(.semibold)).foregroundStyle(.tint).accessibilityLabel("Selected") }
                        }.contentShape(.rect)
                    }
                    .buttonStyle(.plain).accessibilityAddTraits(selected ? .isSelected : []).tip(model.baseURL.absoluteString)
                }
            }
        } header: {
            HStack(spacing: 6) {
                Text("Local Servers"); Spacer()
                if scanningServers { ProgressView().controlSize(.mini) }
                else if let lastScannedAt { Text("Checked \(lastScannedAt.formatted(date: .omitted, time: .standard))").font(.caption2.monospacedDigit()).foregroundStyle(.secondary) }
                if externalSelection != nil { Button("Use Built-in") { settings.selectExternalLocal(nil) }.buttonStyle(.borderless).font(.caption) }
                Button { scanLocalServers() } label: { Label("Refresh", systemImage: "arrow.clockwise") }
                    .buttonStyle(.borderless).accessibilityLabel("Refresh local server models").disabled(scanningServers).tip("Look for server apps running on this Mac.")
            }
        } footer: { Text("Choose a server app's model for Local chats. Cloak can't check how that app handles your data.") }
    }

    private func testingSection(hardware: MacHardwareProfile, chipTier: LocalChipTier) -> some View {
        let catalogExtras = LocalModelCatalog.records.filter { $0.builtInModelName == nil }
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
                                if !fits { StatusPill("Needs \(rec.minMacRAMGiB) GB", .off) }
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
            HStack {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Custom model overrides (`models.user.toml`)").font(.callout)
                    Text("Configure custom local GGUFs, draft models, KV quant, or MoE ratios.").font(.caption).foregroundStyle(.secondary)
                }
                Spacer()
                Button("Reload") { loadUserOverrides() }.controlSize(.small)
                Button("Edit models.user.toml") { openUserOverridesFile() }.controlSize(.small)
            }
            if let rep = overridesReport, !rep.overrides.isEmpty {
                Text("Loaded \(rep.overrides.count) custom override\(rep.overrides.count == 1 ? "" : "s"): \(rep.overrides.map(\.id).joined(separator: ", "))")
                    .font(.caption).foregroundStyle(.secondary)
            }
            if let diags = overridesReport?.diagnostics, !diags.isEmpty {
                ForEach(Array(diags.prefix(6).enumerated()), id: \.offset) { _, d in
                    Label("Line \(d.line) (\(d.key)): \(d.message)", systemImage: d.severity == "error" ? "exclamationmark.triangle.fill" : "info.circle")
                        .font(.caption).foregroundStyle(d.severity == "error" ? .orange : .secondary)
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
    private func checkModelUpdates() {
        guard settings.securityProfile != .localOnly, !checkingUpdates else { return }
        let profile = settings.securityProfile.rawValue, modelsDir = Launch.layout.support.appending(path: "models").path
        checkingUpdates = true
        Task.detached(priority: .utility) {
            let list = (try? CloakFFI.checkModelUpdates(profile: profile, modelsDir: modelsDir)) ?? []
            let result = Dictionary(uniqueKeysWithValues: list.filter(\.updateAvailable).map { ($0.modelId, $0) })
            await MainActor.run { updatesByModel = result; checkingUpdates = false }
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
        let hw = MacHardwareProfile.current, tier: UInt8 = switch hw.tier { case .base: 0; case .pro: 1; case .max: 2; case .ultra: 3 }
        let diskGiB = freeDiskBytes.map { UInt32(min($0 / 1_000_000_000, UInt64(UInt32.max))) }, dir = Launch.layout.support.path
        Task.detached(priority: .utility) { let res = try? CloakFFI.resolveModelMatrix(dataDir: dir, platform: "macos", ramGiB: UInt32(hw.memoryGiB), backend: "metal", chipTier: tier, freeDiskGiB: diskGiB); await MainActor.run { matrixResolution = res } }
    }
    private static func statusPill(_ status: TestedModelRecord.QualificationStatus) -> StatusPill {
        let tone: Tone = switch status { case .verifiedDefault, .verifiedAlternative: .ready; case .evaluationCandidate: .off; case .experimentalEngine: .attention }
        return StatusPill(status.badge, tone)
    }
    private func scanLocalServers() {
        guard !scanningServers else { return }; scanningServers = true
        Task { discovered = await LocalServerDiscovery.discover(); lastScannedAt = .now; scanningServers = false }
    }
}

private struct UnfilteredAdapterSection: View {
    @Bindable var settings: AppSettings; let adapter: Manifest.Model.Adapter; let download: ModelDownload
    var body: some View {
        let size = DownloadSection.text(download.total)
        let repoURL = adapter.repositoryURL ?? URL(string: "https://huggingface.co/AtomicChat/Inkling-2-Mini-Uncensored-GGUF")!
        Section {
            Toggle("Unfiltered", isOn: Binding(get: { settings.unfilteredLocal }, set: { on in
                settings.unfilteredLocal = on; if on, download.state != .installed, !download.isUnderWay { download.start() }
            }))
            if settings.unfilteredLocal && download.state != .installed {
                HStack(spacing: 8) {
                    if download.isUnderWay {
                        ProgressView(value: Double(download.done), total: Double(max(download.total, 1))).controlSize(.small).accessibilityLabel("Download")
                        Text("\(DownloadSection.status(download.state)) \(DownloadSection.text(download.done)) of \(size)").font(.callout).foregroundStyle(.secondary).monospacedDigit()
                        Spacer(); Button("Pause") { download.pause() }.controlSize(.small)
                    } else {
                        Text(DownloadSection.note(download) ?? "Adapter download required (\(size)).").font(.callout).foregroundStyle(.secondary)
                        Spacer(); Button(download.done > 0 ? "Continue" : "Download") { download.start() }.controlSize(.small).disabled(download.blocked != nil)
                    }
                }
            }
        } header: { Text("Behavior") } footer: {
            Text("An optional \(size) uncensored add-on from [Hugging Face](\(repoURL.absoluteString)). It stops refusals, with about 1.5% lower accuracy.")
        }
    }
}
