import CloakChat
import CloakControl
import CloakSupervisor
import SwiftUI

/// The top of an empty chat: the mode's mark in its colour, its name, the
/// model that will answer and one word for whether it can. A model served by
/// another app says so, with what Cloak can't check behind the info button.
/// The word gains a tick as a download lands.
private struct EmptyChatHeader: View {
    let mode: Chat.Kind
    let model: String
    let servedByAnotherApp: Bool
    let status: String
    let tone: Tone
    @State private var landed = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        VStack(spacing: 8) {
            Image(systemName: mode.symbol)
                .font(.title)
                .foregroundStyle(mode.tint)
                .accessibilityHidden(true)
            Text(mode.name)
                .font(.title3.weight(.semibold))
            HStack(spacing: 2) {
                Text(servedByAnotherApp ? "\(model) · served by another app" : model)
                if servedByAnotherApp {
                    InfoButton("Another app", note: "Cloak can't check what that app sends out.")
                }
            }
            .font(.callout)
            .foregroundStyle(.secondary)
            HStack(spacing: 6) {
                StatusPill(status, tone)
                if landed {
                    DoneTick()
                }
            }
        }
        .frame(maxWidth: .infinity)
        .padding(.top, 56)
        .padding(.bottom, 12)
        .animation(reduceMotion ? nil : Motion.settle, value: landed)
        .onChange(of: tone) { old, new in
            landed = old == .working && new == .ready
        }
    }
}

/// An empty chat, its own view so a download's progress redraws only it:
/// the mode, its model and whether it can answer; then the one way to make
/// it able to, or ways to begin; and, in Local, the offer of a better model.
struct EmptyChat: View {
    let chat: Chat
    let conversation: Conversation
    let mode: Chat.Kind
    let agent: Bool
    let showNearSettings: () -> Void
    let showLlamaSettings: () -> Void
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        let requirement = ModeSetupRequirement.evaluate(chat: chat, mode: mode, agent: agent, conversation: conversation)
        let needed = mode == .llama ? chat.neededLocalDownload : nil
        let better = mode == .llama ? chat.betterLocalDownload : nil
        let status = status(needed: needed, requirement: requirement)
        VStack(alignment: .leading, spacing: 16) {
            EmptyChatHeader(
                mode: mode, model: model(needed: needed),
                servedByAnotherApp: mode == .llama && chat.settings.externalLocalSelection != nil,
                status: status.text, tone: status.tone)
            if let needed {
                LocalOnboardingCard(chat: chat, download: needed)
                    .transition(.opacity)
            } else if let requirement {
                ModeSetupCard(
                    requirement: requirement,
                    openFunds: { chat.showingWallet = true },
                    openNearSettings: showNearSettings,
                    openLocalModels: showLlamaSettings)
            } else if !agent {
                StarterChips(chat: chat, mode: mode)
            }
            if let better {
                BetterModelCard(chat: chat, download: better)
                    .transition(.opacity)
            }
            if let notes = ReleaseNotes.current, chat.settings.releaseNotesSeen != notes.version {
                ReleaseNotesCard(notes: notes) { chat.settings.releaseNotesSeen = notes.version }
                    .transition(.opacity)
            }
        }
        .animation(reduceMotion ? nil : Motion.settle, value: needed == nil)
        .animation(reduceMotion ? nil : Motion.settle, value: better == nil)
        .animation(reduceMotion ? nil : Motion.settle, value: chat.settings.releaseNotesSeen)
    }

    /// The word for whether `mode` can answer.
    private func status(needed: ModelDownload?, requirement: ModeSetupRequirement?) -> (text: String, tone: Tone) {
        if mode == .llama {
            guard let needed else { return ("Ready", .ready) }
            guard needed.fits else { return ("Too large", .blocked) }
            if needed.state == .installed { return ("Not chosen", .off) }
            return needed.stateWord
        }
        return requirement.map { ($0.badge, $0.tone) } ?? ("Ready", .ready)
    }

    /// The model the first message goes to: in Local, the one the download
    /// card offers while none can answer.
    private func model(needed: ModelDownload?) -> String {
        let model =
            switch mode {
            case .llama:
                chat.settings.externalLocalSelection?.displayName ?? needed?.model.label
                    ?? chat.activeModelName(for: .llama, conversation: conversation)
            case .token:
                [chat.activeProviderName(for: mode, conversation: conversation), chat.activeModelName(for: mode, conversation: conversation)]
                    .compactMap(\.self).joined(separator: " · ")
            case .near, .v:
                chat.activeModelName(for: mode, conversation: conversation)
            }
        return agent ? "\(Chat.Kind.agentName) · \(model)" : model
    }
}

/// Local's way to its first answer while no model can give one: the
/// download that answer needs (`Chat.neededLocalDownload`), its progress and
/// a notice when it finishes. A Mac too small for it is offered NEAR AI.
private struct LocalOnboardingCard: View {
    let chat: Chat
    let download: ModelDownload
    @State private var confirmingCancel = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        Card {
            if download.fits {
                downloadRows
            } else {
                tooSmallRows
            }
        }
        .padding(.top, 8)
        .animation(reduceMotion ? nil : Motion.settle, value: download.isUnderWay)
        .animation(reduceMotion ? nil : Motion.settle, value: line)
        .task { await Notifier.shared.refresh() }
        .confirmationDialog("Cancel download", isPresented: $confirmingCancel) {
            Button("Cancel Download", role: .destructive) { download.cancel() }
            Button("Keep Downloading", role: .cancel) {}
        } message: {
            Text("What has downloaded so far is deleted from this Mac.")
        }
    }

    private var downloadRows: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(alignment: .firstTextBaseline, spacing: 6) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(download.model.label)
                        .font(.headline)
                    Text(line)
                        .font(.callout)
                        .foregroundStyle(.secondary)
                        .monospacedDigit()
                        .contentTransition(.numericText())
                        .fixedSize(horizontal: false, vertical: true)
                }
                if let source = download.model.repositoryURL {
                    InfoButton("Source", hint: "Where the model comes from") {
                        VStack(alignment: .leading, spacing: 8) {
                            Text("Cloak downloads \(download.model.label) from Hugging Face and checks every file before using it.")
                            Link("Open on Hugging Face", destination: source)
                        }
                        .font(.callout)
                        .fixedSize(horizontal: false, vertical: true)
                        .padding(14)
                        .frame(width: 300, alignment: .leading)
                    }
                }
            }
            if download.isUnderWay || (download.done > 0 && download.state != .installed) {
                ProgressView(value: Double(download.done), total: Double(max(download.total, 1)))
                    .accessibilityLabel("Downloading \(download.model.label)")
                    .accessibilityValue(DownloadSection.progress(download))
                    .transition(.opacity)
            }
            if let note = DownloadSection.note(download) {
                Label(note, systemImage: "exclamationmark.circle.fill")
                    .symbolRenderingMode(.multicolor)
                    .font(.callout)
                    .foregroundStyle(.secondary)
            } else if !download.isUnderWay, download.state != .installed, let block = download.blocked {
                Text(DownloadSection.text(block))
                    .font(.callout)
                    .foregroundStyle(.secondary)
            }
            HStack(spacing: 10) {
                if download.isUnderWay {
                    Button("Pause") { download.pause() }
                    Button("Cancel") { confirmingCancel = true }
                    Spacer(minLength: 0)
                    notifyControl
                } else {
                    Button(download.state == .installed ? "Use" : download.done > 0 ? "Continue" : "Download") {
                        chat.downloadNeededLocalModel()
                    }
                        .buttonStyle(.borderedProminent)
                        .disabled(download.blocked != nil)
                    if download.hasPartials {
                        Button("Cancel") { confirmingCancel = true }
                    }
                    Spacer(minLength: 0)
                }
            }
        }
    }

    /// Size, progress, or what to do while the download runs.
    private var line: String {
        if download.state == .installed {
            return "\(DownloadSection.text(download.total)) · already on this Mac"
        }
        guard download.isUnderWay || download.done > 0 else {
            return "\(DownloadSection.text(download.total)) download, then it works offline."
        }
        let progress = DownloadSection.progress(download)
        guard download.isUnderWay, chat.downloadToWaitFor === download, chat.waitingQuestion == nil else { return progress }
        return "\(progress). Ask now and it sends when ready."
    }

    /// Asks for notices only from this press, and only while undecided.
    @ViewBuilder private var notifyControl: some View {
        if chat.settings.notifyWhenReady {
            switch Notifier.shared.permission {
            case .undecided:
                Button("Notify me") { Task { await Notifier.shared.ask() } }
            case .allowed:
                StatusPill("Will notify", .ready)
            case .refused, .unavailable:
                EmptyView()
            }
        }
    }

    private var tooSmallRows: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("This Mac can't run a local model.")
                .font(.callout)
                .foregroundStyle(.secondary)
            if chat.settings.securityProfile.allowsNear {
                Button("Use \(Chat.Kind.near.name)") { chat.selectMode(.near) }
                    .buttonStyle(.borderedProminent)
            }
        }
    }
}

/// Ways to begin an empty chat that can answer. Each fills the box and puts
/// the cursor there; nothing is sent. Summarise also opens the file picker,
/// so only in Local, whose chats read files on this Mac.
private struct StarterChips: View {
    let chat: Chat
    let mode: Chat.Kind

    private struct Starter {
        let title: String
        let symbol: String
        let text: String
        var attaches = false
    }

    private static let starters = [
        Starter(
            title: "Summarise a document", symbol: "doc.text", text: "Summarise this document in five bullet points.",
            attaches: true),
        Starter(title: "Draft a reply", symbol: "arrowshape.turn.up.left", text: "Draft a short, friendly reply to this message:\n\n"),
        Starter(title: "Explain something", symbol: "lightbulb", text: "Explain this to me simply:\n\n"),
        Starter(title: "Plan my week", symbol: "calendar", text: "Help me plan my week. Here is what I need to get done:\n\n"),
    ]

    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        let blank = Chat.isBlank(chat.draft)
        VStack {
            if blank {
                grid
                    .transition(.opacity)
            }
        }
        .animation(reduceMotion ? nil : Motion.quick, value: blank)
    }

    private var grid: some View {
        LazyVGrid(columns: [GridItem(.adaptive(minimum: 190), spacing: 8, alignment: .leading)], alignment: .leading, spacing: 8) {
            ForEach(Self.starters.filter { !$0.attaches || mode == .llama }, id: \.title) { starter in
                Button {
                    chat.draft = starter.text
                    chat.composerFocus += 1
                    if starter.attaches { pickLocalFiles(for: chat) }
                } label: {
                    Label(starter.title, systemImage: starter.symbol)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                .buttonStyle(.bordered)
                .buttonBorderShape(.roundedRectangle(radius: 10))
                .controlSize(.large)
                .accessibilityLabel(starter.title)
                .accessibilityHint(starter.attaches ? "Fills in the message and opens the file picker" : "Fills in the message")
            }
        }
        .padding(.top, 4)
    }
}

/// The quiet offer of a better Local model once the starter answers and the
/// larger one fits (`Chat.betterLocalDownload`): Download, then Switch once
/// it is in place. Nothing switches without that press; closing it is
/// remembered.
private struct BetterModelCard: View {
    let chat: Chat
    let download: ModelDownload
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        let installed = download.state == .installed
        Card {
            HStack(alignment: .center, spacing: 10) {
                if installed {
                    DoneTick()
                }
                VStack(alignment: .leading, spacing: 2) {
                    HStack(spacing: 6) {
                        Text(installed ? download.model.label : "Better answers")
                            .font(.headline)
                        if installed {
                            StatusPill("Ready", .ready)
                        }
                    }
                    if !installed {
                        Text(
                            download.isUnderWay || download.done > 0
                                ? DownloadSection.progress(download)
                                : "\(download.model.label) · \(DownloadSection.text(download.total))"
                        )
                        .font(.callout)
                        .foregroundStyle(.secondary)
                        .monospacedDigit()
                    }
                }
                Spacer(minLength: 8)
                if installed {
                    Button("Switch") { chat.chooseLocalModel(download) }
                        .buttonStyle(.borderedProminent)
                } else if download.isUnderWay {
                    Button("Pause") { download.pause() }
                } else {
                    Button(download.done > 0 ? "Continue" : "Download") { download.start() }
                        .disabled(download.blocked != nil)
                }
                Button {
                    chat.settings.betterModelOfferClosed = true
                } label: {
                    Image(systemName: "xmark")
                        .foregroundStyle(.secondary)
                        .frame(width: 22, height: 22)
                        .contentShape(Circle())
                }
                .buttonStyle(.plain)
                .hover(Circle())
                .tip("Close")
                .accessibilityLabel("Close")
            }
            if download.isUnderWay {
                ProgressView(value: Double(download.done), total: Double(max(download.total, 1)))
                    .accessibilityLabel("Downloading \(download.model.label)")
                    .accessibilityValue(DownloadSection.progress(download))
                    .transition(.opacity)
            }
            if let note = DownloadSection.note(download) {
                Label(note, systemImage: "exclamationmark.circle.fill")
                    .symbolRenderingMode(.multicolor)
                    .font(.callout)
                    .foregroundStyle(.secondary)
            } else if !installed, !download.isUnderWay, let block = download.blocked {
                Text(DownloadSection.text(block))
                    .font(.callout)
                    .foregroundStyle(.secondary)
            }
        }
        .animation(reduceMotion ? nil : Motion.settle, value: download.isUnderWay)
        .animation(reduceMotion ? nil : Motion.settle, value: installed)
    }
}

/// This release's news, in an empty chat until closed: once per release,
/// and never on a new install (`AppSettings.releaseNotesSeen`).
private struct ReleaseNotesCard: View {
    let notes: ReleaseNotes
    let close: () -> Void

    var body: some View {
        Card {
            HStack(alignment: .center, spacing: 6) {
                Text("Version \(notes.version)")
                    .font(.headline)
                StatusPill("Updated", .ready)
                Spacer(minLength: 8)
                Button(action: close) {
                    Image(systemName: "xmark")
                        .foregroundStyle(.secondary)
                        .frame(width: 22, height: 22)
                        .contentShape(Circle())
                }
                .buttonStyle(.plain)
                .hover(Circle())
                .tip("Close")
                .accessibilityLabel("Close")
            }
            ReleaseNotesLines(notes: notes)
                .font(.callout)
        }
    }
}
