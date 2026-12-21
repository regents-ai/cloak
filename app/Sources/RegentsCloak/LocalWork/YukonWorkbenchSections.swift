import AppKit
import CloakChat
import CloakDoor
import SwiftUI

/// Native virtualized scroll container for nested DisclosureGroup lists (bounded above `threshold`).
struct YukonBoundedList<Content: View>: View {
    let count: Int
    let threshold: Int
    let height: CGFloat
    let spacing: CGFloat
    @ViewBuilder let content: () -> Content
    var body: some View {
        if count > threshold {
            ScrollView {
                LazyVStack(alignment: .leading, spacing: spacing, content: content).frame(maxWidth: .infinity, alignment: .leading)
            }.frame(height: height)
        } else {
            VStack(alignment: .leading, spacing: spacing, content: content)
        }
    }
}

/// Compact inline filter bar for native virtualized Yukon lists (mirrors `PoidhInlineFilterBar`).
struct YukonInlineFilterBar: View {
    let prompt: String
    @Binding var query: String
    let shownCount: Int
    let totalCount: Int
    var alwaysVisible = false
    var ltr = false
    @Environment(\.layoutDirection) private var dir
    var body: some View {
        let active = !query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        if alwaysVisible || totalCount > 5 || active {
            AdaptiveSplitRow(spacing: 8, minSpacer: nil) {
                TextField(prompt, text: clamped($query, 256)).textFieldStyle(.roundedBorder).controlSize(.small)
                    .environment(\.layoutDirection, ltr ? .leftToRight : dir)
            } trailing: {
                if active {
                    HStack(spacing: 6) {
                        Text("\(shownCount.formatted()) of \(totalCount.formatted())")
                            .font(.caption.monospacedDigit()).foregroundStyle(.secondary)
                        Button("Clear") { query = "" }.controlSize(.small).fixedSize()
                    }
                }
            }
        }
    }
}

/// Editable-scope byte budget gauge, delta summary, and offline Privacy Shield leak pre-flight.
struct YukonScopePreflightCard: View {
    let current: YukonCandidate
    let previous: YukonCandidate?
    let maxBytes: UInt64?
    @State private var findingQuery = ""

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            CalmStatusLabel(
                current.isManifestVerified ? "Pinned manifest verified" : "Unpinned local pre-flight · revision unverified",
                current.isManifestVerified ? .ready : .attention
            )
            if let limit = maxBytes, limit > 0 {
                let ratio = min(Double(current.totalBytes) / Double(limit), 1.0)
                let over = UInt64(current.totalBytes) > limit
                AdaptiveSplitRow { Text("Upload byte budget").font(.caption.weight(.medium)) } trailing: {
                    Text(verbatim: "\(current.totalBytes.formatted()) / \(limit.formatted()) bytes")
                        .font(.caption.monospacedDigit()).foregroundStyle(over ? .red : .secondary)
                }
                ProgressView(value: ratio).tint(over ? .red : (ratio > 0.8 ? .orange : .accentColor))
                    .accessibilityLabel("Upload byte budget").accessibilityValue("\(Int(ratio * 100)) percent used")
            }
            if let previous {
                let d = YukonCandidate.diffSummary(current: current, previous: previous)
                let sign = d.byteDelta >= 0 ? "+" : ""
                let msg = "Delta · +\(d.added.formatted()) added · ~\(d.changed.formatted()) changed · "
                    + "-\(d.removed.formatted()) removed · \(sign)\(d.byteDelta.formatted()) B"
                Text(verbatim: msg).font(.caption.monospacedDigit()).foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if let findings = current.preflightFindings {
                if findings.isEmpty {
                    Label("Privacy Shield pre-flight: 0 secrets detected in editable text files.", systemImage: "checkmark.shield")
                        .font(.caption).foregroundStyle(.green).fixedSize(horizontal: false, vertical: true)
                } else {
                    let fq = findingQuery.trimmingCharacters(in: .whitespacesAndNewlines)
                    let shown = findings.filter {
                        fq.isEmpty || $0.path.localizedCaseInsensitiveContains(fq) || $0.kind.localizedCaseInsensitiveContains(fq)
                    }
                    let secretWord = findings.count == 1 ? "potential secret" : "potential secrets"
                    DisclosureGroup {
                        YukonInlineFilterBar(
                            prompt: "Filter findings by path or rule", query: $findingQuery,
                            shownCount: shown.count, totalCount: findings.count
                        )
                        if shown.isEmpty {
                            Text("No findings match this filter.").font(.caption).foregroundStyle(.secondary)
                        } else {
                            YukonBoundedList(count: shown.count, threshold: 6, height: 220, spacing: 4) {
                                ForEach(Array(shown.enumerated()), id: \.offset) { _, hit in
                                    Text(verbatim: "\(hit.path):\(hit.line) · \(hit.kind)")
                                        .font(.caption.monospaced()).foregroundStyle(.orange)
                                        .fixedSize(horizontal: false, vertical: true).environment(\.layoutDirection, .leftToRight)
                                }
                            }
                        }
                    } label: {
                        Label {
                            Text(verbatim: "Privacy Shield flagged \(findings.count.formatted()) \(secretWord) before submission")
                                .font(.caption.weight(.medium)).monospacedDigit().fixedSize(horizontal: false, vertical: true)
                        } icon: { Image(systemName: "exclamationmark.shield") }.foregroundStyle(.orange)
                    }
                }
            } else {
                Text("Privacy Shield pre-flight not recorded for this inventory. Re-inspect to scan.")
                    .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
        }
    }
}

/// First-class Hypothesis & Dead-End Ledger with inline 5-trial entry and scrubbed Discussion export.
struct YukonExperimentLedgerSection: View {
    @Bindable var store: YukonStore
    let track: YukonTrack
    let attribution: YukonObservedAttribution
    let settings: AppSettings
    let chatAvailable: Bool
    let openDraft: (String) -> Void
    private enum LedgerFilter: String, CaseIterable {
        case all = "All", active = "Active", deadEnd = "Dead ends", wins = "Wins"
    }

    @State private var lens: YukonLens = .profiler
    @State private var filter: LedgerFilter = .all
    @State private var hypothesis = ""
    @State private var targetFile = ""
    @State private var baselineText = ""
    @State private var trialInputs: [UUID: String] = [:]
    @State private var searchQuery = ""

    private var filteredList: [YukonExperiment] {
        let q = searchQuery.trimmingCharacters(in: .whitespacesAndNewlines)
        return store.trackState.experiments.filter { exp in
            let statusOk: Bool = switch filter {
            case .all: true
            case .active: exp.status == .planned || exp.status == .running
            case .deadEnd: exp.status == .deadEnd
            case .wins: exp.status == .win || exp.status == .promoted
            }
            guard statusOk else { return false }
            if q.isEmpty { return true }
            return exp.hypothesis.localizedCaseInsensitiveContains(q)
                || exp.targetFile.localizedCaseInsensitiveContains(q)
                || exp.notes.localizedCaseInsensitiveContains(q)
                || (exp.recordedBy?.localizedCaseInsensitiveContains(q) == true)
        }
    }

    var body: some View {
        let unit = track.labinius ? " ms" : ""
        Section("Research ledger & local trials") {
            YukonTrialStripView(trialsMs: store.bestLocalExperiment?.trialsMs ?? [], officialBest: track.bestScoreValue,
                                higherWins: track.higherIsBetter == true, unitSuffix: unit)
            AdaptiveSplitRow {
                AdaptiveSegmentedPicker(title: "Show", selection: $filter) { ForEach(LedgerFilter.allCases, id: \.self) { Text($0.rawValue).tag($0) } }
            } trailing: {
                Button("Copy Track Brief") {
                    Task { @MainActor in
                        await copyOrDraftYukonExport(
                            store: store, kind: .trackBrief, track: track, attribution: attribution, settings: settings
                        )
                    }
                }.controlSize(.small).fixedSize()
            }
            Picker("Lens", selection: $lens) { ForEach(YukonLens.allCases) { Text($0.title).tag($0) } }
            VStack(alignment: .trailing, spacing: 2) {
                TextField("Hypothesis", text: clamped($hypothesis, 240), prompt: Text("One falsifiable mechanism or optimization"))
                    .textFieldStyle(.roundedBorder)
                Text(verbatim: "\(hypothesis.count.formatted()) / 240").font(.caption2.monospacedDigit()).foregroundStyle(.secondary)
            }
            AdaptiveSplitRow(minSpacer: nil) {
                VStack(alignment: .trailing, spacing: 2) {
                    TextField("Target path", text: clamped($targetFile, 160), prompt: Text(verbatim: track.editablePaths?.first ?? "solution/"))
                        .textFieldStyle(.roundedBorder).environment(\.layoutDirection, .leftToRight)
                    if !targetFile.isEmpty { Text(verbatim: "\(targetFile.count.formatted()) / 160").font(.caption2.monospacedDigit()).foregroundStyle(.secondary) }
                }
            } trailing: {
                HStack(spacing: 8) {
                    TextField("Baseline (ms)", text: clamped($baselineText, 32), prompt: Text("Optional"))
                        .textFieldStyle(.roundedBorder).frame(minWidth: 80, maxWidth: 130)
                    Button("Add") {
                        store.addExperiment(lens: lens, hypothesis: hypothesis, targetFile: targetFile, baselineMs: Double(baselineText))
                        hypothesis = ""
                        targetFile = ""
                        baselineText = ""
                    }.disabled(hypothesis.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty).fixedSize()
                }
            }
            let list = filteredList
            YukonInlineFilterBar(prompt: "Filter experiments by hypothesis, path, or note", query: $searchQuery,
                                 shownCount: list.count, totalCount: store.trackState.experiments.count)
            if list.isEmpty {
                Text(store.trackState.experiments.isEmpty
                    ? "Log hypotheses, local 5-trial timings, and dead ends here so parallel runs don’t repeat failed ideas."
                    : "No experiments match this filter.")
                    .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            } else {
                ForEach(list) { exp in
                    YukonExperimentRow(
                        exp: exp, unitSuffix: unit,
                        trialText: Binding(get: { trialInputs[exp.id] ?? "" }, set: { trialInputs[exp.id] = String($0.prefix(32)) }),
                        notesBinding: Binding(get: { exp.notes }, set: { store.updateExperimentNotes(String($0.prefix(600)), for: exp.id) }),
                        chatAvailable: chatAvailable,
                        onRecordTrial: {
                            if let val = Double($0), val.isFinite, val > 0 {
                                store.recordTrial(val, for: exp.id)
                                trialInputs[exp.id] = ""
                            }
                        },
                        onStatus: { store.updateExperimentStatus($0, for: exp.id, attribution: attribution) },
                        onExport: { toChat in
                            Task { @MainActor in
                                await copyOrDraftYukonExport(
                                    store: store, kind: .discussionDraft, track: track, experiment: exp,
                                    attribution: attribution, settings: settings, openDraft: toChat ? openDraft : nil
                                )
                            }
                        },
                        onDelete: { store.deleteExperiment(exp.id) }
                    )
                }
            }
        }
    }
}

private struct YukonExperimentRow: View {
    let exp: YukonExperiment
    let unitSuffix: String
    @Binding var trialText: String
    @Binding var notesBinding: String
    let chatAvailable: Bool
    let onRecordTrial: (String) -> Void
    let onStatus: (YukonExperiment.Status) -> Void
    let onExport: (Bool) -> Void
    let onDelete: () -> Void
    @State private var isHovered = false

    private var statusTone: Tone {
        switch exp.status {
        case .promoted, .win: .ready
        case .running: .working
        case .deadEnd: .attention
        case .planned: .off
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            AdaptiveSplitRow {
                TMFlowLayout(spacing: 6) {
                    CalmStatusLabel(exp.status.rawValue, statusTone)
                    Text("·").font(.caption).foregroundStyle(.tertiary).accessibilityHidden(true)
                    Text(verbatim: exp.lens.title).font(.caption.weight(.medium)).foregroundStyle(.secondary)
                }
            } trailing: {
                Menu("Status") {
                    ForEach(YukonExperiment.Status.allCases, id: \.self) { st in Button(st.rawValue) { onStatus(st) } }
                    Divider()
                    Button("Delete", role: .destructive, action: onDelete)
                }.menuStyle(.borderlessButton).fixedSize()
            }
            Text(verbatim: exp.hypothesis).fixedSize(horizontal: false, vertical: true)
            if !exp.targetFile.isEmpty {
                Text(verbatim: exp.targetFile).font(.caption.monospaced()).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true).environment(\.layoutDirection, .leftToRight)
            }
            if let med = exp.medianMs {
                let n = exp.validTrialsMs.count
                Text(verbatim: "Local p50 · \(med.formatted(.number.precision(.fractionLength(2))))\(unitSuffix) (\(n == 1 ? "1 trial" : "\(n.formatted()) trials") · unverified)")
                    .font(.caption.monospacedDigit()).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
            }
            if let by = exp.recordedBy, !by.isEmpty {
                Text(verbatim: "Recorded by \(by)").font(.caption2).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
            if let model = exp.observedModel {
                Text(verbatim: "Observed · \(model) · \(exp.observedRoute ?? "Incognito") · \(ArcUSDC(microUnits: exp.observedSpendMicroUSD).formattedUSD)")
                    .font(.caption.monospacedDigit()).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
            VStack(alignment: .trailing, spacing: 2) {
                TextField("Notes", text: $notesBinding, prompt: Text("Dead-end takeaway or profiler note (scrubbed on export)")).textFieldStyle(.roundedBorder).font(.caption)
                if !notesBinding.isEmpty { Text(verbatim: "\(notesBinding.count.formatted()) / 600").font(.caption2.monospacedDigit()).foregroundStyle(.secondary) }
            }
            AdaptiveSplitRow(trailingWrap: .flow) {
                HStack(spacing: 8) {
                    TextField("Trial (ms)", text: $trialText).textFieldStyle(.roundedBorder).frame(minWidth: 76, maxWidth: 110)
                    Button("+ Trial") { onRecordTrial(trialText) }.controlSize(.small).fixedSize().disabled(Double(trialText).map { !$0.isFinite || $0 <= 0 } ?? true)
                }
            } trailing: {
                Button("Copy Discussion") { onExport(false) }.controlSize(.small).fixedSize()
                Button("Draft in Chat") { onExport(true) }.controlSize(.small).fixedSize().disabled(!chatAvailable)
            }
        }
        .padding(10)
        .background(Color.primary.opacity(isHovered ? 0.05 : 0.025), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(Color.primary.opacity(isHovered ? 0.16 : 0.07), lineWidth: 1))
        .onHover { isHovered = $0 }
    }
}

/// Single source of truth for Yukon's live Cloak Incognito + funding readiness across Action Graph & Stack cards.
struct YukonIncognitoReadiness {
    private static let stealthRoutes: Set<Door.MacRoute> = [
        .phala, .near, .blackthorn, .orbioIncognito, .chutes, .openGradientPrivate, .openGradientVerified,
        .venice, .surplus, .zkapi,
    ]
    let singleApp: AgentApp?
    let route: Door.MacRoute?
    let stealthReady: Bool
    let privateFundsReady: Bool
    let gatewayOpen: Bool
    let dailyCap: ArcUSDC?

    @MainActor init(door: Door, settings: AppSettings, agentName: String) {
        let apps = door.apps.filter { $0.name.caseInsensitiveCompare(agentName) == .orderedSame }
        singleApp = apps.count == 1 ? apps.first : nil
        route = singleApp.map { door.effectiveRoute(for: $0) }
        stealthReady = route.map { Self.stealthRoutes.contains($0) || $0 == .local } ?? false
        privateFundsReady = ShieldedWallet.ifInitialized != nil || ZcashWallet.ifInitialized != nil
        gatewayOpen = door.state == .open && !door.isPaused && !settings.doorPaused
        dailyCap = settings.spendGuardEnabled ? ArcUSDC.parseUSD(settings.spendDailyLimitUSD) : nil
    }
}

/// Cross-Cloak fabric: Observed Incognito attribution, guardrails, Local AI / Private Cloud / Private Money / Regents cards, and Copy-Only Agent Command.
struct YukonCrossCloakStackSection: View {
    @Bindable var store: YukonStore
    @Bindable var settings: AppSettings
    let track: YukonTrack?
    let agentName: String
    let attribution: YukonObservedAttribution
    let door: Door

    private func planBinding<T>(_ keyPath: WritableKeyPath<YukonCampaignPlan, T>) -> Binding<T> {
        Binding(get: { store.cache.campaign[keyPath: keyPath] }, set: { val in store.updateCampaign { $0[keyPath: keyPath] = val } })
    }

    var body: some View {
        let campaign = store.cache.campaign
        let ready = YukonIncognitoReadiness(door: door, settings: settings, agentName: agentName)
        let singleApp = ready.singleApp, route = ready.route, stealthReady = ready.stealthReady
        let privateFundsReady = ready.privateFundsReady, gatewayOpen = ready.gatewayOpen, dailyCap = ready.dailyCap

        Section("Cloak Incognito & observed attribution") {
            LabeledContent("Preferred agent", value: agentName)
            if attribution.hasTraffic {
                let usd = ArcUSDC(microUnits: attribution.chargedMicroUSD).formattedUSD
                yukonKV("Observed model (this session)", attribution.modelSummary)
                yukonKV("Observed route", attribution.routeSummary)
                LabeledContent("Session traffic", value: "\(attribution.requestCount.formatted()) req · \((attribution.promptTokens + attribution.completionTokens).formatted()) tok · \(usd)").monospacedDigit()
                if attribution.teeVerifiedCount > 0 || attribution.secretsBlockedCount > 0 {
                    let sec = attribution.secretsBlockedCount
                    LabeledContent("Protections", value: "\(attribution.teeVerifiedCount.formatted()) TEE/OHTTP · \(sec == 1 ? "1 secret blocked" : "\(sec.formatted()) secrets blocked")").monospacedDigit()
                }
            } else {
                LabeledContent("Actual solver model", value: "Unknown")
                Text(verbatim: "No matching Cloak Incognito traffic observed for \(agentName) in this session. Route your coding agent through 127.0.0.1:\(settings.doorPort) for live attribution.")
                    .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
            if let app = singleApp, let route {
                LabeledContent("Matching app", value: app.policy.isPaused ? "Paused" : "Registered · \(route.providerName)")
                yukonKV("Model override", app.policy.modelOverride ?? (settings.doorModel.isEmpty ? "None" : settings.doorModel))
            } else {
                Text("No unique matching app. Review the connection and model in Connected Apps.").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
            LabeledContent("Gateway", value: gatewayOpen ? "Open" : "Unavailable")
            if let cap = dailyCap {
                LabeledContent("Shared daily cap", value: "\(cap.formattedUSD) · no per-run allowance granted").monospacedDigit()
            } else {
                Text("Set a daily spend cap in Connected Apps.").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
            if door.spendSnapshot.corruption != nil { Text("Spend history needs attention in Connected Apps.").foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true) }
        }

        Section("Cross-Cloak research stack") {
            LazyVGrid(columns: [GridItem(.adaptive(minimum: 220), spacing: 10)], spacing: 10) {
                YukonStackCard(
                    symbol: "cpu", title: "Local AI hybrid loop", status: campaign.localHybridTriage ? "Triage on" : "Off",
                    tone: campaign.localHybridTriage ? .ready : .off,
                    detail: "Route edit/compile/log cycles to local MLX or llama-server before escalating breakthroughs.",
                    actionTitle: "Local Models", toggleTitle: "Local triage first",
                    isOn: planBinding(\.localHybridTriage), onOpen: { AppDelegate.current?.openLocalModels() }
                )
                YukonStackCard(
                    symbol: "lock.shield", title: "Private Cloud Stealth R&D", status: stealthReady ? "TEE / ZDR ready" : "Review route",
                    tone: stealthReady ? .ready : .attention,
                    detail: "Keep pre-submission algorithms on TEE-attested (Phala, NEAR, Orbio, Chutes) or OHTTP/ZDR providers.",
                    actionTitle: "Cloud AI", toggleTitle: "Stealth cloud only",
                    isOn: planBinding(\.stealthPrivateCloudOnly), onOpen: { AppDelegate.current?.showCloudAndFunds() }
                )
                YukonStackCard(
                    symbol: "dollarsign.circle", title: "Private Money budget", status: privateFundsReady ? "Wallet initialized" : "Not opened",
                    tone: privateFundsReady ? .working : .off,
                    detail: "Plan a hard-capped campaign via \(campaign.fundingRail.rawValue). Cloak never spends funds automatically.",
                    actionTitle: "Private Funds", toggleTitle: nil, isOn: nil, onOpen: { AppDelegate.current?.showShieldedWallet() }
                )
                YukonStackCard(
                    symbol: "point.3.connected.trianglepath.dotted", title: "Regents Research Hub", status: "Local only",
                    tone: .off,
                    detail: "Sync Keyfleet saves a preference only. Fleet sharing is unavailable. Copied commands omit your fleet ID.",
                    actionTitle: "Open Regents", toggleTitle: "Sync Keyfleet",
                    isOn: planBinding(\.syncKeyfleet), onOpen: { AppDelegate.current?.showMain(sphere: .regents) }
                )
            }
            AdaptiveSplitRow(minSpacer: nil) {
                TextField("Campaign cap (USD)", text: clamped(planBinding(\.budgetCapUSD), 32))
                    .textFieldStyle(.roundedBorder).frame(minWidth: 100, maxWidth: 160)
            } trailing: {
                Picker("Funding rail", selection: planBinding(\.fundingRail)) {
                    ForEach(YukonCampaignPlan.FundingRail.allCases, id: \.self) { Text($0.rawValue).tag($0) }
                }.fixedSize()
            }
            if let track {
                Text(verbatim: YukonStore.commandWarning).font(.callout)
                TMFlowLayout(spacing: 8) {
                    Button("Copy command for review") {
                        let cmd = store.buildGuardedAgentCommand(config: settings.yukonRunnerConfig, track: track, doorPort: settings.doorPort)
                        NSPasteboard.general.clearContents()
                        store.notice = NSPasteboard.general.setString(cmd, forType: .string)
                            ? "Command copied for review. Nothing was run."
                            : "Couldn’t copy the command."
                    }
                    Button("Open Connected Apps") { AppDelegate.current?.showAgents() }
                }
            }
        }
    }
}

private struct YukonStackCard: View {
    let symbol, title, status: String
    let tone: Tone
    let detail, actionTitle: String
    let toggleTitle: String?
    let isOn: Binding<Bool>?
    let onOpen: () -> Void
    @State private var isHovered = false

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            AdaptiveSplitRow(spacing: 6) {
                HStack(spacing: 6) {
                    Image(systemName: symbol).foregroundStyle(Color.accentColor).accessibilityHidden(true)
                    Text(verbatim: title).font(.subheadline.weight(.semibold)).lineLimit(1).help(title)
                }
            } trailing: { CalmStatusLabel(status, tone) }
            Text(verbatim: detail).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            AdaptiveSplitRow(spacing: 6) {
                if let toggleTitle, let isOn { Toggle(toggleTitle, isOn: isOn).toggleStyle(.checkbox).font(.caption) }
            } trailing: { Button(actionTitle, action: onOpen).controlSize(.small).fixedSize() }
        }
        .padding(10).frame(maxWidth: .infinity, alignment: .leading)
        .background(Color.primary.opacity(isHovered ? 0.055 : 0.025), in: RoundedRectangle(cornerRadius: 9, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 9, style: .continuous).strokeBorder(Color.primary.opacity(isHovered ? 0.18 : 0.08), lineWidth: 1))
        .onHover { isHovered = $0 }
    }
}

/// 3-step Receipt Provenance Timeline + Claimed vs Official comparison + Scrubbed Note copy.
struct YukonReceiptProvenanceView: View {
    let receipt: YukonReceipt
    let onCopyNote: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            TMFlowLayout(spacing: 6) {
                stepChip("Submitted", value: receipt.submittedRev.map { String($0.prefix(8)) }, ok: receipt.submittedRev != nil)
                Image(systemName: "arrow.forward").font(.caption2).foregroundStyle(.secondary).accessibilityHidden(true)
                stepChip("Evaluated", value: receipt.evaluatedRev.map { String($0.prefix(8)) }, ok: receipt.evaluatedRev != nil)
                Image(systemName: "arrow.forward").font(.caption2).foregroundStyle(.secondary).accessibilityHidden(true)
                stepChip(receipt.decision, value: receipt.promotedRev.map { String($0.prefix(8)) } ?? receipt.promotionStatus, ok: receipt.isAccepted == true)
            }
            if let claimed = receipt.claimedScoreText {
                Text(verbatim: "Claimed \(claimed) vs Official \(receipt.score ?? "Unavailable")")
                    .font(.caption.monospacedDigit()).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
            Button("Copy scrubbed submission note", action: onCopyNote).controlSize(.small)
        }.padding(.vertical, 2)
    }

    private func stepChip(_ label: String, value: String?, ok: Bool) -> some View {
        let text = value.map { "\(label) · \($0)" } ?? label
        return CalmStatusLabel(text, ok ? .ready : .off, symbol: ok ? "checkmark.circle.fill" : "circle")
            .environment(\.layoutDirection, .leftToRight)
    }
}

/// Frozen candidates, agent-proposed submissions, local `ApprovalBindingV3` review, and reconciliation.
struct YukonProposalsSection: View {
    let store: YukonStore
    let track: YukonTrack
    let now: Date
    let defaultHarness: String
    let observedModel: String?
    let privateTerms: [String]
    @State private var modelDrafts: [UUID: String] = [:]
    @State private var harnessDrafts: [UUID: String] = [:]
    @State private var noteDrafts: [UUID: String] = [:]
    @State private var remoteIdDrafts: [UUID: String] = [:]
    @State private var resolutionNoteDrafts: [UUID: String] = [:]
    @State private var traceVersion = ""
    @State private var traceJson = ""
    @State private var traceVerdict: YukonTracePolicyVerdict?
    @State private var checkingTrace = false
    @State private var ownerConfirmedIDs: Set<UUID> = []
    @State private var dryRunDrafts: [UUID: String] = [:]
    @State private var verifiedDryRunIDs: Set<UUID> = []
    @State private var submitOutputDrafts: [UUID: String] = [:]
    @State private var opQuery = ""

    private func draftBinding(_ map: Binding<[UUID: String]>, id: UUID, max: Int) -> Binding<String> {
        Binding(get: { map.wrappedValue[id] ?? "" }, set: { map.wrappedValue[id] = String($0.prefix(max)) })
    }

    private func clearDrafts(_ id: UUID) {
        modelDrafts.removeValue(forKey: id)
        harnessDrafts.removeValue(forKey: id)
        noteDrafts.removeValue(forKey: id)
        remoteIdDrafts.removeValue(forKey: id)
        resolutionNoteDrafts.removeValue(forKey: id)
        ownerConfirmedIDs.remove(id)
        verifiedDryRunIDs.remove(id)
        dryRunDrafts.removeValue(forKey: id)
        submitOutputDrafts.removeValue(forKey: id)
    }

    private func opMono(_ text: String) -> some View {
        Text(verbatim: text)
            .font(.caption2.monospaced()).foregroundStyle(.secondary).textSelection(.enabled)
            .fixedSize(horizontal: false, vertical: true).environment(\.layoutDirection, .leftToRight)
    }

    private func opField(_ title: String, _ map: Binding<[UUID: String]>, id: UUID, max: Int) -> some View {
        TextField(title, text: draftBinding(map, id: id, max: max)).textFieldStyle(.roundedBorder).font(.caption)
    }

    private func withdrawBtn(_ id: UUID, busy: Bool) -> some View {
        Button("Withdraw", role: .destructive) {
            clearDrafts(id)
            Task { @MainActor in
                await store.withdrawProposal(opId: id)
            }
        }.controlSize(.small).disabled(busy)
    }

    private func reconcileBtn(_ id: UUID, busy: Bool) -> some View {
        Button("Reconcile with history") {
            Task { @MainActor in await store.reconcileSubmission(opId: id) }
        }.controlSize(.small).disabled(busy)
    }

    private func resolveBtn(_ title: String, opId: UUID, remote: UUID?, role: ButtonRole? = nil, disabled: Bool) -> some View {
        Button(title, role: role) {
            let note = resolutionNoteDrafts[opId] ?? ""
            Task { @MainActor in
                let ok = await store.resolveNeedsAttention(opId: opId, remoteSubmissionId: remote, resolutionNote: note)
                if ok != nil { clearDrafts(opId) }
            }
        }.controlSize(.small).disabled(disabled)
    }

    private func copyCommand(_ command: String, locked: Bool = false) {
        NSPasteboard.general.clearContents()
        if NSPasteboard.general.setString(command, forType: .string) {
            store.notice = locked
                ? "Dispatch locked. Run the copied command once in your terminal, then record the submission ID."
                : "Command copied. Run it in your terminal and paste the output here."
        } else {
            store.notice = locked ? "Dispatch locked, but copying failed. Check history before resolving." : "Couldn’t copy the command."
        }
    }

    private var traceCheck: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text("Turn off trace capture manually. Run the copied command in your terminal and paste the output below.")
            TMFlowLayout(spacing: 8) {
                Text("Trace policy pre-flight").font(.subheadline.bold())
                Button("Copy CLI Policy Check") { copyCommand(YukonSubmissionOpDTO.tracePolicyCommand) }
                Text(traceVerdict?.verifiedOff == true ? "Trace capture verified OFF" : "Trace capture ON / unverified")
            }
            HStack {
                TextField("CLI version", text: $traceVersion).frame(maxWidth: 130)
                TextField("Trace policy JSON", text: $traceJson, axis: .vertical).lineLimit(1...3)
                Button("Verify trace policy") {
                    traceVerdict = nil
                    checkingTrace = true
                    Task { @MainActor in
                        traceVerdict = await store.verifyTracePolicy(cliVersion: traceVersion, policyJson: traceJson)
                        checkingTrace = false
                    }
                }.disabled(traceVersion.isEmpty || traceJson.isEmpty)
            }.textFieldStyle(.roundedBorder).disabled(checkingTrace || !store.busyOpIDs.isEmpty)
        }.controlSize(.small).font(.caption)
            .onChange(of: traceVersion) { traceVerdict = nil }
            .onChange(of: traceJson) { traceVerdict = nil }
    }

    private func approvalReview(_ op: YukonSubmissionOpDTO, busy: Bool) -> some View {
        let id = op.opId
        let confirmed = Binding(get: { ownerConfirmedIDs.contains(id) }, set: { checked in
            if checked { ownerConfirmedIDs.insert(id) } else { ownerConfirmedIDs.remove(id) }
        })
        return VStack(alignment: .leading, spacing: 6) {
            if !op.publicNote.isEmpty { opMono("Public note · \(op.publicNote)") }
            if let names = op.coauthors, !names.isEmpty { opMono("Coauthors · \(names.joined(separator: ", "))") }
            if let items = op.disclosures, !items.isEmpty { opMono("Disclosures · \(items.joined(separator: " · "))") }
            if let ids = op.reusedSubmissionIds, !ids.isEmpty { opMono("Reused submissions · \(ids.joined(separator: ", "))") }
            Toggle("I reviewed the frozen candidate SHA-256, attribution, and public disclosures.", isOn: confirmed)
                .toggleStyle(.checkbox).disabled(busy)
            TMFlowLayout(spacing: 8) {
                Button("Approve frozen plan") {
                    ownerConfirmedIDs.remove(id)
                    Task { @MainActor in _ = await store.approveSubmission(opId: id) }
                }.disabled(busy || !confirmed.wrappedValue || !store.submissionAllowed)
                withdrawBtn(id, busy: busy)
            }
        }.controlSize(.small)
    }

    private func dispatchReview(_ op: YukonSubmissionOpDTO, busy: Bool) -> some View {
        let id = op.opId
        let manifest = draftBinding($dryRunDrafts, id: id, max: .max)
        return VStack(alignment: .leading, spacing: 6) {
            TextField("Dry-run manifest JSON", text: manifest, axis: .vertical).lineLimit(1...3)
                .textFieldStyle(.roundedBorder).onChange(of: manifest.wrappedValue) { verifiedDryRunIDs.remove(id) }
            TMFlowLayout(spacing: 8) {
                Button("Copy dry-run command") { copyCommand(op.submitCommand(dryRun: true)) }
                Button("Verify dry-run") {
                    verifiedDryRunIDs.remove(id)
                    Task { @MainActor in
                        let json = manifest.wrappedValue
                        if await store.verifyDryRunManifest(opId: id, dryRunJson: json), json == manifest.wrappedValue {
                            verifiedDryRunIDs.insert(id)
                        }
                    }
                }.disabled(manifest.wrappedValue.isEmpty)
                if verifiedDryRunIDs.contains(id) { Text("Dry-run verified").font(.caption) }
                Button("Lock single-dispatch & copy submit") {
                    Task { @MainActor in
                        guard await store.beginSingleDispatch(
                            opId: id, candidateSha256: op.candidateSha256,
                            cliVersion: traceVersion, policyJson: traceJson, dryRunJson: manifest.wrappedValue
                        ) != nil else { return }
                        clearDrafts(id)
                        copyCommand(op.submitCommand(dryRun: false), locked: true)
                    }
                }.disabled(!store.submissionAllowed || traceVerdict?.verifiedOff != true || !verifiedDryRunIDs.contains(id))
            }
        }.controlSize(.small).disabled(busy)
    }

    private func outcomeReview(_ id: UUID, busy: Bool) -> some View {
        let output = draftBinding($submitOutputDrafts, id: id, max: .max)
        func record(_ raw: String?, _ reason: String?) {
            Task { @MainActor in
                if await store.recordDispatchOutcome(opId: id, rawSubmitOutput: raw, ambiguousReason: reason) != nil { clearDrafts(id) }
            }
        }
        return VStack(alignment: .leading, spacing: 6) {
            TextField("Paste yukon submit stdout or submission UUID", text: output, axis: .vertical)
                .lineLimit(1...3).textFieldStyle(.roundedBorder)
            TMFlowLayout(spacing: 8) {
                Button("Record submission ID") { record(output.wrappedValue, nil) }
                    .disabled(output.wrappedValue.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                Button("Mark interrupted (check history)") {
                    record(nil, "Owner marked dispatch interrupted; checking public history without retrying.")
                }
                reconcileBtn(id, busy: busy)
            }
        }.controlSize(.small).disabled(busy)
    }

    var body: some View {
        proposals.onChange(of: track.id) {
            ownerConfirmedIDs.removeAll()
            verifiedDryRunIDs.removeAll()
            dryRunDrafts.removeAll()
            submitOutputDrafts.removeAll()
            traceVersion = ""
            traceJson = ""
            traceVerdict = nil
        }
    }

    @ViewBuilder private var proposals: some View {
        let ops = store.stagedOps.filter { $0.trackId == track.id && $0.phase != "withdrawn" }
        let oq = opQuery.trimmingCharacters(in: .whitespacesAndNewlines)
        let shownOps = ops.filter { op in
            oq.isEmpty || op.scopeLabel.localizedCaseInsensitiveContains(oq) || op.phaseLabel.localizedCaseInsensitiveContains(oq)
                || op.candidateSha256.localizedCaseInsensitiveContains(oq) || (op.model?.localizedCaseInsensitiveContains(oq) == true)
                || (op.harness?.localizedCaseInsensitiveContains(oq) == true) || op.proposedBy.localizedCaseInsensitiveContains(oq)
        }
        if !ops.isEmpty {
            Section("Staged candidates & frozen review") {
                traceCheck
                YukonInlineFilterBar(
                    prompt: "Filter candidates by scope, phase, model, or digest",
                    query: $opQuery, shownCount: shownOps.count, totalCount: ops.count
                )
                if shownOps.isEmpty { Text("No candidates match this filter.").font(.callout).foregroundStyle(.secondary) }
                ForEach(shownOps) { op in
                    let busy = store.busyOpIDs.contains(op.opId)
                    let expired = op.isApprovalExpired(at: now)
                    let fileCountText = op.files.count == 1 ? "1 file" : "\(op.files.count.formatted()) files"
                    let sizeText = ByteCountFormatter.string(fromByteCount: Int64(op.totalBytes), countStyle: .file)
                    let statusTone: Tone = expired || op.phase == "needsAttention" ? .attention
                        : (op.phase == "approved" || op.phase == "promoted" ? .ready : .off)
                    VStack(alignment: .leading, spacing: 6) {
                        AdaptiveSplitRow(spacing: 6) {
                            Text(verbatim: "\(op.scopeLabel) · \(fileCountText) · \(sizeText)")
                                .font(.subheadline.weight(.semibold)).fixedSize(horizontal: false, vertical: true)
                        } trailing: { CalmStatusLabel(expired ? "Approval expired" : op.phaseLabel, statusTone, truncatable: false) }
                        opMono("Digest · \(op.candidateSha256)")
                        if let m = op.model, let h = op.harness {
                            Text(verbatim: "Attribution · \(m) via \(h) · Proposed by \(op.proposedBy)")
                                .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        }
                        if let note = op.statusNote {
                            Text(verbatim: note).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        }
                        if op.phase == "staged" {
                            opField("Model (explicit, never guessed)", $modelDrafts, id: op.opId, max: 128)
                            opField("Harness", $harnessDrafts, id: op.opId, max: 128)
                            opField("Public note (Privacy Shield checked)", $noteDrafts, id: op.opId, max: 600)
                            TMFlowLayout(spacing: 8) {
                                Button("Prepare for review") {
                                    let rawM = modelDrafts[op.opId] ?? ""
                                    let rawH = harnessDrafts[op.opId] ?? ""
                                    let rawN = noteDrafts[op.opId] ?? ""
                                    let m = rawM.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? (observedModel ?? "") : rawM
                                    let h = rawH.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? defaultHarness : rawH
                                    Task { @MainActor in
                                        let ok = await store.proposeSubmission(
                                            opId: op.opId, model: m, harness: h, publicNote: rawN, privateTerms: privateTerms
                                        )
                                        if ok != nil { clearDrafts(op.opId) }
                                    }
                                }.controlSize(.small).disabled(busy)
                                withdrawBtn(op.opId, busy: busy)
                            }
                        } else if op.phase == "pendingOwnerApproval" {
                            approvalReview(op, busy: busy)
                        } else if op.phase == "approved" {
                            if let d = op.approvalDigest { opMono("ApprovalBindingV3 · \(d)") }
                            if !expired { dispatchReview(op, busy: busy) }
                            TMFlowLayout(spacing: 8) {
                                if expired, let m = op.model, let h = op.harness {
                                    Button("Re-open for review") {
                                        clearDrafts(op.opId)
                                        Task { @MainActor in
                                            _ = await store.proposeSubmission(
                                                opId: op.opId, model: m, harness: h,
                                                publicNote: op.publicNote, privateTerms: privateTerms
                                            )
                                        }
                                    }.controlSize(.small).disabled(busy)
                                }
                                withdrawBtn(op.opId, busy: busy)
                            }
                        } else if op.phase == "needsAttention" {
                            let parsedRemote = UUID(uuidString: (remoteIdDrafts[op.opId] ?? "").trimmingCharacters(in: .whitespacesAndNewlines))
                            opField("Remote submission UUID (if found on Yukon)", $remoteIdDrafts, id: op.opId, max: 64)
                                .environment(\.layoutDirection, .leftToRight)
                            opField("Manual resolution note (optional)", $resolutionNoteDrafts, id: op.opId, max: 240)
                            TMFlowLayout(spacing: 8) {
                                reconcileBtn(op.opId, busy: busy)
                                resolveBtn("Link remote ID", opId: op.opId, remote: parsedRemote, disabled: busy || parsedRemote == nil)
                                resolveBtn("Mark not submitted", opId: op.opId, remote: nil, role: .destructive, disabled: busy)
                            }
                        } else if op.phase == "dispatched" {
                            outcomeReview(op.opId, busy: busy)
                        } else if op.phase == "checkingSubmission" {
                            reconcileBtn(op.opId, busy: busy)
                        }
                    }.padding(.vertical, 3)
                        .onChange(of: op.candidateSha256) { clearDrafts(op.opId) }
                }
            }
        }
    }
}

/// Calm, zero-badge-soup action-graph readiness checklist with direct 1-click unblock CTAs.
struct YukonActionGraphSection: View {
    let steps: [YukonActionStep]
    let onAction: (YukonActionStep.Target) -> Void
    @State private var expandedOverride: Bool?

    private func badge(_ s: YukonActionStep.State) -> (String, Tone) {
        switch s {
        case .ready: ("Ready", .ready)
        case .needsAction: ("Next step", .attention)
        case .blocked: ("Blocked", .attention)
        case .unavailable: ("Manual only", .off)
        }
    }

    var body: some View {
        let attn = steps.filter { $0.state == .blocked || $0.state == .needsAction }.count
        let summary = attn == 0 ? "Readiness · Ready for browsing & local pre-flight"
            : "Readiness · \(attn == 1 ? "1 item needs action" : "\(attn.formatted()) items need action")"
        Section {
            DisclosureGroup(isExpanded: Binding(get: { expandedOverride ?? (attn > 0) }, set: { expandedOverride = $0 })) {
                ForEach(steps) { step in
                    let b = badge(step.state)
                    AdaptiveSplitRow(alignment: .top, spacing: 8) {
                        VStack(alignment: .leading, spacing: 2) {
                            TMFlowLayout(spacing: 6) {
                                Text(verbatim: step.title).font(.callout.weight(.medium))
                                CalmStatusLabel(b.0, b.1, truncatable: false, sep: true)
                            }
                            Text(verbatim: step.detail)
                                .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        }
                    } trailing: {
                        if let cta = step.ctaLabel, let target = step.ctaTarget {
                            Button(cta) { onAction(target) }.controlSize(.small).fixedSize()
                        }
                    }
                }
            } label: { Text(verbatim: summary).font(.subheadline.weight(.medium)).monospacedDigit() }
        }
    }
}

private func clamped(_ b: Binding<String>, _ max: Int) -> Binding<String> {
    Binding(get: { b.wrappedValue }, set: { b.wrappedValue = String($0.prefix(max)) })
}
private func yukonKV(_ label: String, _ value: String) -> some View {
    VStack(alignment: .leading, spacing: 2) {
        Text(verbatim: label).font(.caption).foregroundStyle(.secondary)
        Text(verbatim: value).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
    }.padding(.vertical, 1)
}

struct YukonDraftPrivacy: Equatable {
    let projectID: UUID?
    let terms: [String]

    @MainActor init(_ settings: AppSettings) {
        projectID = settings.activeProjectProfileID
        terms = ProjectProfileResolver.mergedPrivateTermsRaw(active: settings.activeProjectProfile, globalTermsRaw: settings.doorPrivateTerms)
            .split { $0 == "," || $0 == "\n" || $0 == "\r" || $0 == ";" }
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { $0.count >= 2 }
    }
}

@MainActor
func copyOrDraftYukonExport(
    store: YukonStore, kind: YukonExportKind, track: YukonTrack,
    experiment: YukonExperiment? = nil, receipt: YukonReceipt? = nil,
    attribution: YukonObservedAttribution, settings: AppSettings,
    openDraft: ((String) -> Void)? = nil
) async {
    let privacy = YukonDraftPrivacy(settings)
    guard let out = await store.buildScrubbedExport(
        kind: kind, track: track, experiment: experiment, receipt: receipt,
        attribution: attribution, privateTerms: privacy.terms
    ), privacy == YukonDraftPrivacy(settings) else { return }
    if let openDraft {
        openDraft(out.text)
    } else {
        NSPasteboard.general.clearContents()
        if !NSPasteboard.general.setString(out.text, forType: .string) {
            store.notice = "Couldn’t copy the draft. Try again."
            return
        }
        let name = kind.rawValue.lowercased()
        store.notice = out.scrubbedCount > 0
            ? "Copied scrubbed \(name) (\(out.scrubbedCount) sensitive item\(out.scrubbedCount == 1 ? "" : "s") masked)."
            : "Copied Privacy Shield–checked \(name)."
    }
}
