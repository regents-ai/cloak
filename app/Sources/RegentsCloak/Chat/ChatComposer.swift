import AppKit
import CloakChat
import CloakControl
import SwiftUI
import UniformTypeIdentifiers

/// Opens the picker for files a Local chat reads on this Mac.
@MainActor
func pickLocalFiles(for chat: Chat) {
    let panel = NSOpenPanel()
    panel.title = "Attach Files"
    panel.message = "PDFs, photos, recordings, text or code. Files stay on this Mac; recordings may need a speech language download."
    panel.canChooseFiles = true
    panel.canChooseDirectories = false
    panel.allowsMultipleSelection = true
    let handleResponse: (NSApplication.ModalResponse) -> Void = { response in
        guard response == .OK, !panel.urls.isEmpty else { return }
        chat.attachLocalFiles(panel.urls)
    }
    NSApp.activate(ignoringOtherApps: true)
    if let window = NSApp.keyWindow ?? NSApp.mainWindow {
        panel.beginSheetModal(for: window, completionHandler: handleResponse)
    } else {
        panel.begin(completionHandler: handleResponse)
    }
}

/// The box for the next message, with a warning under it while Never
/// reword is ticked, what stopped this chat's last new message's rewording,
/// unless Cloak is running, the state and its way on, and, while another
/// chat's rewording runs in a chat that would reword, that, with Cancel.
/// Its button rewords, its symbol
/// Reword's, or sends when nothing is left to review: with Never reword
/// ticked or Review off. In the agent's conversation, the box for the next
/// task, with Run, or Stop while a task runs there, and a note when the
/// agent starts without the earlier tasks. While the conversation is empty,
/// in Anon Inference and Private Cloud the Agent switch, which makes it the
/// agent's. Above either box, its details; at the foot, the Tor and cover
/// traffic switches. In a NEAR AI conversation,
/// the box's button sends each message as written, with no details, and at
/// the foot NEAR's Tor switch and what its hardware check last found. In a
/// Local conversation, it asks the model on this Mac, with Stop while
/// the model answers, no details and no switches, and Cloak need not be
/// running; when asking is certain to stop, why, and the way on.
struct Compose: View {
    private struct FocusKey: Hashable {
        var selection: UUID?
        var tick: Int
    }

    @Bindable var chat: Chat
    let showDetails: () -> Void
    let showNearSettings: () -> Void
    let showLlamaSettings: () -> Void
    let showLocalAccessSettings: () -> Void
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var agentToast: Bool?
    @State private var agentToastTask: Task<Void, Never>?
    @State private var isDroppingLocalFiles = false
    /// The agent notice's dot, which grows with its words.
    @ScaledMetric(relativeTo: .callout) private var toastDotSize: CGFloat = 7

    var body: some View {
        let conversation = chat.selected
        let mode = conversation.map(chat.kind(of:)) ?? chat.kind
        let agent = conversation.map(chat.isAgent) ?? false
        let near = conversation.map(chat.isNear) ?? false
        let llama = conversation.map(chat.isLlama) ?? false
        let running = conversation.flatMap { chat.agent.runs[$0.id] } != nil
        let answering = conversation.flatMap { chat.answering[$0.id] } != nil
        let neverReword = !agent && !near && !llama && chat.settings.neverReword
        let sends = neverReword || near || (!agent && !chat.settings.review)
        let label = agent ? "Task" : "Message"
        VStack(alignment: .leading, spacing: 10) {
            // A turn's own Reword that stopped says so on its card.
            if let conversation, let stop = chat.stops[conversation.id], stop.turn == nil {
                Notice(symbol: "exclamationmark.circle.fill", tint: .orange, title: stop.title, detail: stop.detail) {
                    chat.stops[conversation.id] = nil
                }
            }
            if let problem = chat.problem {
                Notice(symbol: "externaldrive.badge.exclamationmark", tint: .red, title: problem.title, detail: problem.detail) {
                    chat.problem = nil
                }
            }
            // Inline auto-start banner when Send/Run triggered Cloak startup (Decision R3b).
            if let autoStart = chat.autoStarting {
                VStack(alignment: .leading, spacing: 10) {
                    HStack(spacing: 8) {
                        ProgressView()
                            .controlSize(.small)
                        Text("Starting Cloak…")
                            .fontWeight(.medium)
                        Text(timerInterval: autoStart.started...Date.distantFuture, countsDown: false)
                            .monospacedDigit()
                            .foregroundStyle(.secondary)
                        Spacer()
                        Button("Stop") { chat.stopAutoStart() }
                            .controlSize(.small)
                    }
                    StartupProgressView(supervisor: chat.supervisor)
                }
                .padding(.horizontal, 12)
                .padding(.vertical, 10)
                .background(.quaternary.opacity(0.5), in: RoundedRectangle(cornerRadius: 10))
            } else if llama {
                // Local needs only the model; hide duplicate banner when the
                // inline onboarding card is already showing on an empty chat.
                if let block = chat.llamaBlock, conversation?.turns.isEmpty != true {
                    LlamaStop(block: block, showDetails: showDetails, showLlamaSettings: showLlamaSettings)
                }
            } else if near {
                if chat.nearMode.route == nil, !chat.canAutoStart {
                    Waiting(
                        supervisor: chat.supervisor, download: chat.rewordingDownload, to: "send through Tor",
                        autoStarts: false, showDetails: showDetails)
                }
            } else if mode == .token, !agent, !chat.settings.tokenTor {
                // Direct Private Cloud (Tor OFF) uses the pinned host helper — no VM/Tor startup needed.
            } else if chat.supervisor.phase != .running,
                !(chat.canAutoStart && (chat.supervisor.phase == .paused || chat.supervisor.phase == .ready))
            {
                Waiting(
                    supervisor: chat.supervisor, download: chat.rewordingDownload,
                    to: agent ? "run" : sends ? "send" : "rewrite", autoStarts: chat.canAutoStart, showDetails: showDetails)
            }
            if chat.rewordsElsewhere {
                RewordingElsewhere(cancel: chat.cancel)
            }
            if !near, !llama {
                DetailsRow(chat: chat)
            }
            if let enabled = agentToast {
                HStack(spacing: 6) {
                    Image(systemName: "circle.fill")
                        .font(.system(size: toastDotSize, weight: .bold))
                        .foregroundStyle(enabled ? Color.green : Color.secondary)
                        .accessibilityHidden(true)
                    Image(systemName: Chat.Kind.agentSymbol)
                        .imageScale(.small)
                        .accessibilityHidden(true)
                    Text(enabled ? "Local agent box enabled" : "Local agent box disabled")
                        .font(.callout.weight(.medium))
                }
                .padding(.horizontal, 12)
                .padding(.vertical, 6)
                .glassEffect(.regular, in: .capsule)
                .transition(.opacity.combined(with: .move(edge: .bottom)))
            }
            if llama, (!chat.localAttachments.isEmpty || chat.attachingLocalFiles || chat.localAttachmentError != nil) {
                VStack(alignment: .leading, spacing: 6) {
                    if !chat.localAttachments.isEmpty || chat.attachingLocalFiles {
                        ScrollView(.horizontal, showsIndicators: false) {
                            HStack(spacing: 6) {
                                ForEach(chat.localAttachments) { item in
                                    DraftAttachmentChip(
                                        item: item,
                                        modelSupportsImages: chat.localModelSupportsImages,
                                        onRemove: { chat.removeLocalAttachment(item.id) })
                                }
                                if chat.attachingLocalFiles {
                                    HStack(spacing: 5) {
                                        ProgressView()
                                            .controlSize(.mini)
                                        StatusPill(chat.attachingMediaFiles ? "Transcribing" : "Reading file", .working)
                                    }
                                }
                            }
                        }
                        if chat.hasUnsupportedImageAttachment {
                            HStack(alignment: .center, spacing: 8) {
                                Image(systemName: "eye.slash.fill")
                                    .foregroundStyle(.orange)
                                    .accessibilityHidden(true)
                                Text("Active model (\(chat.activeModelName(for: .llama))) can't view images — only text. Switch to a vision model before sending.")
                                    .foregroundStyle(.primary)
                                    .fixedSize(horizontal: false, vertical: true)
                                Spacer(minLength: 4)
                                if let vision = chat.recommendedVisionDownload {
                                    Button(vision.state == .installed ? "Switch to \(vision.model.label)" : "Download \(vision.model.label)") {
                                        chat.switchToRecommendedVisionModel()
                                    }
                                    .buttonStyle(.borderedProminent)
                                    .controlSize(.mini)
                                }
                                Button("Models…", action: showLlamaSettings)
                                    .controlSize(.mini)
                            }
                            .font(.caption)
                            .padding(.horizontal, 10)
                            .padding(.vertical, 7)
                            .background(Color.orange.opacity(0.12), in: RoundedRectangle(cornerRadius: 8))
                            .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Color.orange.opacity(0.30), lineWidth: 1))
                        } else if chat.hasOCROnlyImageAttachment {
                            HStack(alignment: .center, spacing: 8) {
                                Image(systemName: "doc.text.viewfinder")
                                    .foregroundStyle(.secondary)
                                    .accessibilityHidden(true)
                                Text("Reading text only — \(chat.activeModelName(for: .llama)) can't see the picture's layout or charts.")
                                    .foregroundStyle(.secondary)
                                    .fixedSize(horizontal: false, vertical: true)
                                Spacer(minLength: 4)
                                if let vision = chat.recommendedVisionDownload {
                                    Button(vision.state == .installed ? "Use \(vision.model.label)" : "Get \(vision.model.label)") {
                                        chat.switchToRecommendedVisionModel()
                                    }
                                    .controlSize(.mini)
                                }
                            }
                            .font(.caption)
                            .padding(.horizontal, 10)
                            .padding(.vertical, 6)
                            .background(Color.primary.opacity(0.05), in: RoundedRectangle(cornerRadius: 8))
                        }
                    }
                    if let error = chat.localAttachmentError {
                        HStack(spacing: 6) {
                            Image(systemName: "exclamationmark.circle")
                                .foregroundStyle(.orange)
                                .accessibilityHidden(true)
                            Text(error)
                                .foregroundStyle(.secondary)
                            Spacer(minLength: 0)
                            Button {
                                chat.localAttachmentError = nil
                            } label: {
                                Label("Dismiss", systemImage: "xmark")
                                    .labelStyle(.iconOnly)
                                    .font(.caption2)
                            }
                            .buttonStyle(.plain)
                            .tip("Dismiss")
                        }
                        .font(.caption)
                    }
                }
            }
            if chat.voice.isListening {
                HStack(spacing: 8) {
                    VoiceLevelBars(level: chat.voice.level)
                    Text(chat.voice.statusTitle)
                        .font(.caption.weight(.medium))
                        .foregroundStyle(.secondary)
                    Spacer(minLength: 0)
                    Button("Stop") { chat.voice.stopDictation() }
                        .controlSize(.mini)
                }
                .padding(.horizontal, 10)
                .padding(.vertical, 5)
                .background(Color.red.opacity(0.08), in: Capsule())
                .overlay(Capsule().strokeBorder(Color.red.opacity(0.22), lineWidth: 0.75))
            } else if let voiceError = chat.voice.errorInfo {
                HStack(spacing: 6) {
                    Image(systemName: "mic.slash")
                        .foregroundStyle(.orange)
                        .accessibilityHidden(true)
                    Text(voiceError.message)
                        .foregroundStyle(.secondary)
                    Spacer(minLength: 0)
                    if let pane = voiceError.settingsPane {
                        Button(pane.buttonTitle) {
                            chat.voice.openSettings(pane)
                        }
                        .controlSize(.mini)
                    }
                    Button {
                        chat.voice.dismissError()
                    } label: {
                        Label("Dismiss", systemImage: "xmark")
                            .labelStyle(.iconOnly)
                            .font(.caption2)
                    }
                    .buttonStyle(.plain)
                    .tip("Dismiss")
                }
                .font(.caption)
            }
            if !llama, let cloudNotice = chat.cloudComposerNotice {
                HStack(spacing: 6) {
                    Image(systemName: "exclamationmark.shield.fill")
                        .foregroundStyle(.orange)
                        .accessibilityHidden(true)
                    Text(cloudNotice)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                    Spacer(minLength: 0)
                    Button {
                        chat.cloudComposerNotice = nil
                    } label: {
                        Label("Dismiss", systemImage: "xmark")
                            .labelStyle(.iconOnly)
                            .font(.caption2)
                    }
                    .buttonStyle(.plain)
                    .tip("Dismiss")
                }
                .font(.caption)
                .padding(.horizontal, 10)
                .padding(.vertical, 6)
                .background(Color.orange.opacity(0.10), in: RoundedRectangle(cornerRadius: 8))
            }
            // Clean prompt input bubble with integrated Local Voice + Review + Send/Stop button.
            HStack(alignment: .bottom, spacing: 8) {
                TextBox(
                    text: $chat.draft, label: label, maxHeight: 160, autofocus: true,
                    focusTrigger: FocusKey(selection: chat.selection, tick: chat.composerFocus),
                    submit: chat.submit,
                    onDropFiles: { urls in
                        if llama {
                            chat.attachLocalFiles(urls)
                        } else {
                            chat.cloudComposerNotice = Self.attachmentsStayHere
                        }
                    })
                    .overlay(alignment: .topLeading) {
                        if chat.draft.isEmpty {
                            Text(label)
                                .foregroundStyle(.tertiary)
                                .padding(.leading, 7)
                                .padding(.top, 6)
                                .allowsHitTesting(false)
                                .accessibilityHidden(true)
                        }
                    }
                VoiceMicButton(voice: chat.voice) {
                    chat.voice.toggleDictation(currentDraft: { chat.draft }) { updated in
                        chat.draft = updated
                    }
                }
                .padding(.bottom, 2)
                if !llama && !agent && !Chat.isBlank(chat.draft) {
                    Button {
                        chat.openDraftCloudReview()
                    } label: {
                        Image(systemName: "eye")
                            .font(.body.weight(.medium))
                            .foregroundStyle(.secondary)
                            .frame(width: 28, height: 28)
                            .contentShape(Circle())
                    }
                    .buttonStyle(.plain)
                    .hover(Circle())
                    .tip("Review cloud request — inspect destination, outgoing text, replacements, included context, and spending before sending.")
                    .accessibilityLabel("Review cloud request")
                    .padding(.bottom, 2)
                }
                if running || answering, let conversation {
                    Button("Stop", systemImage: "stop.fill") {
                        if llama { chat.stopAnswer(in: conversation.id) } else { chat.agent.stop(conversation.id) }
                    }
                    .buttonStyle(RoundButtonStyle())
                    .tip("Stop")
                    .keyboardShortcut(".", modifiers: .command)
                    .padding(.bottom, 2)
                } else {
                    let title = agent ? "Run" : llama ? "Ask" : sends ? "Send" : "Rewrite"
                    Button(title, systemImage: !agent && !llama && !sends ? "pencil.line" : "arrow.up") { chat.submit() }
                        .buttonStyle(RoundButtonStyle())
                        .tip(llama ? localAskTip ?? title : title)
                        .disabled(!chat.canSubmit)
                        .padding(.bottom, 2)
                }
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 8)
            .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 14))
            .overlay(
                RoundedRectangle(cornerRadius: 14)
                    .strokeBorder(
                        chat.voice.isListening
                            ? Color.red.opacity(0.6)
                            : (llama && isDroppingLocalFiles ? Color.accentColor : Color(nsColor: .separatorColor)),
                        lineWidth: (chat.voice.isListening || (llama && isDroppingLocalFiles)) ? 1.5 : 1)
            )
            .overlay(alignment: .center) {
                if llama && isDroppingLocalFiles {
                    Label("Drop PDFs, photos, audio/video, or files locally", systemImage: "paperclip")
                        .font(.caption.weight(.medium))
                        .padding(.horizontal, 10)
                        .padding(.vertical, 5)
                        .background(.regularMaterial, in: Capsule())
                        .allowsHitTesting(false)
                }
            }
            .contentShape(RoundedRectangle(cornerRadius: 14))
            .onTapGesture { chat.composerFocus += 1 }
            .onDrop(of: [.fileURL], isTargeted: $isDroppingLocalFiles) { providers in
                if llama {
                    return handleLocalFileDrop(providers)
                }
                chat.cloudComposerNotice = Self.attachmentsStayHere
                return false
            }

            // Clean contextual controls below the prompt input bubble.
            // Route / model selection lives in the single titlebar "Run on" selector.
            let showModeControls = conversation.map {
                $0.turns.isEmpty && chat.rewording?.conversation != $0.id && chat.autoStarting?.conversation != $0.id
            } ?? false
            let showTokenTor = mode == .token && !agent
            let showCoverToggle = mode == .v || (mode == .token && (agent || chat.settings.tokenTor))
            let setupRequirement = ModeSetupRequirement.evaluate(
                chat: chat, mode: mode, agent: agent, conversation: conversation)
            let showBottomRow = (showModeControls && chat.kind.hasAgent) || showTokenTor || showCoverToggle || setupRequirement != nil || llama || near || neverReword
                || (agent && chat.supervisor.phase == .running && (conversation.map(chat.startsFresh) == true || chat.runBlock(in: mode) != nil))
            if showBottomRow {
                HStack(spacing: 8) {
                    if showModeControls && chat.kind.hasAgent {
                        AgentPill(
                            isOn: Binding(
                                get: { chat.agentOn },
                                set: { newValue in
                                    chat.agentOn = newValue
                                    showAgentToast(enabled: newValue)
                                }))
                    }
                    if llama {
                        LocalComposeControls(
                            activeCount: chat.settings.activeLocalContextSummary.count,
                            supportsReasoningEffort: chat.localModelCapabilities.reasoningEffort,
                            effort: Binding(
                                get: { chat.settings.localReasoningEffort },
                                set: { chat.settings.localReasoningEffort = $0 }),
                            onAttachFiles: { pickLocalFiles(for: chat) },
                            onOpenLocalAccess: showLocalAccessSettings)
                    }
                    if showTokenTor {
                        CompactPrivacyToggleButton(
                            symbol: torSymbol,
                            label: "Tor",
                            isOn: chat.settings.tokenTor,
                            isActive: chat.settings.tokenTor && chat.supervisor.phase == .running,
                            isBusy: chat.settings.tokenTor && chat.supervisor.phase.state == .preparing,
                            tip: chat.settings.tokenTor
                                ? (chat.supervisor.phase == .running
                                    ? "Tor is ON — hides your IP from \(chat.usesVenice(for: conversation) ? "Venice" : "Boundless") (slower). Click to switch to direct HTTPS."
                                    : "Tor is ON (connects through Tor on Send). Click to switch to direct HTTPS.")
                                : "Tor is OFF — faster direct HTTPS (provider sees your IP). Click to route through Tor."
                        ) {
                            let next = !chat.settings.tokenTor
                            chat.settings.tokenTor = next
                            if next, chat.supervisor.phase != .running, chat.supervisor.phase.state != .preparing,
                                chat.rewordingDownload.state == .installed
                            {
                                chat.supervisor.send(.start)
                            }
                        }
                    }
                    if showCoverToggle {
                        CoverTrafficToggleButton(settings: chat.settings, supervisor: chat.supervisor)
                    }
                    if near {
                        NearSwitches(
                            settings: chat.settings, nearMode: chat.nearMode,
                            supervisor: chat.supervisor, download: chat.rewordingDownload)
                    }
                    if neverReword {
                        Image(systemName: "exclamationmark.triangle.fill")
                            .foregroundStyle(.orange)
                            .tip("Prompt rewriting is off — messages send as written.")
                            .accessibilityLabel("Prompt rewriting is off — messages send as written.")
                    } else if agent, let conversation, chat.supervisor.phase == .running, chat.startsFresh(conversation) {
                        Label("Starts fresh", systemImage: "info.circle")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .tip("The agent won't remember the earlier tasks here.")
                    }
                    Spacer(minLength: 0)
                    if let setupRequirement {
                        ModeSetupPill(
                            requirement: setupRequirement,
                            openFunds: { chat.showingWallet = true },
                            openNearSettings: showNearSettings,
                            openLocalModels: showLlamaSettings)
                    } else if agent, chat.supervisor.phase == .running, let block = chat.runBlock(in: mode) {
                        Text(block)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                        Button("Funds…") { chat.showingWallet = true }
                            .controlSize(.small)
                    }
                }
            }
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 12)
        .animation(reduceMotion ? nil : Motion.settle, value: chat.picks.details)
        .animation(reduceMotion ? nil : Motion.settle, value: agentToast)
        .onDisappear {
            agentToastTask?.cancel()
            chat.voice.stopAll()
        }
    }

    private func showAgentToast(enabled: Bool) {
        agentToastTask?.cancel()
        agentToast = enabled
        agentToastTask = Task {
            try? await Task.sleep(for: .seconds(2.2))
            guard !Task.isCancelled else { return }
            agentToast = nil
        }
    }

    private static let attachmentsStayHere =
        "Attachments stay on this Mac. Drop files in a \(Chat.Kind.llama.name) chat, or paste a text excerpt here."

    /// What Ask does while the Local model downloads.
    private var localAskTip: String? {
        if chat.waitingQuestion != nil, chat.downloadToWaitFor != nil {
            return "A question is already waiting for the download."
        }
        return chat.downloadToWaitFor == nil ? nil : "Asks once the download finishes."
    }

    private func handleLocalFileDrop(_ providers: [NSItemProvider]) -> Bool {
        let matching = providers.filter { $0.hasItemConformingToTypeIdentifier(UTType.fileURL.identifier) }
        guard !matching.isEmpty else { return false }
        Task {
            var urls: [URL] = []
            for provider in matching {
                if let url = await Self.loadFileURL(from: provider) {
                    urls.append(url)
                }
            }
            if !urls.isEmpty {
                chat.attachLocalFiles(urls)
            }
        }
        return true
    }

    private static func loadFileURL(from provider: NSItemProvider) async -> URL? {
        await withCheckedContinuation { continuation in
            provider.loadItem(forTypeIdentifier: UTType.fileURL.identifier, options: nil) { item, _ in
                if let data = item as? Data, let url = URL(dataRepresentation: data, relativeTo: nil) {
                    continuation.resume(returning: url)
                } else if let url = item as? URL {
                    continuation.resume(returning: url)
                } else if let nsurl = item as? NSURL, let url = nsurl as URL? {
                    continuation.resume(returning: url)
                } else {
                    continuation.resume(returning: nil)
                }
            }
        }
    }
}
