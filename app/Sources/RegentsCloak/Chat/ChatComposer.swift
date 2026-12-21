import AppKit
import CloakChat
import CloakControl
import CloakFFI
import CloakSupervisor
import SwiftUI
import UniformTypeIdentifiers

@MainActor
func pickLocalFiles(for chat: Chat) {
    let panel = NSOpenPanel()
    panel.title = "Attach Files"; panel.message = "PDFs, photos, recordings, text or code. Files stay on this Mac; recordings may need a speech language download."
    panel.canChooseFiles = true; panel.canChooseDirectories = false; panel.allowsMultipleSelection = true
    let handle: (NSApplication.ModalResponse) -> Void = { if $0 == .OK, !panel.urls.isEmpty { chat.attachLocalFiles(panel.urls) } }
    NSApp.activate(ignoringOtherApps: true)
    if let window = NSApp.keyWindow ?? NSApp.mainWindow { panel.beginSheetModal(for: window, completionHandler: handle) } else { panel.begin(completionHandler: handle) }
}

struct Compose: View {
    private struct FocusKey: Hashable { var selection: UUID?; var tick: Int }

    private struct ParanoidStatusKey: Equatable {
        let paranoidEnabled: Bool
        let profile: SecurityProfile
        let offline: Bool
        let mode: Chat.Kind
        let payProvider: PayProvider
        let localReady: Bool
        let torReady: Bool
        let coverRequired: Bool
        let coverState: CoverTraffic.SessionState
        let zkapiReady: Bool
        let rewriterReady: Bool
        let budgetEnforceable: Bool
        let remainingBudgetMicroUsd: UInt64?
        let pendingReview: Bool
        let modelLabel: String
    }

    @Bindable var chat: Chat
    var fixedConversationID: UUID? = nil
    let showDetails, showNearSettings, showLlamaSettings, showLocalAccessSettings: () -> Void
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var agentToast: Bool?; @State private var agentToastTask: Task<Void, Never>?
    @State private var isDroppingLocalFiles = false
    @State private var showingParanoidDetails = false
    @State private var cachedParanoidStatus: CloakFFI.ParanoidStatusDTO?
    @ScaledMetric(relativeTo: .callout) private var toastDotSize: CGFloat = 7
    private static let attachmentsStayHere = "Attachments stay on this Mac. Drop files in a \(Chat.Kind.llama.name) chat, or paste a text excerpt here."

    private func ensureTargetSelected() { if let id = fixedConversationID, chat.selection != id { chat.selection = id } }

    var body: some View {
        let conversation = fixedConversationID.flatMap { id in chat.conversations.first { $0.id == id } } ?? chat.selected
        let mode = conversation.map(chat.kind(of:)) ?? chat.kind
        let agent = conversation.map(chat.isAgent) ?? false, near = conversation.map(chat.isNear) ?? false, llama = conversation.map(chat.isLlama) ?? false
        let running = conversation.flatMap { chat.agent.runs[$0.id] } != nil, answering = conversation.flatMap { chat.answering[$0.id] } != nil
        let neverReword = !agent && !near && !llama && !chat.usesBoundlessBase(conversation) && chat.settings.neverReword
        let sends = neverReword || near || (!agent && !chat.settings.review), label = agent ? "Task" : "Message"

        VStack(alignment: .leading, spacing: 10) {
            if let conversation, let stop = chat.stops[conversation.id], stop.turn == nil {
                Notice(symbol: "exclamationmark.circle.fill", tint: .orange, title: stop.title, detail: stop.detail) { chat.stops[conversation.id] = nil }
            }
            if let problem = chat.problem {
                Notice(symbol: "externaldrive.badge.exclamationmark", tint: .red, title: problem.title, detail: problem.detail) { chat.problem = nil }
            }
            statusBanner(mode: mode, agent: agent, near: near, llama: llama, sends: sends, conversation: conversation)
            if chat.rewordsElsewhere { RewordingElsewhere(cancel: chat.cancel) }
            if !near, !llama { DetailsRow(chat: chat) }
            if let enabled = agentToast {
                HStack(spacing: 6) {
                    Image(systemName: "circle.fill").font(.system(size: toastDotSize, weight: .bold)).foregroundStyle(enabled ? Color.green : Color.secondary).accessibilityHidden(true)
                    Image(systemName: Chat.Kind.agentSymbol).imageScale(.small).accessibilityHidden(true)
                    Text(enabled ? "Local agent box enabled" : "Local agent box disabled").font(.callout.weight(.medium)).foregroundStyle(.primary)
                }.padding(.horizontal, 12).padding(.vertical, 6)
                    .background(.regularMaterial, in: Capsule())
                    .overlay(Capsule().strokeBorder(Color.primary.opacity(0.12), lineWidth: 0.75))
                    .transition(.opacity.combined(with: .move(edge: .bottom)))
            }
            if llama, (!chat.localAttachments.isEmpty || chat.attachingLocalFiles || chat.localAttachmentError != nil) { attachmentsSection }
            if conversation?.visaWorkKey != nil {
                AdaptiveSplitRow(spacing: 8, verticalSpacing: 4) {
                    Text("Visa draft · Project notes, memory and folder search are off.").foregroundStyle(.secondary)
                } trailing: {
                    Button("Return to Visa") { AppDelegate.current?.showLocalWork(tab: .visa) }
                        .buttonStyle(.link)
                }.font(.caption)
            } else if conversation?.isContextIsolated == true {
                Text("\(conversation?.taskmarketTitle != nil ? "Taskmarket" : "Isolated chat") · Project notes, memory, skills and folder search are off for this chat.")
                    .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            } else if llama { localSkillAndGroundingBar(conversation: conversation) }
            voiceBanner
            if !llama, let cloudNotice = chat.cloudComposerNotice {
                InlineNoticeBanner(cloudNotice, tone: .attention, symbol: "exclamationmark.shield.fill") { chat.cloudComposerNotice = nil }
            }
            inputBubble(mode: mode, label: label, llama: llama, agent: agent, sends: sends, running: running, answering: answering, conversation: conversation)
            bottomControls(mode: mode, agent: agent, near: near, llama: llama, neverReword: neverReword, conversation: conversation)
        }
        .padding(.horizontal, 16).padding(.vertical, 12)
        .animation(reduceMotion ? nil : Motion.settle, value: chat.picks.details)
        .animation(reduceMotion ? nil : Motion.settle, value: agentToast)
        .onAppear { if chat.localSkillCatalog.isEmpty { chat.refreshLocalSkillCatalog() } }
        .onDisappear { agentToastTask?.cancel(); agentToast = nil; chat.voice.stopAll() }
        .task(id: paranoidStatusKey(mode: mode)) {
            refreshParanoidStatus(for: paranoidStatusKey(mode: mode))
        }
        .onChange(of: mode) { _, _ in showingParanoidDetails = false }
    }

    @ViewBuilder
    private func statusBanner(mode: Chat.Kind, agent: Bool, near: Bool, llama: Bool, sends: Bool, conversation: Conversation?) -> some View {
        if let autoStart = chat.autoStarting {
            VStack(alignment: .leading, spacing: 10) {
                HStack(spacing: 8) {
                    ProgressView().controlSize(.small); Text("Starting Cloak…").fontWeight(.medium)
                    Text(timerInterval: autoStart.started...Date.distantFuture, countsDown: false).monospacedDigit().foregroundStyle(.secondary)
                    Spacer(); Button("Stop") { chat.stopAutoStart() }.controlSize(.small)
                }
                StartupProgressView(supervisor: chat.supervisor)
            }.padding(.horizontal, 12).padding(.vertical, 10).background(.quaternary.opacity(0.5), in: RoundedRectangle(cornerRadius: 10))
        } else if llama {
            if let block = chat.llamaBlock, conversation?.turns.isEmpty != true {
                LlamaStop(block: block, showDetails: showDetails, showLlamaSettings: showLlamaSettings)
            }
        } else if near {
            if chat.nearMode.route == nil, !chat.canAutoStart {
                Waiting(supervisor: chat.supervisor, download: chat.rewordingDownload, to: "send through Tor", autoStarts: false, showDetails: showDetails)
            }
        } else if mode == .token, !agent, !chat.tokenUsesTor(for: conversation) {
        } else if chat.supervisor.phase != .running,
                  chat.usesBoundlessBase(conversation)
                    || !(chat.canAutoStart && (chat.supervisor.phase == .paused || chat.supervisor.phase == .ready)) {
            Waiting(supervisor: chat.supervisor, download: chat.rewordingDownload, to: agent ? "run" : sends ? "send" : "rewrite", autoStarts: chat.canAutoStart, showDetails: showDetails)
        }
    }

    @ViewBuilder private var attachmentsSection: some View {
        VStack(alignment: .leading, spacing: 6) {
            if !chat.localAttachments.isEmpty || chat.attachingLocalFiles {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 6) {
                        ForEach(chat.localAttachments) { item in
                            DraftAttachmentChip(item: item, modelSupportsImages: chat.localModelSupportsImages) { chat.removeLocalAttachment(item.id) }
                        }
                        if chat.attachingLocalFiles {
                            HStack(spacing: 5) { ProgressView().controlSize(.mini); StatusPill(chat.attachingMediaFiles ? "Transcribing" : "Reading file", .working) }
                        }
                    }
                }
                if chat.hasUnsupportedImageAttachment {
                    InlineNoticeBanner(text: "Active model (\(chat.activeModelName(for: .llama))) can't view images — only text. Switch to a vision model before sending.", tone: .attention, symbol: "eye.slash.fill") {
                        if let vision = chat.recommendedVisionDownload {
                            Button(vision.state == .installed ? "Switch to \(vision.model.label)" : "Download \(vision.model.label)") { chat.switchToRecommendedVisionModel() }
                                .buttonStyle(.cloakProminent).controlSize(.mini)
                        }
                        Button("Models…", action: showLlamaSettings).controlSize(.mini)
                    }
                } else if chat.hasOCROnlyImageAttachment {
                    InlineNoticeBanner(text: "Reading text only — \(chat.activeModelName(for: .llama)) can't see the picture's layout or charts.", tone: .off, symbol: "doc.text.viewfinder") {
                        if let vision = chat.recommendedVisionDownload {
                            Button(vision.state == .installed ? "Use \(vision.model.label)" : "Get \(vision.model.label)") { chat.switchToRecommendedVisionModel() }.controlSize(.mini)
                        }
                    }
                }
            }
            if let error = chat.localAttachmentError { InlineNoticeBanner(error, tone: .attention, symbol: "exclamationmark.circle") { chat.localAttachmentError = nil } }
        }
    }

    @ViewBuilder private var voiceBanner: some View {
        if chat.voice.isListening {
            HStack(spacing: 8) {
                VoiceLevelBars(level: chat.voice.level)
                Text(chat.voice.statusTitle).font(.caption.weight(.medium)).foregroundStyle(.secondary)
                Spacer(minLength: 0)
                Button("Stop") { chat.voice.stopDictation() }.controlSize(.mini)
            }.padding(.horizontal, 10).padding(.vertical, 5)
                .background(Color.red.opacity(0.08), in: Capsule()).overlay(Capsule().strokeBorder(Color.red.opacity(0.22), lineWidth: 0.75))
        } else if chat.voice.errorInfo != nil { VoiceErrorBanner(voice: chat.voice) }
    }

    private func inputBubble(mode: Chat.Kind, label: String, llama: Bool, agent: Bool, sends: Bool, running: Bool, answering: Bool, conversation: Conversation?) -> some View {
        let reviewsBase = mode == .token && !agent && chat.usesBoundlessBase(conversation)
        return HStack(alignment: .bottom, spacing: 8) {
            TextBox(text: $chat.draft, label: label, maxHeight: 160, autofocus: true, focusTrigger: FocusKey(selection: conversation?.id ?? chat.selection, tick: chat.composerFocus), submit: { ensureTargetSelected(); chat.submit() }) { urls in
                if llama { ensureTargetSelected(); chat.attachLocalFiles(urls) } else { chat.cloudComposerNotice = Self.attachmentsStayHere }
            }
            .overlay(alignment: .topLeading) {
                if chat.draft.isEmpty { Text(label).foregroundStyle(.tertiary).padding(.leading, 7).padding(.top, 6).allowsHitTesting(false).accessibilityHidden(true) }
            }
            VoiceMicButton(voice: chat.voice) { chat.voice.toggleDictation(currentDraft: { chat.draft }) { chat.draft = $0 } }.padding(.bottom, 2)
            if !llama && !agent && !reviewsBase && !Chat.isBlank(chat.draft) {
                let mustRewrite = chat.requiresLocalRewrite(for: mode)
                Button { ensureTargetSelected(); chat.openDraftCloudReview() } label: {
                    Image(systemName: "eye").font(.body.weight(.medium)).foregroundStyle(.secondary).frame(width: 28, height: 28)
                }
                .buttonStyle(.tactile(Circle(), pressScale: 0.92)).accessibilityLabel("Review cloud request").disabled(mustRewrite && !chat.canReword).padding(.bottom, 2)
                .tip(mustRewrite ? "Rewrite locally and review cloud request before sending." : "Review cloud request — inspect destination, outgoing text, replacements, included context, and spending before sending.")
            }
            if running || answering, let conversation {
                Button("Stop", systemImage: "stop.fill") { if llama { chat.stopAnswer(in: conversation.id) } else { chat.agent.stop(conversation.id) } }
                    .buttonStyle(RoundButtonStyle()).tip("Stop").keyboardShortcut(".", modifiers: .command).padding(.bottom, 2)
            } else {
                let title = reviewsBase ? "Review" : agent ? "Run" : llama ? "Ask" : sends ? "Send" : "Rewrite"
                let icon = reviewsBase ? "eye" : !agent && !llama && !sends ? "pencil.line" : "arrow.up"
                Button(title, systemImage: icon) {
                    ensureTargetSelected()
                    chat.submit()
                }
                    .buttonStyle(RoundButtonStyle()).tip(llama ? localAskTip ?? title : title).disabled(!chat.canSubmit).padding(.bottom, 2)
            }
        }
        .padding(.horizontal, 10).padding(.vertical, 8)
        .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 14))
        .overlay(RoundedRectangle(cornerRadius: 14).strokeBorder(
            chat.voice.isListening ? Color.red.opacity(0.6) : (llama && isDroppingLocalFiles ? Color.accentColor : Color(nsColor: .separatorColor)),
            lineWidth: (chat.voice.isListening || (llama && isDroppingLocalFiles)) ? 1.5 : 1))
        .overlay(alignment: .center) {
            if llama && isDroppingLocalFiles {
                Label("Drop PDFs, photos, audio/video, or files locally", systemImage: "paperclip")
                    .font(.caption.weight(.medium)).padding(.horizontal, 10).padding(.vertical, 5)
                    .background(.regularMaterial, in: Capsule()).allowsHitTesting(false)
            }
        }
        .contentShape(RoundedRectangle(cornerRadius: 14)).onTapGesture { chat.composerFocus += 1 }
        .arrivalPulse(llama ? .localChatComposer : .cloudChatComposer, cornerRadius: 14)
        .onDrop(of: [.fileURL], isTargeted: $isDroppingLocalFiles) { providers in
            if llama { return FileDropHelper.handleFileURLs(providers) { chat.attachLocalFiles($0) } }
            chat.cloudComposerNotice = Self.attachmentsStayHere; return false
        }
    }

    @ViewBuilder
    private func bottomControls(mode: Chat.Kind, agent: Bool, near: Bool, llama: Bool, neverReword: Bool, conversation: Conversation?) -> some View {
        let showModeControls = conversation.map {
            $0.visaWorkKey == nil && $0.baseDraftModel == nil && $0.turns.isEmpty
                && chat.rewording?.conversation != $0.id && chat.autoStarting?.conversation != $0.id
        } ?? false
        let activePay = chat.activePayProvider(for: conversation)
        let showTokenTor = mode == .token && !agent
            && (activePay.usesTokenTor || activePay.usesPearlTor || activePay.usesGrayTor
                || activePay.usesOrbioTor || activePay == .primeInference)
        let activeTorOn = chat.tokenUsesTor(for: conversation)
        let showCoverToggle = mode == .v || (mode == .token && (agent || activeTorOn))
        let emptySetupShown = conversation.map { $0.turns.isEmpty && chat.rewording?.conversation != $0.id } ?? false
        let setupReq = emptySetupShown ? nil : ModeSetupRequirement.evaluate(chat: chat, mode: mode, agent: agent, conversation: conversation)
        let showAgentBlocked = agent && chat.supervisor.phase == .running
            && (conversation.map(chat.startsFresh) == true
                || chat.runBlock(in: mode, for: conversation) != nil)
        let showParanoidPill = chat.settings.paranoidModeEnabled
            || chat.settings.offlineSessionEnforced
            || chat.settings.effectiveSecurityProfile == .localOnly
            || (llama && chat.llamaBlock == nil)
        let showRow = (showModeControls && mode.hasAgent) || showTokenTor || showCoverToggle
            || setupReq != nil || llama || near || neverReword || showAgentBlocked || showParanoidPill
        if showRow {
            HStack(spacing: 8) {
                if showModeControls && mode.hasAgent {
                    AgentPill(isOn: Binding(get: { chat.agentOn }, set: { chat.agentOn = $0; showAgentToast(enabled: $0) }))
                }
                if llama {
                    TMFlowLayout(spacing: 6) {
                        LocalComposeControls(
                            activeCount: conversation?.isContextIsolated == true ? 0 : chat.settings.activeLocalContextSummary.count,
                            supportsReasoningEffort: chat.localModelCapabilities.reasoningEffort,
                            effort: Binding(get: { chat.settings.localReasoningEffort }, set: { chat.settings.localReasoningEffort = $0 }),
                            onAttachFiles: { pickLocalFiles(for: chat) }, onOpenLocalAccess: showLocalAccessSettings)
                        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
                        let effBudget = BreakUIStore.shared.isActive ? BreakUIStore.shared.contextBudget : (conversation.flatMap { $0.turns.isEmpty ? nil : chat.localContextBudget(for: $0) })
                        #else
                        let effBudget = conversation.flatMap { $0.turns.isEmpty ? nil : chat.localContextBudget(for: $0) }
                        #endif
                        if let conversation, let budget = effBudget { localContextMeterPill(conversation: conversation, budget: budget) }
                    }
                }
                if showTokenTor {
                    let torRunning = chat.supervisor.phase == .running
                    let torBusy = chat.supervisor.phase.state == .preparing
                    let torTip = activeTorOn
                        ? (torRunning
                            ? "Tor is ON — hides your IP from \(activePay.shortTitle) (slower). Click for direct HTTPS."
                            : "Tor is ON (connects through Tor on Send). Click to switch to direct HTTPS.")
                        : "Tor is OFF — faster direct HTTPS (\(activePay.shortTitle) sees your IP). Click for Tor."
                    CompactPrivacyToggleButton(
                        symbol: torSymbol, label: "Tor", isOn: activeTorOn,
                        isActive: activeTorOn && torRunning, isBusy: activeTorOn && torBusy,
                        tip: torTip
                    ) {
                        let next = !activeTorOn
                        if activePay.usesPearlTor {
                            chat.settings.pearlTor = next
                            PearlStore.syncViaTor(next)
                        } else if activePay.usesGrayTor {
                            chat.settings.grayViaTor = next
                            GrayStore.syncViaTor(next)
                        } else if activePay.usesOrbioTor {
                            chat.settings.orbioTor = next
                        } else if activePay == .primeInference {
                            chat.settings.primeTor = next
                        } else {
                            chat.settings.tokenTor = next
                        }
                        if next, !torRunning, !torBusy, chat.rewordingDownload.state == .installed {
                            chat.supervisor.send(.start)
                        }
                    }
                }
                if showCoverToggle { CoverTrafficToggleButton(settings: chat.settings, supervisor: chat.supervisor) }
                if near { NearSwitches(settings: chat.settings, nearMode: chat.nearMode, supervisor: chat.supervisor, download: chat.rewordingDownload) }
                if neverReword {
                    Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(.orange)
                        .tip("Prompt rewriting is off — messages send as written.").accessibilityLabel("Prompt rewriting is off — messages send as written.")
                } else if agent, let conversation, chat.supervisor.phase == .running, chat.startsFresh(conversation) {
                    Label("Starts fresh", systemImage: "info.circle").font(.caption).foregroundStyle(.secondary).tip("The agent won't remember the earlier tasks here.")
                }
                Spacer(minLength: 0)
                if llama, chat.settings.paranoidModeEnabled, !chat.settings.offlineSessionEnforced {
                    Button { chat.openParanoidAbstractConsultation() } label: {
                        Label("Consult Remote (Abstract)", systemImage: "arrow.up.forward.circle")
                            .font(.caption.weight(.medium))
                    }
                    .controlSize(.small)
                    .disabled(chat.draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                    .tip("Keeps attached files and local history on this Mac and previews one scrubbed abstract question for zkAPI over Tor.")
                }
                if showParanoidPill { paranoidStatusPill(mode: mode) }
                if let setupReq {
                    ModeSetupPill(requirement: setupReq, openFunds: { chat.showingWallet = true }, openNearSettings: showNearSettings, openLocalModels: showLlamaSettings)
                } else if agent, chat.supervisor.phase == .running, let block = chat.runBlock(in: mode, for: conversation) {
                    Text(block).font(.caption).foregroundStyle(.secondary)
                    Button("Funds…") { chat.showingWallet = true }.controlSize(.small)
                }
            }
            .padding(.trailing, 38)
        }
    }

    private func paranoidRemoteRoute(mode: Chat.Kind, payProvider: PayProvider) -> String {
        switch mode {
        case .llama: return "local"
        case .v: return "zkapi"
        case .near: return "near"
        case .token:
            switch payProvider {
            case .venice: return "venice"
            case .surplus: return "surplus"
            case .boundless: return chat.usesBoundlessBase(chat.selected) ? "boundlessX402" : "tempo"
            case .phala: return "phala"
            case .orbioIncognito: return "orbioIncognito"
            case .orbioGateway: return "orbioGateway"
            case .openGradientPrivate: return "openGradientPrivate"
            case .openGradientVerified: return "openGradientVerified"
            case .primeInference: return "primeInference"
            case .openRouter: return "openRouter"
            case .engy: return "engy"
            case .boundlessKey: return "boundlessKey"
            case .deepInfra: return "deepInfra"
            case .akashMl: return "akashMl"
            case .malibu: return "malibu"
            case .gray: return "gray"
            case .chutes: return "chutes"
            case .pearl: return "pearl"
            case .blackthorn: return "blackthorn"
            }
        }
    }

    private func paranoidStatusKey(mode: Chat.Kind) -> ParanoidStatusKey {
        let profile = chat.settings.effectiveSecurityProfile
        let torReady = chat.supervisor.phase == .running && chat.supervisor.torSocket != nil
        let spendPolicy = AppSettings.spendPolicy(in: .standard)
        let remaining = spendPolicy.enabled
            ? (AppDelegate.current?.door.spendSnapshot.remainingTodayMicroUSD(limit: spendPolicy.dailyLimitMicroUSD) ?? spendPolicy.dailyLimitMicroUSD)
            : nil
        return ParanoidStatusKey(
            paranoidEnabled: chat.settings.paranoidModeEnabled,
            profile: profile,
            offline: chat.settings.offlineSessionEnforced,
            mode: mode,
            payProvider: chat.settings.payProvider,
            localReady: chat.llamaBlock == nil,
            torReady: torReady,
            coverRequired: chat.settings.paranoidModeEnabled || profile.enforcesTorAndCover || chat.settings.cover,
            coverState: chat.supervisor.coverSessionState,
            zkapiReady: torReady && chat.payer.state == .ready,
            rewriterReady: chat.canReword,
            budgetEnforceable: spendPolicy.enabled,
            remainingBudgetMicroUsd: remaining,
            pendingReview: chat.reviewingCloudRequest != nil,
            modelLabel: chat.activeModelName(for: .llama)
        )
    }

    private func refreshParanoidStatus(for key: ParanoidStatusKey) {
        let params = CloakFFI.ParanoidStatusParams(
            paranoidEnabled: key.paranoidEnabled,
            offlineSessionEnforced: key.offline,
            localModelReady: key.localReady,
            torReady: key.torReady,
            coverRequired: key.coverRequired,
            zkapiReady: key.zkapiReady,
            rewriterReady: key.rewriterReady,
            budgetEnforceable: key.budgetEnforceable,
            pendingQuestionReview: key.pendingReview,
            securityProfile: key.profile.rawValue,
            platform: "macos",
            remoteRoute: paranoidRemoteRoute(mode: key.mode, payProvider: key.payProvider),
            coverState: key.coverState.rawValue,
            installedModelLabel: key.modelLabel,
            hostRamGb: UInt64(max(ProcessInfo.processInfo.physicalMemory / (1024 * 1024 * 1024), 8)),
            remainingBudgetMicroUsd: key.remainingBudgetMicroUsd
        )
        cachedParanoidStatus = try? CloakFFI.paranoidStatus(params)
    }

    private static func coverStateLabel(_ state: CoverTraffic.SessionState) -> String {
        switch state {
        case .off: "Off"
        case .active: "Active"
        case .pausedCapReached: "Paused (cap reached)"
        case .pausedTorDown: "Paused (Tor off)"
        case .stoppedSessionEnded: "Stopped"
        }
    }

    @ViewBuilder
    private func paranoidStatusPill(mode: Chat.Kind) -> some View {
        let torReady = chat.supervisor.phase == .running && chat.supervisor.torSocket != nil
        let coverState = Self.coverStateLabel(chat.supervisor.coverSessionState)
        let stats = chat.supervisor.coverSessionStats
        let paranoidOn = chat.settings.paranoidModeEnabled
        let showCoverControls = paranoidOn || torReady
        if let status = cachedParanoidStatus {
            let tone: Tone = status.pill == "onThisDevice" ? .ready : (status.pill == "reviewOneQuestion" ? .working : .attention)
            Button { showingParanoidDetails.toggle() } label: { StatusPill(status.pillLabel, tone) }
                .buttonStyle(.plain)
                .accessibilityLabel("Paranoid status: \(status.pillLabel)")
                .popover(isPresented: $showingParanoidDetails, arrowEdge: .top) {
                    VStack(alignment: .leading, spacing: 8) {
                        HStack {
                            Text(paranoidOn ? "Paranoid Mode" : "Local Privacy").font(.subheadline.weight(.semibold))
                            Spacer(minLength: 8)
                            if !paranoidOn {
                                Text("Paranoid").font(.caption).foregroundStyle(.secondary)
                            }
                            Toggle(
                                "Paranoid Mode",
                                isOn: Binding(
                                    get: { chat.settings.paranoidModeEnabled },
                                    set: { chat.settings.paranoidModeEnabled = $0 }
                                )
                            )
                                .toggleStyle(.switch).labelsHidden()
                        }
                        Text("Selected: \(status.selectedPosture)").font(.caption)
                        Text("Live: \(status.liveReadiness)").font(.caption).foregroundStyle(.secondary)
                        if showCoverControls {
                            let bytesUsed = CloakByteFormat.string(stats.bytes)
                            let bytesCap = CloakByteFormat.string(stats.maxBytes)
                            let torWord = torReady ? "Connected" : "Stopped"
                            Text("Tor: \(torWord) · Cover: \(coverState) (\(bytesUsed) / \(bytesCap), \(stats.failures) err)")
                                .font(.caption2.monospacedDigit()).foregroundStyle(.secondary)
                        }
                        if let prereq = status.missingPrerequisite { Text(prereq).font(.caption).foregroundStyle(.orange) }
                        Text(status.externalCloudAgentCaveat).font(.caption2).foregroundStyle(.secondary)
                        if showCoverControls || status.pill == "setupNeeded" {
                            HStack(spacing: 8) {
                                if status.pill == "setupNeeded" {
                                    Button("Local Models…") {
                                        showingParanoidDetails = false
                                        showLlamaSettings()
                                    }.controlSize(.mini)
                                }
                                if showCoverControls {
                                    Button("Cap 16 MB") { chat.supervisor.setCoverSessionCap(megabytes: 16) }.controlSize(.mini)
                                    Button("Cap 64 MB") { chat.supervisor.setCoverSessionCap(megabytes: 64) }.controlSize(.mini)
                                    if paranoidOn {
                                        Label("Cover locked on", systemImage: "lock.fill").font(.caption2).foregroundStyle(.secondary)
                                    } else if torReady, chat.supervisor.coverSessionState == .active {
                                        Button("Stop Cover") { chat.supervisor.endProtectedCoverSession() }.controlSize(.mini)
                                    } else if torReady {
                                        Button("Restart Cover") { chat.supervisor.restartProtectedCoverSession() }.controlSize(.mini)
                                    }
                                }
                            }
                        }
                    }.padding(12).frame(width: 340)
                }
        }
    }

    private func showAgentToast(enabled: Bool) {
        agentToastTask?.cancel(); agentToast = enabled
        agentToastTask = Task { try? await Task.sleep(for: .seconds(2.2)); if !Task.isCancelled { agentToast = nil } }
    }

    private var localAskTip: String? {
        if chat.waitingQuestion != nil, chat.downloadToWaitFor != nil { return "A question is already waiting for the download." }
        return chat.downloadToWaitFor == nil ? nil : "Asks once the download finishes."
    }

    private var activeAtMentionQuery: String? {
        guard let lastToken = chat.draft.split(whereSeparator: \.isWhitespace).last,
              lastToken.hasPrefix("@"), !chat.draft.hasSuffix(" "), !chat.draft.hasSuffix("\n") else { return nil }
        return String(lastToken.dropFirst()).lowercased()
    }

    private func insertSkillMention(_ name: String) {
        if let atRange = chat.draft.range(of: "@", options: .backwards) {
            chat.draft.replaceSubrange(atRange.lowerBound..., with: "@\(name) ")
        } else {
            chat.draft += (chat.draft.isEmpty || chat.draft.hasSuffix(" ") ? "" : " ") + "@\(name) "
        }
    }

    @ViewBuilder
    private func localSkillAndGroundingBar(conversation: Conversation?) -> some View {
        let catalog: [SkillCatalogEntryDTO] = {
            #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
            if BreakUIStore.shared.isActive { return BreakUIStore.shared.skills }
            #endif
            return chat.localSkillCatalog
        }()
        let query = activeAtMentionQuery
        let suggestions: [SkillCatalogEntryDTO] = {
            guard let query else { return [] }
            return catalog
                .filter { $0.userInvocable && (query.isEmpty || $0.name.localizedCaseInsensitiveContains(query) || $0.description.localizedCaseInsensitiveContains(query)) }
                .prefix(6)
                .map { $0 }
        }()
        let grounding: LocalGroundingResultDTO? = {
            #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
            if BreakUIStore.shared.isActive { return BreakUIStore.shared.grounding }
            #endif
            return conversation.flatMap { chat.loadedGroundingByConversation[$0.id] }
        }()
        let trailingFade = LinearGradient(stops: [.init(color: .black, location: 0), .init(color: .black, location: 0.92), .init(color: .clear, location: 1)], startPoint: .leading, endPoint: .trailing)
        if !suggestions.isEmpty {
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 6) {
                    Text("Skills").font(.caption2.weight(.semibold)).foregroundStyle(.secondary).fixedSize()
                    ForEach(suggestions) { skill in
                        Button { insertSkillMention(skill.name) } label: {
                            HStack(spacing: 4) {
                                Text("@\(skill.name)").font(.caption.weight(.semibold)).lineLimit(1).truncationMode(.middle)
                                Text(skill.source).font(.caption2).foregroundStyle(.secondary).lineLimit(1).truncationMode(.tail)
                            }
                            .frame(maxWidth: 240, alignment: .leading).padding(.horizontal, 8).padding(.vertical, 3)
                            .background(Color.accentColor.opacity(0.12), in: Capsule())
                        }
                        .buttonStyle(.plain)
                        .tip(skill.description.isEmpty ? "\(skill.name) (\(skill.source))" : "@\(skill.name) (\(skill.source)) · \(skill.description) · \(skill.byteLen.formatted()) B")
                    }
                }
            }.mask(trailingFade)
        } else if let grounding, (!grounding.loadedSkills.isEmpty || !grounding.loadedAgentsFiles.isEmpty) {
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 6) {
                    ForEach(grounding.loadedSkills) { receipt in
                        let ok = receipt.status == "loaded"
                        HStack(spacing: 4) {
                            Image(systemName: ok ? "checkmark.seal.fill" : "exclamationmark.triangle.fill")
                                .font(.caption2).foregroundStyle(ok ? .green : .orange)
                            Text("@\(receipt.name)").font(.caption2.weight(.medium)).lineLimit(1).truncationMode(.middle)
                            if ok && !receipt.sha256Prefix.isEmpty {
                                Text(receipt.sha256Prefix.prefix(7)).font(.caption2.monospaced()).foregroundStyle(.tertiary).fixedSize()
                            }
                        }
                        .frame(maxWidth: 220, alignment: .leading).padding(.horizontal, 7).padding(.vertical, 2)
                        .background(Color.primary.opacity(0.05), in: Capsule())
                        .tip("@\(receipt.name) · \(receipt.detail)")
                    }
                    ForEach(grounding.loadedAgentsFiles) { af in
                        let clean = af.blockedSecrets.isEmpty
                        HStack(spacing: 4) {
                            Image(systemName: clean ? "doc.text.fill" : "exclamationmark.shield.fill")
                                .font(.caption2).foregroundStyle(clean ? Color.secondary : Color.orange)
                            Text(af.label.split(separator: "/").last.map(String.init) ?? "AGENTS.md").font(.caption2.weight(.medium)).lineLimit(1).truncationMode(.middle)
                        }
                        .frame(maxWidth: 220, alignment: .leading).padding(.horizontal, 7).padding(.vertical, 2)
                        .background(Color.primary.opacity(0.05), in: Capsule())
                        .tip(clean ? "\(af.label) · \(af.byteLen.formatted()) B · sha256:\(af.sha256Prefix)" : "Blocked by Privacy Shield: \(af.blockedSecrets.joined(separator: ", "))")
                    }
                }
            }.mask(trailingFade)
        }
    }

    private static func compactTokens(_ n: Int, fractionDigits: Int = 1) -> String {
        if n >= 1_000_000 { let v = Double(n) / 1_000_000.0; return "\(v.formatted(.number.precision(.fractionLength(0...fractionDigits))))M" }
        if n >= 1_000 { let v = Double(n) / 1_000.0; return "\(v.formatted(.number.precision(.fractionLength(0...fractionDigits))))k" }
        return n.formatted()
    }

    @ViewBuilder
    private func localContextMeterPill(conversation: Conversation, budget: ContextBudgetReportDTO) -> some View {
        let compacting = chat.compactingConversationID == conversation.id
        let canCompact = budget.recommendedCompactTurnCount >= 1 && !compacting
        let tone: Color = budget.utilizationPct >= 78 ? .orange : .secondary
        let meterLabel = budget.contextWindow > 0 ? "\(Self.compactTokens(budget.totalTokens)) / \(Self.compactTokens(budget.contextWindow, fractionDigits: 0))" : "\(Self.compactTokens(budget.totalTokens)) tok"
        HStack(spacing: 5) {
            Text(meterLabel).font(.caption2.monospacedDigit()).foregroundStyle(tone).lineLimit(1).fixedSize()
            if compacting {
                ProgressView().controlSize(.mini)
            } else if canCompact {
                Button("Compact") { chat.compactLocalConversation(conversation.id) }
                    .buttonStyle(.borderless).font(.caption2.weight(.medium)).lineLimit(1).fixedSize()
                    .tip("Compacts older turns into a lossless rolling checkpoint ($0 on-device) while keeping every original message visible.")
            }
        }
        .padding(.horizontal, 8).frame(minHeight: 24).fixedSize()
        .background(Color.primary.opacity(0.04), in: Capsule())
        .tip(budget.contextWindow > 0 ? "Local context usage: \(budget.utilizationPct)% (\(budget.totalTokens.formatted()) of \(budget.contextWindow.formatted()) tokens). Auto-compacts losslessly at 78%." : "Local context usage: \(budget.totalTokens.formatted()) tokens.")
    }
}
