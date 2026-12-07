import CloakChat
import CloakControl
import CloakSupervisor
import SwiftUI

/// The model that answers Local chats (`AppSettings.answerModel`,
/// decision 21 in docs/plan.md), one row for each model that can, smallest
/// first, each with its own download. Rewording always uses the model that
/// rewords, whichever is chosen. A model this Mac can't run is dimmed and
/// can be neither chosen nor downloaded; any model but the one that rewords
/// can be removed, once asked.
struct LlamaPane: View {
    @Bindable var settings: AppSettings
    let downloads: [ModelDownload]
    let adapterDownloads: [String: ModelDownload]
    let rewording: Manifest.Model
    @State private var discovered: [DiscoveredLocalModel] = []
    @State private var scanningServers = false
    @State private var showMoreModels = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    /// The model rows' symbol column and More Models' chevron column, which
    /// grow with the text beside them.
    @ScaledMetric(relativeTo: .body) private var roleSymbolWidth: CGFloat = 16
    @ScaledMetric(relativeTo: .caption) private var chevronWidth: CGFloat = 12

    /// Sorts Cloak's built-in models by hardware fit, then tested catalog recommendation status.
    private static func ranked(_ models: [ModelDownload]) -> [ModelDownload] {
        models.sorted { lhs, rhs in
            if lhs.fits != rhs.fits { return lhs.fits && !rhs.fits }
            let lRec = LocalModelCatalog.builtInRecord(for: lhs.model.name)
            let rRec = LocalModelCatalog.builtInRecord(for: rhs.model.name)
            let lRank: Int = switch lRec?.status {
            case .verifiedDefault: 0
            case .verifiedAlternative: 1
            case .evaluationCandidate: 2
            case .experimentalEngine: 3
            case nil: 4
            }
            let rRank: Int = switch rRec?.status {
            case .verifiedDefault: 0
            case .verifiedAlternative: 1
            case .evaluationCandidate: 2
            case .experimentalEngine: 3
            case nil: 4
            }
            if lRank != rRank { return lRank < rRank }
            let roleOrder: (LocalModelRole?) -> Int = { role in
                switch role {
                case .everyday: 0
                case .fastSmall: 1
                case .codingTools: 2
                case .specialist: 3
                case nil: 4
                }
            }
            let lRole = roleOrder(lRec?.role)
            let rRole = roleOrder(rRec?.role)
            if lRole != rRole { return lRole < rRole }
            let lHighlight = lRec?.highlightBadge != nil
            let rHighlight = rRec?.highlightBadge != nil
            if lHighlight != rHighlight { return lHighlight && !rHighlight }
            return lhs.model.memory < rhs.model.memory
        }
    }

    var body: some View {
        let hardware = MacHardwareProfile.current
        let chipTier: LocalChipTier = switch hardware.tier {
        case .base: .base
        case .pro: .pro
        case .max: .max
        case .ultra: .ultra
        }
        let guidance = hardware.localModelGuidance
        let chatDownloads = Self.ranked(downloads.filter { !$0.rewords })
        let rewriterDownload = downloads.first(where: \.rewords)
        let bestDownload = chatDownloads.first(where: { $0.fits && $0.model.name == guidance.recommendedBuiltInID })
            ?? chatDownloads.first(where: { $0.fits && $0.model.engine == .vmlx })
            ?? chatDownloads.first(where: \.fits)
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
            Section {
                VStack(alignment: .leading, spacing: 8) {
                    HStack(spacing: 6) {
                        Image(systemName: "cpu")
                            .foregroundStyle(.tint)
                            .accessibilityHidden(true)
                        Text("Recommended")
                            .font(.subheadline.weight(.semibold))
                        Spacer()
                        Text(hardware.summaryBadge)
                            .font(.caption2.weight(.medium))
                            .foregroundStyle(.secondary)
                            .padding(.horizontal, 7)
                            .padding(.vertical, 2)
                            .background(Color.primary.opacity(0.06), in: Capsule())
                    }
                    Text(
                        LocalModelCatalog.hardwareGuidance(
                            memoryGiB: hardware.memoryGiB,
                            chipTier: chipTier,
                            chipGeneration: hardware.generation
                        )
                    )
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
                .padding(.vertical, 2)

                ForEach([LocalModelRole.everyday, .fastSmall, .codingTools]) { role in
                    if let rec = LocalModelCatalog.recommended(
                        for: role,
                        memoryGiB: hardware.memoryGiB,
                        chipTier: chipTier,
                        chipGeneration: hardware.generation
                    ) {
                        let matchingDownload = rec.builtInModelName.flatMap { name in
                            chatDownloads.first(where: { $0.model.name == name })
                        }
                        let isSelected = externalSelection == nil && matchingDownload?.model.name == chosenBuiltIn
                        HStack(alignment: .top, spacing: 8) {
                            Image(systemName: role.symbol)
                                .foregroundStyle(.tint)
                                .frame(width: roleSymbolWidth)
                                .padding(.top, 2)
                                .accessibilityHidden(true)
                            VStack(alignment: .leading, spacing: 2) {
                                HStack(spacing: 6) {
                                    Text(role.title)
                                        .font(.callout.weight(.semibold))
                                    Text("· \(rec.name)")
                                        .font(.callout)
                                        .foregroundStyle(.secondary)
                                        .lineLimit(1)
                                    if let highlight = rec.highlightBadge {
                                        Text(highlight)
                                            .font(.caption2.weight(.semibold))
                                            .foregroundStyle(.tint)
                                            .padding(.horizontal, 6)
                                            .padding(.vertical, 1)
                                            .background(.tint.opacity(0.14), in: Capsule())
                                            .fixedSize()
                                    } else {
                                        Self.statusPill(rec.status)
                                    }
                                }
                                Text(rec.resourceSummary)
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                                    .monospacedDigit()
                                if !rec.capabilities.badges.isEmpty {
                                    HStack(spacing: 4) {
                                        ForEach(rec.capabilities.badges, id: \.self) { pill in
                                            Text(pill)
                                                .font(.caption2)
                                                .foregroundStyle(.secondary)
                                                .padding(.horizontal, 5)
                                                .padding(.vertical, 1)
                                                .background(Color.primary.opacity(0.05), in: Capsule())
                                        }
                                    }
                                    .padding(.top, 1)
                                }
                            }
                            Spacer(minLength: 6)
                            if let matchingDownload, matchingDownload.fits {
                                if isSelected {
                                    StatusPill("Active", .ready)
                                } else {
                                    Button("Use") {
                                        settings.selectExternalLocal(nil)
                                        settings.answerModel = matchingDownload.model.name
                                    }
                                    .controlSize(.small)
                                }
                            } else if let url = rec.repositoryURL {
                                Link(destination: url) {
                                    Label("Open on Hugging Face", systemImage: "arrow.up.right.square")
                                        .labelStyle(.iconOnly)
                                }
                                .help("View \(rec.repo) on Hugging Face")
                            }
                        }
                        .padding(.vertical, 1)
                    }
                }
            } header: {
                Text("Tasks")
            } footer: {
                Text("Photos and Coding tools tags show only once Cloak has tested them end to end.")
            }

            if hardware.isM5OrNewer || hardware.canRunInkling2Small {
                Section {
                    ForEach(MacHardwareProfile.verifiedInkling2SmallQuants) { quant in
                        let fits = hardware.memoryGiB >= quant.minRAMGiB
                        let isTopPick = guidance.recommendedSmallQuant?.id == quant.id
                        HStack(alignment: .top, spacing: 8) {
                            Image(systemName: fits ? "checkmark.circle.fill" : "exclamationmark.circle")
                                .foregroundStyle(fits ? .green : .secondary)
                                .padding(.top, 2)
                                .accessibilityLabel(fits ? "Fits" : "Too large")
                            VStack(alignment: .leading, spacing: 2) {
                                HStack(spacing: 6) {
                                    Text(quant.title)
                                        .fontWeight(isTopPick ? .semibold : .regular)
                                    if fits && isTopPick {
                                        StatusPill("Best fit", .ready)
                                    } else if !fits {
                                        StatusPill("Needs \(quant.minRAMGiB) GB", .off)
                                    }
                                }
                                Text("\(quant.engine) · \(String(format: "%.1f", quant.sizeGB)) GB · \(quant.highlight)")
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                                    .fixedSize(horizontal: false, vertical: true)
                            }
                            Spacer(minLength: 6)
                            Link(destination: quant.url) {
                                Label("Open on Hugging Face", systemImage: "arrow.up.right.square")
                                    .labelStyle(.iconOnly)
                            }
                            .help("Open \(quant.repo) on Hugging Face")
                        }
                        .opacity(fits ? 1.0 : 0.78)
                    }
                } header: {
                    Text("Inkling 2 Small")
                } footer: {
                    HStack(spacing: 4) {
                        Text("Needs 192 GB or more. Run it in a server app, then choose it under Local Servers.")
                        InfoButton(
                            "About Inkling 2 Small",
                            note: "Inkling 2 Small uses 17B of its 594B parameters at a time (384 experts). On 192–512 GB Macs, such as an M5 Ultra Mac Studio, serve a version above with oMLX, mlx-serve or llama-server on this Mac. On 16–128 GB Macs, use Inkling 2 Mini."
                        )
                    }
                }
            }

            Section {
                if let ext = externalSelection,
                    !discovered.contains(where: { $0.baseURL == ext.baseURL && $0.modelID == ext.modelID })
                {
                    HStack(spacing: 8) {
                        Image(systemName: "largecircle.fill.circle")
                            .foregroundStyle(.tint)
                            .accessibilityHidden(true)
                        VStack(alignment: .leading, spacing: 2) {
                            Text(ext.displayName)
                                .fontWeight(.medium)
                            Text(ext.serverName)
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                        Spacer()
                        StatusPill("Not running", .attention)
                    }
                    .tip(ext.baseURL.absoluteString)
                }
                if scanningServers && discovered.isEmpty {
                    HStack(spacing: 8) {
                        StatusPill("Scanning", .working)
                        Text("Looking for server apps on this Mac…")
                            .font(.callout)
                            .foregroundStyle(.secondary)
                    }
                    .frame(minHeight: 26, alignment: .leading)
                } else if discovered.isEmpty {
                    HStack(spacing: 4) {
                        Text("No server apps running on this Mac.")
                            .font(.callout)
                            .foregroundStyle(.secondary)
                        InfoButton(
                            "Servers Checked",
                            note: "Splash on port 8000, TensorFold on 8080, mlx-serve on 11234, LM Studio on 1234, Ollama on 11434, and Darkbloom Local."
                        )
                    }
                    .frame(minHeight: 26, alignment: .leading)
                } else {
                    ForEach(discovered) { model in
                        let selected = externalSelection?.baseURL == model.baseURL && externalSelection?.modelID == model.modelID
                        let caps = LocalModelCatalog.externalCapabilities(server: model.server, modelID: model.modelID)
                        Button {
                            settings.selectExternalLocal(model)
                        } label: {
                            HStack(spacing: 8) {
                                Image(systemName: selected ? "largecircle.fill.circle" : "circle")
                                    .foregroundStyle(selected ? AnyShapeStyle(.tint) : AnyShapeStyle(.secondary))
                                    .accessibilityHidden(true)
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(model.displayName)
                                        .fontWeight(selected ? .semibold : .regular)
                                    HStack(spacing: 5) {
                                        Text(model.server.rawValue)
                                            .font(.caption)
                                            .foregroundStyle(.secondary)
                                        ForEach(caps.badges, id: \.self) { pill in
                                            Text(pill)
                                                .font(.caption2.weight(.medium))
                                                .foregroundStyle(pill == "Photos" ? Color.accentColor : .secondary)
                                                .padding(.horizontal, 5)
                                                .padding(.vertical, 1)
                                                .background(
                                                    (pill == "Photos" ? Color.accentColor : Color.primary).opacity(0.08),
                                                    in: Capsule())
                                        }
                                    }
                                }
                                Spacer()
                                StatusPill(selected ? "Active" : "Ready", .ready)
                            }
                            .contentShape(.rect)
                        }
                        .buttonStyle(.plain)
                        .accessibilityAddTraits(selected ? .isSelected : [])
                        .tip(model.baseURL.absoluteString)
                    }
                }
            } header: {
                HStack {
                    Text("Local Servers")
                    Spacer()
                    if externalSelection != nil {
                        Button("Use Built-in") {
                            settings.selectExternalLocal(nil)
                        }
                        .buttonStyle(.borderless)
                        .font(.caption)
                    }
                    Button {
                        scanLocalServers()
                    } label: {
                        Label("Refresh", systemImage: "arrow.clockwise")
                    }
                    .buttonStyle(.borderless)
                    .accessibilityLabel("Refresh local server models")
                    .disabled(scanningServers)
                    .tip("Look for server apps running on this Mac.")
                }
            } footer: {
                Text("Choose a server app's model for Local chats. Cloak can't check how that app handles your data.")
            }

            Section {
                ForEach(chatDownloads, id: \.model.name) { download in
                    ModelRow(
                        download: download,
                        chosen: externalSelection == nil && download.model.name == chosenBuiltIn,
                        best: download.model.name == best,
                        selectable: true
                    ) {
                        settings.selectExternalLocal(nil)
                        settings.answerModel = download.model.name
                    }
                }
            } header: {
                HStack(spacing: 2) {
                    Text("Built-in Models")
                    InfoButton("About Model", hint: bullets.joined(separator: " ")) {
                        BulletNote("Local Models", bullets: bullets)
                    }
                }
            } footer: {
                HStack(spacing: 4) {
                    Text("Open-source engines run every model on this Mac.")
                    InfoButton("Engines") {
                        LinkNote(text: "[vmlx-swift](https://github.com/osaurus-ai/vmlx-swift) (pinned 52fdb628 · RAM-only KV cache) · [nanoattention](https://github.com/justrach/nanoattention) (v0.3.4 · Zig + Metal · DFlash 2) · [llama.cpp](https://github.com/ggml-org/llama.cpp) (GGUF & prompt rewriter).")
                    }
                }
            }

            Section {
                LabeledContent("Depth") {
                    Picker("Depth", selection: $settings.localReasoningEffort) {
                        ForEach(LocalReasoningEffort.allCases) { effort in
                            Text(effort.title).tag(effort)
                        }
                    }
                    .pickerStyle(.segmented)
                    .labelsHidden()
                    .fixedSize()
                }
            } header: {
                Text("Thinking")
            } footer: {
                Text(settings.localReasoningEffort.detail)
            }

            Section {
                let catalogExtras = LocalModelCatalog.records.filter { $0.builtInModelName == nil }
                Button {
                    withAnimation(reduceMotion ? nil : Motion.settle) {
                        showMoreModels.toggle()
                    }
                } label: {
                    HStack(spacing: 6) {
                        Image(systemName: "chevron.right")
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(.secondary)
                            .rotationEffect(.degrees(showMoreModels ? 90 : 0))
                            .frame(width: chevronWidth)
                            .accessibilityHidden(true)
                        Text("More Models")
                            .foregroundStyle(.primary)
                        Spacer()
                        Text("\(catalogExtras.count) models")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .monospacedDigit()
                    }
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)

                if showMoreModels {
                    ForEach(catalogExtras) { rec in
                        let fits = rec.fits(memoryGiB: hardware.memoryGiB)
                        HStack(alignment: .top, spacing: 8) {
                            Image(systemName: rec.role.symbol)
                                .foregroundStyle(fits ? .secondary : .tertiary)
                                .frame(width: roleSymbolWidth)
                                .padding(.top, 2)
                                .accessibilityHidden(true)
                            VStack(alignment: .leading, spacing: 2) {
                                HStack(spacing: 6) {
                                    Text(rec.name)
                                        .font(.callout.weight(.medium))
                                    Self.statusPill(rec.status)
                                    if !fits {
                                        StatusPill("Needs \(rec.minMacRAMGiB) GB", .off)
                                    } else if let bwNote = rec.bandwidthNote(chipTier: chipTier) {
                                        Text(bwNote)
                                            .font(.caption2)
                                            .foregroundStyle(.secondary)
                                    }
                                }
                                Text("\(rec.role.title) · \(rec.resourceSummary) · \(rec.engine)")
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                                    .monospacedDigit()
                                Text(rec.evidence)
                                    .font(.caption)
                                    .foregroundStyle(.tertiary)
                                    .fixedSize(horizontal: false, vertical: true)
                            }
                            Spacer(minLength: 6)
                            if let url = rec.repositoryURL {
                                Link(destination: url) {
                                    Label("Open on Hugging Face", systemImage: "arrow.up.right.square")
                                        .labelStyle(.iconOnly)
                                }
                                .help("View \(rec.repo) on Hugging Face")
                            }
                        }
                        .opacity(fits ? 1.0 : 0.78)
                        .padding(.vertical, 3)
                    }
                }
            } header: {
                Text("Testing")
            } footer: {
                Text("Each model is tested for speed, memory and reliability before it joins Built-in Models.")
            }

            if externalSelection == nil,
                let adapter = chosenDownload?.model.unfilteredLora,
                let adapterDownload = adapterDownloads[adapter.name]
            {
                UnfilteredAdapterSection(settings: settings, adapter: adapter, download: adapterDownload)
            }
            if let rewriterDownload {
                Section {
                    ModelRow(download: rewriterDownload, chosen: false, best: false, selectable: false) {}
                } header: {
                    Text("Prompt Rewriter")
                } footer: {
                    Text("Rewrites prompts on this Mac before Private Cloud, Anon Inference, Connected Apps and agents send them over Tor.")
                }
            }
        }
        // The files and the free space are read again, so the words about
        // space and Download's state follow them: as the pane shows, as its
        // window comes back, and as any model's download changes stage,
        // since a download that ends, stops or is removed changes the space
        // the others have. Download reads them again at its press.
        .onAppear {
            refresh()
            scanLocalServers()
        }
        .onReturn {
            refresh()
            scanLocalServers()
        }
        .onChange(of: downloads.map(\.state), refresh)
    }

    private func refresh() {
        downloads.forEach { $0.refreshAsync() }
        adapterDownloads.values.forEach { $0.refreshAsync() }
    }

    /// A catalog model's standing, as the Tasks and Testing lists show it.
    private static func statusPill(_ status: TestedModelRecord.QualificationStatus) -> StatusPill {
        let tone: Tone = switch status {
        case .verifiedDefault, .verifiedAlternative: .ready
        case .evaluationCandidate: .off
        case .experimentalEngine: .attention
        }
        return StatusPill(status.badge, tone)
    }

    private func scanLocalServers() {
        guard !scanningServers else { return }
        scanningServers = true
        Task {
            let found = await LocalServerDiscovery.discover()
            discovered = found
            scanningServers = false
        }
    }
}

/// Optional 44 MB AtomicChat uncensored LoRA adapter toggle for Inkling 2 Mini.
/// Toggling it on automatically starts downloading the pinned 44 MB GGUF LoRA
/// if not already installed; toggling it off immediately restores the standard
/// model without re-downloading weights.
private struct UnfilteredAdapterSection: View {
    @Bindable var settings: AppSettings
    let adapter: Manifest.Model.Adapter
    let download: ModelDownload

    var body: some View {
        let size = DownloadSection.text(download.total)
        // A literal address, so it always parses.
        let repoURL = adapter.repositoryURL ?? URL(string: "https://huggingface.co/AtomicChat/Inkling-2-Mini-Uncensored-GGUF")!
        Section {
            Toggle(
                "Unfiltered",
                isOn: Binding(
                    get: { settings.unfilteredLocal },
                    set: { enabled in
                        settings.unfilteredLocal = enabled
                        if enabled, download.state != .installed, !download.isUnderWay {
                            download.start()
                        }
                    })
            )
            if settings.unfilteredLocal && download.state != .installed {
                HStack(spacing: 8) {
                    if download.isUnderWay {
                        ProgressView(value: Double(download.done), total: Double(max(download.total, 1)))
                            .controlSize(.small)
                            .accessibilityLabel("Download")
                        Text("\(DownloadSection.status(download.state)) \(DownloadSection.text(download.done)) of \(size)")
                            .font(.callout)
                            .foregroundStyle(.secondary)
                            .monospacedDigit()
                        Spacer()
                        Button("Pause") { download.pause() }
                            .controlSize(.small)
                    } else {
                        Text(DownloadSection.note(download) ?? "Adapter download required (\(size)).")
                            .font(.callout)
                            .foregroundStyle(.secondary)
                        Spacer()
                        Button(download.done > 0 ? "Continue" : "Download") { download.start() }
                            .controlSize(.small)
                            .disabled(download.blocked != nil)
                    }
                }
            }
        } header: {
            Text("Behavior")
        } footer: {
            Text(
                "An optional \(size) uncensored add-on from [Hugging Face](\(repoURL.absoluteString)). It stops refusals, with about 1.5% lower accuracy."
            )
        }
    }
}
