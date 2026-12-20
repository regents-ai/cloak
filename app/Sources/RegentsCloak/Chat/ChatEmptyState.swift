import CloakChat
import CloakControl
import CloakSupervisor
import SwiftUI

private struct EmptyChatHeader: View {
    let mode: Chat.Kind; var providerLogo: SettingsView.CloudProviderTab? = nil; let model: String
    let servedByAnotherApp: Bool; let status: String; let tone: Tone
    @State private var landed = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        VStack(spacing: 5) {
            if let providerLogo { CloudProviderLogo(provider: providerLogo, size: 24) }
            else { Image(systemName: mode.symbol).font(.title2).foregroundStyle(mode.tint).accessibilityHidden(true) }
            Text(mode.name).font(.title3.weight(.semibold))
            HStack(spacing: 2) {
                Text(servedByAnotherApp ? "\(model) · served by another app" : model)
                if servedByAnotherApp { InfoButton("Another app", note: "Cloak can't check what that app sends out.") }
            }.font(.callout).foregroundStyle(.secondary)
            if tone != .ready || landed {
                HStack(spacing: 6) {
                    if tone != .ready { StatusPill(status, tone) }
                    if landed { DoneTick() }
                }
            }
        }
        .frame(maxWidth: .infinity).padding(.top, 6).padding(.bottom, 2)
        .animation(reduceMotion ? nil : Motion.settle, value: landed)
        .onChange(of: tone) { old, new in landed = old == .working && new == .ready }
    }
}

struct EmptyChat: View {
    let chat: Chat; let conversation: Conversation; let mode: Chat.Kind; let agent: Bool
    let showNearSettings: () -> Void; let showLlamaSettings: () -> Void; var showPhonePairing: () -> Void = {}
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        let requirement = ModeSetupRequirement.evaluate(chat: chat, mode: mode, agent: agent, conversation: conversation)
        let needed = mode == .llama ? chat.neededLocalDownload : nil
        let better = mode == .llama ? chat.betterLocalDownload : nil
        let status = status(needed: needed, requirement: requirement)
        VStack(alignment: .leading, spacing: 10) {
            EmptyChatHeader(
                mode: mode, providerLogo: CloudProviderLogo.forChat(kind: mode, providerName: chat.activeProviderName(for: mode, conversation: conversation)),
                model: model(needed: needed), servedByAnotherApp: mode == .llama && chat.settings.externalLocalSelection != nil,
                status: status.text, tone: status.tone)
            if let needed {
                if chat.waitingQuestion?.conversation != conversation.id {
                    LocalOnboardingCard(chat: chat, download: needed, showLlamaSettings: showLlamaSettings).transition(.opacity)
                }
            } else if let requirement {
                ModeSetupCard(requirement: requirement, openFunds: { chat.showingWallet = true }, openNearSettings: showNearSettings, openLocalModels: showLlamaSettings)
            } else if !agent { StarterChips(chat: chat, mode: mode) }
            if let better { BetterModelCard(chat: chat, download: better).transition(.opacity) }
            if !chat.settings.trioOnboardingClosed, chat.phone.state.name == nil {
                ConnectTrioCard(
                    hasPendingPhone: chat.phone.state.pending != nil, onPairPhone: showPhonePairing,
                    onConnectWeb: { AppDelegate.current?.showSettings(on: .general) }, onDismiss: { chat.settings.trioOnboardingClosed = true }
                ).transition(.opacity)
            }
            if let notes = ReleaseNotes.current, chat.settings.releaseNotesSeen != notes.version {
                ReleaseNotesCard(notes: notes) { chat.settings.releaseNotesSeen = notes.version }.transition(.opacity)
            }
        }
        .animation(reduceMotion ? nil : Motion.settle, value: needed == nil)
        .animation(reduceMotion ? nil : Motion.settle, value: better == nil)
        .animation(reduceMotion ? nil : Motion.settle, value: chat.settings.trioOnboardingClosed)
        .animation(reduceMotion ? nil : Motion.settle, value: chat.settings.releaseNotesSeen)
    }

    private func status(needed: ModelDownload?, requirement: ModeSetupRequirement?) -> (text: String, tone: Tone) {
        if mode == .llama {
            guard let needed else {
                if chat.settings.externalLocalSelection == nil, let model = chat.answerDownload {
                    return model.chatStatus(chat.supervisor, unfiltered: chat.settings.unfilteredLocal)
                }
                return ("Ready", .ready)
            }
            guard needed.fits else { return ("Too large", .blocked) }
            return needed.state == .installed ? ("Not chosen", .off) : needed.stateWord
        }
        return requirement.map { ($0.badge, $0.tone) } ?? ("Ready", .ready)
    }

    private func model(needed: ModelDownload?) -> String {
        let model = switch mode {
        case .llama: chat.settings.externalLocalSelection?.displayName ?? needed?.model.label ?? chat.activeModelName(for: .llama, conversation: conversation)
        case .token: [chat.activeProviderName(for: mode, conversation: conversation), chat.activeModelName(for: mode, conversation: conversation)].compactMap(\.self).joined(separator: " · ")
        case .near, .v: chat.activeModelName(for: mode, conversation: conversation)
        }
        return agent ? "\(Chat.Kind.agentName) · \(model)" : model
    }
}

private struct LocalOnboardingCard: View {
    let chat: Chat; let download: ModelDownload; let showLlamaSettings: () -> Void
    @State private var confirmingCancel = false
    @State private var blockedDownload: (label: String, resume: () -> Void)?
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    private func guardDownload(label: String, action: @escaping () -> Void) {
        guard chat.settings.effectiveSecurityProfile.allowsDirectModelDownloads else {
            blockedDownload = (label, action)
            return
        }
        blockedDownload = nil
        action()
    }

    var body: some View {
        Card {
            if download.fits { downloadRows } else {
                VStack(alignment: .leading, spacing: 12) {
                    Text("This Mac can't run a local model.").font(.callout).foregroundStyle(.secondary)
                    if chat.settings.effectiveSecurityProfile.allowsNear { Button("Use \(Chat.Kind.near.name)") { chat.selectMode(.near) }.buttonStyle(.cloakProminent) }
                }
            }
        }
        .padding(.top, 8).animation(reduceMotion ? nil : Motion.settle, value: download.isUnderWay)
        .task { await Notifier.shared.refresh() }
        .confirmationDialog("Cancel download", isPresented: $confirmingCancel) {
            Button("Cancel Download", role: .destructive) { download.cancel() }; Button("Keep Files", role: .cancel) {}
        } message: { Text("Cloak discards partial files and keeps completed files.") }
    }

    private var downloadRows: some View {
        let isRecommended = download.model.name == chat.recommendedLocalDownload.model.name
        let alternatives = (download.state == .stopped(nil) && !download.hasPartials && download.done == 0)
            ? chat.recommendedLocalDownloads.filter { $0 !== download && $0.fits && $0.state != .installed && !$0.isUnderWay }
            : []
        return VStack(alignment: .leading, spacing: 12) {
            HStack(alignment: .firstTextBaseline, spacing: 6) {
                VStack(alignment: .leading, spacing: 2) {
                    HStack(spacing: 6) {
                        Text(download.model.label).font(.headline)
                        if isRecommended && download.state != .installed { StatusPill("Recommended", .ready) }
                    }
                    Text(line).font(.callout).foregroundStyle(.secondary).monospacedDigit()
                        .fixedSize(horizontal: false, vertical: true)
                }
                if let source = download.model.repositoryURL {
                    InfoButton("Source", hint: "Where the model comes from") {
                        VStack(alignment: .leading, spacing: 8) {
                            Text("Cloak downloads \(download.model.label) from Hugging Face and checks every file before using it.")
                            Link("Open on Hugging Face", destination: source)
                        }.font(.callout).fixedSize(horizontal: false, vertical: true).padding(14).frame(width: 300, alignment: .leading)
                    }
                }
            }
            ModelDownloadStatusFooter(download: download, showPartialProgress: true)
            if let blocked = blockedDownload, !download.isUnderWay {
                InlineDownloadModeBar(
                    settings: chat.settings,
                    targetLabel: blocked.label,
                    onContinue: {
                        let resume = blocked.resume
                        blockedDownload = nil
                        resume()
                    },
                    onDismiss: { blockedDownload = nil }
                )
            }
            HStack(spacing: 10) {
                if download.isUnderWay {
                    Button("Pause") { download.pause() }; Button("Cancel") { confirmingCancel = true }; Spacer(minLength: 0)
                    if chat.settings.notifyWhenReady {
                        if Notifier.shared.permission == .undecided { Button("Notify me") { Task { await Notifier.shared.ask() } } }
                        else if Notifier.shared.permission == .allowed { StatusPill("Will notify", .ready) }
                    }
                } else {
                    Button(download.state == .installed ? "Use" : download.resumeTitle) {
                        if download.state == .installed { chat.downloadNeededLocalModel() }
                        else { guardDownload(label: download.model.label) { chat.downloadNeededLocalModel() } }
                    }.buttonStyle(.cloakProminent).disabled(download.state != .installed && download.blocked != nil)
                    if download.hasPartials || download.state == .stopped(.paused) { Button("Cancel") { confirmingCancel = true } }
                    Spacer(minLength: 0)
                    Button("More Models…") { showLlamaSettings() }.buttonStyle(.link).font(.callout)
                }
            }
            if !alternatives.isEmpty {
                Divider().opacity(0.5)
                ForEach(alternatives, id: \.model.name) { alt in
                    HStack(spacing: 10) {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(alt.model.label).font(.callout.weight(.semibold))
                            Text("Also recommended · \(DownloadSection.text(alt.total))").font(.caption).foregroundStyle(.secondary).monospacedDigit()
                            ModelSources(download: alt)
                        }
                        Spacer(minLength: 8)
                        Button(alt.resumeTitle) {
                            guardDownload(label: alt.model.label) {
                                chat.chooseLocalModel(alt)
                                alt.start()
                            }
                        }
                        .controlSize(.small).disabled(alt.blocked != nil)
                    }
                }
            }
        }
    }

    private var line: String {
        if download.state == .installed { return "\(DownloadSection.text(download.total)) · already on this Mac" }
        guard download.isUnderWay || download.done > 0 || download.hasPartials || download.state == .stopped(.paused) else {
            return "\(DownloadSection.text(download.total)) download for \(MacHardwareProfile.current.summaryBadge), then it works offline."
        }
        let progress = DownloadSection.progress(download)
        guard download.isUnderWay, chat.downloadToWaitFor === download, chat.waitingQuestion == nil else { return progress }
        return "\(progress). Ask now and it sends when ready."
    }
}

private struct StarterChips: View {
    let chat: Chat; let mode: Chat.Kind
    private struct Starter { let title, symbol, text: String; var attaches = false }
    private static let starters = [
        Starter(title: "Summarise a document", symbol: "doc.text", text: "Summarise this document in five bullet points.", attaches: true),
        Starter(title: "Draft a reply", symbol: "arrowshape.turn.up.left", text: "Draft a short, friendly reply to this message:\n\n"),
        Starter(title: "Explain something", symbol: "lightbulb", text: "Explain this to me simply:\n\n"),
        Starter(title: "Plan my week", symbol: "calendar", text: "Help me plan my week. Here is what I need to get done:\n\n"),
    ]
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        let blank = Chat.isBlank(chat.draft)
        VStack {
            if blank {
                LazyVGrid(columns: [GridItem(.adaptive(minimum: 190), spacing: 8, alignment: .leading)], alignment: .leading, spacing: 8) {
                    ForEach(Self.starters.filter { !$0.attaches || mode == .llama }, id: \.title) { s in
                        Button {
                            chat.draft = s.text; chat.composerFocus += 1; if s.attaches { pickLocalFiles(for: chat) }
                        } label: { Label(s.title, systemImage: s.symbol).frame(maxWidth: .infinity, alignment: .leading) }
                        .buttonStyle(.cloakPush).buttonBorderShape(.roundedRectangle(radius: 10)).controlSize(.large)
                        .accessibilityLabel(s.title).accessibilityHint(s.attaches ? "Fills in the message and opens the file picker" : "Fills in the message")
                    }
                }.padding(.top, 4).transition(.opacity)
            }
        }.animation(reduceMotion ? nil : Motion.quick, value: blank)
    }
}

private struct BetterModelCard: View {
    let chat: Chat; let download: ModelDownload
    @State private var showModeBar = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        let installed = download.state == .installed
        Card {
            if showModeBar && !installed && !download.isUnderWay {
                InlineDownloadModeBar(
                    settings: chat.settings,
                    targetLabel: download.model.label,
                    onContinue: {
                        showModeBar = false
                        download.start()
                    },
                    onDismiss: { showModeBar = false }
                )
            }
            HStack(spacing: 10) {
                if installed { DoneTick() }
                VStack(alignment: .leading, spacing: 2) {
                    Text(installed ? download.model.label : "Better answers").font(.headline)
                    if !installed {
                        Text(download.isUnderWay || download.done > 0 ? DownloadSection.progress(download) : "\(download.model.label) · \(DownloadSection.text(download.total))")
                            .font(.callout).foregroundStyle(.secondary).monospacedDigit()
                    }
                }
                Spacer(minLength: 8)
                if installed { Button("Switch") { chat.chooseLocalModel(download) }.buttonStyle(.cloakProminent) }
                else if download.isUnderWay { Button("Pause") { download.pause() } }
                else {
                    Button(download.resumeTitle) {
                        if chat.settings.effectiveSecurityProfile.allowsDirectModelDownloads {
                            showModeBar = false
                            download.start()
                        } else {
                            showModeBar = true
                        }
                    }.disabled(download.blocked != nil)
                }
                CloseXButton { chat.settings.betterModelOfferClosed = true }
            }
            ModelDownloadStatusFooter(download: download, showPartialProgress: false)
        }
        .animation(reduceMotion ? nil : Motion.settle, value: download.isUnderWay).animation(reduceMotion ? nil : Motion.settle, value: installed)
    }
}

private struct ConnectTrioCard: View {
    let hasPendingPhone: Bool; let onPairPhone: () -> Void; let onConnectWeb: () -> Void; let onDismiss: () -> Void
    var body: some View {
        Card {
            VStack(alignment: .leading, spacing: 10) {
                HStack(spacing: 8) {
                    Image(systemName: "laptopcomputer.and.iphone").font(.callout.weight(.semibold)).foregroundStyle(Color.accentColor).accessibilityHidden(true)
                    Text("Connect iPhone & regents.sh").font(.headline); StatusPill("Optional", .off); Spacer(minLength: 8); CloseXButton(action: onDismiss)
                }
                Text("Pair Regents Mobile on iPhone and optionally link your regents.sh account to hand off local chats, stream this Mac’s models away from home, and co-sign with Face ID.")
                    .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                HStack(spacing: 8) {
                    Button(hasPendingPhone ? "Approve iPhone…" : "Pair iPhone…", action: onPairPhone).buttonStyle(.cloakProminent)
                    Button("Connect regents.sh…", action: onConnectWeb).buttonStyle(.cloakPush); Spacer(minLength: 0)
                }
            }
        }
    }
}

private struct ReleaseNotesCard: View {
    let notes: ReleaseNotes; let close: () -> Void
    var body: some View {
        Card {
            HStack(spacing: 6) { Text("Version \(notes.version)").font(.headline); StatusPill("Updated", .ready); Spacer(minLength: 8); CloseXButton(action: close) }
            ReleaseNotesLines(notes: notes).font(.callout)
        }
    }
}

private struct ModelDownloadStatusFooter: View {
    let download: ModelDownload
    let showPartialProgress: Bool

    var body: some View {
        let installed = download.state == .installed
        if download.preparationLabel == nil, download.total > 0,
           download.isUnderWay || (showPartialProgress && !installed && (download.hasPartials || download.done > 0)) {
            ProgressView(value: Double(download.done), total: Double(max(download.total, 1)))
                .accessibilityLabel("Downloading \(download.model.label)").accessibilityValue(DownloadSection.progress(download)).transition(.opacity)
        }
        if !installed { ModelSources(download: download) }
        if let note = DownloadSection.note(download) {
            Label(note, systemImage: "exclamationmark.circle.fill").symbolRenderingMode(.multicolor).font(.callout).foregroundStyle(.secondary)
        } else if !installed, !download.isUnderWay, let block = download.blocked {
            Text(DownloadSection.text(block)).font(.callout).foregroundStyle(.secondary)
        }
    }
}

private struct CloseXButton: View {
    let action: () -> Void
    var body: some View {
        Button(action: action) { Image(systemName: "xmark").foregroundStyle(.secondary).frame(width: 22, height: 22).contentShape(Circle()) }
            .buttonStyle(.plain).hover(Circle()).tip("Close").accessibilityLabel("Close")
    }
}
