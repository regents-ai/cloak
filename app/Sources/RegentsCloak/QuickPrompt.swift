import AppKit
import Carbon.HIToolbox
import CloakChat
import CloakDoor
import CloakSupervisor
import Observation
import SwiftUI

/// Anywhere-on-Mac Floating Quick Bar (`⌥Space` / `⌘⇧K` / custom shortcut):
///
/// - Opens over any app, Space, or fullscreen window without pulling Cloak to the front.
/// - Supports opt-in Clipboard attachment (never silently reads clipboard without click),
///   inline 100% offline voice dictation (`LocalVoice` / `SpeechAnalyzer`), instant 0ms
///   local secret scrubbing on clipboard text, and inline local-model streaming replies
///   with 1-click Copy or Continue in Chat.
/// - `Return` answers inline when a local model is ready (or opens Chat otherwise);
///   `⇧Return` always hands the draft straight into a new Chat thread.
enum QuickBarRoute: String, Equatable, Sendable {
    case local
    case privateCloud
}

struct QuickBarCapabilities: Equatable, Sendable {
    let hasLocalModel: Bool
    let isDownloadingLocalModel: Bool
    let recommendedLocalModelTitle: String
    /// Non-nil only when the active Security Profile allows cloud inference AND a Private Cloud rail is ready.
    let privateCloudProvider: String?
    /// True when Apple Intelligence FoundationModels is opted in and `.available` on this Mac.
    let appleFoundationReady: Bool

    init(
        hasLocalModel: Bool,
        isDownloadingLocalModel: Bool,
        recommendedLocalModelTitle: String,
        privateCloudProvider: String?,
        appleFoundationReady: Bool = false
    ) {
        self.hasLocalModel = hasLocalModel
        self.isDownloadingLocalModel = isDownloadingLocalModel
        self.recommendedLocalModelTitle = recommendedLocalModelTitle
        self.privateCloudProvider = privateCloudProvider
        self.appleFoundationReady = appleFoundationReady
    }

    static let localOnlyDefault = QuickBarCapabilities(
        hasLocalModel: false,
        isDownloadingLocalModel: false,
        recommendedLocalModelTitle: "Inkling 2 Mini",
        privateCloudProvider: nil,
        appleFoundationReady: false
    )
}

struct QuickBarAnswer: Equatable, Sendable {
    let text: String
    let route: QuickBarRoute
    let providerLabel: String?
    let scrubbedSecretCount: Int
    let usage: CloudUsageReceipt?

    init(
        text: String,
        route: QuickBarRoute,
        providerLabel: String?,
        scrubbedSecretCount: Int,
        usage: CloudUsageReceipt? = nil
    ) {
        self.text = text
        self.route = route
        self.providerLabel = providerLabel
        self.scrubbedSecretCount = scrubbedSecretCount
        self.usage = usage
    }
}

@MainActor
@Observable
final class QuickPrompt {
    typealias InstantAnswerHandler = @MainActor (
        _ prompt: String,
        _ route: QuickBarRoute,
        _ onStage: @escaping @Sendable (LocalAnswerStage) -> Void,
        _ onPartial: @escaping @Sendable (String) -> Void
    ) async throws -> QuickBarAnswer?

    /// Why the shortcut last chosen isn't the one working, in plain words,
    /// naming what is still the shortcut; nil when it is, or there is none.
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
    @ObservationIgnored private var resizeTask: Task<Void, Never>?
    @ObservationIgnored private var presentedAt: ContinuousClock.Instant?

    private var panel: QuickBarPanel {
        ensurePanel().0
    }

    private var hosting: NSHostingController<QuickBarView> {
        ensurePanel().1
    }

    private func ensurePanel() -> (QuickBarPanel, NSHostingController<QuickBarView>) {
        if let madePanel, let madeHosting {
            return (madePanel, madeHosting)
        }
        let panel = QuickBarPanel()
        let hosting = NSHostingController(
            rootView: QuickBarView(
                state: state,
                voice: voice,
                onSubmitInline: { [weak self] in self?.submit(openInChat: false) },
                onSubmitChat: { [weak self] in self?.submit(openInChat: true) },
                onToggleClipboard: { [weak self] in self?.toggleClipboardAttachment() },
                onToggleFolderSearch: { [weak self] in self?.toggleFolderSearch() },
                onToggleAIProfile: { [weak self] in self?.toggleAIProfile() },
                onSaveToInbox: { [weak self] in self?.saveInputToPrivateInbox() },
                onSaveAnswerToInbox: { [weak self] in self?.saveAnswerToPrivateInbox() },
                onScrubClipboard: { [weak self] in self?.scrubClipboardDirectly() },
                onSelectRoute: { [weak self] route in self?.selectRoute(route) },
                onDownloadLocalModel: { [weak self] in self?.triggerRecommendedLocalDownload() },
                onOpenLocalModels: { [weak self] in self?.openLocalModelsSettings() },
                onApplyPreset: { [weak self] prefix in self?.applyQuickAction(prefix) },
                onCopyAnswer: { [weak self] in self?.copyAnswerAndDismiss() },
                onStopAnswer: { [weak self] in self?.stopAnswering() },
                onDismiss: { [weak self] in self?.dismiss() }
            )
        )
        hosting.sizingOptions = [.preferredContentSize]
        hosting.view.wantsLayer = true
        hosting.view.layer?.backgroundColor = NSColor.clear.cgColor

        let glass = NSGlassEffectView()
        glass.cornerRadius = 18
        glass.wantsLayer = true
        glass.layer?.cornerRadius = 18
        glass.layer?.cornerCurve = .continuous
        glass.layer?.masksToBounds = true
        glass.contentView = hosting.view
        panel.contentView = glass
        panel.onResignKey = { [weak self] in
            guard let self else { return }
            if let presentedAt = self.presentedAt, presentedAt.duration(to: .now) < .milliseconds(350) {
                return
            }
            // Keep open while actively dictating or streaming an inline answer.
            if !self.voice.isListening && !self.state.isAnswering {
                self.dismiss()
            }
        }
        panel.onEscape = { [weak self] in
            self?.dismiss()
        }
        self.madePanel = panel
        self.madeHosting = hosting
        return (panel, hosting)
    }

    init(
        settings: AppSettings,
        capabilities: @escaping @MainActor () -> QuickBarCapabilities,
        startRecommendedDownload: @escaping @MainActor () -> Void,
        openLocalModels: @escaping @MainActor () -> Void,
        instantAnswer: InstantAnswerHandler?,
        hand: @escaping (String) -> Void
    ) {
        self.settings = settings
        self.capabilities = capabilities
        self.startRecommendedDownload = startRecommendedDownload
        self.openLocalModels = openLocalModels
        self.instantAnswer = instantAnswer
        self.hand = hand

        hotKey.pressed = { [unowned self] in toggle() }
        if let shortcut = settings.shortcut, !hotKey.register(shortcut) {
            refusal = "macOS didn't accept \(shortcut.title). Choose another."
        }
    }

    func choose(_ shortcut: Shortcut?) {
        guard let shortcut else {
            hotKey.clear()
            refusal = nil
            settings.shortcut = nil
            return
        }
        guard shortcut != settings.shortcut || !hotKey.holds else {
            refusal = nil
            return
        }
        guard hotKey.register(shortcut) else {
            refusal = switch (settings.shortcut, hotKey.holds) {
            case (let kept?, true): "macOS didn't accept \(shortcut.title). \(kept.title) is still the shortcut."
            case (let kept?, false): "macOS didn't accept \(shortcut.title) or \(kept.title). Choose another."
            case (nil, _): "macOS didn't accept \(shortcut.title). Choose another."
            }
            return
        }
        refusal = nil
        settings.shortcut = shortcut
    }

    /// Warms the glass panel asynchronously after menu bar ready so the first
    /// hotkey press renders in a single frame without penalizing cold launch.
    func warmPanel() {
        _ = ensurePanel()
    }

    func toggle() {
        if madePanel?.isVisible == true { dismiss() } else { present() }
    }

    func present() {
        present(withAttachedContext: nil, autoPrompt: nil)
    }

    /// Presents the Floating Quick Bar, optionally pre-loaded with highlighted text
    /// from a macOS System Service and/or an immediate preset prompt.
    func present(withAttachedContext attachedText: String?, autoPrompt: String?) {
        presentedAt = .now
        state.notice = nil
        state.errorText = nil
        let caps = capabilities()
        state.capabilities = caps
        state.approvedFolderCount = settings.localApprovedFolders.count
        if state.approvedFolderCount == 0 {
            state.searchFoldersEnabled = false
        }
        let profile = PortableAIProfileStore.shared.load()
        state.profileApprovedCount = profile.approvedCount
        state.useAIProfile = profile.approvedCount > 0
            && settings.localUseAIProfile
            && !settings.localSharedProfileCategories.isEmpty
        // Enforce Security Profile fail-closed: never allow Private Cloud when unavailable or disallowed.
        if caps.privateCloudProvider == nil {
            state.route = .local
        } else if !caps.hasLocalModel {
            state.route = .privateCloud
        }
        if let attachedText, !attachedText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            let capped = String(attachedText.trimmingCharacters(in: .whitespacesAndNewlines).prefix(12_000))
            state.attachedClipboard = capped
            state.attachedLabel = "Selection"
            state.clipboardSecretKinds = ClipboardSecretGuard.detectKinds(in: capped)
        } else {
            state.attachedLabel = "Clipboard"
        }
        state.clipboardAvailable = NSPasteboard.general.types?.contains(.string) == true
        state.focusRequestID &+= 1

        let isResting = state.draft.isEmpty && state.attachedClipboard == nil && state.answerText.isEmpty
            && state.notice == nil && state.errorText == nil
        let size: NSSize
        if isResting, let cached = lastRestingSize {
            size = cached
        } else {
            size = measuredSize()
            if isResting { lastRestingSize = size }
        }
        let panel = self.panel
        if panel.contentLayoutRect.size != size {
            panel.setContentSize(size)
        }
        let mouseScreen = NSScreen.screens.first { $0.frame.contains(NSEvent.mouseLocation) }
        let screen = mouseScreen ?? NSScreen.main
        if let area = screen?.visibleFrame {
            let x = area.midX - size.width / 2
            let top = area.minY + area.height * 0.78
            panel.setFrameOrigin(NSPoint(x: x, y: max(area.minY + 24, top - size.height)))
        }
        panel.alphaValue = 1
        panel.makeKeyAndOrderFront(nil)
        startResizeObserver()

        if let autoPrompt, !autoPrompt.isEmpty {
            state.draft = autoPrompt
            submit(openInChat: false)
        }
    }

    func dismiss() {
        answerTask?.cancel()
        answerTask = nil
        resizeTask?.cancel()
        resizeTask = nil
        if voice.isListening {
            voice.stopDictation()
        }
        madePanel?.orderOut(nil)
        state.reset()
    }

    // MARK: - Actions

    private func toggleClipboardAttachment() {
        if state.attachedClipboard != nil {
            state.attachedClipboard = nil
            state.clipboardSecretKinds = []
            return
        }
        guard let raw = NSPasteboard.general.string(forType: .string) else {
            state.notice = "Clipboard has no text."
            return
        }
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            state.notice = "Clipboard has no text."
            return
        }
        // Cap opt-in context cleanly to keep local prompts snappy.
        let capped = String(trimmed.prefix(12_000))
        state.attachedClipboard = capped
        state.attachedLabel = "Clipboard"
        state.clipboardSecretKinds = ClipboardSecretGuard.detectKinds(in: capped)
        state.notice = nil
    }

    private func toggleFolderSearch() {
        guard state.approvedFolderCount > 0 else { return }
        state.searchFoldersEnabled.toggle()
    }

    private func toggleAIProfile() {
        guard state.profileApprovedCount > 0 else { return }
        state.useAIProfile.toggle()
    }

    private func saveInputToPrivateInbox() {
        if voice.isListening {
            voice.stopDictation()
        }
        let draftText = state.draft.trimmingCharacters(in: .whitespacesAndNewlines)
        let clipText = state.attachedClipboard?.trimmingCharacters(in: .whitespacesAndNewlines)
        let body: String
        let source: PrivateInboxItem.Source
        if !draftText.isEmpty, let clipText, !clipText.isEmpty {
            body = "\(draftText)\n\n\(clipText)"
            source = .note
        } else if !draftText.isEmpty {
            body = draftText
            source = .note
        } else if let clipText, !clipText.isEmpty {
            body = clipText
            source = .clipboard
        } else {
            state.notice = "Enter a note or attach clipboard text to save to Private Inbox."
            return
        }
        do {
            _ = try PrivateInboxStore.shared.capture(body: body, source: source)
            NotificationCenter.default.post(name: KnowledgeSnapshotCoordinator.notification, object: nil)
            state.draft = ""
            state.attachedClipboard = nil
            state.clipboardSecretKinds = []
            state.errorText = nil
            state.notice = "Saved to Private Inbox on this Mac."
        } catch {
            state.errorText = error.localizedDescription
        }
    }

    private func saveAnswerToPrivateInbox() {
        let answer = state.answerText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !answer.isEmpty else { return }
        let question = state.draft.trimmingCharacters(in: .whitespacesAndNewlines)
        let title = question.isEmpty ? "Quick Bar Answer" : String(question.prefix(80))
        let body = question.isEmpty ? answer : "**Prompt:** \(question)\n\n\(answer)"
        do {
            _ = try PrivateInboxStore.shared.capture(title: title, body: body, source: .note)
            NotificationCenter.default.post(name: KnowledgeSnapshotCoordinator.notification, object: nil)
            state.errorText = nil
            state.notice = "Answer saved to Private Inbox."
        } catch {
            state.errorText = error.localizedDescription
        }
    }

    private func scrubClipboardDirectly() {
        let source = state.attachedClipboard ?? NSPasteboard.general.string(forType: .string) ?? ""
        let (cleaned, count) = ClipboardSecretGuard.scrubText(source)
        guard count > 0 else {
            state.notice = "No credentials or secrets found on clipboard."
            return
        }
        Clipboard.copy(cleaned)
        if state.attachedClipboard != nil {
            state.attachedClipboard = cleaned
            state.clipboardSecretKinds = []
        }
        state.notice = "Scrubbed \(count) secret\(count == 1 ? "" : "s") on clipboard locally."
    }

    private func selectRoute(_ route: QuickBarRoute) {
        let caps = capabilities()
        state.capabilities = caps
        if route == .privateCloud && caps.privateCloudProvider == nil {
            state.route = .local
            return
        }
        state.route = route
        state.errorText = nil
    }

    private func triggerRecommendedLocalDownload() {
        startRecommendedDownload()
        state.capabilities = capabilities()
        state.notice = "Started downloading \(state.capabilities.recommendedLocalModelTitle) in the background."
    }

    private func openLocalModelsSettings() {
        dismiss()
        openLocalModels()
    }

    private func applyQuickAction(_ prefix: String) {
        if state.attachedClipboard == nil && state.clipboardAvailable {
            toggleClipboardAttachment()
        }
        state.draft = prefix
        submit(openInChat: false)
    }

    private func composedPrompt() -> String {
        let trimmed = state.draft.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let clip = state.attachedClipboard, !clip.isEmpty else {
            return trimmed
        }
        if trimmed.isEmpty {
            return clip
        }
        return "\(trimmed)\n\n```\n\(clip)\n```"
    }

    private func submit(openInChat: Bool) {
        if voice.isListening {
            voice.stopDictation()
        }
        let fullPrompt = composedPrompt()
        guard !fullPrompt.isEmpty else { return }

        if openInChat || instantAnswer == nil {
            dismiss()
            hand(fullPrompt)
            return
        }

        let caps = capabilities()
        state.capabilities = caps
        let activeRoute: QuickBarRoute = (state.route == .privateCloud && caps.privateCloudProvider != nil)
            ? .privateCloud
            : .local
        state.route = activeRoute

        let foldersForRAG = state.searchFoldersEnabled ? settings.localApprovedFolders : []

        // Stream an instant answer directly inside the floating Quick Bar.
        answerTask?.cancel()
        state.isAnswering = true
        state.statusNote = !foldersForRAG.isEmpty
            ? "Searching indexed local folders…"
            : (activeRoute == .privateCloud
                ? "Asking \(caps.privateCloudProvider ?? "Private Cloud") privately…"
                : "Thinking on this Mac…")
        state.answerText = ""
        state.answerFooter = nil
        state.errorText = nil
        state.notice = nil

        let handler = instantAnswer!
        answerTask = Task { @MainActor [weak self] in
            guard let self else { return }
            do {
                var enrichedPrompt = fullPrompt
                var ragHitCount = 0
                var usedAIProfile = false
                if activeRoute == .local,
                   self.state.useAIProfile,
                   let profileBlock = PortableAIProfileStore.shared.load().contextBlock(
                       categories: self.settings.localSharedProfileCategories,
                       maxChars: 1_800
                   )
                {
                    usedAIProfile = true
                    enrichedPrompt = """
                    [Portable AI Profile (Local Only)]
                    \(profileBlock)
                    [/Portable AI Profile]

                    \(enrichedPrompt)
                    """
                }
                if !foldersForRAG.isEmpty {
                    let hits = await Task.detached(priority: .userInitiated) {
                        LocalFolderRAGIndex.shared.search(
                            query: fullPrompt,
                            folders: foldersForRAG,
                            limit: 4,
                            maxTotalCharacters: 4_000
                        )
                    }.value
                    guard !Task.isCancelled else { return }
                    if !hits.isEmpty {
                        ragHitCount = hits.count
                        let excerpts = hits.map { "### \($0.formattedHeader)\n\($0.snippet)" }.joined(separator: "\n\n")
                        enrichedPrompt = """
                        [Local Folder Context (RAG)]
                        \(excerpts)
                        [/Local Folder Context]

                        \(fullPrompt)
                        """
                    }
                }

                // Always scrub secrets locally at 0ms before any Private Cloud prompt leaves the Mac.
                let outgoingPrompt: String
                let localScrubCount: Int
                if activeRoute == .privateCloud {
                    let (scrubbed, count) = ClipboardSecretGuard.scrubText(enrichedPrompt)
                    outgoingPrompt = scrubbed
                    localScrubCount = count
                    let provider = caps.privateCloudProvider ?? "Private Cloud"
                    let ragTag = ragHitCount > 0 ? " · \(ragHitCount) local excerpts" : ""
                    self.state.statusNote = localScrubCount > 0
                        ? "Scrubbed \(localScrubCount) secret\(localScrubCount == 1 ? "" : "s") locally\(ragTag) · Asking \(provider)…"
                        : "Asking \(provider) privately\(ragTag)…"
                } else {
                    outgoingPrompt = enrichedPrompt
                    localScrubCount = 0
                    self.state.statusNote = ragHitCount > 0
                        ? "Thinking locally with \(ragHitCount) indexed folder excerpt\(ragHitCount == 1 ? "" : "s")…"
                        : "Thinking on this Mac…"
                }

                let result = try await handler(
                    outgoingPrompt,
                    activeRoute,
                    { [weak self] stage in
                        Task { @MainActor in
                            guard let self, self.state.isAnswering else { return }
                            if activeRoute == .local {
                                self.state.statusNote = stage == .startingModel ? "Loading local model…" : "Answering on this Mac…"
                            }
                        }
                    },
                    { [weak self] partial in
                        Task { @MainActor in
                            guard let self, self.state.isAnswering else { return }
                            self.state.answerText = partial
                        }
                    }
                )
                guard !Task.isCancelled else { return }
                self.state.isAnswering = false
                self.state.statusNote = nil
                if let result {
                    self.state.answerText = result.text
                    let totalScrubbed = max(localScrubCount, result.scrubbedSecretCount)
                    let ragSuffix = ragHitCount > 0 ? " · \(ragHitCount) folder citation\(ragHitCount == 1 ? "" : "s")" : ""
                    if result.route == .privateCloud {
                        let provider = result.providerLabel ?? caps.privateCloudProvider ?? "Private Cloud"
                        let usageSuffix = result.usage.map { " · \($0.shortBadgeText)" } ?? ""
                        if totalScrubbed > 0 {
                            self.state.answerFooter = "Answered via Private Cloud (\(provider))\(ragSuffix)\(usageSuffix) · \(totalScrubbed) secret\(totalScrubbed == 1 ? "" : "s") scrubbed locally"
                        } else {
                            self.state.answerFooter = "Answered via Private Cloud (\(provider))\(ragSuffix)\(usageSuffix) · secrets scrubbed locally"
                        }
                    } else {
                        let profileSuffix = usedAIProfile ? " · AI Profile" : ""
                        if let localEngine = result.providerLabel, !localEngine.isEmpty {
                            self.state.answerFooter = "Answered locally via \(localEngine)\(profileSuffix)\(ragSuffix)"
                        } else {
                            self.state.answerFooter = "Answered 100% locally on this Mac\(profileSuffix)\(ragSuffix)"
                        }
                    }
                } else {
                    // No local model ready on disk — open full Chat cleanly with the prompt pre-filled.
                    self.dismiss()
                    self.hand(fullPrompt)
                }
            } catch is CancellationError {
                self.state.isAnswering = false
                self.state.statusNote = nil
            } catch {
                self.state.isAnswering = false
                self.state.statusNote = nil
                self.state.errorText = error.localizedDescription
            }
        }
    }

    private func stopAnswering() {
        answerTask?.cancel()
        answerTask = nil
        state.isAnswering = false
        state.statusNote = nil
    }

    private func copyAnswerAndDismiss() {
        let text = state.answerText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty else { return }
        Clipboard.copy(text)
        dismiss()
    }

    private func measuredSize() -> NSSize {
        let width: CGFloat = 640
        let fitting = hosting.sizeThatFits(in: CGSize(width: width, height: 480))
        return NSSize(width: width, height: min(max(fitting.height, 64), 460))
    }

    private func startResizeObserver() {
        resizeTask?.cancel()
        resizeTask = Task { [weak self, state, voice] in
            for await _ in Observations({
                (state.attachedClipboard != nil, state.answerText.count, state.isAnswering, state.notice, state.errorText, state.route, state.capabilities, voice.state)
            }) {
                guard let self, self.panel.isVisible else { break }
                await Task.yield()
                guard self.panel.isVisible else { break }
                self.updateHeightPinnedToTop()
            }
        }
    }

    private func updateHeightPinnedToTop() {
        let next = measuredSize()
        let current = panel.frame
        guard abs(current.height - next.height) > 1 else { return }
        let screen = panel.screen ?? NSScreen.main
        let visible = screen?.visibleFrame ?? NSRect(x: 0, y: 0, width: 1440, height: 900)
        let top = min(current.maxY, visible.maxY - 24)
        let y = max(visible.minY + 24, top - next.height)
        panel.setFrame(NSRect(x: current.minX, y: y, width: next.width, height: next.height), display: true, animate: true)
    }
}

@MainActor
@Observable
private final class QuickBarState {
    var draft = ""
    var attachedClipboard: String?
    var attachedLabel = "Clipboard"
    var clipboardAvailable = false
    var clipboardSecretKinds: [String] = []
    var approvedFolderCount = 0
    var searchFoldersEnabled = false
    var profileApprovedCount = 0
    var useAIProfile = false
    var route: QuickBarRoute = .local
    var capabilities: QuickBarCapabilities = .localOnlyDefault
    var isAnswering = false
    var statusNote: String?
    var answerText = ""
    var answerFooter: String?
    var errorText: String?
    var notice: String?
    var focusRequestID: UInt64 = 0

    func reset() {
        draft = ""
        attachedClipboard = nil
        clipboardSecretKinds = []
        isAnswering = false
        statusNote = nil
        answerText = ""
        answerFooter = nil
        errorText = nil
        notice = nil
    }
}

/// Carbon global hotkey handler (needs zero Accessibility permission).
@MainActor
private final class HotKey {
    var pressed: () -> Void = {}
    private var registered: EventHotKeyRef?

    init() {
        var type = EventTypeSpec(eventClass: OSType(kEventClassKeyboard), eventKind: UInt32(kEventHotKeyPressed))
        let installed = InstallEventHandler(GetApplicationEventTarget(), { _, _, context in
            MainActor.assumeIsolated {
                Unmanaged<HotKey>.fromOpaque(context!).takeUnretainedValue().pressed()
            }
            return noErr
        }, 1, &type, Unmanaged.passUnretained(self).toOpaque(), nil)
        precondition(installed == noErr, "the quick prompt's key handler was not installed")
    }

    var holds: Bool { registered != nil }

    func register(_ shortcut: Shortcut) -> Bool {
        var made: EventHotKeyRef?
        let id = EventHotKeyID(signature: OSType(0x434C_4B51), id: 1) // "CLKQ"
        guard RegisterEventHotKey(shortcut.keyCode, shortcut.modifiers, id, GetApplicationEventTarget(), 0, &made) == noErr else {
            return false
        }
        clear()
        registered = made
        return true
    }

    func clear() {
        if let registered { UnregisterEventHotKey(registered) }
        registered = nil
    }
}

private final class QuickBarPanel: NSPanel {
    var onResignKey: (() -> Void)?
    var onEscape: (() -> Void)?

    init() {
        super.init(
            contentRect: NSRect(x: 0, y: 0, width: 640, height: 100),
            styleMask: [.borderless, .nonactivatingPanel],
            backing: .buffered,
            defer: true
        )
        isFloatingPanel = true
        level = .floating
        collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
        hidesOnDeactivate = false
        isReleasedWhenClosed = false
        isOpaque = false
        backgroundColor = .clear
        hasShadow = false
    }

    override var canBecomeKey: Bool { true }
    override var canBecomeMain: Bool { false }

    override func resignKey() {
        super.resignKey()
        onResignKey?()
    }

    override func cancelOperation(_ sender: Any?) {
        onEscape?()
    }

    override func performKeyEquivalent(with event: NSEvent) -> Bool {
        let flags = event.modifierFlags.intersection(.deviceIndependentFlagsMask)
        guard let key = event.charactersIgnoringModifiers?.lowercased() else {
            return super.performKeyEquivalent(with: event)
        }
        if flags == .command {
            switch key {
            case "v": return NSApp.sendAction(#selector(NSText.paste(_:)), to: nil, from: self)
            case "c": return NSApp.sendAction(#selector(NSText.copy(_:)), to: nil, from: self)
            case "x": return NSApp.sendAction(#selector(NSText.cut(_:)), to: nil, from: self)
            case "a": return NSApp.sendAction(#selector(NSText.selectAll(_:)), to: nil, from: self)
            case "z": return NSApp.sendAction(Selector(("undo:")), to: nil, from: self)
            default: break
            }
        } else if flags == [.command, .shift], key == "z" {
            return NSApp.sendAction(Selector(("redo:")), to: nil, from: self)
        }
        return super.performKeyEquivalent(with: event)
    }
}

private struct QuickBarView: View {
    @Bindable var state: QuickBarState
    let voice: LocalVoice
    let onSubmitInline: () -> Void
    let onSubmitChat: () -> Void
    let onToggleClipboard: () -> Void
    let onToggleFolderSearch: () -> Void
    let onToggleAIProfile: () -> Void
    let onSaveToInbox: () -> Void
    let onSaveAnswerToInbox: () -> Void
    let onScrubClipboard: () -> Void
    let onSelectRoute: (QuickBarRoute) -> Void
    let onDownloadLocalModel: () -> Void
    let onOpenLocalModels: () -> Void
    let onApplyPreset: (String) -> Void
    let onCopyAnswer: () -> Void
    let onStopAnswer: () -> Void
    let onDismiss: () -> Void

    @FocusState private var inputFocused: Bool
    @Environment(\.accessibilityReduceTransparency) private var reduceTransparency
    /// The input bar's symbols, and the dictation button's circle, which grow
    /// with the text they sit beside.
    @ScaledMetric(relativeTo: .title2) private var shieldSize: CGFloat = 16
    @ScaledMetric(relativeTo: .title2) private var micSize: CGFloat = 15
    @ScaledMetric(relativeTo: .title2) private var micSide: CGFloat = 28
    @ScaledMetric(relativeTo: .title2) private var sendSize: CGFloat = 22

    private var hasInput: Bool {
        !state.draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || state.attachedClipboard != nil
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            // 1. Primary Spotlight-style input bar
            HStack(spacing: 10) {
                Image(systemName: "lock.shield.fill")
                    .font(.system(size: shieldSize, weight: .semibold))
                    .foregroundStyle(.green)
                    .accessibilityHidden(true)

                ZStack(alignment: .leading) {
                    if state.draft.isEmpty {
                        Text(voice.isListening ? voice.statusTitle : "Ask Cloak anything privately…")
                            .font(.title2)
                            .foregroundStyle(.secondary)
                            .allowsHitTesting(false)
                            .accessibilityHidden(true)
                    }
                    TextField("", text: $state.draft)
                        .textFieldStyle(.plain)
                        .focusEffectDisabled()
                        .font(.title2)
                        .focused($inputFocused)
                        .accessibilityLabel("Ask Cloak")
                        .onSubmit {
                            if NSEvent.modifierFlags.contains(.shift) {
                                onSubmitChat()
                            } else {
                                onSubmitInline()
                            }
                        }
                }
                .frame(maxWidth: .infinity, minHeight: 28, alignment: .leading)

                // Offline Voice Dictation toggle (100% on-device SpeechAnalyzer)
                Button {
                    voice.toggleDictation(
                        currentDraft: { state.draft },
                        onUpdate: { state.draft = $0 }
                    )
                } label: {
                    Label(voice.isListening ? "Stop dictation" : "Dictate",
                          systemImage: voice.isListening ? "waveform.circle.fill" : "mic.fill")
                        .labelStyle(.iconOnly)
                        .font(.system(size: micSize, weight: .semibold))
                        .foregroundStyle(voice.isListening ? Color.red : Color.secondary)
                        .frame(width: micSide, height: micSide)
                        .background(
                            voice.isListening ? Color.red.opacity(0.16) : Color.primary.opacity(0.06),
                            in: Circle()
                        )
                }
                .buttonStyle(.plain)
                .tip(voice.isListening ? "Stop offline dictation" : "Dictate offline on this Mac (SpeechAnalyzer)")

                if state.isAnswering {
                    Button(action: onStopAnswer) {
                        Label("Stop", systemImage: "stop.circle.fill")
                            .labelStyle(.iconOnly)
                            .font(.system(size: sendSize))
                            .foregroundStyle(.orange)
                    }
                    .buttonStyle(.plain)
                    .tip("Stop generating")
                } else {
                    Button(action: onSubmitInline) {
                        Label("Send", systemImage: "arrow.up.circle.fill")
                            .labelStyle(.iconOnly)
                            .font(.system(size: sendSize))
                            .foregroundStyle(hasInput ? Color.accentColor : Color.secondary.opacity(0.35))
                    }
                    .buttonStyle(.plain)
                    .disabled(!hasInput)
                    .tip("Answer inline (Return) · Open in Chat (⇧Return)")
                }
            }
            .padding(.horizontal, 16)
            .padding(.top, 14)

            // 2. Opt-in Context & Quick Actions bar
            HStack(spacing: 6) {
                QuickBarChip(
                    title: state.attachedClipboard.map { "\(state.attachedLabel) (\($0.count) chars)" } ?? "Attach Clipboard",
                    symbol: state.attachedClipboard != nil ? "doc.on.clipboard.fill" : "doc.on.clipboard",
                    tint: state.attachedClipboard != nil
                        ? (state.clipboardSecretKinds.isEmpty ? .accentColor : .orange)
                        : .secondary,
                    active: state.attachedClipboard != nil,
                    action: onToggleClipboard
                )

                if state.approvedFolderCount > 0 {
                    QuickBarChip(
                        title: state.searchFoldersEnabled ? "Folders ON (\(state.approvedFolderCount))" : "Search Folders",
                        symbol: state.searchFoldersEnabled ? "folder.fill" : "folder",
                        tint: .teal,
                        active: state.searchFoldersEnabled,
                        action: onToggleFolderSearch
                    )
                }

                if state.route == .local && state.profileApprovedCount > 0 {
                    QuickBarChip(
                        title: state.useAIProfile ? "AI Profile ON" : "AI Profile",
                        symbol: state.useAIProfile ? "person.text.rectangle.fill" : "person.text.rectangle",
                        tint: .indigo,
                        active: state.useAIProfile,
                        action: onToggleAIProfile
                    )
                }

                if hasInput {
                    QuickBarChip(
                        title: "Save to Inbox",
                        symbol: "tray.and.arrow.down",
                        tint: .blue,
                        active: false,
                        action: onSaveToInbox
                    )
                }

                if state.attachedClipboard != nil || state.clipboardAvailable {
                    QuickBarChip(title: "Explain", symbol: "sparkles", tint: .secondary, active: false) {
                        onApplyPreset("Explain this concisely:")
                    }
                    QuickBarChip(title: "Fix & Polish", symbol: "wand.and.stars", tint: .secondary, active: false) {
                        onApplyPreset("Fix any issues and rewrite clearly:")
                    }
                    QuickBarChip(title: "Scrub Secrets", symbol: "eraser.line.dashed", tint: .orange, active: !state.clipboardSecretKinds.isEmpty, action: onScrubClipboard)
                }

                Spacer(minLength: 4)

                if let cloudProvider = state.capabilities.privateCloudProvider {
                    HStack(spacing: 2) {
                        QuickBarRoutePill(
                            title: "Local",
                            symbol: "laptopcomputer",
                            selected: state.route == .local,
                            tint: .green
                        ) {
                            onSelectRoute(.local)
                        }
                        QuickBarRoutePill(
                            title: cloudProvider,
                            symbol: "cloud",
                            selected: state.route == .privateCloud,
                            tint: .accentColor
                        ) {
                            onSelectRoute(.privateCloud)
                        }
                    }
                    .padding(2)
                    .background(Color.primary.opacity(0.06), in: Capsule())
                    .overlay(Capsule().strokeBorder(Color.primary.opacity(0.10), lineWidth: 1))
                    .tip("Switch between 100% offline local answers and Private Cloud (with local secret scrubbing).")
                }

                Button("Open in Chat") {
                    onSubmitChat()
                }
                .buttonStyle(.plain)
                .font(.caption.weight(.medium))
                .foregroundStyle(.secondary)
                .tip("Open this prompt in a full Cloak Chat window (⇧Return)")
            }
            .padding(.horizontal, 16)

            if state.route == .local && !state.capabilities.hasLocalModel {
                HStack(spacing: 8) {
                    if state.capabilities.isDownloadingLocalModel {
                        ProgressView()
                            .controlSize(.mini)
                        Text(state.capabilities.recommendedLocalModelTitle)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                        StatusPill("Downloading", .working)
                        Spacer(minLength: 4)
                        Button("View Progress") {
                            onOpenLocalModels()
                        }
                        .buttonStyle(.plain)
                        .font(.caption.weight(.medium))
                        .foregroundStyle(Color.accentColor)
                    } else {
                        Image(systemName: "arrow.down.circle.fill")
                            .font(.caption)
                            .foregroundStyle(Color.accentColor)
                            .accessibilityHidden(true)
                        Text("Local model")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                        StatusPill("Not downloaded", .off)
                        Spacer(minLength: 4)
                        if let cloudProvider = state.capabilities.privateCloudProvider {
                            Button("Use \(cloudProvider)") {
                                onSelectRoute(.privateCloud)
                            }
                            .buttonStyle(.plain)
                            .font(.caption.weight(.medium))
                            .foregroundStyle(.secondary)
                            .padding(.horizontal, 8)
                            .padding(.vertical, 3)
                            .background(Color.primary.opacity(0.07), in: Capsule())
                        }
                        Button("Download \(state.capabilities.recommendedLocalModelTitle)") {
                            onDownloadLocalModel()
                        }
                        .buttonStyle(.plain)
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(.white)
                        .padding(.horizontal, 9)
                        .padding(.vertical, 3)
                        .background(Color.accentColor, in: Capsule())
                    }
                }
                .padding(.horizontal, 12)
                .padding(.vertical, 7)
                .background(Color.primary.opacity(0.05), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(Color.primary.opacity(0.10), lineWidth: 1))
                .padding(.horizontal, 16)
            }

            if !state.clipboardSecretKinds.isEmpty {
                HStack(spacing: 6) {
                    Image(systemName: "exclamationmark.shield.fill")
                        .font(.caption)
                        .foregroundStyle(.orange)
                        .accessibilityHidden(true)
                    Text("Clipboard contains \(state.clipboardSecretKinds.joined(separator: ", ")). Click Scrub Secrets before sharing externally.")
                        .font(.caption2)
                        .foregroundStyle(.orange)
                        .lineLimit(2)
                }
                .padding(.horizontal, 16)
            }

            if let notice = state.notice {
                HStack(spacing: 6) {
                    Image(systemName: "checkmark.circle.fill")
                        .font(.caption)
                        .foregroundStyle(.green)
                        .accessibilityHidden(true)
                    Text(notice)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                .padding(.horizontal, 16)
            }

            if let voiceErr = voice.errorInfo {
                Text(voiceErr.message)
                    .font(.caption)
                    .foregroundStyle(.orange)
                    .padding(.horizontal, 16)
            }

            if let err = state.errorText {
                Text(err)
                    .font(.caption)
                    .foregroundStyle(.orange)
                    .padding(.horizontal, 16)
            }

            // 3. Inline streaming local answer panel
            if state.isAnswering || !state.answerText.isEmpty {
                Divider().opacity(0.45)
                VStack(alignment: .leading, spacing: 8) {
                    if let note = state.statusNote, state.answerText.isEmpty {
                        HStack(spacing: 8) {
                            ProgressView()
                                .controlSize(.small)
                            Text(note)
                                .font(.callout)
                                .foregroundStyle(.secondary)
                        }
                        .padding(.vertical, 6)
                    } else {
                        ScrollView {
                            Text(state.answerText)
                                .font(.callout)
                                .textSelection(.enabled)
                                .frame(maxWidth: .infinity, alignment: .leading)
                        }
                        .frame(maxHeight: 240)
                    }

                    if !state.answerText.isEmpty {
                        HStack(spacing: 8) {
                            Text(state.answerFooter ?? "Answered 100% locally on this Mac")
                                .font(.caption2)
                                .foregroundStyle(.secondary)
                            Spacer()
                            Button {
                                onSaveAnswerToInbox()
                            } label: {
                                Label("Save to Inbox", systemImage: "tray.and.arrow.down")
                                    .font(.caption.weight(.medium))
                                    .foregroundStyle(.secondary)
                                    .padding(.horizontal, 9)
                                    .padding(.vertical, 4)
                                    .background(Color.primary.opacity(0.07), in: Capsule())
                            }
                            .buttonStyle(.plain)
                            Button {
                                onCopyAnswer()
                            } label: {
                                Label("Copy Answer", systemImage: "doc.on.doc")
                                    .font(.caption.weight(.semibold))
                                    .foregroundStyle(.white)
                                    .padding(.horizontal, 10)
                                    .padding(.vertical, 4)
                                    .background(Color.accentColor, in: Capsule())
                            }
                            .buttonStyle(.plain)
                        }
                    }
                }
                .padding(.horizontal, 16)
            }
        }
        .padding(.bottom, 12)
        .frame(width: 640)
        .background(reduceTransparency ? Color(nsColor: .windowBackgroundColor) : Color.clear)
        .clipShape(RoundedRectangle(cornerRadius: 18, style: .continuous))
        .onChange(of: state.focusRequestID, initial: true) {
            inputFocused = true
        }
    }
}

private struct QuickBarChip: View {
    let title: String
    let symbol: String
    let tint: Color
    let active: Bool
    let action: () -> Void
    @State private var hovering = false

    var body: some View {
        Button(action: action) {
            Label(title, systemImage: symbol)
                .font(.caption2.weight(.medium))
                .foregroundStyle(active ? tint : (hovering ? .primary : .secondary))
                .padding(.horizontal, 8)
                .padding(.vertical, 4)
                .background(
                    active ? tint.opacity(0.14) : (hovering ? Color.primary.opacity(0.10) : Color.primary.opacity(0.05)),
                    in: Capsule()
                )
                .overlay(
                    Capsule().strokeBorder(active ? tint.opacity(0.35) : Color.primary.opacity(0.10), lineWidth: 1)
                )
        }
        .buttonStyle(.plain)
        .onHover { hovering = $0 }
    }
}

private struct QuickBarRoutePill: View {
    let title: String
    let symbol: String
    let selected: Bool
    let tint: Color
    let action: () -> Void
    /// The symbol, which grows with the title beside it.
    @ScaledMetric(relativeTo: .caption2) private var symbolSize: CGFloat = 10

    var body: some View {
        Button(action: action) {
            HStack(spacing: 3) {
                Image(systemName: symbol)
                    .font(.system(size: symbolSize, weight: .semibold))
                    .accessibilityHidden(true)
                Text(title)
                    .font(.caption2.weight(.semibold))
            }
            .foregroundStyle(selected ? tint : .secondary)
            .padding(.horizontal, 7)
            .padding(.vertical, 3)
            .background(selected ? tint.opacity(0.16) : Color.clear, in: Capsule())
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(selected ? .isSelected : [])
    }
}
