import CloakChat
import CloakControl
import SwiftUI

struct MalibuWorkspaceView: View {
    let settings: AppSettings
    @Bindable var store: MalibuStore
    let isVisible: Bool
    let onExternalURL: (URL) -> Void
    let onOpenCloudSettings: () -> Void

    @State private var inviteInput = ""
    @State private var inviteFeedback: String?
    @State private var modelSearchQuery = ""
    @State private var showScriptPreview = false
    @State private var confirmDryRunScript = false
    @State private var confirmExecuteScript = false
    @ScaledMetric(relativeTo: .caption) private var logBoxHeight: CGFloat = 160

    private static let msFmt: FloatingPointFormatStyle<Double> = .number.precision(.fractionLength(0))
    private static let decFmt: FloatingPointFormatStyle<Double> = .number.precision(.fractionLength(1))
    private static func shortSHA(_ hex: String) -> String {
        let t = hex.trimmingCharacters(in: .whitespacesAndNewlines)
        return t.count > 16 ? "\(t.prefix(8))…\(t.suffix(8))" : (t.isEmpty ? "unknown" : t)
    }
    private static func formatGiB(_ bytes: UInt64) -> String {
        "\((Double(bytes) / 1_073_741_824.0).formatted(.number.precision(.fractionLength(0)))) GB"
    }

    var body: some View {
        let allowed = store.canUseNetwork(settings: settings)
        let blockMessage = store.blockMessage(settings: settings)

        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                headerCard(allowed: allowed)
                if let blockMessage {
                    WorkBlockedBanner(
                        offline: settings.offlineSessionEnforced,
                        disallowed: !settings.effectiveSecurityProfile.allowsCloudIntegrations,
                        message: blockMessage
                    )
                    .padding(12)
                    .background(.quaternary.opacity(0.45), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                }
                agentRoutingCard(allowed: allowed)
                disclosuresCard
                poolTelemetryCard(allowed: allowed)
                hostWorkbenchCard(allowed: allowed)
                verifiedInstallerCard(allowed: allowed)
            }
            .padding(20)
            .frame(maxWidth: 960, alignment: .leading)
            .frame(maxWidth: .infinity)
        }
        .textSelection(.enabled)
        .onDisappear {
            store.cancelTelemetryRefresh()
        }
        .task(id: "\(isVisible)|\(settings.effectiveSecurityProfile.rawValue)|\(settings.offlineSessionEnforced)") {
            if !store.canUseNetwork(settings: settings) {
                store.clearForPostureChange()
                return
            }
            guard isVisible else {
                store.cancelTelemetryRefresh()
                return
            }
            await store.refreshKeychainPresence()
            await store.refreshLocalHostProbe()
            store.refreshPublicTelemetry(settings: settings)
        }
        .confirmationDialog(
            "Run Verified Dry-Run Preview?",
            isPresented: $confirmDryRunScript,
            titleVisibility: .visible
        ) {
            Button("Run --dry-run") { Task { await store.runVerifiedDryRun(settings: settings) } }
            Button("Cancel", role: .cancel) {}
        } message: {
            if let script = store.stagedScript {
                Text(
                    verbatim: "Running --dry-run executes the inspected script (\(Self.shortSHA(script.sha256Hex))) "
                        + "via verified stdin on your Mac."
                )
            }
        }
        .confirmationDialog(
            store.stagedScript?.kind.title ?? "Run Verified Malibu Script",
            isPresented: $confirmExecuteScript,
            titleVisibility: .visible
        ) {
            Button("Run Verified Script", role: .destructive) {
                Task { await store.executeVerifiedStagedScript(settings: settings) }
            }
            Button("Cancel", role: .cancel) {}
        } message: {
            if let script = store.stagedScript {
                let inviteNote = (script.kind == .install && store.hasInviteKey)
                    ? " Your saved Keychain invite will be passed via an ephemeral 0600 "
                        + "MACPROVIDER_REFERRAL_CODE_FILE and zeroized on exit."
                    : ""
                Text(
                    verbatim: "Cloak will re-verify SHA-256 \(Self.shortSHA(script.sha256Hex)) via O_NOFOLLOW "
                        + "and pipe exact verified bytes to /bin/bash -s.\(inviteNote)"
                )
            }
        }
    }

    private func card<Content: View>(@ViewBuilder _ content: () -> Content) -> some View {
        VStack(alignment: .leading, spacing: 10, content: content)
            .padding(14)
            .background(.background.secondary, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
    }

    private func headerCard(allowed: Bool) -> some View {
        AdaptiveSplitRow(trailingWrap: .trailing) {
            HStack(spacing: 10) {
                let tint: Color = store.hostDaemonRunning ? .green : .accentColor
                BrandLogoView(asset: .malibu, size: 22)
                    .foregroundStyle(tint)
                    .frame(width: 34, height: 34)
                    .background(tint.opacity(0.12), in: RoundedRectangle(cornerRadius: 9, style: .continuous))
                VStack(alignment: .leading, spacing: 2) {
                    TMFlowLayout(spacing: 6) {
                        Text("Malibu").font(.title2.bold())
                        if store.hostDaemonRunning {
                            CalmStatusLabel("Host running", .ready, truncatable: false, sep: true)
                        } else if let badge = AppPostureSupport.privateCloudOnly.badge(
                            for: settings.effectiveSecurityProfile,
                            offline: settings.offlineSessionEnforced
                        ) {
                            CalmStatusLabel(badge.title, badge.tone, truncatable: false, sep: true)
                        }
                        if store.rateLimitGate.retryAfter != nil {
                            TimelineView(.periodic(from: .now, by: 1)) { ctx in
                                if store.rateLimitGate.isLimited(at: ctx.date) {
                                    let rem = store.rateLimitGate.remainingSeconds(at: ctx.date).formatted()
                                    CalmStatusLabel("429 backoff (\(rem)s)", .attention, truncatable: false, sep: true)
                                }
                            }
                        }
                    }
                    Text(
                        "Apple Silicon MLX provider host (macOS only) & OpenAI-compatible client pool "
                            + "(1M free tokens/day on GLM 5.3 Flash Uncensored)."
                    )
                    .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                }
            }
        } trailing: {
            TMFlowLayout(spacing: 8) {
                Button { store.refreshPublicTelemetry(settings: settings) } label: {
                    Label(store.isRefreshing ? "Refreshing…" : "Refresh", systemImage: "arrow.clockwise")
                }.controlSize(.small).fixedSize().disabled(!allowed || store.isRefreshing)
                Button { onOpenCloudSettings() } label: {
                    Label(store.hasApiKey ? "Cloud API Ready" : "Set Up Cloud API", systemImage: "cloud")
                }.controlSize(.small).buttonStyle(.borderedProminent).fixedSize()
                Button { onExternalURL(MalibuEndpoints.hostPortalURL) } label: {
                    Label("malibu.tech/host", systemImage: "arrow.up.right").environment(\.layoutDirection, .leftToRight)
                }.controlSize(.small).fixedSize()
            }
        }
    }

    private func agentRoutingCard(allowed: Bool) -> some View {
        let activeModel = settings.compatModel(for: .malibu)
        let safeModel = MalibuEndpoints.sanitizeModelID(activeModel)
        let isDefault = settings.doorPayment == .malibu
        let receipts = (AppDelegate.current?.door.spendSnapshot.recentReceipts ?? [])
            .filter { $0.provider.lowercased().contains("malibu") }
        let envSnippet = "export OPENAI_BASE_URL=\"http://127.0.0.1:\(settings.doorPort)/v1\"\n"
            + "export OPENAI_API_KEY=\"<Cloak Connected App token>\"\nexport OPENAI_MODEL=\"\(safeModel)\""
        return card {
            AdaptiveSplitRow(spacing: 8, verticalSpacing: 6, trailingWrap: .flow) {
                TMFlowLayout(spacing: 6) {
                    Label("Route Coding Agents via Malibu", systemImage: "shield.lefthalf.filled").font(.headline)
                    if isDefault { CalmStatusLabel("Active Default Route", .ready, truncatable: false, sep: true) }
                }
            } trailing: {
                TMFlowLayout(spacing: 8) {
                    Button(isDefault ? "Sync Model to Agents" : "Route Agents via Malibu") {
                        store.routeAgentsViaMalibu(settings: settings, modelID: safeModel)
                    }.buttonStyle(.borderedProminent).controlSize(.small).fixedSize().disabled(!allowed || !store.hasApiKey)
                    CopyButton("Copy Env", text: envSnippet)
                }
            }
            CaptionNote(
                "Routes coding agents through Cloak Incognito (127.0.0.1:\(settings.doorPort)) with Privacy Shield "
                    + "scrubbing secrets before prompts reach Apple Silicon hosts. Your mp_… key stays in macOS Keychain."
            )
            TMFlowLayout(spacing: 10) {
                metricChip(title: "Selected Model", value: activeModel)
                metricChip(title: "Privacy Shield", value: settings.doorBlockSecrets ? "Secret Blocking On" : "Custom")
                metricChip(title: "Client Receipts", value: "\(receipts.count.formatted()) \(receipts.count == 1 ? "turn" : "turns")")
                metricChip(title: "Cloud API Key", value: store.hasApiKey ? "Saved in Keychain" : "Not saved")
            }
            if let feedback = store.agentRouteFeedback {
                CaptionNote(feedback, color: isDefault ? .green : .orange)
            }
        }
    }

    private var disclosuresCard: some View {
        card {
            AdaptiveSplitRow(spacing: 8, verticalSpacing: 4) {
                Label("Protocol & Economics Honesty", systemImage: "checkmark.shield").font(.headline)
            } trailing: {
                Button("Read skill.md") { onExternalURL(MalibuEndpoints.skillDocsURL) }.buttonStyle(.link).font(.caption).fixedSize()
            }
            disclosureRow(label: "Weight Hashes", value: store.disclosures.weightHashStatus, tone: .secondary)
            disclosureRow(label: "Compute Integrity", value: store.disclosures.computeIntegrityStatus, tone: .orange)
            disclosureRow(label: "Plaintext Boundary", value: store.disclosures.relayBlindStatus, tone: .orange)
            disclosureRow(label: "App Attest", value: store.disclosures.attestationBoundaryNote, tone: .secondary)
            disclosureRow(label: "USDC (Base)", value: store.disclosures.usdcEarningsNotice, tone: .secondary)
            disclosureRow(label: "MALIBU Points", value: store.disclosures.malibuPointsNotice, tone: .secondary)
        }
    }

    private func disclosureRow(label: String, value: String, tone: Color) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(verbatim: label).font(.caption.weight(.semibold)).foregroundStyle(.secondary)
            Text(verbatim: value).font(.caption).foregroundStyle(tone).fixedSize(horizontal: false, vertical: true)
        }.frame(maxWidth: .infinity, alignment: .leading)
    }

    private func poolTelemetryCard(allowed: Bool) -> some View {
        card {
            AdaptiveSplitRow(spacing: 8, verticalSpacing: 4) {
                Label("Live Network Pool (api.malibu.tech)", systemImage: "waveform.path.ecg").font(.headline)
            } trailing: {
                if let updated = store.lastUpdated {
                    let sameDay = Calendar.current.isDateInToday(updated)
                    let stamp = updated.formatted(date: sameDay ? .omitted : .abbreviated, time: .shortened)
                    Text(verbatim: "Updated \(stamp)").font(.caption).monospacedDigit().foregroundStyle(.secondary).fixedSize()
                }
            }
            if let err = store.networkError { CaptionNote(err, color: .orange) }

            if let status = store.status {
                let rawState = status.status.trimmingCharacters(in: .whitespacesAndNewlines)
                let poolState = rawState.isEmpty ? "Unknown" : rawState
                TMFlowLayout(spacing: 10) {
                    metricChip(title: "Pool", value: status.degraded ? "\(poolState) (degraded)" : poolState)
                    metricChip(title: "Ready Hosts", value: "\(status.pool.ready.formatted())/\(status.pool.totalProviders.formatted())")
                    metricChip(title: "Busy", value: status.pool.busy.formatted())
                    metricChip(title: "Degraded", value: status.pool.degraded.formatted())
                }
                if status.models.isEmpty {
                    CaptionNote("No models reported in this pool snapshot.")
                } else {
                    if status.models.count > 5 {
                        TextField("Filter \(status.models.count.formatted()) live models…", text: $modelSearchQuery)
                            .textFieldStyle(.roundedBorder)
                    }
                    let q = modelSearchQuery.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
                    let filtered = status.models.filter { m in
                        guard !q.isEmpty else { return true }
                        let joined = MalibuCatalogBridge.resolve(
                            statusModelID: m.id, catalog: store.modelsCatalog, statsByModel: store.statsByModel
                        )
                        return m.id.lowercased().contains(q)
                            || joined.canonicalID.lowercased().contains(q)
                            || (joined.entry?.aliases.contains { $0.lowercased().contains(q) } ?? false)
                    }
                    if filtered.isEmpty {
                        CaptionNote("No live models match '\(modelSearchQuery)'.")
                    } else {
                        LazyVStack(alignment: .leading, spacing: 8) {
                            ForEach(filtered) { model in
                                let joined = MalibuCatalogBridge.resolve(
                                    statusModelID: model.id, catalog: store.modelsCatalog, statsByModel: store.statsByModel
                                )
                                modelTelemetryRow(model: model, joined: joined)
                            }
                        }
                    }
                }
            } else if allowed {
                CaptionNote(
                    store.isRefreshing
                        ? "Loading live pool capacity from api.malibu.tech…"
                        : "Press Refresh to inspect live Malibu pool capacity and 24h latency stats."
                )
            }
        }
    }

    private func metricChip(title: String, value: String) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(verbatim: title).font(.caption2).foregroundStyle(.secondary)
            Text(verbatim: value).font(.callout.weight(.semibold).monospacedDigit()).lineLimit(1).truncationMode(.middle)
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 6)
        .background(.quaternary.opacity(0.45), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
    }

    private func modelTelemetryRow(model: MalibuStatusModel, joined: MalibuCatalogBridge.JoinedModel) -> some View {
        let rawID = joined.canonicalID.trimmingCharacters(in: .whitespacesAndNewlines)
        let displayID = rawID.isEmpty ? "Unknown model" : rawID
        let total = max(0, model.totalSlots)
        let free = min(max(0, model.slotsFree), total)
        let isSelected = settings.compatModel(for: .malibu) == displayID
        let stats = joined.stats
        let caps = joined.entry?.capabilities

        return VStack(alignment: .leading, spacing: 4) {
            AdaptiveSplitRow(spacing: 8, verticalSpacing: 4, trailingWrap: .flow) {
                Text(verbatim: displayID).font(.callout.monospaced().weight(.medium))
                    .lineLimit(1).truncationMode(.middle).frame(minWidth: 0, alignment: .leading)
                    .environment(\.layoutDirection, .leftToRight).help(model.id)
            } trailing: {
                TMFlowLayout(spacing: 6) {
                    let slotText = model.available
                        ? "\(free.formatted())/\(total.formatted()) \(total == 1 ? "slot" : "slots") free"
                        : "Unavailable"
                    CalmStatusLabel(slotText, model.available ? .ready : .attention, truncatable: false)
                    Button(isSelected ? "Active" : "Use") { settings.setCompatModel(displayID, for: .malibu) }
                        .controlSize(.mini).fixedSize().disabled(isSelected)
                }
            }
            TMFlowLayout(spacing: 12, lineSpacing: 4) {
                Text(verbatim: "Hosts: \(max(0, model.readyProviderCount).formatted())/\(max(0, model.providerCount).formatted())")
                if let ctx = model.maxContextTokens, ctx > 0 { Text(verbatim: "Ctx: \(ctx.formatted())") }
                if caps?.tools == true { Text("Tools") }
                if caps?.reasoning == true { Text("Reasoning") }
                if let ttft = stats?.ttftP50Ms, ttft.isFinite, ttft >= 0 { Text(verbatim: "TTFT p50: \(ttft.formatted(Self.msFmt)) ms") }
                if let tok = stats?.decodeTokPerSP50, tok.isFinite, tok >= 0 { Text(verbatim: "\(tok.formatted(Self.decFmt)) tok/s") }
                if let up = stats?.uptime24hPct, up.isFinite {
                    Text(verbatim: "24h uptime: \(min(max(up, 0), 100).formatted(Self.decFmt))%")
                }
                if let hit = stats?.cacheHitRatePct, hit.isFinite {
                    Text(verbatim: "Cache: \(min(max(hit, 0), 100).formatted(Self.msFmt))%")
                }
            }
            .font(.caption.monospacedDigit()).foregroundStyle(.secondary)
        }
        .padding(10)
        .background(.background, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
    }

    private func hostWorkbenchCard(allowed: Bool) -> some View {
        let leaseText: String = if store.workLeasePreempted {
            "Preemption requested (stop manually)"
        } else if let lid = store.activeWorkLeaseId {
            "Active #\(lid) · \(Self.formatGiB(MalibuStore.reservedLeaseBytes)) (non-preemptible)"
        } else {
            "Idle"
        }
        return card {
            AdaptiveSplitRow(spacing: 8, verticalSpacing: 4) {
                Label("Apple Silicon Provider Host", systemImage: "desktopcomputer").font(.headline)
            } trailing: {
                if let version = store.cliVersion?.split(whereSeparator: \.isNewline)
                    .map({ $0.trimmingCharacters(in: .whitespacesAndNewlines) }).first(where: { !$0.isEmpty }) {
                    Text(verbatim: version).font(.caption.monospaced()).foregroundStyle(.secondary)
                        .lineLimit(1).truncationMode(.middle).frame(minWidth: 0)
                        .environment(\.layoutDirection, .leftToRight).help(version)
                }
            }
            TMFlowLayout(spacing: 10) {
                metricChip(title: "Unified RAM", value: Self.formatGiB(store.systemPhysicalMemoryBytes))
                metricChip(title: "Memory Lease", value: leaseText)
                metricChip(title: "CLI Binary", value: store.localProbe.codesignStatus.shortLabel)
                metricChip(title: "Control Socket", value: store.localProbe.controlSocketPresent ? "Owner 0600 Ready" : "Inactive")
                metricChip(title: "LaunchAgent", value: store.localProbe.launchAgentInstalled ? "Present" : "Not installed")
                metricChip(title: "Provider Invite", value: store.hasInviteKey ? "Saved in Keychain" : "Not saved")
            }
            if let summary = store.hostSummary {
                TMFlowLayout(spacing: 10) {
                    if let st = summary.providerState { metricChip(title: "Host State", value: st) }
                    if let m = summary.servedModel { metricChip(title: "Served Model", value: m) }
                    if let rec = summary.recommendedModel { metricChip(title: "Autotune Rec", value: rec) }
                    if let tier = summary.tier { metricChip(title: "Tier", value: tier) }
                    if let slots = summary.activeSlots { metricChip(title: "Active Slots", value: slots.formatted()) }
                    if let cnt = summary.discoveredModelCount { metricChip(title: "Discovered", value: "\(cnt.formatted()) models") }
                }
            }
            if let denial = store.workLeaseDenialReason { CaptionNote(denial, color: .orange) }
            if case .rejected(let candidatePath, let reason) = store.localProbe.codesignStatus {
                CaptionNote(
                    "Refused unverified binary at \(candidatePath): \(reason). "
                        + "Cloak requires Apple Developer ID + Hardened Runtime signing for macprovider-cli.",
                    color: .orange
                )
            }
            VStack(alignment: .leading, spacing: 6) {
                Text("Provider Invite Key (macOS Keychain Only)").font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                AdaptiveSplitRow(spacing: 8, verticalSpacing: 6, trailingWrap: .flow) {
                    SecureField("Paste malibu.tech/j#/MAL1-… or MAL1-… key", text: $inviteInput)
                        .textFieldStyle(.roundedBorder).frame(minWidth: 160).environment(\.layoutDirection, .leftToRight)
                } trailing: {
                    TMFlowLayout(spacing: 8) {
                        Button("Save to Keychain") {
                            let raw = inviteInput
                            inviteInput = ""
                            Task {
                                switch await store.saveInviteKey(raw) {
                                case .success: inviteFeedback = "Invite saved to macOS Keychain (never logged or echoed)."
                                case .failure(let err): inviteFeedback = err.localizedDescription
                                }
                            }
                        }.controlSize(.small).fixedSize().disabled(inviteInput.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                        if store.hasInviteKey {
                            Button("Remove", role: .destructive) {
                                Task {
                                    await store.removeInviteKey()
                                    inviteFeedback = "Removed invite key from macOS Keychain."
                                }
                            }.controlSize(.small).fixedSize()
                        }
                    }
                }
                if let inviteFeedback {
                    CaptionNote(inviteFeedback)
                } else if store.hasInviteKey {
                    CaptionNote(
                        "Saved in macOS Keychain. Passed via an ephemeral 0600 MACPROVIDER_REFERRAL_CODE_FILE "
                            + "during verified install and zeroized immediately on exit."
                    )
                }
            }
            VStack(alignment: .leading, spacing: 6) {
                Text("Read-Only Host Diagnostics (Direct Argv · No Shell)").font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                TMFlowLayout(spacing: 6) {
                    ForEach(MalibuCLIAction.allCases) { action in
                        Button(action.title) { Task { await store.runReadOnlyCLI(action, settings: settings) } }
                            .controlSize(.small)
                            .disabled(store.isRunningCLI || store.localProbe.cliPath == nil || (!action.isOfflineSafe && !allowed))
                    }
                }
                if !store.lastCLIOutput.isEmpty {
                    VStack(alignment: .leading, spacing: 4) {
                        HStack {
                            Text(verbatim: store.lastCLIAction?.title ?? "Command Output").font(.caption.weight(.semibold))
                            if let code = store.lastCLIExitCode { CalmStatusLabel("exit \(code)", code == 0 ? .ready : .attention, sep: true) }
                            Spacer()
                        }
                        monospacedLogBox(store.lastCLIOutput, maxHeight: min(logBoxHeight, 320))
                    }
                }
            }
        }
    }

    private func verifiedInstallerCard(allowed: Bool) -> some View {
        card {
            Label("Verified Script Installer (No curl | bash)", systemImage: "lock.doc").font(.headline)
            CaptionNote(
                "Cloak fetches scripts once to an owner-only 0600 file, computes SHA-256, and runs parse-only "
                    + "bash -n (zero execution during inspect). Dry-run and execution require your explicit approval."
            )
            TMFlowLayout(spacing: 8) {
                Button(store.isStagingScript ? "Fetching & Checking Syntax…" : "Fetch & Inspect install.sh") {
                    Task { await store.stageAndInspectScript(.install, settings: settings) }
                }.controlSize(.small).disabled(!allowed || store.isStagingScript || store.isRunningDryRun || store.isExecutingScript)
                Button("Fetch & Inspect uninstall.sh") {
                    Task { await store.stageAndInspectScript(.uninstall, settings: settings) }
                }.controlSize(.small).disabled(!allowed || store.isStagingScript || store.isRunningDryRun || store.isExecutingScript)
                if store.stagedScript != nil {
                    Button("Discard Staged File") { store.discardStagedScript() }
                        .controlSize(.small).disabled(store.isRunningDryRun || store.isExecutingScript)
                }
            }
            if let c = store.lastInstallClassification {
                VStack(alignment: .leading, spacing: 4) {
                    TMFlowLayout(spacing: 6) {
                        let catTitle = c.category.replacingOccurrences(of: "_", with: " ").capitalized
                        CalmStatusLabel("exit \(c.exitCode) · \(catTitle)", .attention)
                        if c.retryable { Text("· Retryable").font(.caption).foregroundStyle(.secondary) }
                    }
                    Text(verbatim: c.userMessage).font(.caption.weight(.medium)).fixedSize(horizontal: false, vertical: true)
                    if let next = c.nextAction { CaptionNote(next) }
                }.padding(10).background(.orange.opacity(0.08), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
            } else if let msg = store.installerMessage {
                CaptionNote(msg)
            }
            if let script = store.stagedScript {
                VStack(alignment: .leading, spacing: 8) {
                    let bytes = max(0, script.byteCount)
                    let sha = script.sha256Hex.trimmingCharacters(in: .whitespacesAndNewlines)
                    AdaptiveSplitRow(spacing: 8, verticalSpacing: 4, trailingWrap: .flow) {
                        TMFlowLayout(spacing: 6) {
                            Text(verbatim: script.kind.title).font(.callout.weight(.semibold))
                            CalmStatusLabel(
                                script.syntaxCheckPassed ? "bash -n passed" : "bash -n failed",
                                script.syntaxCheckPassed ? .ready : .attention,
                                truncatable: false,
                                sep: true
                            )
                        }
                    } trailing: {
                        Text(verbatim: bytes == 1 ? "1 byte" : "\(bytes.formatted()) bytes")
                            .font(.caption.monospacedDigit()).foregroundStyle(.secondary).fixedSize()
                    }
                    HStack(spacing: 6) {
                        Text(verbatim: "SHA-256: \(sha.isEmpty ? "Unknown" : sha)").font(.system(.caption2, design: .monospaced))
                            .foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle)
                            .frame(minWidth: 0, alignment: .leading).environment(\.layoutDirection, .leftToRight).help(sha)
                        if !sha.isEmpty { CopyButton("Copy SHA-256", text: sha) }
                    }
                    if let dryRun = script.dryRunOutput {
                        Text("Dry-Run Output:").font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                        monospacedLogBox(dryRun, maxHeight: min(logBoxHeight * 0.85, 280))
                    } else {
                        CaptionNote("Script has NOT been executed yet (bash -n is parse-only). Review preview & SHA-256 before running.")
                    }
                    DisclosureGroup("Inspect Script Preview (first 40 lines)", isExpanded: $showScriptPreview) {
                        monospacedLogBox(
                            script.previewLines,
                            font: .system(.caption2, design: .monospaced),
                            maxHeight: min(logBoxHeight, 320)
                        )
                    }.font(.caption)
                    TMFlowLayout(spacing: 8) {
                        let dryLabel = store.isRunningDryRun ? "Running Dry-Run…" : "Run --dry-run Preview…"
                        let runLabel = store.isExecutingScript
                            ? "Running Verified Script…"
                            : "Approve & Run Verified \(script.kind.stagedFilename)"
                        let runDisabled = !allowed || !script.canExecuteVerified || store.isRunningDryRun || store.isExecutingScript
                        Button(dryLabel) { confirmDryRunScript = true }
                            .controlSize(.small).disabled(runDisabled)
                        Button(runLabel) { confirmExecuteScript = true }
                            .buttonStyle(.borderedProminent).controlSize(.small).disabled(runDisabled)
                    }
                }.padding(12).background(.quaternary.opacity(0.35), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
            }
        }
    }

    private func monospacedLogBox(_ text: String, font: Font = .system(.caption, design: .monospaced), maxHeight: CGFloat) -> some View {
        ScrollView([.vertical, .horizontal]) {
            Text(verbatim: text).font(font).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
        }
        .scrollIndicators(.visible).environment(\.layoutDirection, .leftToRight)
        .frame(maxHeight: maxHeight).padding(8)
        .background(.background, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
    }
}
