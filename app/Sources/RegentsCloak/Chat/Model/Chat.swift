import CloakChat
import CloakDoor
import CloakFFI
import CloakSupervisor
import Foundation
import Observation
import os

/// Main Chat window controller: saved conversations, active composer/rewording,
/// cloud/local/NEAR/agent dispatch, and per-conversation Tor & firewall state.
@MainActor @Observable
final class Chat {
    enum Access { case unopened, opening(again: Bool), open(ConversationStore), missingKey, failed(again: Bool) }
    var ephemeralSession = false
    var keychainErrorStatus: OSStatus?

    struct Rewording {
        let id: UUID; let conversation: UUID; let original: String; let asked: Asked; let started: Date; let task: Task<Void, Never>
        var turn: UUID? { if case .again(let turn, _) = asked { turn } else { nil } }
    }
    enum Asked {
        case new(draft: String, picks: DetailPicks, mode: Kind, sends: Bool, openReview: Bool = false, approvedProvider: PayProvider? = nil)
        case again(UUID, openReview: Bool = false)
    }
    struct PendingDelete: Equatable { let id: UUID, unreadable: Bool, inPopout: Bool }
    enum Problem { case save, delete }
    struct Sending { let started: Date; var presses = 1 }

    struct SendStop {
        let reason: Reason; var dismissed = false
        enum Reason: Error {
            case tempo(RemoteStop), venice(VeniceStop), surplus(SurplusStop), zkapi(PayStop), near(NearStop), phala(NearStop)
            case boundlessCancelled
            case compat(provider: String, message: String, sent: Bool), secretBlocked(String), neuralPIIBlocked(String)
            var code: String {
                switch self {
                case .tempo(let s): s.code.rawValue; case .venice(let s): s.kind.rawValue
                case .surplus(let s): s.kind.rawValue; case .zkapi(let s): s.code.rawValue
                case .near(let s): s.kind.rawValue; case .phala(let s): "phala_\(s.kind.rawValue)"; case .compat: "compat_provider_error"
                case .boundlessCancelled: "boundless_cancelled"
                case .secretBlocked: "secret_blocked"; case .neuralPIIBlocked: "neural_pii_unavailable"
                }
            }
            var detail: String {
                switch self {
                case .tempo(let s): s.detail; case .venice(let s): s.text; case .surplus(let s): s.text
                case .zkapi(let s): s.detail; case .near(let s), .phala(let s): s.text; case .compat(_, let m, _): m
                case .boundlessCancelled: "No payment sent"
                case .secretBlocked(let d), .neuralPIIBlocked(let d): d
                }
            }
            var mayHaveGone: Bool {
                switch self {
                case .tempo(let s): s.paymentUnconfirmed || s.code == .answerRefused
                case .venice(let s): s.sent
                case .surplus(let s): s.sent
                case .zkapi(let s): [.providerFailed, .answerRefused, .timedOut, .ended].contains(s.code)
                case .boundlessCancelled: true // The quote already shared the message.
                case .near(let s), .phala(let s): s.sent; case .compat(_, _, let sent): sent; case .secretBlocked, .neuralPIIBlocked: false
                }
            }
        }
    }

    struct Stop { let reason: RewriteStop; let turn: UUID?; var back: Back? }
    struct Back { let draft: String; let picks: DetailPicks }
    struct Answering { var requestID = UUID(); let turn: UUID; let started: Date; var stage: LocalAnswerStage; var didColdStart: Bool; var partial = ""; let task: Task<Void, Never> }
    struct AutoStart { let id: UUID; let conversation: UUID; let started: Date; let task: Task<Void, Never> }
    struct PendingProviderSwitch: Equatable {
        enum Action: Equatable { case submit(draft: String, picks: DetailPicks), send(turn: UUID), sendOriginal(turn: UUID) }
        let conversation: UUID; let from: PayProvider; let to: PayProvider; let priorTurnCount: Int; let action: Action
    }
    enum Kind: String { case v, token, near, llama; var hasAgent: Bool { self == .v || self == .token } }
    struct WaitingQuestion { let conversation: UUID; let text: String; let download: ModelDownload }
    struct CloudReviewSession: Identifiable {
        var id: UUID { prepared.id }
        let prepared: PreparedCloudRequest
        let fromComposerDraft: Bool; let draftSnapshot: String?; let picksSnapshot: DetailPicks?; let allowDegradedNeural: Bool
    }
    struct PendingCloudContinuation: Identifiable {
        let id = UUID(); let sourceConversationID: UUID; let sourceConversationTitle: String
        let sourceTurn: Turn; let hadAttachments: Bool; let hadEarlierTurns: Bool
    }
    struct CompatModelInfo: Identifiable, Equatable, Sendable {
        let id, name: String; let contextLength: Int?; let inputPerMillion, outputPerMillion: Decimal?; let subtitle: String?; let createdAt: Date?
    }

    let supervisor: Supervisor; let settings: AppSettings; let phone = PhoneHandoff(); let agent: Agent; let folder: URL
    let projectAgent = CloakAgentStore()
    let wallet: Wallet; let veniceMode: VeniceMode; let surplusMode: SurplusMode; let arcMode: ArcMode
    let payer: Payer; let nearMode: NearMode; let phalaMode: PhalaMode; let downloads: [ModelDownload]; let adapterDownloads: [String: ModelDownload]
    let voice = LocalVoice()

    var access = Access.unopened
    var conversations: [Conversation] = []
    var unreadable: [UUID] = []
    var unsaved: Set<UUID> = []

    var selection: UUID? {
        didSet {
            guard selection != oldValue else { return }
            pendingDraftReviewAfterContinuation = false
            Speed.untilDrawn("chat switch")
            if let oldValue {
                if let previous = conversations.first(where: { $0.id == oldValue }),
                   !localAttachments.isEmpty || (!previous.isIsolatedLocal && previous.turns.isEmpty && !Self.isBlank(draft)) {
                    suspendedDrafts[oldValue] = (kind(of: previous), agentOn, localAttachments)
                }
                keepDraft(in: oldValue, async: true)
                draft = ""
                if quickBarOffer?.conversation == oldValue { quickBarOffer = nil }
            }
            voice.stopAll(); pendingProviderSwitch = nil; picks = DetailPicks()
            resetLocalAttachments()
            if let selected, let saved = suspendedDrafts.removeValue(forKey: selected.id) {
                if selected.turns.isEmpty && !selected.isIsolatedLocal {
                    kind = saved.mode
                    agentOn = saved.agent
                }
                localAttachments = saved.files
            }
            if let kept = selected?.draft { draft = Self.isBlank(draft) ? kept : kept + "\n\n" + draft }
            askDetails(); giveBack(); giveBackQuestion()
        }
    }
    var draft = "" { didSet { guard draft != oldValue else { return }; if Self.isBlank(draft) { picks = DetailPicks() }; askDetails() } }

    var localAttachments: [LocalAttachment] = []
    var suspendedDrafts: [UUID: (mode: Kind, agent: Bool, files: [LocalAttachment])] = [:]
    var localAttachmentError: String?
    var attachingLocalFileCount = 0
    var attachingMediaFiles = false
    @ObservationIgnored var attachGeneration: UInt64 = 0
    @ObservationIgnored var attachTasks: [UUID: Task<Void, Never>] = [:]
    @ObservationIgnored var turnLocalAttachments: [UUID: [LocalAttachment]] = [:]

    var picks = DetailPicks()
    var askingDetails = false
    @ObservationIgnored var detailsAsk: Task<Void, Never>?

    var kind = Kind.llama {
        didSet {
            guard kind != oldValue else { return }
            settings.lastChatMode = kind.rawValue
            if kind != .llama { resetLocalAttachments() }
            askDetails()
        }
    }
    var agentOn = false { didSet { if agentOn != oldValue { askDetails() } } }

    @ObservationIgnored var onAnswerArrived: ((UUID) -> Void)?
    var quickBarOffer: (conversation: UUID, turn: UUID)?
    var searchFocus = 0
    var showingWallet = false
    var requestedWalletTab: WalletView.FundsTab?
    var showingModelPicker = false
    var chooseModelWhenOpened = false
    @ObservationIgnored var showWhenOpened: UUID?
    @ObservationIgnored var pendingIsolatedDraft: (text: String, onFailure: (() -> Void)?)?
    var showingTour = false
    var tourStartsInBeginnerMode = false
    var localSkillCatalog: [SkillCatalogEntryDTO] = []
    var loadedGroundingByConversation: [UUID: LocalGroundingResultDTO] = [:]
    var compactingConversationID: UUID?
    var exportingTraceConversation: Conversation?

    var waitingQuestion: WaitingQuestion?
    @ObservationIgnored var waitingWatch: Task<Void, Never>?
    @ObservationIgnored var returnedQuestion: (conversation: UUID, text: String)?
    var composerFocus = 0
    var rewording: Rewording?
    var autoStarting: AutoStart?
    @ObservationIgnored private var expiryGuard: ExpiryGuard?
    var stops: [UUID: Stop] = [:]
    var opened: UUID?
    var sending: [UUID: Sending] = [:]
    @ObservationIgnored var sendTasks: [UUID: Task<Void, Never>] = [:]
    var sendStops: [UUID: SendStop] = [:]
    var boundlessPartial: [UUID: String] = [:]
    var answering: [UUID: Answering] = [:]
    var answerStops: [UUID: AnswerStop] = [:]
    var pendingProviderSwitch: PendingProviderSwitch?
    var pendingDelete: PendingDelete?
    var problem: Problem?
    @ObservationIgnored var identities: [UUID: String] = [:]
    @ObservationIgnored var privacyMaps: [UUID: RedactionMap] = [:]
    @ObservationIgnored let draftPersistenceQueue = DispatchQueue(label: "sh.regents.cloak.chat.draft-save", qos: .utility)
    @ObservationIgnored let deletedConversationIDs = OSAllocatedUnfairLock<Set<UUID>>(initialState: [])
    struct PendingParanoidConsultation: Identifiable, Equatable {
        let id = UUID()
        let sourceConversationID: UUID
        let sourceConversationTitle: String
        var draftText: String
        let attachments: [CloakFFI.LiveConsultationAttachmentDTO]
        let localHistoryMessages: [String]
        let privateTerms: [String]
        var preview: CloakFFI.LiveConsultationPreviewDTO
    }

    var reviewingCloudRequest: CloudReviewSession?
    var cloudReviewStaleNotice: String?
    var cloudComposerNotice: String?
    var inspectingSentReceipt: SentCloudReceipt?
    var pendingCloudContinuation: PendingCloudContinuation?
    var pendingParanoidConsultation: PendingParanoidConsultation?
    @ObservationIgnored var pendingDraftReviewAfterContinuation = false
    var sentCloudReceipts: [UUID: SentCloudReceipt] = [:]
    var shieldedCounts: [UUID: Int] = [:]
    var degradedPrivacyTurns: [UUID: String] = [:]
    var compatModels: [PayProvider: [CompatModelInfo]] = [:]
    var boundlessKeyID = UUID()
    var compatLoading: Set<PayProvider> = []
    var compatErrors: [PayProvider: String] = [:]
    var compatKeyPresent: [PayProvider: Bool] = [:]
    @ObservationIgnored let logger = Logger(subsystem: "sh.regents.cloak.app", category: "chat")

    init(
        supervisor: Supervisor, settings: AppSettings, folder: URL, wallet: URL, queue: PayQueue, door: Door,
        nearMode: NearMode, phalaMode: PhalaMode, surplusMode: SurplusMode, downloads: [ModelDownload],
        adapterDownloads: [String: ModelDownload] = [:]
    ) {
        self.supervisor = supervisor; self.settings = settings; self.folder = folder
        let walletModel = Wallet(supervisor: supervisor, settings: settings, folder: wallet); self.wallet = walletModel
        let veniceMode = VeniceMode(supervisor: supervisor, settings: settings); self.veniceMode = veniceMode
        self.surplusMode = surplusMode
        self.arcMode = ArcMode(supervisor: supervisor, settings: settings, walletFolder: wallet)
        let payer = Payer(queue: queue, running: { supervisor.phase == .running }, expiry: settings.depositExpires, keep: { settings.depositExpires = $0 }, chosen: { settings.vModel })
        self.payer = payer; self.nearMode = nearMode; self.phalaMode = phalaMode; self.downloads = downloads; self.adapterDownloads = adapterDownloads
        self.agent = Agent(parts: Agent.Parts(run: { supervisor.run($0) }, pass: { door.pass(for: $0, paying: $1) }, reworded: { door.reworded(for: $0) }))
        self.expiryGuard = ExpiryGuard(payer: payer, settings: settings)
        if let last = settings.lastChatMode.flatMap(Kind.init(rawValue:)), isModeAllowed(last) { kind = last }
        Task {
            for await running in Observations({ supervisor.phase == .running }) {
                if running, !settings.offlineSessionEnforced {
                    self.agent.restarted()
                    if settings.securityProfile.allowsTokenInference && settings.walletTermsAccepted {
                        Task { await veniceMode.refresh() }; Task { await surplusMode.refresh() }
                    }
                    if settings.securityProfile.allowsZkAPI && settings.walletTermsAccepted { Task { try? await payer.loadModels() } }
                }
                if !running || (!settings.offlineSessionEnforced && settings.securityProfile.allowsZkAPI && settings.walletTermsAccepted) { payer.follow() }
            }
        }
        Task {
            for await useTor in Observations({ settings.tokenTor }) {
                if !useTor && !settings.offlineSessionEnforced && settings.securityProfile.allowsTokenInference && settings.walletTermsAccepted {
                    Task { await walletModel.refresh() }
                    Task { await basePayments?.refresh() }
                    Task { await veniceMode.refresh() }
                    Task { await surplusMode.refresh() }
                }
            }
        }
        Task {
            for await (profile, offline) in Observations({ (settings.securityProfile, settings.offlineSessionEnforced) }) {
                if !self.isModeAllowed(self.kind) { self.kind = .llama }
                if (!profile.allowsAnyCloud || offline), self.autoStarting != nil { self.stopAutoStart() }
            }
        }
    }
}
