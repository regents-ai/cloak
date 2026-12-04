import AppKit
import CloakChat
import CloakDoor
import CloakSupervisor
import Foundation
import Observation
import os

/// What the Chat window holds: the saved conversations, the one shown, the
/// message being written, the one rewording at a time, and the turns being
/// sent. A conversation's first message fixes its mode (`Kind`). In V and
/// Token Inference, a turn leaves this Mac as reworded, or as written when
/// its owner presses Send Original Text on it or has Never reword ticked
/// (decision 11 in docs/plan.md), and only when its owner presses a Send,
/// or, with Review off, the box's Send, which sends it once it is reworded:
/// through Tor to a remote model, a V chat's paid through zkAPI by the
/// guest's payer, a new key for each request (`Payer`, decision 24), a
/// Token Inference chat's through the guest's sender from the one Tempo
/// wallet (`Wallet`, decisions 10 and 25). In either, a conversation whose
/// first message is a task is the agent's (decisions 12 and 26): each task
/// runs when its owner presses Run, its model requests reworded at the door
/// and paid as its chat's are. A conversation whose first message went to
/// NEAR is NEAR's (`NearMode`): each message goes there as written, at
/// once, paid by the owner's NEAR key. A conversation whose first message
/// went to the model on this Mac is Local Llama's: each message goes there
/// as written, with the conversation so far, and nothing leaves this Mac
/// (`Supervisor.answer`). With Saved chats off, a conversation started or
/// continued is kept in memory only (`unsaved`).
@MainActor
@Observable
final class Chat {
    /// The saved chats' one stage, so one open runs at a time.
    enum Access {
        /// Before the first open.
        case unopened
        /// Finding the key and reading the files: the first time, or
        /// `again` after they did not open.
        case opening(again: Bool)
        case open(ConversationStore)
        /// The key is missing while conversations are on disk, so none
        /// opens and no new key is made.
        case missingKey
        /// The keychain did not give the key, or the folder did not open;
        /// `again` when trying again did not open them either.
        case failed(again: Bool)
    }

    /// The one rewording under way, in all chats: one model on this Mac.
    struct Rewording {
        let conversation: UUID
        let original: String
        let asked: Asked
        let started: Date
        let task: Task<Void, Never>

        /// The turn asked again, or nil for a new message.
        var turn: UUID? {
            if case .again(let turn) = asked { turn } else { nil }
        }
    }

    /// What one rewording is for.
    enum Asked {
        /// A new message, with the box as it was written, picks and all, to
        /// give back if the rewording stops; the mode it was written in; and
        /// whether it is sent once reworded, as its press said: the box's
        /// Send, with Review off, rather than its Reword. `approvedProvider`
        /// carries a single-send provider-switch confirmation and is discarded
        /// automatically if rewording is cancelled or fails.
        case new(draft: String, picks: DetailPicks, mode: Kind, sends: Bool, approvedProvider: PayProvider? = nil)
        /// A turn asked again.
        case again(UUID)
    }

    enum Problem {
        case save
        case delete
    }

    /// The presses of Send on one turn still under way.
    struct Sending {
        let started: Date
        var presses = 1
    }

    /// Why a turn's last send stopped, kept with the turn until its next
    /// press of Send. Dismissing it hides its row only, so the card still
    /// says whether that send may have gone.
    struct SendStop {
        let reason: Reason
        var dismissed = false

        /// Why, from the way it was paid.
        enum Reason: Error {
            /// Token Inference's Boundless/Tempo wallet.
            case tempo(RemoteStop)
            /// Pay-Per-Prompt's Venice provider (Base USDC or Venice key).
            case venice(VeniceStop)
            /// Paranoid (V)'s zkAPI payer.
            case zkapi(PayStop)
            /// Private Cloud (NEAR), with the owner's NEAR key.
            case near(NearStop)
            /// Local Privacy Shield blocked credentials/private keys before leaving this Mac.
            case secretBlocked(String)
            /// Neural PII inspection failed or was unloaded while the fail-closed policy is active.
            case neuralPIIBlocked(String)

            var code: String {
                switch self {
                case .tempo(let stop): stop.code.rawValue
                case .venice(let stop): stop.kind.rawValue
                case .zkapi(let stop): stop.code.rawValue
                case .near(let stop): stop.kind.rawValue
                case .secretBlocked: "secret_blocked"
                case .neuralPIIBlocked: "neural_pii_unavailable"
                }
            }

            var detail: String {
                switch self {
                case .tempo(let stop): stop.detail
                case .venice(let stop): stop.text
                case .zkapi(let stop): stop.detail
                case .near(let stop): stop.text
                case .secretBlocked(let detail): detail
                case .neuralPIIBlocked(let detail): detail
                }
            }

            /// Whether the message may have reached the model, or been paid
            /// for, as the stop's own words say: the model answered with no
            /// text, or no answer came after the request went.
            var mayHaveGone: Bool {
                switch self {
                case .tempo(let stop): stop.code == .answerRefused
                case .venice(let stop): stop.sent
                case .zkapi(let stop): [.providerFailed, .answerRefused, .timedOut, .ended].contains(stop.code)
                case .near(let stop): stop.sent
                case .secretBlocked, .neuralPIIBlocked: false
                }
            }
        }
    }

    /// A rewording that ended without a reworded text, kept with its
    /// conversation until dismissed or the conversation's next rewording.
    struct Stop {
        let reason: RewriteStop
        /// The turn asked again, whose card says so; nil for a new message,
        /// which the box says so for.
        let turn: UUID?
        /// The new message's box, until it goes back into the box: at once
        /// when its conversation is shown as the rewording ends, else when
        /// it is next shown.
        var back: Back?
    }

    /// A new message's box as it was written.
    struct Back {
        let draft: String
        let picks: DetailPicks
    }

    /// A Local Llama answer under way, including live lifecycle stage and streamed partial text.
    struct Answering {
        let turn: UUID
        let started: Date
        var stage: LocalAnswerStage
        var didColdStart: Bool
        var partial = ""
        let task: Task<Void, Never>
    }

    /// An auto-start triggered by pressing Send/Run while Cloak was paused
    /// (Decision R3b), waiting for Cloak to reach `.running` before proceeding.
    struct AutoStart {
        let conversation: UUID
        let started: Date
        let task: Task<Void, Never>
    }

    /// Confirmation shown before sending an existing Token Inference thread's
    /// history to a newly selected provider (`Venice` ↔ `Boundless`).
    struct PendingProviderSwitch: Equatable {
        enum Action: Equatable {
            case submit(draft: String, picks: DetailPicks)
            case send(turn: UUID)
            case sendOriginal(turn: UUID)
        }

        let conversation: UUID
        let from: PayProvider
        let to: PayProvider
        let priorTurnCount: Int
        let action: Action
    }

    /// A conversation's mode, fixed by its first message.
    enum Kind: Hashable {
        case v
        case token
        case near
        case llama

        /// Whether its chats can be the agent's.
        var hasAgent: Bool {
            self == .v || self == .token
        }
    }

    let supervisor: Supervisor
    /// Read here for Never reword, Review and Saved chats.
    let settings: AppSettings
    let agent: Agent
    let folder: URL
    /// Boundless / Tempo wallet.
    let wallet: Wallet
    /// Venice (Base USDC / optional key), the default Pay-Per-Prompt provider (Decision N5.1b).
    let veniceMode: VeniceMode
    /// Arc Mainnet (`chainID: 5042`) & Circle CCTP V2 / Gateway wallet controller.
    let arcMode: ArcMode
    /// Paranoid (V) zkAPI payer.
    let payer: Payer
    let nearMode: NearMode
    /// One download for each model that answers Local Llama chats, the
    /// least memory first: read here for whether the chosen one is on this
    /// Mac, which a Local Llama chat needs.
    let downloads: [ModelDownload]
    /// Optional 44 MB uncensored LoRA adapter downloads, keyed by adapter name.
    let adapterDownloads: [String: ModelDownload]
    private(set) var access = Access.unopened
    /// Newest first.
    private(set) var conversations: [Conversation] = []
    /// Conversation files that did not open; they are left as they are.
    private(set) var unreadable: [UUID] = []
    /// The conversations started or continued while Saved chats was off:
    /// none of their changes is written, for as long as Cloak runs, even
    /// once it is on again, so what was said while it was off never reaches
    /// the disk. One saved before keeps its file as it was then.
    private(set) var unsaved: Set<UUID> = []
    var selection: UUID? {
        didSet {
            guard selection != oldValue else { return }
            voice.stopAll()
            pendingProviderSwitch = nil
            picks = DetailPicks()
            resetLocalAttachments()
            askDetails()
            giveBack()
        }
    }
    /// 100% on-device dictation and read-aloud controller.
    let voice = LocalVoice()
    /// The message being written.
    var draft = "" {
        didSet {
            guard draft != oldValue else { return }
            if Self.isBlank(draft) { picks = DetailPicks() }
            askDetails()
        }
    }
    /// Local-only file, PDF, document, or OCR'd image attachments for the next
    /// Local Mode turn. Cleared automatically when switching conversations,
    /// switching away from Local Mode, or submitting a turn so local files are
    /// never attached to cloud chats.
    var localAttachments: [LocalAttachment] = []
    var localAttachmentError: String?
    private var attachingLocalFileCount = 0
    var attachingLocalFiles: Bool { attachingLocalFileCount > 0 }
    var attachingMediaFiles = false
    @ObservationIgnored private var attachGeneration: UInt64 = 0
    @ObservationIgnored private var attachTasks: [UUID: Task<Void, Never>] = [:]
    @ObservationIgnored private var turnLocalAttachments: [UUID: [LocalAttachment]] = [:]

    /// True while extracted attachment text for `turn` is still in memory
    /// (cleared when Cloak quits so file contents are not persisted on disk).
    func hasLocalAttachments(for turn: UUID) -> Bool {
        !(turnLocalAttachments[turn] ?? []).isEmpty
    }

    /// Looks up a loaded attachment from a sent turn (while still in memory) for inspection preview.
    func localAttachment(id: UUID, in turn: UUID) -> LocalAttachment? {
        turnLocalAttachments[turn]?.first(where: { $0.id == id })
    }

    /// Verified end-to-end capabilities of the currently selected Local Mode model & engine.
    var localModelCapabilities: LocalModelCapabilities {
        if let ext = settings.externalLocalSelection {
            let server = DiscoveredLocalModel.ServerKind(rawValue: ext.serverName) ?? .lmStudio
            return LocalModelCatalog.externalCapabilities(server: server, modelID: ext.modelID)
        }
        return LocalModelCatalog.builtInRecord(for: answerDownload?.model.name)?.capabilities
            ?? LocalModelCapabilities(images: false, tools: false, streaming: true, reasoningEffort: true)
    }

    /// True only when the active Local Mode engine delivers raw image pixels end-to-end.
    var localModelSupportsImages: Bool {
        localModelCapabilities.images
    }

    /// True when the local composer holds a photo/image that cannot be viewed by the active
    /// text-only local model AND has no extracted OCR text (so sending would silently omit it).
    var hasUnsupportedImageAttachment: Bool {
        !localModelSupportsImages
            && localAttachments.contains(where: { $0.hasImagePayload && !$0.hasExtractedText })
    }

    /// True when an image has OCR text extracted locally, while the active model is text-only
    /// (distinguishing reading text in an image from understanding the image visually).
    var hasOCROnlyImageAttachment: Bool {
        !localModelSupportsImages
            && localAttachments.contains(where: { $0.hasImagePayload && $0.hasExtractedText })
    }

    /// Best built-in vision-capable local model download that fits this Mac (prefers already installed).
    var recommendedVisionDownload: ModelDownload? {
        let visionDownloads = downloads.filter { dl in
            dl.fits && (LocalModelCatalog.builtInRecord(for: dl.model.name)?.capabilities.images == true)
        }
        if let installed = visionDownloads.first(where: { $0.state == .installed }) {
            return installed
        }
        return visionDownloads.first
    }

    /// Switches Local Mode directly to a vision-capable built-in model (or kicks off its download).
    func switchToRecommendedVisionModel() {
        guard let target = recommendedVisionDownload else { return }
        settings.selectExternalLocal(nil)
        settings.answerModel = target.model.name
        if target.state != .installed && !target.isUnderWay {
            target.start()
        }
    }

    /// Count of active local-only chat requests currently running.
    var activeLocalRequestCount: Int {
        answering.count
    }

    /// Count of active cloud chat requests (sends + agent runs) currently running.
    var activeCloudRequestCount: Int {
        sending.count + agent.runs.count
    }

    /// Whether a local audio/video file is currently being transcribed on this Mac.
    var isTranscribingLocally: Bool {
        attachingLocalFiles && attachingMediaFiles
    }
    /// The details of the message being written, from the model on this Mac
    /// (decision 13), and what is picked for them. Cleared when the draft is
    /// emptied or another conversation is shown; given back with the draft
    /// when a new message's rewording stops (`giveBack`).
    private(set) var picks = DetailPicks()
    /// The details of the draft are being asked for.
    private(set) var askingDetails = false
    @ObservationIgnored private var detailsAsk: Task<Void, Never>?
    /// The mode the empty conversation's first message puts it in. Defaults to
    /// Local on first launch (Decision R2b) so new users can start immediately
    /// without wallets, keys, or Tor. In memory only.
    var kind = Kind.llama {
        didSet {
            if kind != oldValue {
                if kind != .llama {
                    resetLocalAttachments()
                }
                askDetails()
            }
        }
    }
    /// Whether the empty conversation's first message is a task, in a mode
    /// with the agent. In memory only: off at each launch.
    var agentOn = false {
        didSet {
            if agentOn != oldValue { askDetails() }
        }
    }
    /// Called when an answer completes in any mode (Local, NEAR, Token Inference,
    /// Anon V, or Agent) so the menu bar can highlight an unread reply if Chat
    /// is not currently in front.
    @ObservationIgnored var onAnswerArrived: ((UUID) -> Void)?
    /// The Funds sheet is shown, for the conversation in front.
    var showingWallet = false
    var showingModelPicker = false
    private var chooseModelWhenOpened = false
    /// The 3-step hardware-aware Welcome Tour sheet is shown.
    var showingTour = false
    /// Step to open the Welcome Tour on (`0` by default; `1` when opened from Local Agent Box).
    var tourStep = 0

    func openTour(step: Int = 0) {
        tourStep = step
        showingTour = true
    }
    private(set) var rewording: Rewording?
    /// An inline auto-start under way after pressing Send/Run while paused.
    private(set) var autoStarting: AutoStart?
    @ObservationIgnored private var expiryGuard: ExpiryGuard?
    /// By conversation. In memory only.
    var stops: [UUID: Stop] = [:]
    /// The unsent message last opened or added; see `isOpen(_:in:)`. In
    /// memory only.
    var opened: UUID?
    /// By turn.
    private(set) var sending: [UUID: Sending] = [:]
    /// In-flight send tasks, by turn, so deleting a chat cancels them cleanly.
    @ObservationIgnored private var sendTasks: [UUID: Task<Void, Never>] = [:]
    /// By turn. In memory only.
    var sendStops: [UUID: SendStop] = [:]
    /// The Local Llama answer under way, by conversation: one at a time in
    /// each.
    private(set) var answering: [UUID: Answering] = [:]
    /// Why each Local Llama message last asked has no answer, by turn. In
    /// memory only.
    private(set) var answerStops: [UUID: AnswerStop] = [:]
    /// Confirmation sheet/alert when sending in an existing Token Inference
    /// thread after switching between Venice and Boundless.
    var pendingProviderSwitch: PendingProviderSwitch?
    /// The last change to disk that failed.
    var problem: Problem?
    /// Each conversation's own Tor identity, so each has circuits of its
    /// own. In memory only: a conversation opened again gets a new one.
    @ObservationIgnored private var identities: [UUID: String] = [:]
    /// Per-conversation in-memory reversible alias maps for cloud Privacy Shield
    /// (Secret Tripwire + structured entities + Private Terms + optional NewmeanPII).
    /// Strictly in memory only — wiped on conversation delete or app quit.
    @ObservationIgnored private var privacyMaps: [UUID: RedactionMap] = [:]
    /// Active pre-send cloud request review session backed by the exact prepared wire payload.
    struct CloudReviewSession: Identifiable {
        var id: UUID { prepared.id }
        let prepared: PreparedCloudRequest
        let wire: Conversation
        let map: RedactionMap
        /// True when opened directly from the composer before creating a Turn.
        let fromComposerDraft: Bool
        let draftSnapshot: String?
        let picksSnapshot: DetailPicks?
        let allowDegradedNeural: Bool
    }

    /// Active pre-send cloud request review sheet, if open.
    var reviewingCloudRequest: CloudReviewSession?
    /// Shown inside the review sheet when edits/route changes invalidated the prior preview.
    var cloudReviewStaleNotice: String?
    /// Inline notice above a cloud composer (e.g. secret detected during pre-send review or unsupported file drop).
    var cloudComposerNotice: String?
    /// Active post-send "What Cloak sent" receipt inspector sheet, if open.
    var inspectingSentReceipt: SentCloudReceipt?
    /// Active "Try a cloud model…" continuation picker opened from a local answer.
    struct PendingCloudContinuation: Identifiable {
        let id = UUID()
        let sourceConversationID: UUID
        let sourceConversationTitle: String
        let sourceTurn: Turn
        let hadAttachments: Bool
        let hadEarlierTurns: Bool
    }
    var pendingCloudContinuation: PendingCloudContinuation?
    /// Immutable receipts captured from the exact prepared request at dispatch time (keyed by turn ID).
    private(set) var sentCloudReceipts: [UUID: SentCloudReceipt] = [:]
    /// Number of entities masked on each cloud turn (in memory only for UI badge).
    private(set) var shieldedCounts: [UUID: Int] = [:]
    /// Reason a cloud turn ran in explicit regex-only degraded mode after Neural PII inspection failed (in memory only).
    private(set) var degradedPrivacyTurns: [UUID: String] = [:]
    @ObservationIgnored private let logger = Logger(subsystem: "sh.regents.cloak.app", category: "chat")

    init(
        supervisor: Supervisor, settings: AppSettings, folder: URL, wallet: URL, queue: PayQueue, door: Door,
        nearMode: NearMode, downloads: [ModelDownload], adapterDownloads: [String: ModelDownload] = [:]
    ) {
        self.supervisor = supervisor
        self.settings = settings
        self.folder = folder
        let walletModel = Wallet(supervisor: supervisor, settings: settings, folder: wallet)
        self.wallet = walletModel
        let veniceMode = VeniceMode(supervisor: supervisor, settings: settings)
        self.veniceMode = veniceMode
        let arcMode = ArcMode(supervisor: supervisor, settings: settings, walletFolder: wallet)
        self.arcMode = arcMode
        let payer = Payer(
            queue: queue, running: { supervisor.phase == .running }, expiry: settings.depositExpires,
            keep: { settings.depositExpires = $0 }, chosen: { settings.vModel })
        self.payer = payer
        self.nearMode = nearMode
        self.downloads = downloads
        self.adapterDownloads = adapterDownloads
        let agent = Agent(parts: Agent.Parts(
            run: { supervisor.run($0) }, pass: { door.pass(for: $0, paying: $1) }, reworded: { door.reworded(for: $0) }))
        self.agent = agent
        self.expiryGuard = ExpiryGuard(payer: payer, settings: settings)
        Task {
            for await running in Observations({ supervisor.phase == .running }) {
                // Each start of Cloak is a new guest, without the agent's
                // earlier work.
                if running {
                    agent.restarted()
                    if settings.securityProfile.allowsTokenInference && settings.walletTermsAccepted {
                        Task { await veniceMode.refresh() }
                    }
                    if settings.securityProfile.allowsZkAPI && settings.walletTermsAccepted {
                        Task { try? await payer.loadModels() }
                    }
                }
                // V's deposit is read as Cloak starts (when allowed by profile & terms),
                // and forgotten as it stops.
                if !running || (settings.securityProfile.allowsZkAPI && settings.walletTermsAccepted) {
                    payer.follow()
                }
            }
        }
        Task {
            for await useTor in Observations({ settings.tokenTor }) {
                if !useTor && settings.securityProfile.allowsTokenInference && settings.walletTermsAccepted {
                    Task { await walletModel.refresh() }
                    Task { await veniceMode.refresh() }
                }
            }
        }
        Task {
            for await profile in Observations({ settings.securityProfile }) {
                if !self.isModeAllowed(self.kind) {
                    self.kind = .llama
                }
                if !profile.allowsAnyCloud, self.autoStarting != nil {
                    self.stopAutoStart()
                }
            }
        }
    }

    /// Whether `mode` is permitted by the user's active Security Profile.
    func isModeAllowed(_ mode: Kind) -> Bool {
        let profile = settings.securityProfile
        return switch mode {
        case .llama: true
        case .near: profile.allowsNear
        case .token: profile.allowsTokenInference
        case .v: profile.allowsZkAPI
        }
    }

    /// Plain-English refusal reason if `mode` is disabled by the active Security Profile.
    func modeRefusal(_ mode: Kind) -> String? {
        guard !isModeAllowed(mode) else { return nil }
        return settings.securityProfile.refusalMessage(for: mode.name)
    }

    var selected: Conversation? {
        conversations.first { $0.id == selection }
    }

    var isOpen: Bool {
        if case .open = access { true } else { false }
    }

    /// The download of the model that rewords, which every Start needs.
    var rewordingDownload: ModelDownload {
        // The manifest lists the model that rewords among those that answer
        // Local Llama chats (decision 21).
        downloads.first(where: \.rewords)!
    }

    /// The best everyday Local answer model that fits this Mac's memory,
    /// matching `Settings → Local Models`'s hardware guidance (`Inkling 2 Mini
    /// (Fast)` on 16 GB+ Macs, `Qwen 3.5 4B (Fast + Vision)` on 8 GB Macs).
    var recommendedLocalDownload: ModelDownload {
        let chatDownloads = downloads.filter { !$0.rewords }
        let preferred = MacHardwareProfile.current.localModelGuidance.recommendedBuiltInID
        return chatDownloads.first(where: { $0.fits && $0.model.name == preferred })
            ?? chatDownloads.first(where: { $0.fits && $0.model.engine == .vmlx })
            ?? chatDownloads.last(where: \.fits)
            ?? rewordingDownload
    }

    /// Selects and starts downloading the recommended Local model for this Mac.
    func downloadRecommendedLocalModel() {
        let target = recommendedLocalDownload
        settings.answerModel = target.rewords ? nil : target.model.name
        target.start()
    }

    /// Whether pressing Send/Run while paused can automatically start Cloak
    /// inline (Decision R3b): paused, ready, or recovered from `.modelMissing`
    /// once the rewording model is on disk, with no auto-start already in flight.
    var canAutoStart: Bool {
        let startable =
            supervisor.phase == .paused
            || supervisor.phase == .ready
            || supervisor.phase == .needsAttention(.modelMissing)
        return startable
            && settings.securityProfile.allowsAnyCloud
            && rewordingDownload.state == .installed
            && autoStarting == nil
    }

    /// Whether Cloak is either running now or ready to auto-start on Send.
    private var runningOrCanAutoStart: Bool {
        supervisor.phase == .running || canAutoStart
    }

    /// Whether the local prompt rewriter model is downloaded and fits on this Mac
    /// so Direct Token Inference can reword prompts locally without booting the VM.
    var canRewordLocally: Bool {
        rewordingDownload.state == .installed && rewordingDownload.fits
    }

    /// Rewording needs the store open, Cloak running (or ready to auto-start, or
    /// standalone local rewriter ready in Direct Token Inference) and no rewording
    /// under way in any chat: one model on this Mac.
    var canReword: Bool {
        let directTokenReword = selected.map(kind(of:)) == .token && !settings.tokenTor && canRewordLocally
        return isOpen && rewording == nil && autoStarting == nil && (runningOrCanAutoStart || directTokenReword)
    }

    /// With Never reword ticked, a message is added without Cloak running;
    /// its card then says why Send is off. A task runs unless running it is
    /// certain to stop, or one runs in its conversation already. A NEAR
    /// message goes unless sending it is certain to stop (auto-starting Cloak
    /// if Tor is on and Cloak is paused). A Local message is asked unless
    /// asking is certain to stop (`llamaBlock`), or the model is answering in
    /// its conversation already.
    var canSubmit: Bool {
        guard let selected, autoStarting == nil else { return false }
        let mode = kind(of: selected)
        guard isModeAllowed(mode) else { return false }
        if mode == .llama {
            let hasContent = !Self.isBlank(draft) || !localAttachments.isEmpty
            return hasContent && !attachingLocalFiles && !hasUnsupportedImageAttachment && isOpen && llamaBlock == nil && answering[selected.id] == nil
        }
        guard !Self.isBlank(draft) else { return false }
        if isAgent(selected) { return isOpen && runBlock(in: mode) == nil && agent.runs[selected.id] == nil }
        if mode == .near {
            return isOpen && (nearMode.sendBlock == nil || (nearMode.hasKey == true && nearMode.route == nil && canAutoStart))
        }
        if mode == .token && !settings.tokenTor {
            return isOpen && rewording == nil && (settings.neverReword || canRewordLocally)
        }
        return settings.neverReword ? isOpen : canReword
    }

    private func resetLocalAttachments() {
        attachGeneration &+= 1
        for task in attachTasks.values { task.cancel() }
        attachTasks.removeAll()
        attachingLocalFileCount = 0
        attachingMediaFiles = false
        localAttachments = []
        localAttachmentError = nil
    }

    /// Attaches one or more local PDF, document, photo, audio/video recording, or text/code files
    /// to the next Local Mode turn. Runs off the main thread so SpeechAnalyzer transcription,
    /// RecognizeDocumentsRequest table extraction, and image encoding never block the UI.
    func attachLocalFiles(_ urls: [URL]) {
        guard !urls.isEmpty else { return }
        localAttachmentError = nil
        attachingLocalFileCount += 1
        let hasMedia = urls.contains { url in
            let ext = url.pathExtension.lowercased()
            return LocalAttachment.audioExtensions.contains(ext) || LocalAttachment.videoExtensions.contains(ext)
        }
        if hasMedia { attachingMediaFiles = true }
        let generation = attachGeneration
        let targetConversation = selection
        let taskID = UUID()
        attachTasks[taskID] = Task { [weak self] in
            let outcome: ([LocalAttachment], [String]) = await Task.detached(priority: .userInitiated) {
                var items: [LocalAttachment] = []
                var errors: [String] = []
                for url in urls {
                    guard !Task.isCancelled else { break }
                    do {
                        items.append(try await LocalAttachment.fromAsync(url: url))
                    } catch is CancellationError {
                        break
                    } catch {
                        errors.append(error.localizedDescription)
                    }
                }
                return (items, errors)
            }.value
            guard let self else { return }
            self.attachTasks[taskID] = nil
            // Drop results cleanly if the user switched conversations, left Local Mode,
            // or submitted a turn while reading so stale work never leaks back.
            guard self.attachGeneration == generation, !Task.isCancelled else { return }
            self.attachingLocalFileCount = max(0, self.attachingLocalFileCount - 1)
            if self.attachingLocalFileCount == 0 {
                self.attachingMediaFiles = false
            }
            guard self.selection == targetConversation,
                let selected = self.selected, self.kind(of: selected) == .llama
            else { return }
            for item in outcome.0 {
                self.localAttachments.removeAll { $0.name == item.name && $0.kind == item.kind }
                self.localAttachments.append(item)
            }
            if !outcome.1.isEmpty {
                self.localAttachmentError = outcome.1.joined(separator: " ")
            }
        }
    }

    func removeLocalAttachment(_ id: UUID) {
        localAttachments.removeAll { $0.id == id }
    }

    /// Whether the shown chat's messages would be reworded while another
    /// chat's rewording runs, so its box says so, with Cancel: a V or Token
    /// Inference chat that is not the agent's, with Never reword off.
    var rewordsElsewhere: Bool {
        guard !settings.neverReword, let selected, let rewording, rewording.conversation != selected.id else { return false }
        let mode = kind(of: selected)
        return (mode == .v || mode == .token) && !isAgent(selected)
    }

    /// The mode of `conversation`: as its first message made it, or, while
    /// it has none, as the one being reworded was written in, or as chosen.
    /// A saved conversation with no mark is V's.
    func kind(of conversation: Conversation) -> Kind {
        guard !conversation.turns.isEmpty else { return firstMode(of: conversation.id) ?? kind }
        if conversation.isNear { return .near }
        if conversation.isLlama { return .llama }
        return conversation.isToken ? .token : .v
    }

    /// Whether `conversation` is the agent's: as its first turn is, or, while
    /// it has none, as chosen, unless its first message is being reworded.
    func isAgent(_ conversation: Conversation) -> Bool {
        conversation.turns.isEmpty ? firstMode(of: conversation.id) == nil && agentOn && kind.hasAgent : conversation.isAgent
    }

    /// The mode the first message of the conversation, being reworded now,
    /// was written in: chosen at its press, whatever is chosen since for
    /// another new chat.
    private func firstMode(of id: UUID) -> Kind? {
        guard let rewording, rewording.conversation == id, case .new(_, _, let mode, _, _) = rewording.asked else { return nil }
        return mode
    }

    func isNear(_ conversation: Conversation) -> Bool {
        kind(of: conversation) == .near
    }

    func isLlama(_ conversation: Conversation) -> Bool {
        kind(of: conversation) == .llama
    }

    /// Marks `conversation`, while it is empty, with `mode`, as its first
    /// turn goes in; a V conversation has no mark.
    private func mark(_ conversation: inout Conversation, as mode: Kind) {
        guard conversation.turns.isEmpty else { return }
        conversation.token = mode == .token ? true : nil
        conversation.near = mode == .near ? true : nil
        conversation.nearModel = mode == .near ? settings.nearModel : nil
        conversation.llama = mode == .llama ? true : nil
    }

    /// Resolves the NEAR Confidential TEE model ID for `conversation`:
    /// uses the conversation's pinned `nearModel`, defaults legacy answered NEAR
    /// threads to `Near.model`, and uses `settings.nearModel` for new threads.
    func resolvedNearModelID(for conversation: Conversation? = nil) -> String {
        if let pinned = conversation?.nearModel, !pinned.isEmpty {
            return pinned
        }
        if let conversation, conversation.isNear, !conversation.turns.isEmpty {
            return Near.model
        }
        return settings.nearModel
    }

    /// The download of the model chosen to answer Local Llama chats
    /// (`AppSettings.answerModel`). Never silently falls back to the prompt
    /// rewriter (`Qwen 3.5 9B`), which Settings marks as not selectable for Local chat.
    var answerDownload: ModelDownload? {
        if let chosen = settings.answerModel {
            return downloads.first { $0.model.name == chosen } ?? recommendedLocalDownload
        }
        return recommendedLocalDownload
    }

    /// Strips a leading `vendor/` prefix from a model identifier for compact
    /// titlebar/header display while preserving the model's full name.
    static func shortModelName(_ id: String) -> String {
        id.split(separator: "/").last.map(String.init) ?? id
    }

    /// Provider label shown beside the model name where a mode routes to a
    /// named remote provider. Built-in Pi Agent in Token Inference always routes
    /// through Boundless + Tempo (`run()`), never Venice.
    func activeProviderName(for mode: Kind, conversation: Conversation? = nil) -> String? {
        let isAgentThread = conversation.map(isAgent) ?? agentOn
        return switch mode {
        case .llama, .v: nil
        case .near: "NEAR"
        case .token: (!isAgentThread && usesVenice(for: conversation)) ? "Venice" : "Boundless"
        }
    }

    /// Concise active model label for `mode` and `conversation`, always non-empty
    /// so users can glance at what model will answer in every mode.
    func activeModelName(for mode: Kind, conversation: Conversation? = nil) -> String {
        let isAgentThread = conversation.map(isAgent) ?? agentOn
        switch mode {
        case .llama:
            if let ext = settings.externalLocalSelection {
                return "\(ext.displayName) · \(ext.serverName)"
            }
            guard let label = answerDownload?.model.label else { return "No model" }
            return activeUnfilteredLora != nil ? "\(label) · Unfiltered" : label
        case .near:
            return NearModel.displayName(for: resolvedNearModelID(for: conversation), in: nearMode.models)
        case .token:
            if !isAgentThread && usesVenice(for: conversation) {
                if let pinnedID = conversation?.venice?.model {
                    if let live = veniceMode.models?.first(where: { $0.id == pinnedID }) {
                        return live.name
                    }
                    if settings.veniceModel?.id == pinnedID, let savedName = settings.veniceModel?.name {
                        return savedName
                    }
                    return Self.shortModelName(pinnedID)
                }
                if let choice = veniceMode.effectiveChoice {
                    return choice.name
                }
                return "Auto"
            }
            return Self.shortModelName(wallet.model)
        case .v:
            if let live = payer.model {
                return Self.shortModelName(live)
            }
            if let chosen = settings.vModel, !chosen.isEmpty {
                return Self.shortModelName(chosen)
            }
            return "Auto"
        }
    }

    /// Full model identifier shown inside the mode popover and tooltips.
    func activeModelFullName(for mode: Kind, conversation: Conversation? = nil) -> String {
        switch mode {
        case .llama:
            if let ext = settings.externalLocalSelection {
                return "\(ext.modelID) via \(ext.serverName) (\(ext.baseURL.absoluteString))"
            }
            guard let model = answerDownload?.model else { return "No local model selected" }
            return activeUnfilteredLora != nil ? "\(model.label) (Unfiltered LoRA)" : model.label
        case .near:
            return resolvedNearModelID(for: conversation)
        case .token:
            if activeProviderName(for: mode, conversation: conversation) == "Venice" {
                if let pinnedID = conversation?.venice?.model {
                    if let live = veniceMode.models?.first(where: { $0.id == pinnedID }) {
                        return "\(live.name) (\(live.id))"
                    }
                    return pinnedID
                }
                if let choice = veniceMode.effectiveChoice {
                    return "\(choice.name) (\(choice.id))"
                }
                return "Auto (first available Private/TEE model once Cloak starts)"
            }
            return wallet.model
        case .v:
            if let live = payer.model {
                return live
            }
            if let chosen = settings.vModel, !chosen.isEmpty {
                return chosen
            }
            return "Auto (lowest-cost zkAPI model once Cloak starts)"
        }
    }

    /// The optional 44 MB uncensored LoRA adapter for the currently selected
    /// Local model when `settings.unfilteredLocal` is enabled; nil otherwise.
    var activeUnfilteredLora: Manifest.Model.Adapter? {
        guard settings.unfilteredLocal, let adapter = answerDownload?.model.unfilteredLora else { return nil }
        return adapter
    }

    /// Why a Local Llama message is certain to stop if asked now.
    enum LlamaBlock {
        /// The model chosen is not one this release has.
        case unknown
        /// This Mac can't run the model chosen.
        case mac(ModelDownload)
        /// The model (or its optional Unfiltered adapter) is not on this Mac.
        case missing(ModelDownload)

        @MainActor var words: String {
            switch self {
            case .unknown: "Choose a model in Settings."
            case .mac: "This Mac can't run the chosen model."
            case .missing(let download):
                download.model.memory == 0 ? "Download the Unfiltered adapter to ask." : "Download the model to ask."
            }
        }
    }

    /// Why a Local Llama message can't be asked now, or nil when it can: off
    /// only where asking is certain to stop. Another model never answers in
    /// the chosen one's place. Cloak need not be running.
    var llamaBlock: LlamaBlock? {
        if settings.externalLocalSelection != nil { return nil }
        guard let download = answerDownload else { return .unknown }
        guard download.fits else { return .mac(download) }
        guard download.state == .installed else { return .missing(download) }
        if let adapter = activeUnfilteredLora, let adapterDownload = adapterDownloads[adapter.name],
            adapterDownload.state != .installed
        {
            return .missing(adapterDownload)
        }
        return nil
    }

    /// Snapshot of which Private Cloud rails are currently funded or configured.
    var privateCloudAvailability: PrivateCloudAvailability {
        let profile = settings.securityProfile
        let nearReady = profile.allowsNear && nearMode.hasKey == true
        let veniceFunded: Bool = switch settings.venicePays {
        case .key:
            veniceMode.hasKey == true && (veniceMode.keyAccount?.canSpend ?? true)
        case .wallet:
            veniceMode.credit?.canSpend == true
        }
        let veniceReady = profile.allowsTokenInference && veniceFunded
        let boundlessReady = profile.allowsTokenInference && wallet.presence.address != nil && !wallet.lacksFunds && wallet.look != nil
        let zkapiReady = profile.allowsZkAPI && (payer.state == .ready || payer.state == .settling)
        return PrivateCloudAvailability(
            nearReady: nearReady,
            veniceReady: veniceReady,
            boundlessReady: boundlessReady,
            zkapiReady: zkapiReady)
    }

    /// Deterministic routing decision for a plain-English Private Cloud intent preset,
    /// honoring Security Profile and runtime provider cooldowns.
    func smartPrivateDecision(for preset: SmartPrivatePreset? = nil) -> SmartPrivateDecision {
        SmartPrivateRouter.resolve(
            preset: preset ?? settings.smartPrivatePreset,
            availability: privateCloudAvailability,
            profile: settings.securityProfile,
            health: SmartRouterHealthTracker.shared.snapshot())
    }

    /// Applies a plain-English Private Cloud intent (`Fast`, `Coding`, `Reasoning`),
    /// switching transparently to the resolved rail without silent fallback.
    func applySmartPrivate(_ preset: SmartPrivatePreset) {
        settings.smartPrivatePreset = preset
        let decision = smartPrivateDecision(for: preset)
        agentOn = false
        switch decision.rail {
        case .near:
            selectMode(.near)
        case .venice:
            selectMode(.token)
            selectPayProvider(.venice)
        case .boundless:
            selectMode(.token)
            selectPayProvider(.boundless)
        case .zkapi:
            selectMode(.v)
        }
    }

    /// Switches the active Saved Project Profile across Chat and Connected Apps,
    /// applying its preferred route cleanly when set.
    func selectProjectProfile(_ id: UUID?) {
        settings.activateProjectProfile(id)
        guard let profile = settings.activeProjectProfile else { return }
        switch profile.route {
        case .keepCurrent:
            break
        case .local:
            selectMode(.llama)
        case .near:
            selectMode(.near)
        case .venice:
            selectMode(.token)
            selectPayProvider(.venice)
        case .boundless:
            selectMode(.token)
            selectPayProvider(.boundless)
        case .zkapi:
            selectMode(.v)
        }
    }

    /// Whether the agent of `conversation`, which has earlier tasks, starts
    /// without them: Cloak has started again since it last ran one.
    func startsFresh(_ conversation: Conversation) -> Bool {
        conversation.isAgent && agent.runs[conversation.id] == nil && !agent.ran.contains(conversation.id)
    }

    /// Whether `turn` is its conversation's open message, the one card that
    /// can be edited, reworded again and sent: the one last opened or added
    /// while it is not answered, otherwise the last message while it is not
    /// answered. Every other card is shrunk.
    func isOpen(_ turn: Turn, in conversation: Conversation) -> Bool {
        guard turn.answer == nil else { return false }
        if conversation.turns.contains(where: { $0.id == opened && $0.answer == nil }) { return turn.id == opened }
        return turn.id == conversation.turns.last?.id
    }

    /// Why Send is off for `turn`, in a chat of `mode`, now, or nil when it
    /// is on. Off only where sending is certain to stop: a reworded text
    /// left blank; Cloak not running, so nothing is routed through Tor; in
    /// Token Inference, no wallet, or, as the network last showed the
    /// wallet, no funds; in V, the chain at the latest block read showing
    /// the deposit closed. A V send with no deposit goes, and the payer
    /// answers it. The card hides this action while a request is under way.
    /// Whether Token Inference currently routes to Venice (`settings.payProvider == .venice`).
    /// Toggling between Venice and Boundless works both before the first message and mid-chat.
    func usesVenice(for conversation: Conversation?) -> Bool {
        settings.payProvider == .venice
    }

    /// Switches the active Token Inference provider (Venice ↔ Boundless) and
    /// warms the newly selected provider's state when Cloak is running.
    func selectPayProvider(_ provider: PayProvider) {
        guard settings.payProvider != provider else { return }
        settings.payProvider = provider
        pendingProviderSwitch = nil
        guard settings.securityProfile.allowsTokenInference && settings.walletTermsAccepted else { return }
        guard supervisor.phase == .running || !settings.tokenTor else { return }
        Task {
            switch provider {
            case .boundless:
                await wallet.refresh()
            case .venice:
                if veniceMode.models == nil {
                    await veniceMode.refresh()
                }
            }
        }
    }

    /// Returns the prior provider and answered-turn count when sending in
    /// `conversation` would share existing Token Inference history with a
    /// different provider than the one that last answered it. `approved` is
    /// scoped to the single in-flight send that the user explicitly confirmed
    /// and is never persisted across cancelled or abandoned sends.
    func providerSwitchNeeded(
        for conversation: Conversation, excluding turn: UUID? = nil, approved: PayProvider? = nil
    ) -> (from: PayProvider, to: PayProvider, priorTurns: Int)? {
        guard kind(of: conversation) == .token, !isAgent(conversation) else { return nil }
        let target = settings.payProvider
        if approved == target { return nil }
        guard let raw = conversation.lastTokenProvider, let prior = PayProvider(rawValue: raw), prior != target else {
            return nil
        }
        let priorTurns = conversation.turns.filter { $0.id != turn && $0.answer != nil }.count
        guard priorTurns > 0 else { return nil }
        return (prior, target, priorTurns)
    }

    func cancelProviderSwitch() {
        pendingProviderSwitch = nil
    }

    /// User confirmed sending the existing thread's full history to the newly
    /// selected Token Inference provider for this single send. Approval is
    /// bound to this send only and discarded automatically if it cancels or stops.
    func confirmProviderSwitchSendContext() {
        guard let pending = pendingProviderSwitch else { return }
        pendingProviderSwitch = nil
        switch pending.action {
        case .submit:
            submit(approvedProvider: pending.to)
        case .send(let turn):
            send(turn, in: pending.conversation, approvedProvider: pending.to)
        case .sendOriginal(let turn):
            sendOriginal(turn, in: pending.conversation, approvedProvider: pending.to)
        }
    }

    /// User chose to start a fresh Token Inference thread on the newly selected
    /// provider with only the new message (no prior thread context shared).
    func confirmProviderSwitchNewThread() {
        guard let pending = pendingProviderSwitch else { return }
        pendingProviderSwitch = nil
        switch pending.action {
        case .submit(let written, let picked):
            agentOn = false
            kind = .token
            newConversation()
            picks = picked
            draft = written
            submit()
        case .send(let turn), .sendOriginal(let turn):
            let asOriginal: Bool
            if case .sendOriginal = pending.action { asOriginal = true } else { asOriginal = false }
            guard var oldConversation = conversations.first(where: { $0.id == pending.conversation }),
                let oldIndex = oldConversation.turns.firstIndex(where: { $0.id == turn })
            else { return }
            let oldTurn = oldConversation.turns[oldIndex]
            let newTurn = Turn(original: oldTurn.original, reworded: asOriginal ? nil : oldTurn.reworded)
            if oldTurn.answer == nil {
                oldConversation.turns.remove(at: oldIndex)
                sendStops[turn] = nil
                update(oldConversation)
            }
            agentOn = false
            kind = .token
            newConversation()
            guard var fresh = selected else { return }
            mark(&fresh, as: .token)
            fresh.turns.append(newTurn)
            opened = newTurn.id
            update(fresh)
            send(newTurn.id, in: fresh.id)
        }
    }

    func sendBlock(_ turn: Turn, in mode: Kind, for conversation: Conversation? = nil) -> String? {
        if let reworded = turn.reworded, Self.isBlank(reworded) { return "Reword it to send." }
        return baseSendBlock(in: mode, for: conversation)
    }

    /// Why Send Original Text is off now, or nil when it is on: enforces
    /// `SecurityProfile.enforcesPromptRewriting` (`zkAPI only` locks
    /// rewriting ON so raw prompts can never bypass the local rewriter).
    func originalBlock(in mode: Kind, for conversation: Conversation? = nil) -> String? {
        if settings.securityProfile.enforcesPromptRewriting {
            return "Prompt rewriting is locked ON with the '\(settings.securityProfile.title)' security profile."
        }
        return baseSendBlock(in: mode, for: conversation)
    }

    private func baseSendBlock(in mode: Kind, for conversation: Conversation? = nil) -> String? {
        if let refusal = modeRefusal(mode) { return refusal }
        let target = conversation ?? selected
        if mode == .token, usesVenice(for: target) {
            return veniceMode.sendBlock(for: target, canAutoStart: canAutoStart)
        }
        return switch block(in: mode) {
        case .notRunning?: "Start Cloak to send."
        case .noWallet?: "Create a wallet to send."
        case .noFunds?: "Add funds to send."
        case .closed?: "Deposit closed."
        case nil: nil
        }
    }

    /// Why Run is off now, or nil when it is on: off only where running is
    /// certain to stop, as for Send.
    func runBlock(in mode: Kind) -> String? {
        if let refusal = modeRefusal(mode) { return refusal }
        return switch block(in: mode, forAgent: true) {
        case .notRunning?: "Start Cloak to run."
        case .noWallet?: "Create a wallet to run."
        case .noFunds?: "Add funds to run."
        case .closed?: "Deposit closed."
        case nil: nil
        }
    }

    /// Whether Send and Run are off for a reason Funds fixes: no wallet,
    /// no funds, no Venice key, or a deposit closed.
    func walletBlocks(in mode: Kind) -> Bool {
        let agentActive = selected.map(isAgent) ?? false
        if mode == .token, !agentActive, usesVenice(for: selected) {
            return veniceMode.walletBlocks(for: selected)
        }
        return switch block(in: mode, forAgent: agentActive) {
        case .noWallet?, .noFunds?, .closed?: true
        case .notRunning?, nil: false
        }
    }

    private func block(in mode: Kind, forAgent: Bool = false) -> Block? {
        let running = (mode == .token && !forAgent && !settings.tokenTor) || runningOrCanAutoStart
        return mode == .token
            ? Block(running: running, hasWallet: wallet.presence.address != nil, lacksFunds: wallet.lacksFunds)
            : Block(running: running, closed: payer.closed)
    }

    /// Finds the key, or makes the first one, then opens every conversation
    /// file. The keychain may ask first. After a failure it tries again;
    /// while an open is under way, and once they are open or locked, it
    /// does nothing.
    func open() async {
        let again: Bool
        switch access {
        case .unopened: again = false
        case .failed, .missingKey: again = true
        case .opening, .open: return
        }
        access = .opening(again: again)
        let folder = self.folder
        do {
            guard let key = try await ConversationStore.key(
                for: folder,
                alsoSealed: [wallet.folder.appending(path: "deposit"), Launch.layout.agents],
                find: Keychain.find, make: Keychain.make)
            else {
                logger.error("the conversations' key is missing; none is made over their files")
                unreadable = try ConversationStore.ids(in: folder)
                access = .missingKey
                return
            }
            let store = ConversationStore(folder: folder, key: key)
            var conversations = [Conversation](), unreadable = [UUID]()
            for entry in try store.load() {
                switch entry {
                case .conversation(let conversation): conversations.append(conversation)
                case .unreadable(let id): unreadable.append(id)
                }
            }
            if !unreadable.isEmpty { logger.error("\(unreadable.count) conversation files did not open; they are left as they are") }
            self.conversations = conversations.sorted { $0.created > $1.created }
            self.unreadable = unreadable
            access = .open(store)
            let chooseModel = chooseModelWhenOpened
            chooseModelWhenOpened = false
            newConversation(choosingModel: chooseModel)
            if !chooseModel {
                selection = self.conversations.first?.id
            }
            wallet.deposits = DepositStore(folder: wallet.folder, key: key)
            await wallet.find()
        } catch {
            logger.error("cannot open the conversations: \(String(describing: error), privacy: .public)")
            access = .failed(again: again)
        }
    }

    /// Shows the empty conversation, made if there is none. It is saved with
    /// its first turn. One whose first message is being reworded is not
    /// empty for this.
    func newConversation(choosingModel: Bool = false) {
        guard isOpen else {
            if choosingModel { chooseModelWhenOpened = true }
            return
        }
        if let empty = conversations.first(where: {
            $0.turns.isEmpty && $0.id != rewording?.conversation && $0.id != autoStarting?.conversation
        }) {
            selection = empty.id
        } else {
            let conversation = Conversation()
            conversations.insert(conversation, at: 0)
            selection = conversation.id
        }
        if choosingModel { showingModelPicker = true }
    }

    /// The quick prompt's Return: a new V chat whose box holds `text`, as if
    /// typed there; nothing is sent or reworded. An empty Return changes
    /// nothing here. The box is one for every chat and follows a change of
    /// chat, so what it holds stays, `text` after it: its picks first go on
    /// as lines of its text, as a change of chat clears them, and a message
    /// given back to the new chat (`giveBack`) joins it. Before the store
    /// opens, the text waits for the empty conversation it opens on.
    func compose(_ text: String) {
        guard !Self.isBlank(text) else { return }
        agentOn = false
        let held = picks.message(draft)
        if held != draft {
            picks = DetailPicks()
            draft = held
        }
        newConversation()
        draft = Self.isBlank(draft) ? text : draft + "\n\n" + text
    }

    /// Switches the active mode (bound to Command-1 through Command-4).
    /// If viewing a non-empty thread, opens a fresh empty chat in `mode` first.
    /// Modes disallowed by the active Security Profile are refused.
    func selectMode(_ mode: Kind) {
        guard isOpen, isModeAllowed(mode) else { return }
        if selected?.turns.isEmpty != true {
            newConversation()
        }
        kind = mode
    }

    /// Keep earlier turns in their original chat when changing a cloud model.
    /// An existing Boundless agent stays an agent even if plain chats use Venice.
    func startChatForModelChange(in mode: Kind) {
        let usesAgent = selected.map(isAgent) ?? agentOn
        selectMode(mode)
        agentOn = usesAgent
    }

    /// Deletes whichever non-empty or unreadable thread is currently selected
    /// (bound to Command-Shift-Delete). Empty "New chat" placeholders are left alone.
    func deleteSelected() {
        guard let id = selection else { return }
        if unreadable.contains(id) {
            deleteUnreadable(id)
            return
        }
        guard let selected = conversations.first(where: { $0.id == id }), !selected.turns.isEmpty else { return }
        delete(id)
    }

    func delete(_ id: UUID) {
        guard case .open(let store) = access, let removedIndex = conversations.firstIndex(where: { $0.id == id }) else { return }
        let conversation = conversations[removedIndex]
        if pendingProviderSwitch?.conversation == id { pendingProviderSwitch = nil }
        if autoStarting?.conversation == id { stopAutoStart() }
        if rewording?.conversation == id { rewording?.task.cancel() }
        stops[id] = nil
        answering.removeValue(forKey: id)?.task.cancel()
        veniceMode.stop(in: conversation)
        agent.stop(id)
        identities[id] = nil
        privacyMaps[id] = nil
        if !conversation.turns.isEmpty {
            do {
                try store.delete(id)
            } catch {
                logger.error("cannot delete a conversation: \(String(describing: error), privacy: .public)")
                problem = .delete
                return
            }
        }
        // Also remove any exported plaintext NEAR trace so deleting a chat
        // truly removes all copies from this Mac.
        if conversation.isNear {
            nearMode.traces.remove(id)
        }
        conversations.remove(at: removedIndex)
        for turn in conversation.turns {
            sendTasks.removeValue(forKey: turn.id)?.cancel()
            sending[turn.id] = nil
            sendStops[turn.id] = nil
            answerStops[turn.id] = nil
            turnLocalAttachments[turn.id] = nil
            shieldedCounts[turn.id] = nil
            degradedPrivacyTurns[turn.id] = nil
            sentCloudReceipts[turn.id] = nil
            if inspectingSentReceipt?.turnID == turn.id { inspectingSentReceipt = nil }
            if reviewingCloudRequest?.prepared.turnID == turn.id { reviewingCloudRequest = nil }
        }
        unsaved.remove(id)
        problem = nil
        if selection == id {
            // Select the prior (chronologically older) thread that slides into
            // `removedIndex`, or the nearest remaining non-empty thread above
            // it, so repeated Command-Shift-Delete presses chain cleanly.
            if removedIndex < conversations.count, !conversations[removedIndex].turns.isEmpty {
                selection = conversations[removedIndex].id
            } else if let above = conversations[..<min(removedIndex, conversations.count)].last(where: { !$0.turns.isEmpty }) {
                selection = above.id
            } else if let firstNonEmpty = conversations.first(where: { !$0.turns.isEmpty }) {
                selection = firstNonEmpty.id
            } else {
                selection = nil
                newConversation()
            }
        }
    }

    /// Deletes a conversation file that could not be opened/decrypted so
    /// corrupted entries don't stay stuck in the sidebar permanently.
    func deleteUnreadable(_ id: UUID) {
        guard case .open(let store) = access, let removedIndex = unreadable.firstIndex(of: id) else { return }
        do {
            try store.delete(id)
            unreadable.remove(at: removedIndex)
            problem = nil
            if selection == id {
                if removedIndex < unreadable.count {
                    selection = unreadable[removedIndex]
                } else if let previous = unreadable.last {
                    selection = previous
                } else if let lastChat = conversations.last(where: { !$0.turns.isEmpty }) {
                    selection = lastChat.id
                } else {
                    selection = nil
                    newConversation()
                }
            }
        } catch {
            logger.error("cannot delete an unreadable conversation: \(String(describing: error), privacy: .public)")
            problem = .delete
        }
    }

    /// Cancels an in-flight auto-start-on-send and pauses Cloak.
    func stopAutoStart() {
        autoStarting?.task.cancel()
        autoStarting = nil
        if supervisor.phase.state == .preparing {
            supervisor.send(.pause)
        }
    }

    /// Auto-starts Cloak inline (Decision R3b) and runs `work` once Cloak
    /// reaches `.running`. If startup fails or is cancelled, runs `onAbort`.
    private func startThen(in id: UUID, onAbort: @escaping @MainActor () -> Void = {}, work: @escaping @MainActor () -> Void) {
        if supervisor.phase == .running {
            work()
            return
        }
        guard canAutoStart else {
            onAbort()
            return
        }
        let task = Task { [weak self] in
            guard let self else { return }
            if Task.isCancelled {
                onAbort()
                return
            }
            if let refusal = self.supervisor.send(.start) {
                self.logger.notice("auto-start refused: \(String(describing: refusal), privacy: .public)")
                self.autoStarting = nil
                onAbort()
                return
            }
            var sawPreparing = false
            for await phase in Observations({ self.supervisor.phase }) {
                if Task.isCancelled {
                    if self.autoStarting?.conversation == id { self.autoStarting = nil }
                    onAbort()
                    return
                }
                if phase == .running {
                    self.autoStarting = nil
                    work()
                    return
                }
                if phase.state == .preparing {
                    sawPreparing = true
                    continue
                }
                if sawPreparing || phase.state == .needsAttention {
                    self.autoStarting = nil
                    onAbort()
                    return
                }
            }
            // `Observations` terminates its async sequence on cancellation
            // without running another loop iteration — always restore the draft.
            if self.autoStarting?.conversation == id { self.autoStarting = nil }
            onAbort()
        }
        autoStarting = AutoStart(conversation: id, started: .now, task: task)
    }

    /// Rewords the message written, as a new turn of the conversation shown,
    /// sent once reworded when Review is off at the press;
    /// or, with Never reword ticked, adds it as written and sends it, the
    /// model on this Mac not asked; or, in the agent's conversation, runs it
    /// as its next task; or, in a NEAR conversation, adds it as written and
    /// sends it to NEAR; or, in a Local conversation, adds it as written and
    /// asks the model on this Mac. If Cloak is paused and a Tor/V/Pay-Per-Prompt
    /// mode needs it, automatically starts Cloak inline first (Decision R3b).
    func submit() {
        submit(approvedProvider: nil)
    }

    private func submit(approvedProvider: PayProvider?) {
        if voice.isListening {
            voice.stopDictation()
        }
        let (written, picked) = (draft, picks)
        let original = picked.message(written.trimmingCharacters(in: .whitespacesAndNewlines))
        guard canSubmit, var conversation = selected else { return }
        let mode = kind(of: conversation)
        let willSendNow = isAgent(conversation) || mode != .token || settings.neverReword || !settings.review
        if willSendNow, let mismatch = providerSwitchNeeded(for: conversation, approved: approvedProvider) {
            pendingProviderSwitch = PendingProviderSwitch(
                conversation: conversation.id,
                from: mismatch.from,
                to: mismatch.to,
                priorTurnCount: mismatch.priorTurns,
                action: .submit(draft: written, picks: picked))
            return
        }
        draft = ""
        let id = conversation.id
        let restoreDraft: @MainActor () -> Void = { [weak self] in
            guard let self, self.selection == id, self.conversations.contains(where: { $0.id == id }) else { return }
            if Self.isBlank(self.draft) {
                self.picks = picked
                self.draft = written
            } else {
                self.draft += "\n\n" + picked.message(written)
            }
        }
        if isAgent(conversation) {
            startThen(in: id, onAbort: restoreDraft) { [weak self] in
                self?.run(original, in: id, mode: mode)
            }
        } else if mode == .near {
            let turn = Turn(original: written.trimmingCharacters(in: .whitespacesAndNewlines), reworded: nil)
            mark(&conversation, as: mode)
            conversation.turns.append(turn)
            opened = turn.id
            update(conversation)
            send(turn.id, in: id)
        } else if mode == .llama {
            let attachments = localAttachments
            resetLocalAttachments()
            let trimmed = written.trimmingCharacters(in: .whitespacesAndNewlines)
            let messageText: String
            if trimmed.isEmpty && !attachments.isEmpty {
                if attachments.allSatisfy({ $0.kind == .audio || $0.kind == .video }) {
                    messageText = "Summarize the attached transcript and list key takeaways."
                } else if attachments.allSatisfy({ $0.kind == .image && !$0.hasExtractedText }) {
                    messageText = "Describe what you see in the attached image."
                } else {
                    messageText = "Summarize the attached local files."
                }
            } else {
                messageText = trimmed
            }
            let turn = Turn(
                original: messageText,
                reworded: nil,
                attachments: attachments.isEmpty
                    ? nil
                    : attachments.map {
                        AttachedFile(
                            id: $0.id, name: $0.name, kind: $0.kind.rawValue,
                            truncated: $0.truncated, detail: $0.detailBadge)
                    })
            if !attachments.isEmpty {
                turnLocalAttachments[turn.id] = attachments
            }
            mark(&conversation, as: mode)
            conversation.turns.append(turn)
            update(conversation)
            ask(turn.id, in: id)
        } else if settings.neverReword {
            let turn = Turn(original: original, reworded: nil)
            mark(&conversation, as: mode)
            conversation.turns.append(turn)
            opened = turn.id
            update(conversation)
            send(turn.id, in: id, approvedProvider: approvedProvider)
        } else if mode == .token && !settings.tokenTor {
            // Fail closed: never send the original prompt while rewriting is enabled
            // if the local rewriter model is missing or does not fit on this Mac.
            guard canRewordLocally else {
                restoreDraft()
                return
            }
            let sends = !settings.review
            start(
                id, original,
                .new(
                    draft: written, picks: picked, mode: mode, sends: sends,
                    approvedProvider: sends ? approvedProvider : nil))
        } else {
            let sends = !settings.review
            startThen(in: id, onAbort: restoreDraft) { [weak self] in
                self?.start(
                    id, original,
                    .new(
                        draft: written, picks: picked, mode: mode, sends: sends,
                        approvedProvider: sends ? approvedProvider : nil))
            }
        }
    }

    /// Rewords a turn again, or for the first time if it was to go as
    /// written, from its original, until it is sent. It never sends, Review
    /// on or off.
    func reword(_ turn: Turn, in conversation: UUID) {
        guard canReword, turn.answer == nil, sending[turn.id] == nil else { return }
        if let conv = conversations.first(where: { $0.id == conversation }),
            kind(of: conv) == .token, !settings.tokenTor, canRewordLocally
        {
            start(conversation, turn.original, .again(turn.id))
            return
        }
        startThen(in: conversation) { [weak self] in
            self?.start(conversation, turn.original, .again(turn.id))
        }
    }

    /// Cancels the rewording under way, in whichever chat it is.
    func cancel() {
        rewording?.task.cancel()
    }

    /// Runs a task that ended without an answer again, as a new turn.
    func runAgain(_ turn: Turn, in id: UUID) {
        guard let conversation = conversations.first(where: { $0.id == id }), runBlock(in: kind(of: conversation)) == nil
        else { return }
        startThen(in: id) { [weak self] in
            self?.run(turn.original, in: id)
        }
    }

    /// Runs a task, running from the press, its model requests paid as its
    /// chat's are: a V chat's through the payer, with V's model, read first,
    /// a Token Inference chat's from the Tempo wallet, with its model. The
    /// first task marks its conversation with its mode, saved with its turn.
    private func run(_ task: String, in id: UUID, mode fixedMode: Kind? = nil) {
        guard let index = conversations.firstIndex(where: { $0.id == id }) else { return }
        let mode = fixedMode ?? kind(of: conversations[index])
        guard mode == .v || mode == .token else { return }
        mark(&conversations[index], as: mode)
        let kept: (Turn) -> Void = { [weak self] turn in
            guard let self else { return }
            keep(turn, in: id)
            // A task that ended may have paid for its model requests.
            guard agent.runs[id] == nil else { return }
            if mode == .token { Task { await wallet.refresh() } } else { payer.follow() }
        }
        guard mode == .v else {
            let model = wallet.model
            agent.run(task, in: id, paying: .tempo, model: { model }, keep: kept)
            return
        }
        agent.run(task, in: id, paying: .zkapi, model: { [payer, logger] () async throws(Agent.End) -> String in
            do throws(PayStop) {
                return try await payer.modelForSend()
            } catch {
                logger.error("V's models did not read: \(error.code.rawValue, privacy: .public) \(error.detail, privacy: .public)")
                throw .failed(error.code == .modelUnavailable
                    ? "The service lists no model now. Try again later." : "Cloak couldn't read V's models. Try again.")
            }
        }, keep: kept)
    }

    /// Puts a task's turn in its conversation, in place of its old self or at
    /// the end, and saves it. A conversation deleted meanwhile takes it with
    /// it.
    private func keep(_ turn: Turn, in id: UUID) {
        guard var conversation = conversations.first(where: { $0.id == id }) else { return }
        let hadAnswer: Bool
        if let index = conversation.turns.firstIndex(where: { $0.id == turn.id }) {
            hadAnswer = conversation.turns[index].answer != nil
            conversation.turns[index] = turn
        } else {
            hadAnswer = false
            conversation.turns.append(turn)
        }
        update(conversation)
        if !hadAnswer, let answer = turn.answer, !Self.isBlank(answer) {
            onAnswerArrived?(id)
            if settings.localVoiceAutoSpeak, selection == id {
                voice.speak(answer, turnID: turn.id)
            }
        }
    }

    /// The reworded text as edited, until it is sent; saved as it changes.
    func edit(_ turn: UUID, in id: UUID, to text: String) {
        guard sending[turn] == nil, var conversation = conversations.first(where: { $0.id == id }),
            let index = conversation.turns.firstIndex(where: { $0.id == turn }), conversation.turns[index].answer == nil,
            conversation.turns[index].reworded != text
        else { return }
        conversation.turns[index].reworded = text
        update(conversation)
    }

    /// Sends the turn as written, in place of its reworded text, which is
    /// dropped: from then on it is a turn that goes as written, shown with
    /// its Original alone, and sent so again after it is answered (decision
    /// 11). Each press is sent, as for Send.
    func sendOriginal(_ turn: UUID, in id: UUID, approvedProvider: PayProvider? = nil) {
        guard sending[turn] == nil, var conversation = conversations.first(where: { $0.id == id }),
            originalBlock(in: kind(of: conversation)) == nil,
            let index = conversation.turns.firstIndex(where: { $0.id == turn }), conversation.turns[index].answer == nil
        else { return }
        if let mismatch = providerSwitchNeeded(for: conversation, excluding: turn, approved: approvedProvider) {
            pendingProviderSwitch = PendingProviderSwitch(
                conversation: id,
                from: mismatch.from,
                to: mismatch.to,
                priorTurnCount: mismatch.priorTurns,
                action: .sendOriginal(turn: turn))
            return
        }
        conversation.turns[index].reworded = nil
        update(conversation)
        send(turn, in: id, approvedProvider: approvedProvider)
    }

    /// Sends the turn, reworded or as written, after the conversation's
    /// earlier turns as sent and answered, and keeps the answer with it.
    /// A turn sent after later ones moves to the end first, so the
    /// conversation is in the order its turns were sent and each request is
    /// the one before it plus more. A turn already sending ignores duplicate
    /// presses so accidental double-clicks never charge twice. A NEAR
    /// conversation's turn goes to NEAR only; a V conversation's through the
    /// payer only, in the owner's turn; a Token Inference conversation's to
    /// the Tempo wallet's provider only.
    /// Builds the exact outbound cloud request payload + `PreparedCloudRequest` metadata.
    /// Used by BOTH **Review cloud request** and actual **Send** dispatch so the user always
    /// reviews and approves the exact request that leaves this Mac.
    private func prepareCloudSend(
        _ turn: UUID,
        in conversation: Conversation,
        allowDegradedNeural: Bool = false,
        commitMap: Bool
    ) -> Result<(wire: Conversation, map: RedactionMap, prepared: PreparedCloudRequest), SendStop.Reason> {
        let mode = kind(of: conversation)
        var policy = settings.doorPrivacyPolicy
        if allowDegradedNeural {
            policy.neuralPIIFailurePolicy = .allowDegradedRegexOnly
        }

        var workingMap = privacyMaps[conversation.id] ?? RedactionMap()
        let wire: Conversation
        let maskedCount: Int
        let degradedNeuralReason: String?

        if policy.isActive {
            let activeNeural: NeuralSpanDetector? = policy.neuralPII ? NeuralPIIManager.shared.detector : nil
            switch ChatPrivacyProtector.prepareOutbound(
                conversation,
                targetTurn: turn,
                map: &workingMap,
                policy: policy,
                neuralDetector: activeNeural
            ) {
            case .blockedSecrets(let kinds):
                return .failure(.secretBlocked(CloudRequestInspector.secretBlockedMessage(kinds: kinds)))
            case .blockedNeuralPII(let detail):
                return .failure(.neuralPIIBlocked(detail))
            case .ready(let preparedWire, let count, let degraded):
                wire = preparedWire
                maskedCount = count
                degradedNeuralReason = degraded
            }
        } else {
            wire = conversation
            maskedCount = 0
            degradedNeuralReason = nil
        }

        let targetTurn = conversation.turns.first { $0.id == turn }
        let wireMessages = CloudRequestInspector.wireMessages(from: wire, targetTurn: turn)
        let outgoingText = wireMessages.last?.content ?? targetTurn?.sent ?? ""
        let replacements = CloudRequestReplacement.extract(from: workingMap.aliases, in: wireMessages)
        let priorTurnCount = max(0, (wireMessages.count - 1) / 2)

        let providerName = activeProviderName(for: mode, conversation: conversation) ?? mode.shortTitle
        let modelName = activeModelName(for: mode, conversation: conversation)
        let destination = "\(providerName) · \(modelName)"
        let transport: String = switch mode {
        case .near:
            settings.nearTor
                ? "Tor · hardware-attested NEAR enclave · \(Near.encryptionLabel)"
                : "Direct HTTPS · hardware-attested NEAR enclave · \(Near.encryptionLabel)"
        case .token:
            if usesVenice(for: conversation) {
                settings.tokenTor ? "Tor · Venice AI" : "Direct HTTPS · Venice AI"
            } else {
                (settings.tokenTor ? "Tor · Boundless" : "Direct HTTPS · Boundless")
                    + (settings.boundlessAttribution ? " · User-Agent: Cloak" : "")
            }
        case .v:
            "Tor · fresh circuit · unlinkable zkAPI"
        case .llama:
            "On this Mac"
        }

        let spending: CloudSpendingSummary = switch mode {
        case .near:
            CloudSpendingSummary(
                method: "NEAR API key",
                detail: "Billed to your configured NEAR AI account.")
        case .token:
            if usesVenice(for: conversation) {
                switch settings.venicePays {
                case .key:
                    CloudSpendingSummary(method: "Venice API key", detail: "Billed to your configured Venice key.")
                case .wallet:
                    CloudSpendingSummary(
                        method: "Base USDC wallet (Venice)",
                        detail: "Paid per request from your local Base USDC balance.")
                }
            } else {
                CloudSpendingSummary(
                    method: "Tempo USDC.e wallet (Boundless)",
                    detail: "Paid per request from your local Tempo deposit.")
            }
        case .v:
            CloudSpendingSummary(
                method: "Ethereum ETH deposit (zkAPI)",
                detail: "Fresh one-time ZK ticket per turn from your zkAPI deposit.")
        case .llama:
            CloudSpendingSummary(method: "Free", detail: "Runs on this Mac.")
        }

        let localExclusionNote: String = {
            if let sourceTitle = conversation.continuedFromTitle, !sourceTitle.isEmpty {
                return "Linked continuation from local chat “\(sourceTitle)”. Local files, USER.md, MEMORY.md, approved folders, and earlier local turns were not copied."
            }
            return "Local files, USER.md, MEMORY.md, and approved folders are not included."
        }()
        let includedContext = CloudIncludedContext(
            priorTurnCount: priorTurnCount,
            projectName: settings.activeProjectProfile?.name,
            privateTermsCount: policy.privateTerms.count,
            localContextExcludedNote: localExclusionNote)

        let prepared = PreparedCloudRequest(
            conversationID: conversation.id,
            turnID: turn,
            providerName: providerName,
            modelName: modelName,
            destination: destination,
            transport: transport,
            outgoingText: outgoingText,
            wireMessages: wireMessages,
            replacements: replacements,
            replacementCount: max(maskedCount, replacements.count),
            includedContext: includedContext,
            spending: spending,
            rewrittenLocally: targetTurn?.reworded != nil,
            restoresInReply: policy.maskEntities && !workingMap.isEmpty,
            degradedNotice: degradedNeuralReason)

        if commitMap {
            if !workingMap.isEmpty {
                privacyMaps[conversation.id] = workingMap
            }
            if prepared.replacementCount > 0 {
                shieldedCounts[turn] = prepared.replacementCount
            }
            degradedPrivacyTurns[turn] = degradedNeuralReason
        }
        return .success((wire, workingMap, prepared))
    }

    /// Opens the explicit "Try a cloud model…" continuation sheet from a local answer.
    /// Preserves per-thread mode locking and never silently copies local files, memory, or history.
    func beginCloudContinuation(from conversationID: UUID, turn: Turn) {
        guard settings.securityProfile.allowsAnyCloud,
            let source = conversations.first(where: { $0.id == conversationID }),
            kind(of: source) == .llama
        else { return }
        pendingCloudContinuation = PendingCloudContinuation(
            sourceConversationID: source.id,
            sourceConversationTitle: source.title,
            sourceTurn: turn,
            hadAttachments: !(turn.attachments ?? []).isEmpty,
            hadEarlierTurns: source.turns.count > 1)
    }

    /// Creates a brand-new linked cloud conversation (defaulting to NEAR E2EE v4 when allowed)
    /// containing ONLY the explicitly chosen prompt text, selects it, and immediately opens
    /// **Review cloud request** so nothing leaves this Mac before review.
    func confirmCloudContinuation(
        _ pending: PendingCloudContinuation,
        targetMode: Kind,
        payProvider: PayProvider? = nil,
        question: String,
        includeLocalAnswer: Bool
    ) {
        pendingCloudContinuation = nil
        guard isOpen, targetMode != .llama, isModeAllowed(targetMode),
            let source = conversations.first(where: { $0.id == pending.sourceConversationID })
        else { return }
        let excerpt: String? = includeLocalAnswer ? pending.sourceTurn.answer : nil
        let built = CloudRequestInspector.buildLinkedContinuation(
            question: question,
            localAnswerExcerpt: excerpt,
            sourceConversation: source,
            sourceTurn: pending.sourceTurn)
        guard !Self.isBlank(built.draft) else { return }

        // Never carry over local composer attachments, memory, or local history.
        resetLocalAttachments()
        agentOn = false
        if targetMode == .token, let payProvider {
            settings.payProvider = payProvider
        }
        kind = targetMode
        conversations.insert(built.conversation, at: 0)
        selection = built.conversation.id
        draft = built.draft
        openDraftCloudReview()
    }

    /// Opens **Review cloud request** for an existing unsent cloud turn.
    func openCloudReview(for turn: UUID, in id: UUID, allowDegradedNeural: Bool = false) {
        guard let conversation = conversations.first(where: { $0.id == id }),
            conversation.turns.contains(where: { $0.id == turn }),
            kind(of: conversation) != .llama
        else { return }
        cloudReviewStaleNotice = nil
        switch prepareCloudSend(turn, in: conversation, allowDegradedNeural: allowDegradedNeural, commitMap: false) {
        case .success(let prepared):
            sendStops[turn] = nil
            reviewingCloudRequest = CloudReviewSession(
                prepared: prepared.prepared,
                wire: prepared.wire,
                map: prepared.map,
                fromComposerDraft: false,
                draftSnapshot: nil,
                picksSnapshot: nil,
                allowDegradedNeural: allowDegradedNeural)
        case .failure(let reason):
            sendStops[turn] = SendStop(reason: reason)
        }
    }

    /// Opens **Review cloud request** directly from the cloud composer before creating a turn.
    func openDraftCloudReview(allowDegradedNeural: Bool = false) {
        guard let selected, kind(of: selected) != .llama, !isAgent(selected) else { return }
        let written = draft
        let trimmed = written.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        let picked = picks
        let original = picked.message(trimmed)
        let previewTurn = Turn(original: original, reworded: nil)
        var previewConversation = selected
        mark(&previewConversation, as: kind(of: selected))
        previewConversation.turns.append(previewTurn)
        cloudReviewStaleNotice = nil
        cloudComposerNotice = nil
        switch prepareCloudSend(previewTurn.id, in: previewConversation, allowDegradedNeural: allowDegradedNeural, commitMap: false) {
        case .success(let prepared):
            reviewingCloudRequest = CloudReviewSession(
                prepared: prepared.prepared,
                wire: prepared.wire,
                map: prepared.map,
                fromComposerDraft: true,
                draftSnapshot: written,
                picksSnapshot: picked,
                allowDegradedNeural: allowDegradedNeural)
        case .failure(let reason):
            cloudComposerNotice = reason.detail
        }
    }

    /// Re-prepares the currently open **Review cloud request** sheet against latest text/model/context.
    func refreshCloudReview() {
        guard let current = reviewingCloudRequest else { return }
        if current.fromComposerDraft {
            openDraftCloudReview(allowDegradedNeural: current.allowDegradedNeural)
        } else {
            openCloudReview(
                for: current.prepared.turnID,
                in: current.prepared.conversationID,
                allowDegradedNeural: current.allowDegradedNeural)
        }
    }

    /// Dispatches the reviewed cloud request ONLY if its fingerprint still matches current
    /// message text, destination/model, transport, and included context; otherwise refreshes
    /// the review sheet so the user never sends an outdated request unknowingly.
    func sendReviewedCloudRequest() {
        guard let session = reviewingCloudRequest else { return }
        if session.fromComposerDraft {
            guard var conversation = conversations.first(where: { $0.id == session.prepared.conversationID }),
                selection == conversation.id
            else {
                reviewingCloudRequest = nil
                return
            }
            let currentDraft = draft
            let currentPicks = picks
            let trimmed = currentDraft.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !trimmed.isEmpty else {
                reviewingCloudRequest = nil
                return
            }
            let original = currentPicks.message(trimmed)
            let checkTurn = Turn(id: session.prepared.turnID, original: original, reworded: nil)
            var checkConversation = conversation
            mark(&checkConversation, as: kind(of: conversation))
            checkConversation.turns.append(checkTurn)
            switch prepareCloudSend(checkTurn.id, in: checkConversation, allowDegradedNeural: session.allowDegradedNeural, commitMap: false) {
            case .failure(let reason):
                reviewingCloudRequest = nil
                cloudComposerNotice = reason.detail
                return
            case .success(let fresh):
                if fresh.prepared.fingerprint != session.prepared.fingerprint {
                    reviewingCloudRequest = CloudReviewSession(
                        prepared: fresh.prepared,
                        wire: fresh.wire,
                        map: fresh.map,
                        fromComposerDraft: true,
                        draftSnapshot: currentDraft,
                        picksSnapshot: currentPicks,
                        allowDegradedNeural: session.allowDegradedNeural)
                    cloudReviewStaleNotice = "The text, route, or context changed after preview. Review the updated request before sending."
                    return
                }
            }
            // Fingerprint matches: create the turn and dispatch the exact reviewed payload.
            reviewingCloudRequest = nil
            cloudReviewStaleNotice = nil
            cloudComposerNotice = nil
            draft = ""
            picks = DetailPicks()
            let mode = kind(of: conversation)
            mark(&conversation, as: mode)
            conversation.turns.append(checkTurn)
            opened = checkTurn.id
            update(conversation)
            send(
                checkTurn.id,
                in: conversation.id,
                allowDegradedNeural: session.allowDegradedNeural,
                precomputed: (session.wire, session.map, session.prepared))
            return
        }

        // Existing unsent turn review: verify fingerprint before dispatch.
        guard let conversation = conversations.first(where: { $0.id == session.prepared.conversationID }),
            conversation.turns.contains(where: { $0.id == session.prepared.turnID })
        else {
            reviewingCloudRequest = nil
            return
        }
        switch prepareCloudSend(session.prepared.turnID, in: conversation, allowDegradedNeural: session.allowDegradedNeural, commitMap: false) {
        case .failure(let reason):
            reviewingCloudRequest = nil
            sendStops[session.prepared.turnID] = SendStop(reason: reason)
            return
        case .success(let fresh):
            if fresh.prepared.fingerprint != session.prepared.fingerprint {
                reviewingCloudRequest = CloudReviewSession(
                    prepared: fresh.prepared,
                    wire: fresh.wire,
                    map: fresh.map,
                    fromComposerDraft: false,
                    draftSnapshot: nil,
                    picksSnapshot: nil,
                    allowDegradedNeural: session.allowDegradedNeural)
                cloudReviewStaleNotice = "The text, route, or context changed after preview. Review the updated request before sending."
                return
            }
        }
        reviewingCloudRequest = nil
        cloudReviewStaleNotice = nil
        send(
            session.prepared.turnID,
            in: session.prepared.conversationID,
            allowDegradedNeural: session.allowDegradedNeural,
            precomputed: (session.wire, session.map, session.prepared))
    }

    private func protectCloudSend(
        _ turn: UUID,
        in conversation: Conversation,
        allowDegradedNeural: Bool = false,
        precomputed: (wire: Conversation, map: RedactionMap, prepared: PreparedCloudRequest)? = nil
    ) -> (wire: Conversation, map: RedactionMap, prepared: PreparedCloudRequest)? {
        if let precomputed {
            if !precomputed.map.isEmpty {
                privacyMaps[conversation.id] = precomputed.map
            }
            if precomputed.prepared.replacementCount > 0 {
                shieldedCounts[turn] = precomputed.prepared.replacementCount
            }
            degradedPrivacyTurns[turn] = precomputed.prepared.degradedNotice
            return precomputed
        }
        switch prepareCloudSend(turn, in: conversation, allowDegradedNeural: allowDegradedNeural, commitMap: true) {
        case .success(let result):
            return result
        case .failure(let reason):
            sendStops[turn] = SendStop(reason: reason)
            return nil
        }
    }

    private func recordSentReceipt(for turn: UUID, prepared: PreparedCloudRequest) {
        sentCloudReceipts[turn] = SentCloudReceipt(from: prepared, sentAt: .now)
    }

    private func restoreAnswer(_ raw: String, turn: UUID, using map: RedactionMap) -> String {
        let (restored, count) = map.restoreCounting(raw)
        if count > 0 {
            sentCloudReceipts[turn]?.restoredPlaceholderCount = count
        }
        return restored
    }

    func send(
        _ turn: UUID,
        in id: UUID,
        approvedProvider: PayProvider? = nil,
        allowDegradedNeural: Bool = false,
        precomputed: (wire: Conversation, map: RedactionMap, prepared: PreparedCloudRequest)? = nil
    ) {
        guard sending[turn] == nil, var conversation = conversations.first(where: { $0.id == id }),
            let index = conversation.turns.firstIndex(where: { $0.id == turn })
        else { return }
        guard isModeAllowed(kind(of: conversation)) else { return }
        if conversation.isNear {
            if nearMode.route == nil, nearMode.hasKey == true, canAutoStart {
                startThen(in: id) { [weak self] in self?.send(turn, in: id, allowDegradedNeural: allowDegradedNeural) }
                return
            }
            guard nearMode.sendBlock == nil, let route = nearMode.route else { return }
            let targetNearModel = resolvedNearModelID(for: conversation)
            if conversation.nearModel == nil {
                conversation.nearModel = targetNearModel
                update(conversation)
            }
            press(turn, at: index, in: &conversation)
            guard let shielded = protectCloudSend(turn, in: conversation, allowDegradedNeural: allowDegradedNeural, precomputed: precomputed) else {
                sending[turn] = nil
                return
            }
            recordSentReceipt(for: turn, prepared: shielded.prepared)
            let wireConversation = shielded.wire
            let restoreMap = shielded.map
            sendTasks[turn] = Task {
                defer { sendTasks[turn] = nil }
                do throws(NearStop) {
                    let answer = try await nearMode.send(turn, in: wireConversation, route: route, model: targetNearModel)
                    let restored = restoreAnswer(answer.text, turn: turn, using: restoreMap)
                    if let signature = answer.signature {
                        sentCloudReceipts[turn]?.nearSignature = signature
                    }
                    finish(turn, in: id, .success(restored), tokens: answer.tokens, nearSignature: answer.signature)
                } catch {
                    finish(turn, in: id, .failure(.near(error)))
                }
            }
            return
        }
        let mode = kind(of: conversation)
        let blockReason = sendBlock(conversation.turns[index], in: mode, for: conversation)
        let awaitingVeniceModels =
            mode == .token && settings.payProvider == .venice
            && conversation.venice == nil && veniceMode.newChat == nil
            && blockReason == "Loading Venice models…"
        guard blockReason == nil || awaitingVeniceModels else { return }
        if let mismatch = providerSwitchNeeded(for: conversation, excluding: turn, approved: approvedProvider) {
            pendingProviderSwitch = PendingProviderSwitch(
                conversation: id,
                from: mismatch.from,
                to: mismatch.to,
                priorTurnCount: mismatch.priorTurns,
                action: .send(turn: turn))
            return
        }
        let needsRunning = mode == .v || settings.tokenTor
        if needsRunning {
            if supervisor.phase != .running, canAutoStart {
                startThen(in: id) { [weak self] in
                    self?.send(turn, in: id, approvedProvider: approvedProvider, allowDegradedNeural: allowDegradedNeural)
                }
                return
            }
            guard supervisor.phase == .running else { return }
        }
        if mode == .token {
            // Route according to the active Token Inference provider toggle
            // (after explicit user confirmation if switching mid-thread).
            let shouldUseVenice = settings.payProvider == .venice
            if shouldUseVenice {
                if conversation.venice == nil {
                    guard let chatConfig = veniceMode.newChat else {
                        // Load Venice models first if Cloak just started, locking the turn in
                        // `sending[turn]` so edits/rewords cannot race the fetch and failures
                        // surface through `sendStops[turn]`.
                        guard sendTasks[turn] == nil else { return }
                        press(turn, at: index, in: &conversation)
                        guard protectCloudSend(turn, in: conversation, allowDegradedNeural: allowDegradedNeural, precomputed: precomputed) != nil else {
                            sending[turn] = nil
                            return
                        }
                        sendTasks[turn] = Task { [weak self] in
                            guard let self else { return }
                            await self.veniceMode.refreshModels()
                            self.sendTasks[turn] = nil
                            guard !Task.isCancelled, self.settings.payProvider == .venice else {
                                self.sent(turn, in: id, answer: nil, tokens: nil)
                                return
                            }
                            guard let chatConfig = self.veniceMode.newChat else {
                                let stop = self.veniceMode.listStop
                                    ?? VeniceStop(.failed, sent: false, "Venice lists no private models right now.")
                                self.finish(turn, in: id, .failure(.venice(stop)))
                                return
                            }
                            guard var latest = self.conversations.first(where: { $0.id == id }),
                                latest.turns.contains(where: { $0.id == turn })
                            else {
                                self.sent(turn, in: id, answer: nil, tokens: nil)
                                return
                            }
                            latest.venice = chatConfig
                            if let prior = latest.lastTokenProvider, prior != PayProvider.venice.rawValue {
                                self.identities[id] = Self.newIdentity()
                            }
                            latest.tokenProvider = PayProvider.venice.rawValue
                            self.update(latest)
                            guard let shielded = self.protectCloudSend(turn, in: latest, allowDegradedNeural: allowDegradedNeural) else {
                                self.sending[turn] = nil
                                return
                            }
                            self.recordSentReceipt(for: turn, prepared: shielded.prepared)
                            self.dispatchVeniceSend(turn, in: id, wire: shielded.wire, restoreMap: shielded.map)
                        }
                        return
                    }
                    conversation.venice = chatConfig
                }
                if let prior = conversation.lastTokenProvider, prior != PayProvider.venice.rawValue {
                    identities[id] = Self.newIdentity()
                }
                conversation.tokenProvider = PayProvider.venice.rawValue
                update(conversation)
                press(turn, at: index, in: &conversation)
                guard let shielded = protectCloudSend(turn, in: conversation, allowDegradedNeural: allowDegradedNeural, precomputed: precomputed) else {
                    sending[turn] = nil
                    return
                }
                recordSentReceipt(for: turn, prepared: shielded.prepared)
                dispatchVeniceSend(turn, in: id, wire: shielded.wire, restoreMap: shielded.map)
                return
            }
            guard let deposits = wallet.deposits else { return }
            if let prior = conversation.lastTokenProvider, prior != PayProvider.boundless.rawValue {
                identities[id] = Self.newIdentity()
            }
            conversation.tokenProvider = PayProvider.boundless.rawValue
            update(conversation)
            press(turn, at: index, in: &conversation)
            guard let shielded = protectCloudSend(turn, in: conversation, allowDegradedNeural: allowDegradedNeural, precomputed: precomputed) else {
                sending[turn] = nil
                return
            }
            recordSentReceipt(for: turn, prepared: shielded.prepared)
            let wireConversation = shielded.wire
            let restoreMap = shielded.map
            let identity = identity(of: id)
            let (model, exchange) = (wallet.model, wallet.exchange)
            let attributeCloak = settings.boundlessAttribution
            sendTasks[turn] = Task {
                defer { sendTasks[turn] = nil }
                let result: Result<String, SendStop.Reason>
                do throws(RemoteStop) {
                    let raw = try await Remote.send(
                        turn, in: wireConversation, model: model, identity: identity,
                        key: { try WalletKeychain.key() }, deposits: deposits, exchange: exchange,
                        attributeCloak: attributeCloak)
                    result = .success(restoreAnswer(raw, turn: turn, using: restoreMap))
                } catch {
                    result = .failure(.tempo(error))
                }
                finish(turn, in: id, result)
                await wallet.refresh()
            }
            return
        }
        press(turn, at: index, in: &conversation)
        guard let shielded = protectCloudSend(turn, in: conversation, allowDegradedNeural: allowDegradedNeural, precomputed: precomputed) else {
            sending[turn] = nil
            return
        }
        recordSentReceipt(for: turn, prepared: shielded.prepared)
        let wireConversation = shielded.wire
        let restoreMap = shielded.map
        let identity = identity(of: id)
        sendTasks[turn] = Task {
            defer { sendTasks[turn] = nil }
            let result: Result<String, SendStop.Reason>
            do throws(PayStop) {
                let raw = try await payer.send(turn, in: wireConversation, identity: identity)
                result = .success(restoreAnswer(raw, turn: turn, using: restoreMap))
            } catch {
                result = .failure(.zkapi(error))
            }
            finish(turn, in: id, result)
            // Its settlement, and the deposit's new balance.
            payer.follow()
        }
    }

    private func dispatchVeniceSend(_ turn: UUID, in id: UUID, wire: Conversation, restoreMap: RedactionMap) {
        let identity = identity(of: id)
        veniceMode.send(
            turn,
            in: wire,
            identity: identity,
            restoreMap: restoreMap.isEmpty ? nil : restoreMap
        ) { [weak self] result in
            guard let self else { return }
            switch result {
            case .success(let answer):
                let tokens: Tokens? =
                    if let i = answer.promptTokens, let o = answer.answerTokens {
                        Tokens(input: i, output: o)
                    } else { nil }
                let restored = self.restoreAnswer(answer.text, turn: turn, using: restoreMap)
                self.finish(turn, in: id, .success(restored), tokens: tokens)
            case .failure(let stop):
                self.finish(turn, in: id, .failure(.venice(stop)))
            }
        }
    }

    /// The conversation's own Tor identity, made the first time.
    private func identity(of id: UUID) -> String {
        let identity = identities[id] ?? Self.newIdentity()
        identities[id] = identity
        return identity
    }

    /// One press of Send ended: why it stopped, kept with its turn, or its
    /// answer, with the tokens and optional response signature NEAR gave for it.
    private func finish(
        _ turn: UUID,
        in id: UUID,
        _ result: Result<String, SendStop.Reason>,
        tokens: Tokens? = nil,
        nearSignature: NearResponseSignature? = nil
    ) {
        if case .failure(let reason) = result {
            logger.error("a send stopped: \(reason.code, privacy: .public) \(reason.detail, privacy: .private)")
            if Self.shouldRotateTorIdentity(for: reason) {
                identities[id] = Self.newIdentity()
            }
            if conversations.contains(where: { $0.id == id }) {
                sendStops[turn] = SendStop(reason: reason)
            }
        }
        sent(turn, in: id, answer: try? result.get(), tokens: tokens, nearSignature: nearSignature)
    }

    /// Rotates a conversation's Tor SOCKS identity after a Tor drop, timeout, or
    /// Cloudflare/WAF exit block so retrying immediately builds a fresh Tor circuit.
    private static func shouldRotateTorIdentity(for reason: SendStop.Reason) -> Bool {
        switch reason {
        case .venice(let stop):
            [.unreachable, .failed, .torExitBlocked].contains(stop.kind)
        case .tempo(let stop):
            [.torDown, .torExitBlocked, .failed].contains(stop.code)
        case .zkapi(let stop):
            [.torDown, .providerFailed, .timedOut, .ended, .failed].contains(stop.code)
        case .near, .secretBlocked, .neuralPIIBlocked:
            false
        }
    }

    /// Moves a turn sent after later ones to the end, counts the press, and
    /// clears why the turn's last send stopped.
    private func press(_ turn: UUID, at index: Int, in conversation: inout Conversation) {
        if index != conversation.turns.count - 1 {
            conversation.turns.append(conversation.turns.remove(at: index))
            update(conversation)
        }
        if sending[turn] == nil { sending[turn] = Sending(started: .now) } else { sending[turn]?.presses += 1 }
        sendStops[turn] = nil
    }

    /// One press of Send on the turn ended; its answer, when one came, is
    /// kept with it, and with it the tokens NEAR counted for that answer,
    /// in place of an earlier answer's. A conversation deleted meanwhile
    /// takes its answer with it.
    private func sent(
        _ turn: UUID,
        in id: UUID,
        answer: String?,
        tokens: Tokens?,
        nearSignature: NearResponseSignature? = nil
    ) {
        if let presses = sending[turn]?.presses, presses > 1 { sending[turn]?.presses -= 1 } else { sending[turn] = nil }
        guard let answer, var conversation = conversations.first(where: { $0.id == id }),
            let index = conversation.turns.firstIndex(where: { $0.id == turn })
        else { return }
        conversation.turns[index].answer = answer
        conversation.turns[index].tokens = tokens
        conversation.turns[index].nearSignature = nearSignature
        update(conversation)
        onAnswerArrived?(id)
        if settings.localVoiceAutoSpeak, selection == id, !Self.isBlank(answer) {
            voice.speak(answer, turnID: turn)
        }
    }

    /// Asks the chosen model on this Mac to answer a Local Llama
    /// conversation's turn, after its earlier turns as written and answered,
    /// and keeps the answer with it, or why none came. One at a time in a
    /// conversation.
    func ask(_ turn: UUID, in id: UUID) {
        guard answering[id] == nil, llamaBlock == nil,
            let conversation = conversations.first(where: { $0.id == id }),
            let index = conversation.turns.firstIndex(where: { $0.id == turn })
        else { return }
        let external = settings.externalLocalSelection
        let builtInModel = answerDownload?.model
        guard external != nil || builtInModel != nil else { return }
        let supportsImages = localModelSupportsImages
        let priorMessages: [LocalMessage] = conversation.turns[..<index].flatMap { earlier -> [LocalMessage] in
            guard let answer = earlier.answer else { return [] }
            let earlierAttachments = turnLocalAttachments[earlier.id] ?? []
            let userContent: String
            if let block = LocalContextBuilder.attachmentsBlock(for: earlierAttachments, visionIncluded: supportsImages) {
                userContent = LocalContextBuilder.inject(block, into: earlier.original)
            } else {
                userContent = earlier.original
            }
            let earlierImages: [Data] = supportsImages ? earlierAttachments.compactMap(\.imageData) : []
            return [.user(userContent, images: earlierImages), .assistant(answer, thinking: earlier.thinking)]
        }
        let promptText = conversation.turns[index].original
        let contextOptions = settings.localContextOptions
        let projectNotesBlock = settings.activeProjectProfile?.localContextBlock
        let attachments = turnLocalAttachments[turn] ?? []
        let currentImages: [Data] = supportsImages ? attachments.compactMap(\.imageData) : []
        let reasoningEffort = settings.localReasoningEffort
        answerStops[turn] = nil
        let lora = activeUnfilteredLora
        let warm = external != nil || builtInModel.map { supervisor.isLocalModelWarm($0, lora: lora) } == true
        let initialStage: LocalAnswerStage = warm ? .answering : .startingModel
        let task = Task { [weak self] in
            guard let self else { return }
            let builtContext = await LocalContextBuilder.build(
                query: promptText,
                options: contextOptions,
                attachments: attachments,
                visionIncluded: supportsImages)
            let localContext: String? = switch (projectNotesBlock, builtContext) {
            case (let notes?, let ctx?): "\(notes)\n\n\(ctx)"
            case (let notes?, nil): notes
            case (nil, let ctx?): ctx
            case (nil, nil): nil
            }
            let finalPrompt = LocalContextBuilder.inject(localContext, into: promptText)
            let messages = priorMessages + [.user(finalPrompt, images: currentImages)]
            let result: Result<LocalAnswer, AnswerStop>
            if let external {
                do {
                    let payload: [String: Any] = [
                        "model": external.modelID,
                        "stream": false,
                        "reasoning_effort": reasoningEffort.rawValue,
                        "messages": messages.map { msg -> [String: Any] in
                            var dict: [String: Any] = ["role": msg.role]
                            if msg.role == "user", !msg.images.isEmpty {
                                var parts: [[String: Any]] = [["type": "text", "text": msg.content]]
                                for imgData in msg.images.prefix(4) {
                                    parts.append([
                                        "type": "image_url",
                                        "image_url": ["url": "data:image/jpeg;base64,\(imgData.base64EncodedString())"],
                                    ])
                                }
                                dict["content"] = parts
                            } else {
                                dict["content"] = msg.content
                            }
                            if let thinking = msg.thinking, !thinking.isEmpty {
                                dict["reasoning_content"] = thinking
                            }
                            return dict
                        },
                    ]
                    let body = try JSONSerialization.data(withJSONObject: payload, options: [.withoutEscapingSlashes])
                    let raw = try await LocalServerDiscovery.complete(
                        baseURL: external.baseURL, modelID: external.modelID, body: body)
                    guard !Task.isCancelled else {
                        self.answered(turn, in: id, .failure(.stopped))
                        return
                    }
                    if let root = try? JSONSerialization.jsonObject(with: raw) as? [String: Any],
                        let choices = root["choices"] as? [[String: Any]],
                        let msg = choices.first?["message"] as? [String: Any],
                        let content = msg["content"] as? String
                    {
                        let thinking = msg["reasoning_content"] as? String
                        result = .success(LocalAnswer(text: content, thinking: thinking))
                    } else {
                        result = .failure(.failed(.workerUnavailable))
                    }
                } catch is CancellationError {
                    result = .failure(.stopped)
                } catch {
                    self.logger.error("external local server failed: \(String(describing: error), privacy: .public)")
                    result = .failure(.failed(.workerUnavailable))
                }
            } else if let model = builtInModel {
                do throws(AnswerStop) {
                    result = .success(try await self.supervisor.answer(
                        messages, with: model, lora: lora, reasoningEffort: reasoningEffort,
                        onStage: { [weak self] stage in
                            Task { @MainActor [weak self] in
                                guard let self, var current = self.answering[id], current.turn == turn else { return }
                                current.stage = stage
                                if stage == .startingModel { current.didColdStart = true }
                                self.answering[id] = current
                            }
                        },
                        onPartial: { [weak self] partial in
                            Task { @MainActor [weak self] in
                                guard let self, var current = self.answering[id], current.turn == turn else { return }
                                current.stage = .answering
                                current.partial = partial
                                self.answering[id] = current
                            }
                        }))
                } catch {
                    result = .failure(error)
                }
            } else {
                result = .failure(.failed(.modelMissing))
            }
            self.answered(turn, in: id, result)
        }
        answering[id] = Answering(
            turn: turn, started: .now, stage: initialStage, didColdStart: !warm, partial: "", task: task)
    }

    /// Stops the Local Llama answer under way in the conversation.
    func stopAnswer(in id: UUID) {
        answering[id]?.task.cancel()
    }

    /// A Local Llama answer ended: kept with its turn, or why it has none.
    /// A conversation deleted meanwhile takes it with it.
    private func answered(_ turn: UUID, in id: UUID, _ result: Result<LocalAnswer, AnswerStop>) {
        answering[id] = nil
        guard var conversation = conversations.first(where: { $0.id == id }),
            let index = conversation.turns.firstIndex(where: { $0.id == turn })
        else { return }
        switch result {
        case .success(let reply):
            conversation.turns[index].answer = reply.text
            conversation.turns[index].thinking = reply.thinking
            update(conversation)
            onAnswerArrived?(id)
            if settings.localVoiceAutoSpeak, selection == id, !Self.isBlank(reply.text) {
                voice.speak(reply.text, turnID: turn)
            }
        case .failure(let stop):
            answerStops[turn] = stop
        }
    }

    /// 32 random bytes, as hex: Tor's user name for one conversation, or for
    /// NEAR's or Intel's connections in NEAR mode.
    static func newIdentity() -> String {
        (0..<32).map { _ in String(format: "%02x", UInt8.random(in: .min ... .max)) }.joined()
    }

    /// Picks for a detail of the message being written, or clears its pick.
    /// The first pick fixes the details shown, so none are asked for until
    /// they are cleared.
    func pick(_ pick: DetailPicks.Pick?, at index: Int) {
        picks.pick(pick, at: index)
        if picks.fixed { stopAskingDetails() }
    }

    /// Once the draft has rested a moment, asks the model on this Mac for its
    /// details, in place of any request before. Not while something is
    /// picked, nor unless the draft has a few words, Cloak is running and
    /// nothing is being reworded, nor in a NEAR or Local Llama
    /// conversation. An answer that does not come shows nothing.
    private func askDetails() {
        stopAskingDetails()
        guard !picks.fixed, Details.enoughToAsk(draft), selected.map({ isNear($0) || isLlama($0) }) != true else { return }
        let draft = draft
        detailsAsk = Task {
            guard (try? await Task.sleep(for: Self.draftRest)) != nil, canReword, !picks.fixed else { return }
            askingDetails = true
            let details = try? await supervisor.details(for: draft)
            guard !Task.isCancelled else { return }
            askingDetails = false
            if let details { picks.show(details) }
        }
    }

    /// How long the draft rests unchanged before its details are asked for.
    private static let draftRest = Duration.milliseconds(1200)

    private func stopAskingDetails() {
        detailsAsk?.cancel()
        detailsAsk = nil
        askingDetails = false
    }

    private func start(_ conversation: UUID, _ original: String, _ asked: Asked) {
        // A rewrite never waits on a details request.
        stopAskingDetails()
        stops[conversation] = nil
        let task = Task { await reword(original, in: conversation, asked) }
        rewording = Rewording(conversation: conversation, original: original, asked: asked, started: .now, task: task)
    }

    private func reword(_ original: String, in id: UUID, _ asked: Asked) async {
        let result: Result<String, RewriteStop>
        do {
            result = .success(try await supervisor.rewrite([original])[0])
        } catch {
            result = .failure(error)
        }
        rewording = nil
        // A conversation deleted meanwhile takes its rewording with it.
        guard var conversation = conversations.first(where: { $0.id == id }) else { return }
        switch result {
        case .success(let reworded):
            let turn: UUID
            if case .again(let again) = asked, let index = conversation.turns.firstIndex(where: { $0.id == again }) {
                conversation.turns[index].reworded = reworded
                turn = again
            } else {
                if case .new(_, _, let mode, _, _) = asked { mark(&conversation, as: mode) }
                let new = Turn(original: original, reworded: reworded)
                conversation.turns.append(new)
                opened = new.id
                turn = new.id
            }
            update(conversation)
            // A new message pressed as Send, with Review off then, goes now,
            // as if Send were pressed: through the same checks, so one
            // certain to stop stays open, saying why. A card's Reword only
            // rewords.
            if case .new(_, _, _, true, let approvedProvider) = asked {
                send(turn, in: id, approvedProvider: approvedProvider)
            }
        case .failure(let reason):
            switch asked {
            case .again(let turn):
                stops[id] = Stop(reason: reason, turn: turn)
            case .new(let written, let picked, _, _, _):
                stops[id] = Stop(reason: reason, turn: nil, back: Back(draft: written, picks: picked))
                giveBack()
            }
        }
    }

    /// Gives the shown conversation's new message whose rewording stopped
    /// back to the box, as it was written, to be written again; it is never
    /// shown as reworded. Into an empty box with its picks, which go first,
    /// so the draft finds them fixed and no new details are asked for; after
    /// what the box holds otherwise, its picks as lines of its text, so
    /// nothing in the box is lost.
    private func giveBack() {
        guard let id = selection, let back = stops[id]?.back else { return }
        stops[id]?.back = nil
        if Self.isBlank(draft) {
            picks = back.picks
            draft = back.draft
        } else {
            draft += "\n\n" + back.picks.message(back.draft)
        }
    }

    /// Puts the conversation in place of its old self and saves it, unless
    /// Saved chats is off now or was off at one of its changes since Cloak
    /// opened (`unsaved`).
    private func update(_ conversation: Conversation) {
        guard case .open(let store) = access, let index = conversations.firstIndex(where: { $0.id == conversation.id }) else { return }
        conversations[index] = conversation
        guard settings.savedChats, !unsaved.contains(conversation.id) else {
            unsaved.insert(conversation.id)
            return
        }
        do {
            try store.save(conversation)
            problem = nil
        } catch {
            logger.error("cannot save a conversation: \(String(describing: error), privacy: .public)")
            problem = .save
        }
    }

    /// Blank as the daemon sees it: nothing but White_Space.
    static func isBlank(_ text: String) -> Bool {
        text.unicodeScalars.allSatisfy(\.properties.isWhitespace)
    }
}
