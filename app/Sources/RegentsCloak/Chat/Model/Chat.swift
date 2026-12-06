import CloakChat
import CloakDoor
import CloakSupervisor
import Foundation
import Observation
import os

/// What the Chat window holds: the saved conversations, the one shown, the
/// message being written, the one rewording at a time, and the turns being
/// sent. A conversation's first message fixes its mode (`Kind`). In Anon
/// Inference and Private Cloud, a turn leaves this Mac as reworded, or as written when
/// its owner presses Send Original Text on it or has Never reword ticked
/// (decision 11 in docs/plan.md), and only when its owner presses a Send,
/// or, with Review off, the box's Send, which sends it once it is reworded:
/// through Tor to a remote model, an Anon Inference chat's paid through zkAPI by the
/// guest's payer, a new key for each request (`Payer`, decision 24), a
/// Private Cloud chat's through the guest's sender from the one Tempo
/// wallet (`Wallet`, decisions 10 and 25). In either, a conversation whose
/// first message is a task is the agent's (decisions 12 and 26): each task
/// runs when its owner presses Run, its model requests reworded at the door
/// and paid as its chat's are. A conversation whose first message went to
/// NEAR is NEAR's (`NearMode`): each message goes there as written, at
/// once, paid by the owner's NEAR key. A conversation whose first message
/// went to the model on this Mac is Local's: each message goes there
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
            /// Private Cloud's Boundless/Tempo wallet.
            case tempo(RemoteStop)
            /// Pay-Per-Prompt's Venice provider (Base USDC or Venice key).
            case venice(VeniceStop)
            /// Private Cloud's Surplus Intelligence provider (Base USDC x402 or buyer API key).
            case surplus(SurplusStop)
            /// Anon Inference's zkAPI payer.
            case zkapi(PayStop)
            /// NEAR AI, with the owner's NEAR key.
            case near(NearStop)
            /// The Firewall blocked credentials or private keys before they left this Mac.
            case secretBlocked(String)
            /// Neural PII inspection failed or was unloaded while the fail-closed policy is active.
            case neuralPIIBlocked(String)

            var code: String {
                switch self {
                case .tempo(let stop): stop.code.rawValue
                case .venice(let stop): stop.kind.rawValue
                case .surplus(let stop): stop.kind.rawValue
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
                case .surplus(let stop): stop.text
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
                case .surplus(let stop): stop.sent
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

    /// A Local answer under way, including live lifecycle stage and streamed partial text.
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

    /// Confirmation shown before sending an existing Private Cloud thread's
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

    /// A conversation's mode, fixed by its first message. Its raw value is
    /// kept as `AppSettings.lastChatMode`.
    enum Kind: String {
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
    let phone = PhoneHandoff()
    let agent: Agent
    let folder: URL
    /// Boundless / Tempo wallet.
    let wallet: Wallet
    /// Venice (Base USDC / optional key), the default Pay-Per-Prompt provider (Decision N5.1b).
    let veniceMode: VeniceMode
    /// Surplus Intelligence (Base USDC x402 / optional buyer API key).
    let surplusMode: SurplusMode
    /// Arc Mainnet (`chainID: 5042`) & Circle CCTP V2 / Gateway wallet controller.
    let arcMode: ArcMode
    /// Anon Inference zkAPI payer.
    let payer: Payer
    let nearMode: NearMode
    /// One download for each model that answers Local chats, the
    /// least memory first: read here for whether the chosen one is on this
    /// Mac, which a Local chat needs.
    let downloads: [ModelDownload]
    /// Optional 44 MB uncensored LoRA adapter downloads, keyed by adapter name.
    let adapterDownloads: [String: ModelDownload]
    var access = Access.unopened
    /// Newest first.
    var conversations: [Conversation] = []
    /// Conversation files that did not open; they are left as they are.
    var unreadable: [UUID] = []
    /// The conversations started or continued while Saved chats was off:
    /// none of their changes is written, for as long as Cloak runs, even
    /// once it is on again, so what was said while it was off never reaches
    /// the disk. One saved before keeps its file as it was then.
    var unsaved: Set<UUID> = []
    var selection: UUID? {
        didSet {
            guard selection != oldValue else { return }
            Speed.untilDrawn("chat switch")
            if let oldValue {
                keepDraft(in: oldValue)
                draft = ""
                if quickBarOffer?.conversation == oldValue { quickBarOffer = nil }
            }
            // The box holds the shown chat's own draft; text put in it before
            // a chat was first shown (`compose` before the store opens) stays
            // after it.
            if let kept = selected?.draft {
                draft = Self.isBlank(draft) ? kept : kept + "\n\n" + draft
            }
            voice.stopAll()
            pendingProviderSwitch = nil
            picks = DetailPicks()
            resetLocalAttachments()
            askDetails()
            giveBack()
            giveBackQuestion()
        }
    }
    /// 100% on-device dictation and read-aloud controller.
    let voice = LocalVoice()
    /// The message being written in the chat shown, kept with that chat
    /// (`keepDraft`) when another is shown, at a send, and at quit.
    var draft = "" {
        didSet {
            guard draft != oldValue else { return }
            if Self.isBlank(draft) { picks = DetailPicks() }
            askDetails()
        }
    }
    /// Local-only file, PDF, document, or OCR'd image attachments for the next
    /// Local turn. Cleared automatically when switching conversations,
    /// switching away from Local, or submitting a turn so local files are
    /// never attached to cloud chats.
    var localAttachments: [LocalAttachment] = []
    var localAttachmentError: String?
    var attachingLocalFileCount = 0
    var attachingMediaFiles = false
    @ObservationIgnored var attachGeneration: UInt64 = 0
    @ObservationIgnored var attachTasks: [UUID: Task<Void, Never>] = [:]
    @ObservationIgnored var turnLocalAttachments: [UUID: [LocalAttachment]] = [:]

    /// The details of the message being written, from the model on this Mac
    /// (decision 13), and what is picked for them. Cleared when the draft is
    /// emptied or another conversation is shown; given back with the draft
    /// when a new message's rewording stops (`giveBack`).
    var picks = DetailPicks()
    /// The details of the draft are being asked for.
    var askingDetails = false
    @ObservationIgnored var detailsAsk: Task<Void, Never>?
    /// The mode the empty conversation's first message puts it in: the one
    /// last chosen (`AppSettings.lastChatMode`) while the security profile
    /// allows it, else Local, which a new install starts in so it needs no
    /// wallet, key or Tor.
    var kind = Kind.llama {
        didSet {
            if kind != oldValue {
                settings.lastChatMode = kind.rawValue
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
    /// Called when an answer completes in any mode (Local, NEAR, Private Cloud,
    /// Anon V, or Agent) so the menu bar can highlight an unread reply if Chat
    /// is not currently in front.
    @ObservationIgnored var onAnswerArrived: ((UUID) -> Void)?
    /// The answer the Quick Bar is offered under, once per install
    /// (`AppSettings.quickBarOffered`): the first one to arrive. Put away by
    /// its Done or close, or once its chat is left. In memory only.
    var quickBarOffer: (conversation: UUID, turn: UUID)?
    /// Moves focus to the sidebar's search field each time it changes
    /// (Command-F).
    var searchFocus = 0
    /// The Funds sheet is shown, for the conversation in front.
    var showingWallet = false
    /// Optional deep-link tab when opening the Funds sheet (e.g. `.activity`).
    var requestedWalletTab: WalletView.FundsTab?
    var showingModelPicker = false
    var chooseModelWhenOpened = false
    /// The chat `show` asked for before the store opened, shown once it does.
    @ObservationIgnored var showWhenOpened: UUID?
    /// The Welcome sheet is shown.
    var showingTour = false
    /// A Local question sent while its model downloads: shown as the
    /// person's turn, and asked of that model once it is in place. One at
    /// most; never asked in another mode or of another model.
    struct WaitingQuestion {
        let conversation: UUID
        let text: String
        let download: ModelDownload
    }
    var waitingQuestion: WaitingQuestion?
    @ObservationIgnored var waitingWatch: Task<Void, Never>?
    /// A waiting question put back unsent while another chat was shown,
    /// until its own chat is shown and it goes back in the box.
    @ObservationIgnored var returnedQuestion: (conversation: UUID, text: String)?
    /// Moves focus to the message box each time it changes: a press on the
    /// box, or on a starter in an empty chat.
    var composerFocus = 0
    var rewording: Rewording?
    /// An inline auto-start under way after pressing Send/Run while paused.
    var autoStarting: AutoStart?
    @ObservationIgnored private var expiryGuard: ExpiryGuard?
    /// By conversation. In memory only.
    var stops: [UUID: Stop] = [:]
    /// The unsent message last opened or added; see `isOpen(_:in:)`. In
    /// memory only.
    var opened: UUID?
    /// By turn.
    var sending: [UUID: Sending] = [:]
    /// In-flight send tasks, by turn, so deleting a chat cancels them cleanly.
    @ObservationIgnored var sendTasks: [UUID: Task<Void, Never>] = [:]
    /// By turn. In memory only.
    var sendStops: [UUID: SendStop] = [:]
    /// The Local answer under way, by conversation: one at a time in
    /// each.
    var answering: [UUID: Answering] = [:]
    /// Why each Local message last asked has no answer, by turn. In
    /// memory only.
    var answerStops: [UUID: AnswerStop] = [:]
    /// Confirmation sheet/alert when sending in an existing Private Cloud
    /// thread after switching between Venice and Boundless.
    var pendingProviderSwitch: PendingProviderSwitch?
    /// The last change to disk that failed.
    var problem: Problem?
    /// Each conversation's own Tor identity, so each has circuits of its
    /// own. In memory only: a conversation opened again gets a new one.
    @ObservationIgnored var identities: [UUID: String] = [:]
    /// Per-conversation reversible alias maps for the cloud Firewall: secrets,
    /// structured entities, Private Terms and, when on, NewmeanPII.
    /// Strictly in memory only — wiped on conversation delete or app quit.
    @ObservationIgnored var privacyMaps: [UUID: RedactionMap] = [:]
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
    var sentCloudReceipts: [UUID: SentCloudReceipt] = [:]
    /// Number of entities masked on each cloud turn (in memory only for UI badge).
    var shieldedCounts: [UUID: Int] = [:]
    /// Reason a cloud turn ran in explicit regex-only degraded mode after Neural PII inspection failed (in memory only).
    var degradedPrivacyTurns: [UUID: String] = [:]
    @ObservationIgnored let logger = Logger(subsystem: "sh.regents.cloak.app", category: "chat")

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
        let surplusMode = SurplusMode(supervisor: supervisor, settings: settings)
        self.surplusMode = surplusMode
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
        if let last = settings.lastChatMode.flatMap(Kind.init(rawValue:)), isModeAllowed(last) {
            kind = last
        }
        Task {
            for await running in Observations({ supervisor.phase == .running }) {
                // Each start of Cloak is a new guest, without the agent's
                // earlier work.
                if running {
                    agent.restarted()
                    if settings.securityProfile.allowsTokenInference && settings.walletTermsAccepted {
                        Task { await veniceMode.refresh() }
                        Task { await surplusMode.refresh() }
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
                    Task { await surplusMode.refresh() }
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
}
