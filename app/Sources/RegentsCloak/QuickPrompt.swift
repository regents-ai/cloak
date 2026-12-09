import AppKit
import Carbon.HIToolbox
import CloakChat
import CloakDoor
import CloakSupervisor
import Observation
import SwiftUI

enum QuickBarRoute: String, Equatable, Sendable { case local, privateCloud }

struct QuickBarLocalModelOption: Equatable, Sendable, Identifiable {
    let id, label: String; let pinned: Bool
}

struct QuickBarCapabilities: Equatable, Sendable {
    let hasLocalModel: Bool
    let isDownloadingLocalModel: Bool
    let recommendedLocalModelTitle: String
    let privateCloudProvider: String?
    let appleFoundationReady: Bool
    let localModels: [QuickBarLocalModelOption]
    let selectedLocalModelID: String?

    init(
        hasLocalModel: Bool, isDownloadingLocalModel: Bool, recommendedLocalModelTitle: String,
        privateCloudProvider: String?, appleFoundationReady: Bool = false,
        localModels: [QuickBarLocalModelOption] = [], selectedLocalModelID: String? = nil
    ) {
        self.hasLocalModel = hasLocalModel; self.isDownloadingLocalModel = isDownloadingLocalModel
        self.recommendedLocalModelTitle = recommendedLocalModelTitle; self.privateCloudProvider = privateCloudProvider
        self.appleFoundationReady = appleFoundationReady; self.localModels = localModels; self.selectedLocalModelID = selectedLocalModelID
    }

    static let localOnlyDefault = QuickBarCapabilities(hasLocalModel: false, isDownloadingLocalModel: false, recommendedLocalModelTitle: "Inkling 2 Mini", privateCloudProvider: nil, appleFoundationReady: false)
}

struct QuickBarAnswer: Equatable, Sendable {
    let text: String; let route: QuickBarRoute; let providerLabel: String?
    let scrubbedSecretCount: Int; let usage: CloudUsageReceipt?

    init(text: String, route: QuickBarRoute, providerLabel: String?, scrubbedSecretCount: Int, usage: CloudUsageReceipt? = nil) {
        self.text = text; self.route = route; self.providerLabel = providerLabel
        self.scrubbedSecretCount = scrubbedSecretCount; self.usage = usage
    }
}

@MainActor
@Observable
final class QuickPrompt {
    typealias InstantAnswerHandler = @MainActor (
        _ prompt: String, _ route: QuickBarRoute,
        _ onStage: @escaping @Sendable (LocalAnswerStage) -> Void,
        _ onPartial: @escaping @Sendable (String) -> Void
    ) async throws -> QuickBarAnswer?

    private(set) var refusal: String?
    @ObservationIgnored private let settings: AppSettings
    @ObservationIgnored private let hotKey = HotKey()
    @ObservationIgnored private var madePanel: QuickBarPanel?
    @ObservationIgnored private var madeHosting: NSHostingController<QuickBarView>?
    @ObservationIgnored private var lastRestingSize: NSSize?
    @ObservationIgnored private let state = QuickBarState()
    @ObservationIgnored private let voice = LocalVoice()
    @ObservationIgnored private let capabilities: @MainActor () -> QuickBarCapabilities
    @ObservationIgnored private let startRecommendedDownload: @MainActor () -> Void
    @ObservationIgnored private let openLocalModels: @MainActor () -> Void
    @ObservationIgnored private let hand: (String) -> Void
    @ObservationIgnored private let instantAnswer: InstantAnswerHandler?
    @ObservationIgnored private var answerTask: Task<Void, Never>?
    @ObservationIgnored private var answerGeneration: UInt64 = 0
    @ObservationIgnored private var resizeTask: Task<Void, Never>?
    @ObservationIgnored private var presentedAt: ContinuousClock.Instant?

    private var panel: QuickBarPanel { ensurePanel().0 }
    private var hosting: NSHostingController<QuickBarView> { ensurePanel().1 }

    init(
        settings: AppSettings, capabilities: @escaping @MainActor () -> QuickBarCapabilities,
        startRecommendedDownload: @escaping @MainActor () -> Void, openLocalModels: @escaping @MainActor () -> Void,
        instantAnswer: InstantAnswerHandler?, hand: @escaping (String) -> Void
    ) {
        self.settings = settings; self.capabilities = capabilities
        self.startRecommendedDownload = startRecommendedDownload; self.openLocalModels = openLocalModels
        self.instantAnswer = instantAnswer; self.hand = hand
        hotKey.pressed = { [unowned self] in toggle() }
        if let shortcut = settings.shortcut, !hotKey.register(shortcut) {
            refusal = "macOS didn't accept \(shortcut.title). Choose another."
        }
    }

    private func ensurePanel() -> (QuickBarPanel, NSHostingController<QuickBarView>) {
        if let madePanel, let madeHosting { return (madePanel, madeHosting) }
        let panel = QuickBarPanel()
        let hosting = NSHostingController(rootView: QuickBarView(
            state: state, voice: voice,
            onSubmitInline: { [weak self] in self?.submit(openInChat: false) },
            onSubmitChat: { [weak self] in self?.submit(openInChat: true) },
            onToggleClipboard: { [weak self] in self?.toggleClipboardAttachment() },
            onToggleFolderSearch: { [weak self] in self?.toggleFolderSearch() },
            onToggleAIProfile: { [weak self] in self?.toggleAIProfile() },
            onSaveToInbox: { [weak self] in self?.saveInputToPrivateInbox() },
            onSaveAnswerToInbox: { [weak self] in self?.saveAnswerToPrivateInbox() },
            onScrubClipboard: { [weak self] in self?.scrubClipboardDirectly() },
            onSelectRoute: { [weak self] in self?.selectRoute($0) },
            onSelectLocalModel: { [weak self] id in self?.settings.selectExternalLocal(nil); self?.settings.answerModel = id; if let self { self.state.capabilities = self.capabilities() } },
            onDownloadLocalModel: { [weak self] in self?.triggerRecommendedLocalDownload() },
            onOpenLocalModels: { [weak self] in self?.dismiss(); self?.openLocalModels() },
            onApplyPreset: { [weak self] in self?.applyQuickAction($0) },
            onCopyAnswer: { [weak self] in self?.copyAnswerAndDismiss() },
            onStopAnswer: { [weak self] in self?.stopAnswering() }))
        hosting.sizingOptions = [.preferredContentSize]
        hosting.view.wantsLayer = true; hosting.view.layer?.backgroundColor = NSColor.clear.cgColor
        let glass = NSGlassEffectView()
        glass.cornerRadius = 18; glass.wantsLayer = true
        glass.layer?.cornerRadius = 18; glass.layer?.cornerCurve = .continuous; glass.layer?.masksToBounds = true
        glass.contentView = hosting.view
        panel.contentView = glass
        panel.onResignKey = { [weak self] in
            guard let self else { return }
            if let presentedAt = self.presentedAt, presentedAt.duration(to: .now) < .milliseconds(350) { return }
            if !self.voice.isListening && !self.state.isAnswering && self.answerTask == nil { self.dismiss() }
        }
        panel.onEscape = { [weak self] in self?.dismiss() }
        madePanel = panel; madeHosting = hosting
        return (panel, hosting)
    }

    func choose(_ shortcut: Shortcut?) {
        guard let shortcut else { hotKey.clear(); refusal = nil; settings.shortcut = nil; return }
        guard shortcut != settings.shortcut || !hotKey.holds else { refusal = nil; return }
        guard hotKey.register(shortcut) else {
            refusal = switch (settings.shortcut, hotKey.holds) {
            case (let kept?, true): "macOS didn't accept \(shortcut.title). \(kept.title) is still the shortcut."
            case (let kept?, false): "macOS didn't accept \(shortcut.title) or \(kept.title). Choose another."
            case (nil, _): "macOS didn't accept \(shortcut.title). Choose another."
            }
            return
        }
        refusal = nil; settings.shortcut = shortcut
    }

    func warmPanel() { _ = ensurePanel() }
    func toggle() { if madePanel?.isVisible == true { dismiss() } else { present() } }
    func present() { present(withAttachedContext: nil, autoPrompt: nil) }

    func present(withAttachedContext attachedText: String?, autoPrompt: String?) {
        presentedAt = .now; state.notice = nil; state.errorText = nil
        let caps = capabilities(); state.capabilities = caps
        state.approvedFolderCount = settings.localApprovedFolders.count
        if state.approvedFolderCount == 0 { state.searchFoldersEnabled = false }
        let profile = PortableAIProfileStore.shared.load()
        state.profileApprovedCount = profile.approvedCount
        state.useAIProfile = profile.approvedCount > 0 && settings.localUseAIProfile && !settings.localSharedProfileCategories.isEmpty
        if caps.privateCloudProvider == nil { state.route = .local } else if !caps.hasLocalModel { state.route = .privateCloud }
        if let attachedText, !attachedText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            let capped = String(attachedText.trimmingCharacters(in: .whitespacesAndNewlines).prefix(12_000))
            state.attachedClipboard = capped; state.attachedLabel = "Selection"
            state.clipboardSecretKinds = ClipboardSecretGuard.detectKinds(in: capped)
        } else { state.attachedLabel = "Clipboard" }
        state.clipboardAvailable = NSPasteboard.general.types?.contains(.string) == true
        state.focusRequestID &+= 1

        let isResting = state.draft.isEmpty && state.attachedClipboard == nil && state.answerText.isEmpty && state.notice == nil && state.errorText == nil
        let size: NSSize
        if isResting, let cached = lastRestingSize {
            size = cached
        } else {
            let s = measuredSize(); if isResting { lastRestingSize = s }; size = s
        }
        let panel = self.panel
        if panel.contentLayoutRect.size != size { panel.setContentSize(size) }
        if let area = (NSScreen.screens.first { $0.frame.contains(NSEvent.mouseLocation) } ?? NSScreen.main)?.visibleFrame {
            panel.setFrameOrigin(NSPoint(x: area.midX - size.width / 2, y: max(area.minY + 24, area.minY + area.height * 0.78 - size.height)))
        }
        panel.alphaValue = 1; panel.makeKeyAndOrderFront(nil); startResizeObserver()
        if let autoPrompt, !autoPrompt.isEmpty { state.draft = autoPrompt; submit(openInChat: false) }
    }

    func dismiss() {
        answerGeneration &+= 1; answerTask?.cancel(); answerTask = nil; resizeTask?.cancel(); resizeTask = nil
        if voice.isListening { voice.stopDictation() }
        madePanel?.orderOut(nil); state.reset()
    }

    private func toggleClipboardAttachment() {
        if state.attachedClipboard != nil { state.attachedClipboard = nil; state.clipboardSecretKinds = []; return }
        guard let trimmed = NSPasteboard.general.string(forType: .string)?.trimmingCharacters(in: .whitespacesAndNewlines), !trimmed.isEmpty else {
            state.notice = "Clipboard has no text."; return
        }
        let capped = String(trimmed.prefix(12_000))
        state.attachedClipboard = capped; state.attachedLabel = "Clipboard"
        state.clipboardSecretKinds = ClipboardSecretGuard.detectKinds(in: capped); state.notice = nil
    }

    private func toggleFolderSearch() { if state.approvedFolderCount > 0 { state.searchFoldersEnabled.toggle() } }
    private func toggleAIProfile() { if state.profileApprovedCount > 0 { state.useAIProfile.toggle() } }

    private func saveInputToPrivateInbox() {
        if voice.isListening { voice.stopDictation() }
        let draftText = state.draft.trimmingCharacters(in: .whitespacesAndNewlines)
        let clipText = state.attachedClipboard?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let (body, source): (String, PrivateInboxItem.Source)
        if !draftText.isEmpty && !clipText.isEmpty { (body, source) = ("\(draftText)\n\n\(clipText)", .note) }
        else if !draftText.isEmpty { (body, source) = (draftText, .note) }
        else if !clipText.isEmpty { (body, source) = (clipText, .clipboard) }
        else { state.notice = "Enter a note or attach clipboard text to save to Private Inbox."; return }
        do {
            _ = try PrivateInboxStore.shared.capture(body: body, source: source)
            NotificationCenter.default.post(name: KnowledgeSnapshotCoordinator.notification, object: nil)
            state.draft = ""; state.attachedClipboard = nil; state.clipboardSecretKinds = []; state.errorText = nil
            state.notice = "Saved to Private Inbox."
        } catch { state.errorText = error.localizedDescription }
    }

    private func saveAnswerToPrivateInbox() {
        let answer = state.answerText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !answer.isEmpty else { return }
        let q = state.draft.trimmingCharacters(in: .whitespacesAndNewlines)
        do {
            _ = try PrivateInboxStore.shared.capture(title: q.isEmpty ? "Quick Bar Answer" : String(q.prefix(80)), body: q.isEmpty ? answer : "**Prompt:** \(q)\n\n\(answer)", source: .note)
            NotificationCenter.default.post(name: KnowledgeSnapshotCoordinator.notification, object: nil)
            state.errorText = nil; state.notice = "Answer saved to Private Inbox."
        } catch { state.errorText = error.localizedDescription }
    }

    private func scrubClipboardDirectly() {
        let (cleaned, count) = ClipboardSecretGuard.scrubText(state.attachedClipboard ?? NSPasteboard.general.string(forType: .string) ?? "")
        guard count > 0 else { state.notice = "No credentials or secrets found on clipboard."; return }
        Clipboard.copy(cleaned)
        if state.attachedClipboard != nil { state.attachedClipboard = cleaned; state.clipboardSecretKinds = [] }
        state.notice = "Scrubbed \(count) secret\(count == 1 ? "" : "s") on clipboard."
    }

    private func selectRoute(_ route: QuickBarRoute) {
        let caps = capabilities(); state.capabilities = caps
        state.route = (route == .privateCloud && caps.privateCloudProvider != nil) ? .privateCloud : .local
        state.errorText = nil
    }

    private func triggerRecommendedLocalDownload() {
        startRecommendedDownload(); state.capabilities = capabilities()
        state.notice = "Started downloading \(state.capabilities.recommendedLocalModelTitle) in the background."
    }

    private func applyQuickAction(_ prefix: String) {
        if state.attachedClipboard == nil && state.clipboardAvailable { toggleClipboardAttachment() }
        let existing = state.draft.trimmingCharacters(in: .whitespacesAndNewlines)
        state.draft = existing.isEmpty ? prefix : "\(prefix)\n\n\(existing)"
        submit(openInChat: false)
    }

    private func composedPrompt() -> String {
        let trimmed = state.draft.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let clip = state.attachedClipboard, !clip.isEmpty else { return trimmed }
        return trimmed.isEmpty ? clip : "\(trimmed)\n\n```\n\(clip)\n```"
    }

    private func submit(openInChat: Bool) {
        if voice.isListening { voice.stopDictation() }
        let fullPrompt = composedPrompt()
        guard !fullPrompt.isEmpty else { return }
        if openInChat || instantAnswer == nil { dismiss(); hand(fullPrompt); return }

        let caps = capabilities(); state.capabilities = caps
        let activeRoute: QuickBarRoute = (state.route == .privateCloud && caps.privateCloudProvider != nil) ? .privateCloud : .local
        state.route = activeRoute
        let draftTrimmed = state.draft.trimmingCharacters(in: .whitespacesAndNewlines), attachedClip = state.attachedClipboard
        let foldersForRAG = (activeRoute == .local && state.searchFoldersEnabled) ? settings.localApprovedFolders : []

        answerGeneration &+= 1; let gen = answerGeneration
        answerTask?.cancel()
        state.isAnswering = true
        state.statusNote = !foldersForRAG.isEmpty ? "Searching indexed folders…" : (activeRoute == .privateCloud ? "Asking \(caps.privateCloudProvider ?? "Private Cloud")…" : "Thinking on this Mac…")
        state.answerText = ""; state.answerFooter = nil; state.errorText = nil; state.notice = nil

        let handler = instantAnswer!
        answerTask = Task { @MainActor [weak self] in
            guard let self else { return }
            defer { if self.answerGeneration == gen { self.answerTask = nil } }
            do {
                var profileBlock: String?, folderExcerpts: String?, ragHitCount = 0, usedAIProfile = false, contextTrimmed = false
                if activeRoute == .local, self.state.useAIProfile { profileBlock = PortableAIProfileStore.shared.load().contextBlock(categories: self.settings.localSharedProfileCategories, maxChars: 1_800) }
                if activeRoute == .local, !foldersForRAG.isEmpty {
                    let hits = await Task.detached(priority: .userInitiated) { LocalFolderRAGIndex.shared.search(query: fullPrompt, folders: foldersForRAG, limit: 4, maxTotalCharacters: 4_000) }.value
                    guard !Task.isCancelled, self.answerGeneration == gen else { return }
                    if !hits.isEmpty { ragHitCount = hits.count; folderExcerpts = hits.map { "### \($0.formattedHeader)\n\($0.snippet)" }.joined(separator: "\n\n") }
                }
                var enrichedPrompt = fullPrompt
                if activeRoute == .local && caps.appleFoundationReady {
                    let b = AppleFoundationEngine.boundedPrompt(userPrompt: draftTrimmed, attachedContext: attachedClip, profileContext: profileBlock, folderContext: folderExcerpts)
                    enrichedPrompt = b.prompt; usedAIProfile = b.includedProfile; contextTrimmed = b.truncatedContext; if !b.includedFolders { ragHitCount = 0 }
                } else {
                    if let profileBlock { usedAIProfile = true; enrichedPrompt = "[Portable AI Profile (Local Only)]\n\(profileBlock)\n[/Portable AI Profile]\n\n\(enrichedPrompt)" }
                    if let folderExcerpts { enrichedPrompt = "[Local Folder Context (RAG)]\n\(folderExcerpts)\n[/Local Folder Context]\n\n\(enrichedPrompt)" }
                }
                guard !Task.isCancelled, self.answerGeneration == gen else { return }
                let outgoingPrompt: String; let localScrubCount: Int
                if activeRoute == .privateCloud {
                    let (scrubbed, count) = ClipboardSecretGuard.scrubText(enrichedPrompt)
                    outgoingPrompt = scrubbed; localScrubCount = count
                    let provider = caps.privateCloudProvider ?? "Private Cloud"
                    let ragTag = ragHitCount > 0 ? " · \(ragHitCount) excerpts" : ""
                    self.state.statusNote = count > 0 ? "Scrubbed \(count) secret\(count == 1 ? "" : "s")\(ragTag) · Asking \(provider)…" : "Asking \(provider)\(ragTag)…"
                } else {
                    outgoingPrompt = enrichedPrompt; localScrubCount = 0
                    self.state.statusNote = ragHitCount > 0 ? "Thinking with \(ragHitCount) folder excerpt\(ragHitCount == 1 ? "" : "s")…" : "Thinking on this Mac…"
                }
                let result = try await handler(outgoingPrompt, activeRoute, { [weak self] stage in
                    Task { @MainActor in
                        guard let self, self.answerGeneration == gen, self.state.isAnswering, activeRoute == .local else { return }
                        self.state.statusNote = stage == .startingModel ? "Loading local model…" : "Answering on this Mac…"
                    }
                }, { [weak self] partial in
                    Task { @MainActor in guard let self, self.answerGeneration == gen, self.state.isAnswering else { return }; self.state.answerText = partial }
                })
                guard !Task.isCancelled, self.answerGeneration == gen else { return }
                self.state.isAnswering = false; self.state.statusNote = nil
                if let result {
                    self.state.answerText = result.text
                    let totalScrubbed = max(localScrubCount, result.scrubbedSecretCount)
                    let ragSuffix = ragHitCount > 0 ? " · \(ragHitCount) folder citation\(ragHitCount == 1 ? "" : "s")" : ""
                    if result.route == .privateCloud {
                        let provider = result.providerLabel ?? caps.privateCloudProvider ?? "Private Cloud"
                        let usageSuffix = result.usage.map { " · \($0.shortBadgeText)" } ?? ""
                        let scrubNote = totalScrubbed > 0 ? " · \(totalScrubbed) secret\(totalScrubbed == 1 ? "" : "s") scrubbed" : ""
                        self.state.answerFooter = "\(provider)\(ragSuffix)\(usageSuffix)\(scrubNote)"
                    } else {
                        let profileSuffix = usedAIProfile ? " · AI Profile" : ""
                        let trimSuffix = contextTrimmed ? " · Context trimmed" : ""
                        let engine = result.providerLabel.flatMap { $0.isEmpty ? nil : $0 } ?? "On this Mac"
                        self.state.answerFooter = "\(engine)\(profileSuffix)\(ragSuffix)\(trimSuffix)"
                    }
                } else { self.dismiss(); self.hand(fullPrompt) }
            } catch is CancellationError { guard self.answerGeneration == gen else { return }; self.state.isAnswering = false; self.state.statusNote = nil }
            catch { guard self.answerGeneration == gen else { return }; self.state.isAnswering = false; self.state.statusNote = nil; if !Task.isCancelled { self.state.errorText = error.localizedDescription } }
        }
    }

    private func stopAnswering() { answerGeneration &+= 1; answerTask?.cancel(); answerTask = nil; state.isAnswering = false; state.statusNote = nil }
    private func copyAnswerAndDismiss() {
        let text = state.answerText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty else { return }; Clipboard.copy(text); dismiss()
        CommandActionHUD.shared.show(symbol: "checkmark.circle.fill", tint: .green, title: "Copied Answer", detail: "Answer placed on your clipboard.", duration: .seconds(1.5))
    }
    private func measuredSize() -> NSSize {
        let fitting = hosting.sizeThatFits(in: CGSize(width: 640, height: 480))
        return NSSize(width: 640, height: min(max(fitting.height, 64), 460))
    }
    private func startResizeObserver() {
        resizeTask?.cancel()
        resizeTask = Task { [weak self, state, voice] in
            for await _ in Observations({ (state.attachedClipboard != nil, state.answerText.count, state.isAnswering, state.notice, state.errorText, state.route, state.capabilities, voice.state) }) {
                guard let self, self.panel.isVisible else { break }; await Task.yield(); guard self.panel.isVisible else { break }
                let next = self.measuredSize(), current = self.panel.frame
                guard abs(current.height - next.height) > 1 else { continue }
                let visible = (self.panel.screen ?? NSScreen.main)?.visibleFrame ?? NSRect(x: 0, y: 0, width: 1440, height: 900)
                let y = max(visible.minY + 24, min(current.maxY, visible.maxY - 24) - next.height)
                self.panel.setFrame(NSRect(x: current.minX, y: y, width: next.width, height: next.height), display: true, animate: true)
            }
        }
    }
}

@MainActor @Observable
private final class QuickBarState {
    var draft = ""; var attachedClipboard: String?; var attachedLabel = "Clipboard"
    var clipboardAvailable = false; var clipboardSecretKinds: [String] = []
    var approvedFolderCount = 0; var searchFoldersEnabled = false
    var profileApprovedCount = 0; var useAIProfile = false
    var route: QuickBarRoute = .local; var capabilities: QuickBarCapabilities = .localOnlyDefault
    var isAnswering = false; var statusNote: String?; var answerText = ""; var answerFooter: String?
    var errorText: String?; var notice: String?; var focusRequestID: UInt64 = 0
    func reset() { draft = ""; attachedClipboard = nil; clipboardSecretKinds = []; isAnswering = false; statusNote = nil; answerText = ""; answerFooter = nil; errorText = nil; notice = nil }
}

@MainActor
private final class HotKey {
    private static let hotKeySignature = OSType(0x434C_4B51)
    private static let hotKeyID: UInt32 = 1
    var pressed: () -> Void = {}; private var registered: EventHotKeyRef?
    init() {
        var type = EventTypeSpec(eventClass: OSType(kEventClassKeyboard), eventKind: UInt32(kEventHotKeyPressed))
        let installed = InstallEventHandler(GetApplicationEventTarget(), { _, event, ctx in
            guard let event, let ctx else { return OSStatus(eventNotHandledErr) }
            var hk = EventHotKeyID()
            let status = GetEventParameter(
                event,
                EventParamName(kEventParamDirectObject),
                EventParamType(typeEventHotKeyID),
                nil,
                MemoryLayout<EventHotKeyID>.size,
                nil,
                &hk
            )
            guard status == noErr, hk.signature == HotKey.hotKeySignature, hk.id == HotKey.hotKeyID else {
                return OSStatus(eventNotHandledErr)
            }
            MainActor.assumeIsolated { Unmanaged<HotKey>.fromOpaque(ctx).takeUnretainedValue().pressed() }; return noErr
        }, 1, &type, Unmanaged.passUnretained(self).toOpaque(), nil)
        precondition(installed == noErr, "the quick prompt's key handler was not installed")
    }
    var holds: Bool { registered != nil }
    func register(_ shortcut: Shortcut) -> Bool {
        var made: EventHotKeyRef?
        guard RegisterEventHotKey(shortcut.keyCode, shortcut.modifiers, EventHotKeyID(signature: Self.hotKeySignature, id: Self.hotKeyID), GetApplicationEventTarget(), 0, &made) == noErr else { return false }
        clear(); registered = made; return true
    }
    func clear() { if let registered { UnregisterEventHotKey(registered) }; registered = nil }
}

private final class QuickBarPanel: NSPanel {
    var onResignKey: (() -> Void)?; var onEscape: (() -> Void)?
    init() {
        super.init(contentRect: NSRect(x: 0, y: 0, width: 640, height: 100), styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: true)
        isFloatingPanel = true; level = .floating; collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
        hidesOnDeactivate = false; isReleasedWhenClosed = false; isOpaque = false; backgroundColor = .clear; hasShadow = false
    }
    override var canBecomeKey: Bool { true }
    override var canBecomeMain: Bool { false }
    override func resignKey() { super.resignKey(); onResignKey?() }
    override func cancelOperation(_ sender: Any?) { onEscape?() }
    override func performKeyEquivalent(with event: NSEvent) -> Bool {
        let flags = event.modifierFlags.intersection(.deviceIndependentFlagsMask)
        guard let key = event.charactersIgnoringModifiers?.lowercased() else { return super.performKeyEquivalent(with: event) }
        if flags == .command {
            let sel: Selector? = switch key { case "v": #selector(NSText.paste(_:)); case "c": #selector(NSText.copy(_:)); case "x": #selector(NSText.cut(_:)); case "a": #selector(NSText.selectAll(_:)); case "z": Selector(("undo:")); default: nil }
            if let sel { return NSApp.sendAction(sel, to: nil, from: self) }
        } else if flags == [.command, .shift], key == "z" { return NSApp.sendAction(Selector(("redo:")), to: nil, from: self) }
        return super.performKeyEquivalent(with: event)
    }
}

private struct QuickBarView: View {
    @Bindable var state: QuickBarState; let voice: LocalVoice
    let onSubmitInline, onSubmitChat, onToggleClipboard, onToggleFolderSearch, onToggleAIProfile: () -> Void
    let onSaveToInbox, onSaveAnswerToInbox, onScrubClipboard: () -> Void
    let onSelectRoute: (QuickBarRoute) -> Void
    let onSelectLocalModel: (String) -> Void
    let onDownloadLocalModel, onOpenLocalModels: () -> Void
    let onApplyPreset: (String) -> Void
    let onCopyAnswer, onStopAnswer: () -> Void

    @FocusState private var inputFocused: Bool
    @Environment(\.accessibilityReduceTransparency) private var reduceTransparency
    @ScaledMetric(relativeTo: .title2) private var shieldSize: CGFloat = 16
    @ScaledMetric(relativeTo: .title2) private var micSize: CGFloat = 15
    @ScaledMetric(relativeTo: .title2) private var micSide: CGFloat = 28
    @ScaledMetric(relativeTo: .title2) private var sendSize: CGFloat = 22
    private var hasInput: Bool { !state.draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || state.attachedClipboard != nil }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 10) {
                Image(systemName: "lock.shield.fill").font(.system(size: shieldSize, weight: .semibold)).foregroundStyle(.green).accessibilityHidden(true)
                ZStack(alignment: .leading) {
                    if state.draft.isEmpty { Text(voice.isListening ? voice.statusTitle : "Ask Cloak…").font(.title2).foregroundStyle(.secondary).allowsHitTesting(false).accessibilityHidden(true) }
                    TextField("", text: $state.draft).textFieldStyle(.plain).focusEffectDisabled().font(.title2).focused($inputFocused).accessibilityLabel("Ask Cloak")
                        .onSubmit { if NSEvent.modifierFlags.contains(.shift) { onSubmitChat() } else { onSubmitInline() } }
                }.frame(maxWidth: .infinity, minHeight: 28, alignment: .leading)
                Button { voice.toggleDictation(currentDraft: { state.draft }, onUpdate: { state.draft = $0 }) } label: {
                    Label(voice.isListening ? "Stop dictation" : "Dictate", systemImage: voice.isListening ? "waveform.circle.fill" : "mic.fill").labelStyle(.iconOnly)
                        .font(.system(size: micSize, weight: .semibold)).foregroundStyle(voice.isListening ? Color.red : Color.secondary)
                        .frame(width: micSide, height: micSide).background(voice.isListening ? Color.red.opacity(0.16) : Color.primary.opacity(0.06), in: Circle())
                }.buttonStyle(.tactile(Circle(), pressScale: 0.92, hoverOpacity: 0.08)).tip(voice.isListening ? "Stop dictation" : "Dictate on this Mac")
                if state.isAnswering {
                    Button(action: onStopAnswer) { Label("Stop", systemImage: "stop.circle.fill").labelStyle(.iconOnly).font(.system(size: sendSize)).foregroundStyle(.orange) }.buttonStyle(.tactile(Circle(), pressScale: 0.92, hoverOpacity: 0.10, outset: 2)).tip("Stop generating")
                } else {
                    Button(action: onSubmitInline) { Label("Send", systemImage: "arrow.up.circle.fill").labelStyle(.iconOnly).font(.system(size: sendSize)).foregroundStyle(hasInput ? Color.accentColor : Color.secondary.opacity(0.35)) }
                        .buttonStyle(.tactile(Circle(), pressScale: 0.92, hoverOpacity: 0.10, outset: 2)).disabled(!hasInput).tip("Answer inline (Return) · Open in Chat (⇧Return)")
                }
            }.padding(.horizontal, 16).padding(.top, 14)
                .arrivalPulse(.quickBarInput, cornerRadius: 12)

            HStack(spacing: 6) {
                QuickBarChip(title: state.attachedClipboard.map { "\(state.attachedLabel) (\($0.count) chars)" } ?? "Attach Clipboard", symbol: state.attachedClipboard != nil ? "doc.on.clipboard.fill" : "doc.on.clipboard", tint: state.attachedClipboard != nil ? (state.clipboardSecretKinds.isEmpty ? .accentColor : .orange) : .secondary, active: state.attachedClipboard != nil, action: onToggleClipboard)
                if state.approvedFolderCount > 0 { QuickBarChip(title: state.searchFoldersEnabled ? "Folders ON (\(state.approvedFolderCount))" : "Search Folders", symbol: state.searchFoldersEnabled ? "folder.fill" : "folder", tint: .teal, active: state.searchFoldersEnabled, action: onToggleFolderSearch) }
                if state.route == .local && state.profileApprovedCount > 0 { QuickBarChip(title: state.useAIProfile ? "AI Profile ON" : "AI Profile", symbol: state.useAIProfile ? "person.text.rectangle.fill" : "person.text.rectangle", tint: .indigo, active: state.useAIProfile, action: onToggleAIProfile) }
                if hasInput { QuickBarChip(title: "Save to Inbox", symbol: "tray.and.arrow.down", tint: .blue, active: false, action: onSaveToInbox) }
                if state.attachedClipboard != nil || state.clipboardAvailable {
                    QuickBarChip(title: "Explain", symbol: "sparkles", tint: .secondary, active: false) { onApplyPreset("Explain this concisely:") }
                    QuickBarChip(title: "Fix & Polish", symbol: "wand.and.stars", tint: .secondary, active: false) { onApplyPreset("Fix any issues and rewrite clearly:") }
                    QuickBarChip(title: "Scrub Secrets", symbol: "eraser.line.dashed", tint: .orange, active: !state.clipboardSecretKinds.isEmpty, action: onScrubClipboard)
                }
                Spacer(minLength: 4)
                if state.route == .local && state.capabilities.localModels.count > 1 {
                    let pinned = state.capabilities.localModels.filter(\.pinned), others = state.capabilities.localModels.filter { !$0.pinned }
                    let activeLabel = state.capabilities.localModels.first { $0.id == state.capabilities.selectedLocalModelID }?.label ?? "Local Model"
                    Menu {
                        ForEach(pinned) { m in Button { onSelectLocalModel(m.id) } label: { Label(m.label, systemImage: m.id == state.capabilities.selectedLocalModelID ? "checkmark" : "pin.fill") } }
                        if !pinned.isEmpty && !others.isEmpty { Divider() }
                        ForEach(others) { m in Button { onSelectLocalModel(m.id) } label: { Label(m.label, systemImage: m.id == state.capabilities.selectedLocalModelID ? "checkmark" : "laptopcomputer") } }
                    } label: {
                        Label(activeLabel, systemImage: "cpu").font(.caption2.weight(.medium)).foregroundStyle(.secondary).lineLimit(1)
                    }.menuStyle(.borderlessButton).fixedSize()
                }
                if let cloudProvider = state.capabilities.privateCloudProvider {
                    HStack(spacing: 2) {
                        QuickBarRoutePill(title: "Local", symbol: "laptopcomputer", selected: state.route == .local, tint: .green) { onSelectRoute(.local) }
                        QuickBarRoutePill(title: cloudProvider, symbol: "cloud", selected: state.route == .privateCloud, tint: .accentColor) { onSelectRoute(.privateCloud) }
                    }.padding(2).background(Color.primary.opacity(0.06), in: Capsule()).overlay(Capsule().strokeBorder(Color.primary.opacity(0.10), lineWidth: 1))
                        .tip("Switch between Local and Private Cloud.")
                }
                Button { onSubmitChat() } label: {
                    Text("Open in Chat").font(.caption.weight(.medium)).foregroundStyle(hasInput ? .secondary : .tertiary).padding(.horizontal, 6).padding(.vertical, 3)
                }.buttonStyle(.tactile(Capsule(), pressScale: 0.96, hoverOpacity: 0.08)).disabled(!hasInput)
                    .tip(hasInput ? "Open this prompt in full Chat (⇧Return)" : "Type a prompt or attach clipboard first (⇧Return)")
            }.padding(.horizontal, 16)

            if state.route == .local && !state.capabilities.hasLocalModel {
                HStack(spacing: 8) {
                    if state.capabilities.isDownloadingLocalModel {
                        ProgressView().controlSize(.mini); Text(state.capabilities.recommendedLocalModelTitle).font(.caption).foregroundStyle(.secondary); StatusPill("Downloading", .working); Spacer(minLength: 4)
                        Button("View Progress", action: onOpenLocalModels).buttonStyle(.plain).font(.caption.weight(.medium)).foregroundStyle(Color.accentColor)
                    } else {
                        Image(systemName: "arrow.down.circle.fill").font(.caption).foregroundStyle(Color.accentColor).accessibilityHidden(true)
                        Text("Local model").font(.caption).foregroundStyle(.secondary); StatusPill("Not downloaded", .off); Spacer(minLength: 4)
                        if let cloudProvider = state.capabilities.privateCloudProvider {
                            Button("Use \(cloudProvider)") { onSelectRoute(.privateCloud) }.buttonStyle(.plain).font(.caption.weight(.medium)).foregroundStyle(.secondary).padding(.horizontal, 8).padding(.vertical, 3).background(Color.primary.opacity(0.07), in: Capsule())
                        }
                        Button("Download \(state.capabilities.recommendedLocalModelTitle)", action: onDownloadLocalModel).buttonStyle(.plain).font(.caption.weight(.semibold)).foregroundStyle(.white).padding(.horizontal, 9).padding(.vertical, 3).background(Color.accentColor, in: Capsule())
                    }
                }.padding(.horizontal, 12).padding(.vertical, 7).background(Color.primary.opacity(0.05), in: RoundedRectangle(cornerRadius: 10, style: .continuous)).padding(.horizontal, 16)
            }

            if !state.clipboardSecretKinds.isEmpty {
                Label("Clipboard contains \(state.clipboardSecretKinds.joined(separator: ", ")). Click Scrub Secrets before sharing externally.", systemImage: "exclamationmark.shield.fill")
                    .font(.caption2).foregroundStyle(.orange).lineLimit(2).padding(.horizontal, 16)
            }
            if let notice = state.notice { Label(notice, systemImage: "checkmark.circle.fill").font(.caption).foregroundStyle(.secondary).padding(.horizontal, 16) }
            if let voiceErr = voice.errorInfo { Text(voiceErr.message).font(.caption).foregroundStyle(.orange).padding(.horizontal, 16) }
            if let err = state.errorText { Text(err).font(.caption).foregroundStyle(.orange).padding(.horizontal, 16) }

            if state.isAnswering || !state.answerText.isEmpty {
                Divider().opacity(0.45)
                VStack(alignment: .leading, spacing: 8) {
                    if let note = state.statusNote, state.answerText.isEmpty {
                        HStack(spacing: 8) { ProgressView().controlSize(.small); Text(note).font(.callout).foregroundStyle(.secondary) }.padding(.vertical, 6)
                    } else {
                        ScrollView { Text(state.answerText).font(.callout).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading) }.frame(maxHeight: 240)
                    }
                    if !state.answerText.isEmpty {
                        HStack(spacing: 8) {
                            Text(state.answerFooter ?? "On this Mac").font(.caption2).foregroundStyle(.secondary)
                            Spacer()
                            Button(action: onSaveAnswerToInbox) { Label("Save to Inbox", systemImage: "tray.and.arrow.down").font(.caption.weight(.medium)).foregroundStyle(.secondary).padding(.horizontal, 9).padding(.vertical, 4).background(Color.primary.opacity(0.07), in: Capsule()) }.buttonStyle(.tactile(Capsule(), pressScale: 0.96, hoverOpacity: 0.08))
                            Button(action: onCopyAnswer) { Label("Copy & Close", systemImage: "doc.on.doc").font(.caption.weight(.semibold)).foregroundStyle(.white).padding(.horizontal, 10).padding(.vertical, 4).background(Color.accentColor, in: Capsule()) }
                                .buttonStyle(.tactile(Capsule(), pressScale: 0.96, hoverOpacity: 0.12)).tip("Copies this answer to your clipboard and closes Quick Bar.")
                        }
                    }
                }.padding(.horizontal, 16)
            }
        }
        .padding(.bottom, 12).frame(width: 640)
        .background(reduceTransparency ? Color(nsColor: .windowBackgroundColor) : Color.clear)
        .clipShape(RoundedRectangle(cornerRadius: 18, style: .continuous))
        .onChange(of: state.focusRequestID, initial: true) { inputFocused = true }
    }
}

private struct QuickBarChip: View {
    let title, symbol: String; let tint: Color; let active: Bool; let action: () -> Void
    @State private var hovering = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    var body: some View {
        Button(action: action) {
            Label(title, systemImage: symbol).font(.caption2.weight(.medium))
                .foregroundStyle(active ? tint : (hovering ? .primary : .secondary))
                .padding(.horizontal, 8).padding(.vertical, 4)
                .background(active ? tint.opacity(hovering ? 0.20 : 0.14) : Color.primary.opacity(hovering ? 0.10 : 0.05), in: Capsule())
                .overlay(Capsule().strokeBorder(active ? tint.opacity(0.35) : Color.primary.opacity(hovering ? 0.18 : 0.10), lineWidth: 1))
                .animation(reduceMotion ? nil : .hover, value: hovering)
                .animation(reduceMotion ? nil : Motion.quick, value: active)
        }.buttonStyle(.tactile(Capsule(), pressScale: 0.96, hoverOpacity: 0)).onHover { hovering = $0 }
    }
}

private struct QuickBarRoutePill: View {
    let title, symbol: String; let selected: Bool; let tint: Color; let action: () -> Void
    @ScaledMetric(relativeTo: .caption2) private var symbolSize: CGFloat = 10
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    var body: some View {
        Button { withAnimation(reduceMotion ? nil : Motion.quick) { action() } } label: {
            HStack(spacing: 3) {
                Image(systemName: symbol).font(.system(size: symbolSize, weight: .semibold)).accessibilityHidden(true)
                Text(title).font(.caption2.weight(.semibold))
            }.foregroundStyle(selected ? tint : .secondary).padding(.horizontal, 7).padding(.vertical, 3).background(selected ? tint.opacity(0.16) : Color.clear, in: Capsule())
        }.buttonStyle(.tactile(Capsule(), pressScale: 0.96, hoverOpacity: 0.08, suppressHover: selected)).accessibilityAddTraits(selected ? .isSelected : [])
    }
}
