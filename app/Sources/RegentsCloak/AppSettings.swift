import AppKit
import Carbon.HIToolbox
import CloakChat
import CloakControl
#if DARKBLOOM
import CloakDarkbloom
#endif
import CloakDoor
import CloakSupervisor
import Darwin
import Observation
import os
import ServiceManagement

/// Cloak's settings, kept in the app's defaults: every key and its default
/// is named here, once, and read and written only here. Only the Settings
/// window sets them, and Never reword also the drop-down beside a Chat
/// card's Send, Cover also its toggle in Chat's toolbar, and Tor for NEAR
/// also its pill under Chat's message box. No setting can be set from a
/// link, from the door, from AppleScript or from the guest: none of those
/// reaches this type. Whether the app opens at login is the system's login
/// item (`LoginItem`), and whether it checks for updates by itself is
/// Sparkle's own setting (`Updates`); neither is a default kept here.
@MainActor
@Observable
final class AppSettings {
    static let standard = AppSettings(.standard)

    /// Every key: one per setting, and one for the deposit's expiry, a fact
    /// kept rather than a setting.
    enum Key: String, CaseIterable {
        case freeMemory
        case shortcut
        case doorPort
        case neverReword
        case cover
        case review
        case savedChats
        case nearTor
        case nearModel
        case nearRequireSignature
        case tokenTor
        case boundlessAttribution
        case nearShareTraces
        case proofFreshness
        case answerModel
        case unfilteredLocal
        case vModel
        case depositExpires
        case autoWithdrawBeforeExpiry
        case payProvider
        case veniceModel
        case veniceAllTiers
        case venicePays
        case veniceStakingWatchAddress
        case surplusModel
        case surplusPays
        case surplusPrivacyLevel
        case surplusRequireZDR
        case surplusTrustedOnly
        case surplusRouteObjective
        case surplusMaxTurnMicroUSD
        case surplusPreferExactUsage
        case localShareMacInfo
        case localUseMemory
        case localSyncHermesMemory
        case localUseAIProfile
        case localSharedProfileCategories
        case localUseAppleFoundationModels
        case contextAPIPromptOnAccess
        case localApprovedFolders
        case localUseCalendar
        case localUseReminders
        case localUseContacts
        case walletTermsVersion
        case walletTermsAcceptedAt
        case doorPayment
        case doorModel
        case doorBlockSecrets
        case doorTripwireHUD
        case clipboardSecretGuard
        case doorMaskEntities
        case doorNeuralPII
        case doorNeuralPIIFailurePolicy
        case doorPrivateTerms
        case localVoiceAutoSpeak
        case localUseDownloadedVoice
        case spendGuardEnabled
        case spendDailyLimitUSD
        case spendMonthlyLimitUSD
        case spendPerCallLimitUSD
        case spendAllowedNetworks
        case localReasoningEffort
        case externalLocalServerURL
        case externalLocalModelID
        case externalLocalServerName
        case smartPrivatePreset
        case smartAutoFailover
        case servingPauseOnBattery
        case servingPauseOnHighThermal
        case servingQuietHoursEnabled
        case servingQuietStartHour
        case servingQuietEndHour
        case servingInUseComputePercent
        case servingInUseMaxRAMGB
        case servingIdleComputePercent
        case servingIdleMaxRAMGB
        case servingIdleAfterMinutes
        case darkbloomLocalHandoff
        case projectProfiles
        case activeProjectProfileID
        case securityProfile
        case doorPaused
        case lastChatMode
        case betterModelOfferClosed
        case notifyWhenReady
        case quickBarOffered
        case completedCodingAgentQuickstart
        case pinnedChats
        case lastChat
        case releaseNotesSeen
    }

    /// Current version of the Beta Wallet Terms of Service & Privacy Policy.
    nonisolated static let currentWalletTermsVersion = 1

    /// Each setting until it is chosen, and again after Restore Defaults.
    /// The Quick Bar's shortcut has none; Never reword is off; Cover,
    /// Review and Saved chats are on; Tor for NEAR is off; Local
    /// answers with the model that rewords.
    nonisolated static let defaultFreeMemory = FreeMemory.twoMinutes
    nonisolated static let defaultProofFreshness = ProofFreshness.tenMinutes
    nonisolated static let defaultTokenTor = true
    nonisolated static let defaultDoorPort: UInt16 = Places.isDev ? 8743 : 8742
    /// The ports the door may take: none the system keeps for itself.
    nonisolated static let doorPorts: ClosedRange<Int> = 1024...65535

    @ObservationIgnored private let defaults: UserDefaults

    init(_ defaults: UserDefaults) {
        self.defaults = defaults
    }

    /// How long the model may go with nothing to reword before it leaves
    /// memory. The supervisor reads it each time that time starts again
    /// (`freeMemory(in:)`), so a change applies from then, with no restart.
    var freeMemory: FreeMemory {
        get {
            access(keyPath: \.freeMemory)
            return Self.freeMemory(in: defaults)
        }
        set {
            withMutation(keyPath: \.freeMemory) { defaults.set(newValue.rawValue, forKey: Key.freeMemory.rawValue) }
        }
    }

    /// The choice as the supervisor reads it, from wherever it asks.
    nonisolated static func freeMemory(in defaults: UserDefaults) -> FreeMemory {
        defaults.string(forKey: Key.freeMemory.rawValue).flatMap(FreeMemory.init) ?? defaultFreeMemory
    }

    /// The Quick Bar's shortcut, or none. Set once the system has taken
    /// it (`QuickPrompt.choose`).
    var shortcut: Shortcut? {
        get {
            access(keyPath: \.shortcut)
            return defaults.data(forKey: Key.shortcut.rawValue).flatMap { try? PropertyListDecoder().decode(Shortcut.self, from: $0) }
        }
        set {
            withMutation(keyPath: \.shortcut) {
                // A shortcut is two numbers and a string, which a property list always holds.
                defaults.set(try! newValue.map(PropertyListEncoder().encode), forKey: Key.shortcut.rawValue)
            }
        }
    }

    /// The port on 127.0.0.1 the door takes at its next open.
    var doorPort: UInt16 {
        access(keyPath: \.doorPort)
        return (defaults.object(forKey: Key.doorPort.rawValue) as? Int).flatMap(UInt16.init(exactly:)) ?? Self.defaultDoorPort
    }

    /// Whether Chat sends each message as written, at once, with no
    /// rewording and no review (decision 11 in docs/plan.md). Chat's own
    /// messages only: the door rewords whatever other apps and the agent
    /// send. It and Review are never both on: turning either on, from any
    /// view, turns the other off here.
    var neverReword: Bool {
        get {
            access(keyPath: \.neverReword)
            if securityProfile.enforcesPromptRewriting { return false }
            return defaults.bool(forKey: Key.neverReword.rawValue)
        }
        set {
            let effective = securityProfile.enforcesPromptRewriting ? false : newValue
            withMutation(keyPath: \.neverReword) { defaults.set(effective, forKey: Key.neverReword.rawValue) }
            if effective { review = false }
        }
    }

    /// Whether the guest's daemon sends cover traffic: its own background
    /// fetches of the public pages in the one list (reference/cover.json).
    /// The supervisor reads it as it writes a guest's boot files; a change
    /// while Running restarts Cloak with it (`Supervisor.followCover`).
    var cover: Bool {
        get {
            access(keyPath: \.cover)
            if securityProfile.enforcesTorAndCover { return true }
            return defaults.object(forKey: Key.cover.rawValue) as? Bool ?? true
        }
        set {
            let effective = securityProfile.enforcesTorAndCover ? true : newValue
            withMutation(keyPath: \.cover) { defaults.set(effective, forKey: Key.cover.rawValue) }
        }
    }

    /// App-wide Security & Privacy Profile governing which modes, Connected Apps
    /// rails, and integrations are permitted (`Local only`, `Anon only`,
    /// or `All modes`).
    var securityProfile: SecurityProfile {
        get {
            access(keyPath: \.securityProfile)
            return Self.securityProfile(in: defaults)
        }
        set {
            withMutation(keyPath: \.securityProfile) {
                defaults.set(newValue.rawValue, forKey: Key.securityProfile.rawValue)
            }
            #if CLOAK_SHIELDED_WALLET_DEV
            ShieldedWallet.shared.endSession()
            #endif
            switch newValue {
            case .localOnly:
                doorPayment = .local
                boundlessAttribution = false
            case .anonCloud:
                cover = true
                neverReword = false
                boundlessAttribution = false
                if !doorPayment.isAllowed(in: .anonCloud) {
                    doorPayment = .zkapi
                }
            case .privateCloud:
                break
            }
            NotificationCenter.default.post(name: .cloakSecurityProfileChanged, object: nil)
        }
    }

    nonisolated static func securityProfile(in defaults: UserDefaults) -> SecurityProfile {
        defaults.string(forKey: Key.securityProfile.rawValue).flatMap(SecurityProfile.init(rawValue:))
            ?? (Places.isWalletPreview ? .localOnly : .privateCloud)
    }

    /// Persistent Connected Apps pause switch. Stops new requests through Cloak and
    /// cancels queued ones independently of whether Tor is running.
    var doorPaused: Bool {
        get {
            access(keyPath: \.doorPaused)
            return Self.doorPaused(in: defaults)
        }
        set {
            withMutation(keyPath: \.doorPaused) {
                defaults.set(newValue, forKey: Key.doorPaused.rawValue)
            }
        }
    }

    nonisolated static func doorPaused(in defaults: UserDefaults) -> Bool {
        if defaults.object(forKey: Key.doorPaused.rawValue) == nil { return Places.isWalletPreview }
        return defaults.bool(forKey: Key.doorPaused.rawValue)
    }

    nonisolated static func doorRouteRefusal(for route: Door.MacRoute, in defaults: UserDefaults) -> String? {
        let profile = securityProfile(in: defaults)
        switch route {
        case .local:
            return nil
        case .zkapi:
            return profile.allowsZkAPI ? nil : profile.refusalMessage(for: "Anon Inference")
        case .near:
            return profile.allowsNear ? nil : profile.refusalMessage(for: "NEAR AI")
        case .venice:
            return profile.allowsTokenInference ? nil : profile.refusalMessage(for: "Venice")
        case .surplus:
            return profile.allowsTokenInference ? nil : profile.refusalMessage(for: "Surplus")
        case .tempo:
            return profile.allowsTokenInference ? nil : profile.refusalMessage(for: "Boundless")
        }
    }

    /// Whether Chat shows each new reworded message for its owner to edit
    /// and send. Off, a new message is sent as soon as its rewording
    /// finishes, as if Send were pressed then. Turning it on turns Never
    /// reword off (`neverReword`). The agent's tasks and the door never have
    /// this step.
    var review: Bool {
        get {
            access(keyPath: \.review)
            return defaults.object(forKey: Key.review.rawValue) as? Bool ?? true
        }
        set {
            withMutation(keyPath: \.review) { defaults.set(newValue, forKey: Key.review.rawValue) }
            if newValue { neverReword = false }
        }
    }

    /// Whether Chat writes its conversations to disk, sealed. Off, a
    /// conversation started or continued is kept in memory only, for as
    /// long as Cloak runs, even once this is on again; the files already
    /// saved stay as they are until their owner deletes them.
    var savedChats: Bool {
        get {
            access(keyPath: \.savedChats)
            return defaults.object(forKey: Key.savedChats.rawValue) as? Bool ?? true
        }
        set {
            withMutation(keyPath: \.savedChats) { defaults.set(newValue, forKey: Key.savedChats.rawValue) }
        }
    }

    /// Whether NEAR mode goes through Tor, which needs Cloak running. Off,
    /// NEAR and Intel see this Mac's internet address.
    var nearTor: Bool {
        get {
            access(keyPath: \.nearTor)
            return defaults.bool(forKey: Key.nearTor.rawValue)
        }
        set {
            withMutation(keyPath: \.nearTor) { defaults.set(newValue, forKey: Key.nearTor.rawValue) }
        }
    }

    /// Selected hardware-attested Confidential TEE model for new NEAR AI Gateway
    /// chats and Connected Apps fallback (defaults to `Near.model`, `Qwen/Qwen3.8-27B`).
    var nearModel: String {
        get {
            access(keyPath: \.nearModel)
            return Self.nearModel(in: defaults)
        }
        set {
            let trimmed = newValue.trimmingCharacters(in: .whitespacesAndNewlines)
            let effective = trimmed.isEmpty ? Near.model : trimmed
            withMutation(keyPath: \.nearModel) { defaults.set(effective, forKey: Key.nearModel.rawValue) }
        }
    }

    nonisolated static func nearModel(in defaults: UserDefaults) -> String {
        let saved = defaults.string(forKey: Key.nearModel.rawValue)?.trimmingCharacters(in: .whitespacesAndNewlines)
        return saved.flatMap { $0.isEmpty ? nil : $0 } ?? Near.model
    }

    /// When true, fail closed if NEAR does not return a verifiable Ed25519
    /// response signature (`provider_tee` or `gateway`). Tampered or forged
    /// signatures ALWAYS fail closed regardless of this setting.
    var nearRequireSignature: Bool {
        get {
            access(keyPath: \.nearRequireSignature)
            return Self.nearRequireSignature(in: defaults)
        }
        set {
            withMutation(keyPath: \.nearRequireSignature) {
                defaults.set(newValue, forKey: Key.nearRequireSignature.rawValue)
            }
        }
    }

    nonisolated static func nearRequireSignature(in defaults: UserDefaults) -> Bool {
        defaults.bool(forKey: Key.nearRequireSignature.rawValue)
    }

    /// Whether Private Cloud (Boundless / Venice) routes through Tor inside
    /// Cloak's Linux VM. On by default; when off, uses the pinned host
    /// `cloak-sender` over direct HTTPS (much faster, no VM/Tor needed, exposes
    /// this Mac's IP address to Boundless/Venice).
    var tokenTor: Bool {
        get {
            access(keyPath: \.tokenTor)
            return defaults.object(forKey: Key.tokenTor.rawValue) as? Bool ?? Self.defaultTokenTor
        }
        set {
            withMutation(keyPath: \.tokenTor) { defaults.set(newValue, forKey: Key.tokenTor.rawValue) }
        }
    }

    /// Opt-in flag to send `User-Agent: Cloak` on Boundless inference requests
    /// so aggregate usage counts toward Cloak community discounts/referrals
    /// (no user ID or prompts logged). Strictly OFF by default, forced OFF and
    /// un-enableable in `Local only` and `Anon only`, and never sent on
    /// Anon Inference, NEAR, Venice, or RPC calls.
    var boundlessAttribution: Bool {
        get {
            access(keyPath: \.boundlessAttribution)
            return Self.boundlessAttribution(in: defaults)
        }
        set {
            let effective = securityProfile.allowsBoundlessAttribution ? newValue : false
            withMutation(keyPath: \.boundlessAttribution) {
                defaults.set(effective, forKey: Key.boundlessAttribution.rawValue)
            }
        }
    }

    nonisolated static func boundlessAttribution(in defaults: UserDefaults) -> Bool {
        guard securityProfile(in: defaults).allowsBoundlessAttribution else { return false }
        return defaults.bool(forKey: Key.boundlessAttribution.rawValue)
    }

    /// Whether NEAR AI Gateway chats can be exported locally as Letta
    /// Trajectory v1 files for handoff to the NEAR AI Gateway app. Off by
    /// default; Cloak never uploads traces on its own.
    var nearShareTraces: Bool {
        get {
            access(keyPath: \.nearShareTraces)
            return defaults.bool(forKey: Key.nearShareTraces.rawValue)
        }
        set {
            withMutation(keyPath: \.nearShareTraces) { defaults.set(newValue, forKey: Key.nearShareTraces.rawValue) }
        }
    }

    /// How long NEAR mode uses a passed check of NEAR's hardware again.
    var proofFreshness: ProofFreshness {
        get {
            access(keyPath: \.proofFreshness)
            return (defaults.object(forKey: Key.proofFreshness.rawValue) as? Int).flatMap(ProofFreshness.init) ?? Self.defaultProofFreshness
        }
        set {
            withMutation(keyPath: \.proofFreshness) { defaults.set(newValue.rawValue, forKey: Key.proofFreshness.rawValue) }
        }
    }

    /// The name of the model Local chats are answered with (decision
    /// 21 in docs/plan.md); nil, the model that rewords. A name the manifest
    /// no longer lists answers nothing until another is chosen.
    var answerModel: String? {
        get {
            access(keyPath: \.answerModel)
            return defaults.string(forKey: Key.answerModel.rawValue)
        }
        set {
            withMutation(keyPath: \.answerModel) { defaults.set(newValue, forKey: Key.answerModel.rawValue) }
        }
    }

    /// The raw value of the chat mode last chosen (`Chat.Kind`), so Chat
    /// opens in it again. Unset until a mode is first chosen. A fact kept,
    /// not a setting: Restore Defaults leaves it.
    var lastChatMode: String? {
        get {
            access(keyPath: \.lastChatMode)
            return defaults.string(forKey: Key.lastChatMode.rawValue)
        }
        set {
            withMutation(keyPath: \.lastChatMode) { defaults.set(newValue, forKey: Key.lastChatMode.rawValue) }
        }
    }

    /// The release whose notes the person has closed in Chat, or that a new
    /// install began on (it has nothing to be told). A fact kept, not a
    /// setting.
    var releaseNotesSeen: String? {
        get {
            access(keyPath: \.releaseNotesSeen)
            return defaults.string(forKey: Key.releaseNotesSeen.rawValue)
        }
        set {
            withMutation(keyPath: \.releaseNotesSeen) { defaults.set(newValue, forKey: Key.releaseNotesSeen.rawValue) }
        }
    }

    /// Whether the person closed Chat's Better answers card, which then
    /// never shows again. A fact kept, not a setting.
    var betterModelOfferClosed: Bool {
        get {
            access(keyPath: \.betterModelOfferClosed)
            return defaults.bool(forKey: Key.betterModelOfferClosed.rawValue)
        }
        set {
            withMutation(keyPath: \.betterModelOfferClosed) { defaults.set(newValue, forKey: Key.betterModelOfferClosed.rawValue) }
        }
    }

    /// Whether Cloak posts "ready" notices: a model finished downloading, or
    /// an answer arrived, while Chat is not in front. On by default.
    var notifyWhenReady: Bool {
        get {
            access(keyPath: \.notifyWhenReady)
            return defaults.object(forKey: Key.notifyWhenReady.rawValue) as? Bool ?? true
        }
        set {
            withMutation(keyPath: \.notifyWhenReady) { defaults.set(newValue, forKey: Key.notifyWhenReady.rawValue) }
        }
    }

    /// Whether Chat offered the Quick Bar, under an answer, which it does
    /// once per install. A fact kept, not a setting.
    var quickBarOffered: Bool {
        get {
            access(keyPath: \.quickBarOffered)
            return defaults.bool(forKey: Key.quickBarOffered.rawValue)
        }
        set {
            withMutation(keyPath: \.quickBarOffered) { defaults.set(newValue, forKey: Key.quickBarOffered.rawValue) }
        }
    }

    /// Whether the user has completed the non-blocking 3-step Coding-Agent
    /// Protection Quickstart from the Chat bar. While `false`, the Chat-bar
    /// shield icon renders a subtle shimmer-glow invitation; once `true`, it
    /// settles into a quiet status icon. A fact kept, not a setting.
    var completedCodingAgentQuickstart: Bool {
        get {
            access(keyPath: \.completedCodingAgentQuickstart)
            return Self.completedCodingAgentQuickstart(in: defaults)
        }
        set {
            withMutation(keyPath: \.completedCodingAgentQuickstart) {
                CodingAgentQuickstart.setCompleted(newValue, in: defaults)
            }
        }
    }

    nonisolated static func completedCodingAgentQuickstart(in defaults: UserDefaults) -> Bool {
        CodingAgentQuickstart.isCompleted(in: defaults)
    }

    /// The chats pinned at the top of Chat's sidebar, in the order pinned.
    /// A fact kept, not a setting: Restore Defaults leaves it.
    var pinnedChats: [UUID] {
        get {
            access(keyPath: \.pinnedChats)
            return (defaults.stringArray(forKey: Key.pinnedChats.rawValue) ?? []).compactMap(UUID.init(uuidString:))
        }
        set {
            withMutation(keyPath: \.pinnedChats) { defaults.set(newValue.map(\.uuidString), forKey: Key.pinnedChats.rawValue) }
        }
    }

    /// The saved chat an answer last arrived in, and when, so the menu bar
    /// can reopen it. Never a chat that is not saved; cleared when that chat
    /// is deleted. A fact kept, not a setting.
    var lastChat: (id: UUID, at: Date)? {
        get {
            access(keyPath: \.lastChat)
            guard let kept = defaults.dictionary(forKey: Key.lastChat.rawValue),
                let id = (kept["id"] as? String).flatMap(UUID.init(uuidString:)),
                let at = kept["at"] as? Date
            else { return nil }
            return (id, at)
        }
        set {
            withMutation(keyPath: \.lastChat) {
                if let newValue {
                    defaults.set(["id": newValue.id.uuidString, "at": newValue.at], forKey: Key.lastChat.rawValue)
                } else {
                    defaults.removeObject(forKey: Key.lastChat.rawValue)
                }
            }
        }
    }

    /// Whether Local Inkling 2 Mini chats apply AtomicChat's optional 44 MB
    /// uncensored LoRA adapter (`Manifest.Model.unfilteredLora`). Off by
    /// default so standard model quality is preserved unless opted in.
    var unfilteredLocal: Bool {
        get {
            access(keyPath: \.unfilteredLocal)
            return defaults.bool(forKey: Key.unfilteredLocal.rawValue)
        }
        set {
            withMutation(keyPath: \.unfilteredLocal) { defaults.set(newValue, forKey: Key.unfilteredLocal.rawValue) }
        }
    }

    /// Thinking depth for reasoning-capable local models (`Fast`, `Balanced`, `Deep`).
    var localReasoningEffort: LocalReasoningEffort {
        get {
            access(keyPath: \.localReasoningEffort)
            return Self.localReasoningEffort(in: defaults)
        }
        set {
            withMutation(keyPath: \.localReasoningEffort) {
                defaults.set(newValue.rawValue, forKey: Key.localReasoningEffort.rawValue)
            }
        }
    }

    nonisolated static func localReasoningEffort(in defaults: UserDefaults) -> LocalReasoningEffort {
        defaults.string(forKey: Key.localReasoningEffort.rawValue).flatMap(LocalReasoningEffort.init(rawValue:)) ?? .balanced
    }

    /// Selected external loopback local server model (LM Studio, `mlx-serve`,
    /// Ollama, or Darkbloom Local), or nil to use Cloak's built-in worker.
    struct ExternalLocalSelection: Equatable, Sendable {
        let serverName: String
        let baseURL: URL
        let modelID: String

        var displayName: String {
            let leaf = modelID.split(separator: "/").last.map(String.init) ?? modelID
            return leaf
                .replacingOccurrences(of: ".gguf", with: "", options: .caseInsensitive)
                .replacingOccurrences(of: "_", with: " ")
        }
    }

    var externalLocalSelection: ExternalLocalSelection? {
        access(keyPath: \.externalLocalSelection)
        return Self.externalLocalSelection(in: defaults)
    }

    func selectExternalLocal(_ model: DiscoveredLocalModel?) {
        withMutation(keyPath: \.externalLocalSelection) {
            if let model, LocalServerDiscovery.isLoopback(model.baseURL) {
                defaults.set(model.baseURL.absoluteString, forKey: Key.externalLocalServerURL.rawValue)
                defaults.set(model.modelID, forKey: Key.externalLocalModelID.rawValue)
                defaults.set(model.server.rawValue, forKey: Key.externalLocalServerName.rawValue)
            } else {
                defaults.removeObject(forKey: Key.externalLocalServerURL.rawValue)
                defaults.removeObject(forKey: Key.externalLocalModelID.rawValue)
                defaults.removeObject(forKey: Key.externalLocalServerName.rawValue)
            }
        }
    }

    nonisolated static func externalLocalSelection(in defaults: UserDefaults) -> ExternalLocalSelection? {
        guard let urlText = defaults.string(forKey: Key.externalLocalServerURL.rawValue),
            let url = URL(string: urlText),
            LocalServerDiscovery.isLoopback(url),
            let modelID = defaults.string(forKey: Key.externalLocalModelID.rawValue),
            !modelID.isEmpty
        else { return nil }
        let serverName = defaults.string(forKey: Key.externalLocalServerName.rawValue) ?? "Local Server"
        return ExternalLocalSelection(serverName: serverName, baseURL: url, modelID: modelID)
    }

    /// Plain-English Private Cloud intent preset (`Fast`, `Coding`, `Reasoning`).
    var smartPrivatePreset: SmartPrivatePreset {
        get {
            access(keyPath: \.smartPrivatePreset)
            return defaults.string(forKey: Key.smartPrivatePreset.rawValue).flatMap(SmartPrivatePreset.init(rawValue:)) ?? .fast
        }
        set {
            withMutation(keyPath: \.smartPrivatePreset) {
                defaults.set(newValue.rawValue, forKey: Key.smartPrivatePreset.rawValue)
            }
        }
    }

    // MARK: - Inference Serving QoS Guardrails

    var servingPauseOnBattery: Bool {
        get {
            access(keyPath: \.servingPauseOnBattery)
            return defaults.object(forKey: Key.servingPauseOnBattery.rawValue) as? Bool ?? true
        }
        set {
            withMutation(keyPath: \.servingPauseOnBattery) {
                defaults.set(newValue, forKey: Key.servingPauseOnBattery.rawValue)
            }
        }
    }

    var servingPauseOnHighThermal: Bool {
        get {
            access(keyPath: \.servingPauseOnHighThermal)
            return defaults.object(forKey: Key.servingPauseOnHighThermal.rawValue) as? Bool ?? true
        }
        set {
            withMutation(keyPath: \.servingPauseOnHighThermal) {
                defaults.set(newValue, forKey: Key.servingPauseOnHighThermal.rawValue)
            }
        }
    }

    var servingQuietHoursEnabled: Bool {
        get {
            access(keyPath: \.servingQuietHoursEnabled)
            return defaults.bool(forKey: Key.servingQuietHoursEnabled.rawValue)
        }
        set {
            withMutation(keyPath: \.servingQuietHoursEnabled) {
                defaults.set(newValue, forKey: Key.servingQuietHoursEnabled.rawValue)
            }
        }
    }

    var servingQuietStartHour: Int {
        get {
            access(keyPath: \.servingQuietStartHour)
            return (defaults.object(forKey: Key.servingQuietStartHour.rawValue) as? Int) ?? 9
        }
        set {
            let clamped = max(0, min(23, newValue))
            withMutation(keyPath: \.servingQuietStartHour) {
                defaults.set(clamped, forKey: Key.servingQuietStartHour.rawValue)
            }
        }
    }

    var servingQuietEndHour: Int {
        get {
            access(keyPath: \.servingQuietEndHour)
            return (defaults.object(forKey: Key.servingQuietEndHour.rawValue) as? Int) ?? 18
        }
        set {
            let clamped = max(0, min(23, newValue))
            withMutation(keyPath: \.servingQuietEndHour) {
                defaults.set(clamped, forKey: Key.servingQuietEndHour.rawValue)
            }
        }
    }

    /// Max compute share (%) Darkbloom may use while this Mac is actively in use (`0` = pause while in use).
    var servingInUseComputePercent: Int {
        get {
            access(keyPath: \.servingInUseComputePercent)
            return (defaults.object(forKey: Key.servingInUseComputePercent.rawValue) as? Int) ?? 0
        }
        set {
            let clamped = max(0, min(100, newValue))
            withMutation(keyPath: \.servingInUseComputePercent) {
                defaults.set(clamped, forKey: Key.servingInUseComputePercent.rawValue)
            }
        }
    }

    /// Max unified RAM (GB) Darkbloom may use while this Mac is actively in use (`0` = Mac-appropriate default).
    var servingInUseMaxRAMGB: Int {
        get {
            access(keyPath: \.servingInUseMaxRAMGB)
            return (defaults.object(forKey: Key.servingInUseMaxRAMGB.rawValue) as? Int) ?? 0
        }
        set {
            let clamped = max(0, newValue)
            withMutation(keyPath: \.servingInUseMaxRAMGB) {
                defaults.set(clamped, forKey: Key.servingInUseMaxRAMGB.rawValue)
            }
        }
    }

    /// Max compute share (%) Darkbloom may use when this Mac is idle (default 100%).
    var servingIdleComputePercent: Int {
        get {
            access(keyPath: \.servingIdleComputePercent)
            return (defaults.object(forKey: Key.servingIdleComputePercent.rawValue) as? Int) ?? 100
        }
        set {
            let clamped = max(25, min(100, newValue))
            withMutation(keyPath: \.servingIdleComputePercent) {
                defaults.set(clamped, forKey: Key.servingIdleComputePercent.rawValue)
            }
        }
    }

    /// Max unified RAM (GB) Darkbloom may use when this Mac is idle (`0` = automatic hardware budget).
    var servingIdleMaxRAMGB: Int {
        get {
            access(keyPath: \.servingIdleMaxRAMGB)
            return (defaults.object(forKey: Key.servingIdleMaxRAMGB.rawValue) as? Int) ?? 0
        }
        set {
            let clamped = max(0, newValue)
            withMutation(keyPath: \.servingIdleMaxRAMGB) {
                defaults.set(clamped, forKey: Key.servingIdleMaxRAMGB.rawValue)
            }
        }
    }

    /// Minutes of keyboard/mouse inactivity before switching from in-use limits to idle limits (1...120, default 2).
    var servingIdleAfterMinutes: Int {
        get {
            access(keyPath: \.servingIdleAfterMinutes)
            return (defaults.object(forKey: Key.servingIdleAfterMinutes.rawValue) as? Int) ?? 2
        }
        set {
            let clamped = max(1, min(120, newValue))
            withMutation(keyPath: \.servingIdleAfterMinutes) {
                defaults.set(clamped, forKey: Key.servingIdleAfterMinutes.rawValue)
            }
        }
    }

    /// When enabled (default `true`), local CloakDoor coding-agent traffic performs sub-second
    /// handoff to Darkbloom's `--me-first` loopback endpoint while Darkbloom is serving, and
    /// cleanly yields Darkbloom if a separate heavy built-in local model needs RAM headroom.
    var darkbloomLocalHandoff: Bool {
        get {
            access(keyPath: \.darkbloomLocalHandoff)
            return defaults.object(forKey: Key.darkbloomLocalHandoff.rawValue) as? Bool ?? true
        }
        set {
            withMutation(keyPath: \.darkbloomLocalHandoff) {
                defaults.set(newValue, forKey: Key.darkbloomLocalHandoff.rawValue)
            }
        }
    }

    #if DARKBLOOM
    nonisolated static func servingQoSPolicy(in defaults: UserDefaults) -> ServingQoSPolicy {
        ServingQoSPolicy(
            pauseOnBattery: defaults.object(forKey: Key.servingPauseOnBattery.rawValue) as? Bool ?? true,
            pauseOnHighThermal: defaults.object(forKey: Key.servingPauseOnHighThermal.rawValue) as? Bool ?? true,
            quietHoursEnabled: defaults.bool(forKey: Key.servingQuietHoursEnabled.rawValue),
            quietStartHour: (defaults.object(forKey: Key.servingQuietStartHour.rawValue) as? Int) ?? 9,
            quietEndHour: (defaults.object(forKey: Key.servingQuietEndHour.rawValue) as? Int) ?? 18,
            inUseComputePercent: (defaults.object(forKey: Key.servingInUseComputePercent.rawValue) as? Int) ?? 0,
            inUseMaxRAMGB: (defaults.object(forKey: Key.servingInUseMaxRAMGB.rawValue) as? Int) ?? 0,
            idleComputePercent: (defaults.object(forKey: Key.servingIdleComputePercent.rawValue) as? Int) ?? 100,
            idleMaxRAMGB: (defaults.object(forKey: Key.servingIdleMaxRAMGB.rawValue) as? Int) ?? 0,
            idleAfterMinutes: (defaults.object(forKey: Key.servingIdleAfterMinutes.rawValue) as? Int) ?? 2)
    }
    #endif

    /// The model V chats are answered with, as its owner chose it in V's
    /// wallet; nil, the one whose requests cost least at most
    /// (`Payer.model`). A model the service no longer lists is passed over
    /// the same way until it lists it again. Kept through Restore Defaults,
    /// since the Settings window doesn't show it.
    var vModel: String? {
        get {
            access(keyPath: \.vModel)
            return defaults.string(forKey: Key.vModel.rawValue)
        }
        set {
            withMutation(keyPath: \.vModel) { defaults.set(newValue, forKey: Key.vModel.rawValue) }
        }
    }

    /// How Chat handles prompt rewriting before sending to remote providers:
    /// a single 3-way control over `neverReword` and `review` so there are no
    /// competing mutually-exclusive toggles.
    var promptRewriting: PromptRewriting {
        get {
            if neverReword { return .off }
            return review ? .review : .automatic
        }
        set {
            switch newValue {
            case .review:
                neverReword = false
                review = true
            case .automatic:
                neverReword = false
                review = false
            case .off:
                neverReword = true
            }
        }
    }

    /// Whether Cloak automatically withdraws an Anon Inference deposit 3 days
    /// before its 30-day expiry while Cloak is open and running. Opt-in
    /// (off by default) so money only moves automatically when the owner asks.
    var autoWithdrawBeforeExpiry: Bool {
        get {
            access(keyPath: \.autoWithdrawBeforeExpiry)
            return defaults.bool(forKey: Key.autoWithdrawBeforeExpiry.rawValue)
        }
        set {
            withMutation(keyPath: \.autoWithdrawBeforeExpiry) {
                defaults.set(newValue, forKey: Key.autoWithdrawBeforeExpiry.rawValue)
            }
        }
    }

    /// Which provider Private Cloud uses for new chats: defaults to Boundless
    /// (Tempo USDC.e) for new users while keeping Venice (Base USDC) on the left
    /// of the toggle slider; persists whichever provider the user last toggled.
    var payProvider: PayProvider {
        get {
            access(keyPath: \.payProvider)
            return defaults.string(forKey: Key.payProvider.rawValue).flatMap(PayProvider.init) ?? .boundless
        }
        set {
            withMutation(keyPath: \.payProvider) {
                defaults.set(newValue.rawValue, forKey: Key.payProvider.rawValue)
            }
        }
    }

    /// The chosen Venice model for new Venice chats; nil picks the first
    /// available Private/TEE model automatically.
    var veniceModel: VeniceChoice? {
        get {
            access(keyPath: \.veniceModel)
            return defaults.data(forKey: Key.veniceModel.rawValue).flatMap { try? JSONDecoder().decode(VeniceChoice.self, from: $0) }
        }
        set {
            withMutation(keyPath: \.veniceModel) {
                defaults.set(newValue.flatMap { try? JSONEncoder().encode($0) }, forKey: Key.veniceModel.rawValue)
            }
        }
    }

    /// Whether the Venice model picker includes Anonymous-tier models in
    /// addition to Private and TEE models (kept in Advanced settings, N3b).
    var veniceAllTiers: Bool {
        get {
            access(keyPath: \.veniceAllTiers)
            return defaults.bool(forKey: Key.veniceAllTiers.rawValue)
        }
        set {
            withMutation(keyPath: \.veniceAllTiers) {
                defaults.set(newValue, forKey: Key.veniceAllTiers.rawValue)
            }
        }
    }

    /// How new Venice chats pay: local Base USDC wallet (default) or user's
    /// own Venice API key.
    var venicePays: VeniceChat.Pays {
        get {
            access(keyPath: \.venicePays)
            return defaults.string(forKey: Key.venicePays.rawValue).flatMap(VeniceChat.Pays.init) ?? .wallet
        }
        set {
            withMutation(keyPath: \.venicePays) {
                defaults.set(newValue.rawValue, forKey: Key.venicePays.rawValue)
            }
        }
    }

    /// Optional read-only Base address watched in Funds → Venice for liquid VVV,
    /// staked sVVV, and liquid DIEM balances (never stores a private key).
    var veniceStakingWatchAddress: String {
        get {
            access(keyPath: \.veniceStakingWatchAddress)
            return defaults.string(forKey: Key.veniceStakingWatchAddress.rawValue) ?? ""
        }
        set {
            withMutation(keyPath: \.veniceStakingWatchAddress) {
                defaults.set(newValue.trimmingCharacters(in: .whitespacesAndNewlines), forKey: Key.veniceStakingWatchAddress.rawValue)
            }
        }
    }

    /// Persisted guard for an ambiguously submitted Venice x402 EIP-3009 top-up.
    /// Stored outside `Key.allCases` so Restore Defaults never clears an
    /// active in-flight payment guard across app launches.
    private static let veniceUncertainTopUpKey = "veniceUncertainTopUp"

    var veniceUncertainTopUp: VeniceTopUpGuard? {
        get {
            access(keyPath: \.veniceUncertainTopUp)
            return defaults.data(forKey: Self.veniceUncertainTopUpKey).flatMap {
                try? JSONDecoder().decode(VeniceTopUpGuard.self, from: $0)
            }
        }
        set {
            withMutation(keyPath: \.veniceUncertainTopUp) {
                if let newValue, let data = try? JSONEncoder().encode(newValue) {
                    defaults.set(data, forKey: Self.veniceUncertainTopUpKey)
                } else {
                    defaults.removeObject(forKey: Self.veniceUncertainTopUpKey)
                }
            }
        }
    }

    // MARK: - Surplus Intelligence

    var surplusModel: SurplusChoice? {
        get {
            access(keyPath: \.surplusModel)
            return defaults.data(forKey: Key.surplusModel.rawValue).flatMap { try? JSONDecoder().decode(SurplusChoice.self, from: $0) }
        }
        set {
            withMutation(keyPath: \.surplusModel) {
                defaults.set(newValue.flatMap { try? JSONEncoder().encode($0) }, forKey: Key.surplusModel.rawValue)
            }
        }
    }

    var surplusPays: SurplusChat.Pays {
        get {
            access(keyPath: \.surplusPays)
            return defaults.string(forKey: Key.surplusPays.rawValue).flatMap(SurplusChat.Pays.init) ?? .wallet
        }
        set {
            withMutation(keyPath: \.surplusPays) {
                defaults.set(newValue.rawValue, forKey: Key.surplusPays.rawValue)
            }
        }
    }

    var surplusPrivacyLevel: SurplusPrivacyLevel {
        get {
            access(keyPath: \.surplusPrivacyLevel)
            return defaults.string(forKey: Key.surplusPrivacyLevel.rawValue).flatMap(SurplusPrivacyLevel.init) ?? .default
        }
        set {
            withMutation(keyPath: \.surplusPrivacyLevel) {
                defaults.set(newValue.rawValue, forKey: Key.surplusPrivacyLevel.rawValue)
            }
        }
    }

    var surplusRequireZDR: Bool {
        get {
            access(keyPath: \.surplusRequireZDR)
            return defaults.bool(forKey: Key.surplusRequireZDR.rawValue)
        }
        set {
            withMutation(keyPath: \.surplusRequireZDR) {
                defaults.set(newValue, forKey: Key.surplusRequireZDR.rawValue)
            }
        }
    }

    var surplusTrustedOnly: Bool {
        get {
            access(keyPath: \.surplusTrustedOnly)
            guard defaults.object(forKey: Key.surplusTrustedOnly.rawValue) != nil else { return true }
            return defaults.bool(forKey: Key.surplusTrustedOnly.rawValue)
        }
        set {
            withMutation(keyPath: \.surplusTrustedOnly) {
                defaults.set(newValue, forKey: Key.surplusTrustedOnly.rawValue)
            }
        }
    }

    var surplusRouteObjective: SurplusRouteObjective {
        get {
            access(keyPath: \.surplusRouteObjective)
            return defaults.string(forKey: Key.surplusRouteObjective.rawValue).flatMap(SurplusRouteObjective.init) ?? .price
        }
        set {
            withMutation(keyPath: \.surplusRouteObjective) {
                defaults.set(newValue.rawValue, forKey: Key.surplusRouteObjective.rawValue)
            }
        }
    }

    /// Maximum single-turn x402 Base USDC ceiling Cloak will sign for Surplus (default $0.25).
    var surplusMaxTurnMicroUSD: UInt64 {
        get {
            access(keyPath: \.surplusMaxTurnMicroUSD)
            let raw = defaults.object(forKey: Key.surplusMaxTurnMicroUSD.rawValue) as? NSNumber
            let val = raw?.uint64Value ?? SurplusWallet.defaultMaxTurnMicroUSD
            return max(10_000, min(val, 25_000_000))
        }
        set {
            withMutation(keyPath: \.surplusMaxTurnMicroUSD) {
                let clamped = max(10_000, min(newValue, 25_000_000))
                defaults.set(NSNumber(value: clamped), forKey: Key.surplusMaxTurnMicroUSD.rawValue)
            }
        }
    }

    /// When true and the Surplus Base USDC wallet has an active on-chain Permit2
    /// allowance, Cloak prefers x402 v2 `upto` exact-usage billing (falling back
    /// cleanly to gasless EIP-3009 `exact` whenever allowance is zero or lower than a quote).
    var surplusPreferExactUsage: Bool {
        get {
            access(keyPath: \.surplusPreferExactUsage)
            guard defaults.object(forKey: Key.surplusPreferExactUsage.rawValue) != nil else { return true }
            return defaults.bool(forKey: Key.surplusPreferExactUsage.rawValue)
        }
        set {
            withMutation(keyPath: \.surplusPreferExactUsage) {
                defaults.set(newValue, forKey: Key.surplusPreferExactUsage.rawValue)
            }
        }
    }

    /// Persisted guard for an ambiguously submitted Surplus x402 EIP-3009 payment.
    /// Kept outside `Key.allCases` so Restore Defaults never clears an active nonce guard.
    private static let surplusUncertainPaymentKey = "surplusUncertainPayment"

    var surplusUncertainPayment: SurplusPaymentGuard? {
        get {
            access(keyPath: \.surplusUncertainPayment)
            return defaults.data(forKey: Self.surplusUncertainPaymentKey).flatMap {
                try? JSONDecoder().decode(SurplusPaymentGuard.self, from: $0)
            }
        }
        set {
            withMutation(keyPath: \.surplusUncertainPayment) {
                if let newValue, let data = try? JSONEncoder().encode(newValue) {
                    defaults.set(data, forKey: Self.surplusUncertainPaymentKey)
                } else {
                    defaults.removeObject(forKey: Self.surplusUncertainPaymentKey)
                }
            }
        }
    }

    // MARK: - Local Access (strictly opt-in, Local Mode only)

    /// Shares basic non-identifying Mac info (date/time, chip, RAM, macOS version,
    /// free disk) strictly with Local Mode models. Off by default.
    var localShareMacInfo: Bool {
        get {
            access(keyPath: \.localShareMacInfo)
            return defaults.bool(forKey: Key.localShareMacInfo.rawValue)
        }
        set {
            withMutation(keyPath: \.localShareMacInfo) {
                defaults.set(newValue, forKey: Key.localShareMacInfo.rawValue)
            }
        }
    }

    /// Includes Hermes-compatible local memory (`USER.md` & `MEMORY.md`) strictly
    /// in Local Mode chats. Off by default.
    var localUseMemory: Bool {
        get {
            access(keyPath: \.localUseMemory)
            return Self.localUseMemory(in: defaults)
        }
        set {
            withMutation(keyPath: \.localUseMemory) {
                defaults.set(newValue, forKey: Key.localUseMemory.rawValue)
            }
        }
    }

    nonisolated static func localUseMemory(in defaults: UserDefaults) -> Bool {
        defaults.bool(forKey: Key.localUseMemory.rawValue)
    }

    /// Mirrors `USER.md` and `MEMORY.md` with `~/.hermes/memories/` when Local
    /// Memory is enabled. Off by default.
    var localSyncHermesMemory: Bool {
        get {
            access(keyPath: \.localSyncHermesMemory)
            return Self.localSyncHermesMemory(in: defaults)
        }
        set {
            withMutation(keyPath: \.localSyncHermesMemory) {
                defaults.set(newValue, forKey: Key.localSyncHermesMemory.rawValue)
            }
        }
    }

    nonisolated static func localSyncHermesMemory(in defaults: UserDefaults) -> Bool {
        defaults.bool(forKey: Key.localSyncHermesMemory.rawValue)
    }

    /// Includes selected approved Portable AI Profile categories strictly in Local Mode chats.
    /// Off by default; never read by cloud modes.
    var localUseAIProfile: Bool {
        get {
            access(keyPath: \.localUseAIProfile)
            return defaults.bool(forKey: Key.localUseAIProfile.rawValue)
        }
        set {
            withMutation(keyPath: \.localUseAIProfile) {
                defaults.set(newValue, forKey: Key.localUseAIProfile.rawValue)
            }
        }
    }

    /// Selected subset of Portable AI Profile categories shared with Local Mode when `localUseAIProfile` is on.
    var localSharedProfileCategories: Set<AIProfileCategory> {
        get {
            access(keyPath: \.localSharedProfileCategories)
            return Self.localSharedProfileCategories(in: defaults)
        }
        set {
            let ordered = AIProfileCategory.allCases.filter { newValue.contains($0) }.map(\.rawValue)
            withMutation(keyPath: \.localSharedProfileCategories) {
                defaults.set(ordered, forKey: Key.localSharedProfileCategories.rawValue)
            }
        }
    }

    nonisolated static func localSharedProfileCategories(in defaults: UserDefaults) -> Set<AIProfileCategory> {
        guard let raw = defaults.stringArray(forKey: Key.localSharedProfileCategories.rawValue) else {
            return Set(AIProfileCategory.allCases)
        }
        return Set(raw.compactMap(AIProfileCategory.init(rawValue:)))
    }

    /// Opt-in flag to run Library Q&A, AI Profile extraction, and local recipe drafting
    /// on macOS 26's built-in on-device Apple Foundation Models (zero model download).
    /// Off by default; fails closed with exact system availability when Apple Intelligence is unready.
    var localUseAppleFoundationModels: Bool {
        get {
            access(keyPath: \.localUseAppleFoundationModels)
            return defaults.bool(forKey: Key.localUseAppleFoundationModels.rawValue)
        }
        set {
            withMutation(keyPath: \.localUseAppleFoundationModels) {
                defaults.set(newValue, forKey: Key.localUseAppleFoundationModels.rawValue)
            }
        }
    }

    /// Whether ungranted Connected App requests to `/v1/context/*` open the interactive
    /// macOS Permission Prompt HUD (`[Deny] [Allow once] [Allow for 1 hour]`).
    /// On by default; when off, ungranted Context API requests fail closed until granted manually.
    var contextAPIPromptOnAccess: Bool {
        get {
            access(keyPath: \.contextAPIPromptOnAccess)
            return defaults.object(forKey: Key.contextAPIPromptOnAccess.rawValue) as? Bool ?? true
        }
        set {
            withMutation(keyPath: \.contextAPIPromptOnAccess) {
                defaults.set(newValue, forKey: Key.contextAPIPromptOnAccess.rawValue)
            }
        }
    }

    /// User-approved read-only folder paths searched locally in Local Mode.
    var localApprovedFolders: [String] {
        get {
            access(keyPath: \.localApprovedFolders)
            return Self.localApprovedFolders(in: defaults)
        }
        set {
            let unique = Array(NSOrderedSet(array: newValue)) as? [String] ?? newValue
            withMutation(keyPath: \.localApprovedFolders) {
                defaults.set(unique, forKey: Key.localApprovedFolders.rawValue)
            }
        }
    }

    nonisolated static func localApprovedFolders(in defaults: UserDefaults) -> [String] {
        defaults.stringArray(forKey: Key.localApprovedFolders.rawValue) ?? []
    }

    /// Opt-in read-only Calendar events (next 7 days) strictly in Local Mode.
    var localUseCalendar: Bool {
        get {
            access(keyPath: \.localUseCalendar)
            return defaults.bool(forKey: Key.localUseCalendar.rawValue)
        }
        set {
            withMutation(keyPath: \.localUseCalendar) {
                defaults.set(newValue, forKey: Key.localUseCalendar.rawValue)
            }
        }
    }

    /// Opt-in read-only open Reminders strictly in Local Mode.
    var localUseReminders: Bool {
        get {
            access(keyPath: \.localUseReminders)
            return defaults.bool(forKey: Key.localUseReminders.rawValue)
        }
        set {
            withMutation(keyPath: \.localUseReminders) {
                defaults.set(newValue, forKey: Key.localUseReminders.rawValue)
            }
        }
    }

    /// Opt-in read-only Contacts lookup (matching names in prompt) strictly in Local Mode.
    var localUseContacts: Bool {
        get {
            access(keyPath: \.localUseContacts)
            return defaults.bool(forKey: Key.localUseContacts.rawValue)
        }
        set {
            withMutation(keyPath: \.localUseContacts) {
                defaults.set(newValue, forKey: Key.localUseContacts.rawValue)
            }
        }
    }

    /// Snapshot of current Local Access options for `LocalContextBuilder`.
    /// When a Saved Project Profile is active, Local Mode strictly scopes folder
    /// search to that project's approved folders so projects never bleed together.
    var localContextOptions: LocalContextOptions {
        LocalContextOptions(
            shareMacInfo: localShareMacInfo,
            useMemory: localUseMemory,
            syncHermesMemory: localSyncHermesMemory,
            useAIProfile: localUseAIProfile,
            sharedProfileCategories: localSharedProfileCategories,
            approvedFolders: ProjectProfileResolver.effectiveApprovedFolders(
                active: activeProjectProfile,
                globalFolders: localApprovedFolders),
            useCalendar: localUseCalendar,
            useReminders: localUseReminders,
            useContacts: localUseContacts)
    }

    /// Human-readable names of currently enabled Local Access sources.
    var activeLocalContextSummary: [String] {
        var names: [String] = []
        if let project = activeProjectProfile {
            names.append("Project: \(project.name)")
        }
        if localShareMacInfo { names.append("Mac info") }
        if localUseAIProfile && !localSharedProfileCategories.isEmpty {
            let total = AIProfileCategory.allCases.count
            let count = localSharedProfileCategories.count
            names.append(count == total ? "AI Profile" : "AI Profile (\(count)/\(total))")
        }
        if localUseMemory { names.append("Memory") }
        let folders = ProjectProfileResolver.effectiveApprovedFolders(
            active: activeProjectProfile,
            globalFolders: localApprovedFolders)
        if !folders.isEmpty {
            let count = folders.count
            names.append(count == 1 ? "1 folder" : "\(count) folders")
        }
        if localUseCalendar { names.append("Calendar") }
        if localUseReminders { names.append("Reminders") }
        if localUseContacts { names.append("Contacts") }
        return names
    }

    // MARK: - Saved Project Profiles (free & unlocked in beta)

    var projectProfiles: [ProjectProfile] {
        get {
            access(keyPath: \.projectProfiles)
            return Self.projectProfiles(in: defaults)
        }
        set {
            withMutation(keyPath: \.projectProfiles) {
                if let data = try? JSONEncoder().encode(newValue) {
                    defaults.set(data, forKey: Key.projectProfiles.rawValue)
                }
            }
        }
    }

    nonisolated static func projectProfiles(in defaults: UserDefaults) -> [ProjectProfile] {
        guard let data = defaults.data(forKey: Key.projectProfiles.rawValue),
            let decoded = try? JSONDecoder().decode([ProjectProfile].self, from: data)
        else { return [] }
        return decoded
    }

    var activeProjectProfileID: UUID? {
        get {
            access(keyPath: \.activeProjectProfileID)
            return Self.activeProjectProfileID(in: defaults)
        }
        set {
            withMutation(keyPath: \.activeProjectProfileID) {
                if let newValue {
                    defaults.set(newValue.uuidString, forKey: Key.activeProjectProfileID.rawValue)
                } else {
                    defaults.removeObject(forKey: Key.activeProjectProfileID.rawValue)
                }
            }
        }
    }

    nonisolated static func activeProjectProfileID(in defaults: UserDefaults) -> UUID? {
        defaults.string(forKey: Key.activeProjectProfileID.rawValue).flatMap(UUID.init(uuidString:))
    }

    var activeProjectProfile: ProjectProfile? {
        guard let id = activeProjectProfileID else { return nil }
        return projectProfiles.first { $0.id == id }
    }

    nonisolated static func activeProjectProfile(in defaults: UserDefaults) -> ProjectProfile? {
        guard let id = activeProjectProfileID(in: defaults) else { return nil }
        return projectProfiles(in: defaults).first { $0.id == id }
    }

    func saveProjectProfile(_ profile: ProjectProfile) {
        var next = projectProfiles
        var updated = profile
        updated.updatedAt = .now
        if let idx = next.firstIndex(where: { $0.id == updated.id }) {
            next[idx] = updated
        } else {
            next.append(updated)
        }
        projectProfiles = next
    }

    func deleteProjectProfile(_ id: UUID) {
        if activeProjectProfileID == id {
            activeProjectProfileID = nil
        }
        projectProfiles = projectProfiles.filter { $0.id != id }
    }

    func activateProjectProfile(_ id: UUID?) {
        activeProjectProfileID = id
        guard let profile = id.flatMap({ target in projectProfiles.first { $0.id == target } }) else { return }
        switch profile.route {
        case .local:
            doorPayment = .local
        case .near where securityProfile.allowsNear:
            doorPayment = .near
        case .venice where securityProfile.allowsTokenInference:
            doorPayment = .venice
        case .surplus where securityProfile.allowsTokenInference:
            doorPayment = .surplus
        case .boundless where securityProfile.allowsTokenInference:
            doorPayment = .tempo
        case .zkapi where securityProfile.allowsZkAPI:
            doorPayment = .zkapi
        case .keepCurrent, .near, .venice, .surplus, .boundless, .zkapi:
            break
        }
    }

    /// When V's deposit may be sent to the service's operator, as the payer
    /// last read it, so Chat can warn while Cloak is paused; nil without a
    /// deposit. Set only by `Payer`, and kept through Restore Defaults.
    var depositExpires: Date? {
        get {
            access(keyPath: \.depositExpires)
            return defaults.object(forKey: Key.depositExpires.rawValue) as? Date
        }
        set {
            withMutation(keyPath: \.depositExpires) { defaults.set(newValue, forKey: Key.depositExpires.rawValue) }
        }
    }

    /// Why a port can't be the door's.
    enum PortRefusal: Error, Equatable {
        /// Not a whole number in `doorPorts`.
        case outOfRange
        /// Something on this Mac listens on it now.
        case taken

        var words: String {
            switch self {
            case .outOfRange: "Use a number from 1024 to 65535."
            case .taken: "Another app is using this port."
            }
        }
    }

    /// Makes `text` the door's port when it is a number in `doorPorts` and
    /// nothing listens on 127.0.0.1 and it now. A refused one changes
    /// nothing. The port already chosen, and `open`, the one the door
    /// listens on now, are taken without a check, since the door holds them.
    func choose(port text: String, open: UInt16?) throws(PortRefusal) {
        guard let number = Int(text.trimmingCharacters(in: .whitespaces)), Self.doorPorts.contains(number) else {
            throw .outOfRange
        }
        let port = UInt16(number)
        guard port == doorPort || port == open || Self.isFree(port) else { throw .taken }
        withMutation(keyPath: \.doorPort) { defaults.set(number, forKey: Key.doorPort.rawValue) }
    }

    /// Whether a socket can take 127.0.0.1 and `port` now, as the door's
    /// listener does: without taking it over from another, and refused when
    /// another listens on it or on every address.
    nonisolated static func isFree(_ port: UInt16) -> Bool {
        let probe = socket(AF_INET, SOCK_STREAM, 0)
        guard probe >= 0 else { return false }
        defer { close(probe) }
        var address = sockaddr_in(
            sin_len: UInt8(MemoryLayout<sockaddr_in>.size), sin_family: sa_family_t(AF_INET), sin_port: port.bigEndian,
            sin_addr: in_addr(s_addr: INADDR_LOOPBACK.bigEndian), sin_zero: (0, 0, 0, 0, 0, 0, 0, 0))
        return withUnsafePointer(to: &address) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { bind(probe, $0, socklen_t(MemoryLayout<sockaddr_in>.size)) == 0 }
        }
    }

    /// Version of the Beta Wallet Terms of Service & Privacy Policy signed
    /// locally on this Mac (0 when never accepted).
    var walletTermsVersion: Int {
        get {
            access(keyPath: \.walletTermsVersion)
            return defaults.integer(forKey: Key.walletTermsVersion.rawValue)
        }
        set {
            withMutation(keyPath: \.walletTermsVersion) {
                defaults.set(newValue, forKey: Key.walletTermsVersion.rawValue)
            }
        }
    }

    /// Timestamp when the current Beta Wallet Terms & Privacy Policy were signed locally.
    var walletTermsAcceptedAt: Date? {
        get {
            access(keyPath: \.walletTermsAcceptedAt)
            return defaults.object(forKey: Key.walletTermsAcceptedAt.rawValue) as? Date
        }
        set {
            withMutation(keyPath: \.walletTermsAcceptedAt) {
                if let newValue {
                    defaults.set(newValue, forKey: Key.walletTermsAcceptedAt.rawValue)
                } else {
                    defaults.removeObject(forKey: Key.walletTermsAcceptedAt.rawValue)
                }
            }
        }
    }

    /// Whether the user has signed the current Beta Wallet Terms & Privacy Policy.
    var walletTermsAccepted: Bool {
        walletTermsVersion >= Self.currentWalletTermsVersion
    }

    /// Records local acceptance of the current Beta Wallet Terms & Privacy Policy.
    func acceptWalletTerms() {
        walletTermsVersion = Self.currentWalletTermsVersion
        walletTermsAcceptedAt = .now
    }

    // MARK: - Connected Apps (Claude Code & OpenAI-compatible clients)

    /// Which payment rail Connected Apps on this Mac bill through: Anon
    /// Inference (default) or Private Cloud (Boundless / Tempo USDC.e).
    var doorPayment: DoorPayment {
        get {
            access(keyPath: \.doorPayment)
            return Self.doorPayment(in: defaults)
        }
        set {
            withMutation(keyPath: \.doorPayment) {
                defaults.set(newValue.rawValue, forKey: Key.doorPayment.rawValue)
            }
        }
    }

    nonisolated static func doorPayment(in defaults: UserDefaults) -> DoorPayment {
        defaults.string(forKey: Key.doorPayment.rawValue).flatMap(DoorPayment.init) ?? .zkapi
    }

    /// Optional model ID override for Connected Apps (empty = pass through
    /// requested model, or auto-map unknown Claude aliases on `/v1/messages`).
    var doorModel: String {
        get {
            access(keyPath: \.doorModel)
            return Self.doorModel(in: defaults) ?? ""
        }
        set {
            withMutation(keyPath: \.doorModel) {
                let trimmed = newValue.trimmingCharacters(in: .whitespacesAndNewlines)
                if trimmed.isEmpty {
                    defaults.removeObject(forKey: Key.doorModel.rawValue)
                } else {
                    defaults.set(trimmed, forKey: Key.doorModel.rawValue)
                }
            }
        }
    }

    nonisolated static func doorModel(in defaults: UserDefaults) -> String? {
        let active = activeProjectProfile(in: defaults)
        return ProjectProfileResolver.effectiveDoorModel(
            active: active,
            globalModel: defaults.string(forKey: Key.doorModel.rawValue))
    }

    nonisolated static func vModel(in defaults: UserDefaults) -> String? {
        defaults.string(forKey: Key.vModel.rawValue)
    }

    /// Whether `CloakDoor` hard-blocks outbound Connected Apps requests containing
    /// detected credentials, private keys, or `.env` secrets. On by default.
    var doorBlockSecrets: Bool {
        get {
            access(keyPath: \.doorBlockSecrets)
            return Self.doorBlockSecrets(in: defaults)
        }
        set {
            withMutation(keyPath: \.doorBlockSecrets) {
                defaults.set(newValue, forKey: Key.doorBlockSecrets.rawValue)
            }
        }
    }

    nonisolated static func doorBlockSecrets(in defaults: UserDefaults) -> Bool {
        defaults.object(forKey: Key.doorBlockSecrets.rawValue) as? Bool ?? true
    }

    /// Whether `CloakDoor` shows the floating secret alert
    /// (`Block` / `Scrub & Send` / `Reroute Locally`) on detected secrets before
    /// failing closed. On by default.
    var doorTripwireHUD: Bool {
        get {
            access(keyPath: \.doorTripwireHUD)
            return Self.doorTripwireHUD(in: defaults)
        }
        set {
            withMutation(keyPath: \.doorTripwireHUD) {
                defaults.set(newValue, forKey: Key.doorTripwireHUD.rawValue)
            }
        }
    }

    nonisolated static func doorTripwireHUD(in defaults: UserDefaults) -> Bool {
        defaults.object(forKey: Key.doorTripwireHUD.rawValue) as? Bool ?? true
    }

    /// Strictly opt-in local Clipboard Secret Guard (off by default).
    /// When enabled, detects newly copied credentials locally and offers 1-click scrub or clear.
    var clipboardSecretGuard: Bool {
        get {
            access(keyPath: \.clipboardSecretGuard)
            return defaults.bool(forKey: Key.clipboardSecretGuard.rawValue)
        }
        set {
            withMutation(keyPath: \.clipboardSecretGuard) {
                defaults.set(newValue, forKey: Key.clipboardSecretGuard.rawValue)
            }
        }
    }

    /// Whether `CloakDoor` masks private terms, wallets, ENS names, home paths, and
    /// emails with reversible per-app aliases before sending and restores them on replies.
    var doorMaskEntities: Bool {
        get {
            access(keyPath: \.doorMaskEntities)
            return Self.doorMaskEntities(in: defaults)
        }
        set {
            withMutation(keyPath: \.doorMaskEntities) {
                defaults.set(newValue, forKey: Key.doorMaskEntities.rawValue)
            }
        }
    }

    nonisolated static func doorMaskEntities(in defaults: UserDefaults) -> Bool {
        defaults.object(forKey: Key.doorMaskEntities.rawValue) as? Bool ?? true
    }

    /// Whether `CloakDoor` also runs the optional on-device `NewmeanPII` neural NER model
    /// (~12 MB) to mask natural-language people, organizations, phones, addresses, and IDs
    /// into reversible aliases (`[PERSON_1]`, `[ORG_1]`, etc.) and rehydrate them in replies.
    /// Off by default; never downloads model weights silently.
    var doorNeuralPII: Bool {
        get {
            access(keyPath: \.doorNeuralPII)
            return Self.doorNeuralPII(in: defaults)
        }
        set {
            withMutation(keyPath: \.doorNeuralPII) {
                defaults.set(newValue, forKey: Key.doorNeuralPII.rawValue)
            }
        }
    }

    nonisolated static func doorNeuralPII(in defaults: UserDefaults) -> Bool {
        defaults.bool(forKey: Key.doorNeuralPII.rawValue)
    }

    /// Fail-closed policy when Smart masking is enabled but the on-device
    /// model is unloaded or fails inference on a cloud-bound request.
    /// Defaults to `.block` so an inspection failure is never silently treated as "clean".
    var doorNeuralPIIFailurePolicy: NeuralPIIFailurePolicy {
        get {
            access(keyPath: \.doorNeuralPIIFailurePolicy)
            return Self.doorNeuralPIIFailurePolicy(in: defaults)
        }
        set {
            withMutation(keyPath: \.doorNeuralPIIFailurePolicy) {
                defaults.set(newValue.rawValue, forKey: Key.doorNeuralPIIFailurePolicy.rawValue)
            }
        }
    }

    nonisolated static func doorNeuralPIIFailurePolicy(in defaults: UserDefaults) -> NeuralPIIFailurePolicy {
        defaults.string(forKey: Key.doorNeuralPIIFailurePolicy.rawValue)
            .flatMap(NeuralPIIFailurePolicy.init(rawValue:)) ?? .block
    }

    /// Comma- or newline-separated private terms (names, organizations, repo slugs)
    /// masked locally by `CloakDoor`'s reversible alias map.
    var doorPrivateTerms: String {
        get {
            access(keyPath: \.doorPrivateTerms)
            return defaults.string(forKey: Key.doorPrivateTerms.rawValue) ?? ""
        }
        set {
            withMutation(keyPath: \.doorPrivateTerms) {
                defaults.set(newValue, forKey: Key.doorPrivateTerms.rawValue)
            }
        }
    }

    /// Live snapshot of all underlying switches governed by the simplified **Cloak Firewall** dial.
    var firewallSnapshot: FirewallSettingsSnapshot {
        let rewriteMode: FirewallRewriteMode = switch promptRewriting {
        case .review: .review
        case .automatic: .automatic
        case .off: .off
        }
        return FirewallSettingsSnapshot(
            securityProfile: securityProfile,
            blockSecrets: doorBlockSecrets,
            tripwireHUD: doorTripwireHUD,
            maskEntities: doorMaskEntities,
            neuralPIIFailurePolicyIsBlock: doorNeuralPIIFailurePolicy == .block,
            spendGuardEnabled: spendGuardEnabled,
            rewriteMode: rewriteMode,
            tokenTor: tokenTor,
            nearTor: nearTor,
            nearRequireSignature: nearRequireSignature,
            cover: cover,
            clipboardSecretGuard: clipboardSecretGuard,
            boundlessAttribution: boundlessAttribution
        )
    }

    /// Plain-English active firewall level (`Standard`, `Strict`, `Paranoid`, or `Custom`).
    var firewallLevel: FirewallLevel {
        FirewallLevel.detect(from: firewallSnapshot)
    }

    /// Atomically applies a **Cloak Firewall** preset across all underlying privacy, transport,
    /// and spend controls without ever silently widening `SecurityProfile` or silently triggering
    /// unrequested model downloads.
    func applyFirewallPreset(_ preset: FirewallPreset) {
        let next = FirewallLevel.applying(preset, to: firewallSnapshot)
        if next.securityProfile != securityProfile {
            securityProfile = next.securityProfile
        }
        doorBlockSecrets = next.blockSecrets
        doorTripwireHUD = next.tripwireHUD
        doorMaskEntities = next.maskEntities
        doorNeuralPIIFailurePolicy = next.neuralPIIFailurePolicyIsBlock ? .block : .allowDegradedRegexOnly
        spendGuardEnabled = next.spendGuardEnabled
        switch next.rewriteMode {
        case .review: promptRewriting = .review
        case .automatic: promptRewriting = .automatic
        case .off: promptRewriting = .off
        }
        tokenTor = next.tokenTor
        nearTor = next.nearTor
        nearRequireSignature = next.nearRequireSignature
        cover = next.cover
        clipboardSecretGuard = next.clipboardSecretGuard
        boundlessAttribution = next.boundlessAttribution

        // Never enable fail-closed Smart masking without weights already on disk (avoids silent downloads
        // and avoids immediate HTTP 503 neural_pii_unavailable blocks on cloud sends).
        let neural = NeuralPIIManager.shared
        switch preset {
        case .standard:
            if doorNeuralPII {
                doorNeuralPII = false
                neural.unloadModel()
            }
        case .strict, .paranoid:
            if neural.isInstalledOnDisk {
                doorNeuralPII = true
                neural.refreshInstallState(loadIfPresent: true)
            }
        }
    }

    var doorPrivacyPolicy: PrivacyShieldPolicy {
        Self.doorPrivacyPolicy(in: defaults)
    }

    nonisolated static func doorPrivacyPolicy(in defaults: UserDefaults) -> PrivacyShieldPolicy {
        doorPrivacyPolicy(forProjectID: nil, in: defaults).policy
    }

    nonisolated static func doorPrivacyPolicy(
        forProjectID projectID: UUID?,
        in defaults: UserDefaults
    ) -> (policy: PrivacyShieldPolicy, projectName: String?) {
        let blockSecrets = doorBlockSecrets(in: defaults)
        let maskEntities = doorMaskEntities(in: defaults)
        let neuralPII = doorNeuralPII(in: defaults)
        let neuralPIIFailurePolicy = doorNeuralPIIFailurePolicy(in: defaults)
        let selectedProject: ProjectProfile? = if let projectID {
            projectProfiles(in: defaults).first { $0.id == projectID }
        } else {
            activeProjectProfile(in: defaults)
        }
        let rawTerms = ProjectProfileResolver.mergedPrivateTermsRaw(
            active: selectedProject,
            globalTermsRaw: defaults.string(forKey: Key.doorPrivateTerms.rawValue) ?? "")
        let policy = PrivacyShieldPolicy(
            blockSecrets: blockSecrets,
            maskEntities: maskEntities,
            neuralPII: neuralPII,
            neuralPIIFailurePolicy: neuralPIIFailurePolicy,
            privateTerms: PrivacyShieldPolicy.parsePrivateTerms(rawTerms))
        return (policy, selectedProject?.name)
    }

    // MARK: - Local Voice (100% on-device)

    /// Whether Cloak automatically reads new assistant replies aloud on this Mac
    /// using macOS's offline speech synthesizer. Off by default.
    var localVoiceAutoSpeak: Bool {
        get {
            access(keyPath: \.localVoiceAutoSpeak)
            return defaults.bool(forKey: Key.localVoiceAutoSpeak.rawValue)
        }
        set {
            withMutation(keyPath: \.localVoiceAutoSpeak) {
                defaults.set(newValue, forKey: Key.localVoiceAutoSpeak.rawValue)
            }
        }
    }

    var localUseDownloadedVoice: Bool {
        get {
            access(keyPath: \.localUseDownloadedVoice)
            return defaults.bool(forKey: Key.localUseDownloadedVoice.rawValue)
        }
        set {
            withMutation(keyPath: \.localUseDownloadedVoice) {
                defaults.set(newValue, forKey: Key.localUseDownloadedVoice.rawValue)
            }
        }
    }

    // MARK: - Local Spend Guardrails (Deterministic, Outside the LLM)

    var spendGuardEnabled: Bool {
        get {
            access(keyPath: \.spendGuardEnabled)
            return defaults.bool(forKey: Key.spendGuardEnabled.rawValue)
        }
        set {
            withMutation(keyPath: \.spendGuardEnabled) {
                defaults.set(newValue, forKey: Key.spendGuardEnabled.rawValue)
            }
        }
    }

    var spendDailyLimitUSD: String {
        get {
            access(keyPath: \.spendDailyLimitUSD)
            return defaults.string(forKey: Key.spendDailyLimitUSD.rawValue) ?? "5.00"
        }
        set {
            withMutation(keyPath: \.spendDailyLimitUSD) {
                defaults.set(newValue, forKey: Key.spendDailyLimitUSD.rawValue)
            }
        }
    }

    var spendMonthlyLimitUSD: String {
        get {
            access(keyPath: \.spendMonthlyLimitUSD)
            return defaults.string(forKey: Key.spendMonthlyLimitUSD.rawValue) ?? "50.00"
        }
        set {
            withMutation(keyPath: \.spendMonthlyLimitUSD) {
                defaults.set(newValue, forKey: Key.spendMonthlyLimitUSD.rawValue)
            }
        }
    }

    /// Opt-in automatic failover across healthy Private Cloud rails when a primary
    /// cloud provider is rate-limited, unreachable, or depleted before dispatch.
    /// Strictly bounded by `securityProfile` (never leaves Local only or Anon only).
    var smartAutoFailover: Bool {
        get {
            access(keyPath: \.smartAutoFailover)
            return Self.smartAutoFailover(in: defaults)
        }
        set {
            withMutation(keyPath: \.smartAutoFailover) {
                defaults.set(newValue, forKey: Key.smartAutoFailover.rawValue)
            }
        }
    }

    nonisolated static func smartAutoFailover(in defaults: UserDefaults) -> Bool {
        guard securityProfile(in: defaults) == .privateCloud else { return false }
        return defaults.bool(forKey: Key.smartAutoFailover.rawValue)
    }

    var spendPerCallLimitUSD: String {
        get {
            access(keyPath: \.spendPerCallLimitUSD)
            return defaults.string(forKey: Key.spendPerCallLimitUSD.rawValue) ?? "0.50"
        }
        set {
            withMutation(keyPath: \.spendPerCallLimitUSD) {
                defaults.set(newValue, forKey: Key.spendPerCallLimitUSD.rawValue)
            }
        }
    }

    var spendAllowedNetworks: Set<PaymentNetwork.ID> {
        get {
            access(keyPath: \.spendAllowedNetworks)
            return Self.spendAllowedNetworks(in: defaults)
        }
        set {
            withMutation(keyPath: \.spendAllowedNetworks) {
                defaults.set(newValue.map(\.rawValue).sorted(), forKey: Key.spendAllowedNetworks.rawValue)
            }
        }
    }

    nonisolated static func spendAllowedNetworks(in defaults: UserDefaults) -> Set<PaymentNetwork.ID> {
        guard let raw = defaults.stringArray(forKey: Key.spendAllowedNetworks.rawValue) else {
            return Set(PaymentNetwork.ID.allCases)
        }
        return Set(raw.compactMap(PaymentNetwork.ID.init(rawValue:)))
    }

    nonisolated static func spendPolicy(in defaults: UserDefaults) -> SpendPolicy {
        let enabled = defaults.bool(forKey: Key.spendGuardEnabled.rawValue)
        let daily: UInt64 =
            if let raw = defaults.string(forKey: Key.spendDailyLimitUSD.rawValue) {
                ArcUSDC.parseUSD(raw)?.microUnits ?? 0
            } else {
                SpendPolicy.defaultDailyLimitMicroUSD
            }
        let monthly: UInt64? =
            if let raw = defaults.string(forKey: Key.spendMonthlyLimitUSD.rawValue) {
                raw.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                    ? nil
                    : (ArcUSDC.parseUSD(raw)?.microUnits ?? 0)
            } else {
                SpendPolicy.defaultMonthlyLimitMicroUSD
            }
        let perCall: UInt64 =
            if let raw = defaults.string(forKey: Key.spendPerCallLimitUSD.rawValue) {
                ArcUSDC.parseUSD(raw)?.microUnits ?? 0
            } else {
                SpendPolicy.defaultPerCallLimitMicroUSD
            }
        return SpendPolicy(
            enabled: enabled,
            dailyLimitMicroUSD: daily,
            monthlyLimitMicroUSD: monthly,
            perCallLimitMicroUSD: perCall,
            allowedNetworks: spendAllowedNetworks(in: defaults)
        )
    }

    /// Puts every setting the Settings window shows back to its default,
    /// each change told to whatever watches that setting. V's model, chosen
    /// in V's wallet, stays, and so does the deposit's expiry, which is not
    /// a setting.
    func restore() {
        for key in Key.allCases {
            let remove = { self.defaults.removeObject(forKey: key.rawValue) }
            switch key {
            case .freeMemory: withMutation(keyPath: \.freeMemory, remove)
            case .shortcut: withMutation(keyPath: \.shortcut, remove)
            case .doorPort: withMutation(keyPath: \.doorPort, remove)
            case .neverReword: withMutation(keyPath: \.neverReword, remove)
            case .cover: withMutation(keyPath: \.cover, remove)
            case .review: withMutation(keyPath: \.review, remove)
            case .savedChats: withMutation(keyPath: \.savedChats, remove)
            case .nearTor: withMutation(keyPath: \.nearTor, remove)
            case .nearModel: withMutation(keyPath: \.nearModel, remove)
            case .nearRequireSignature: withMutation(keyPath: \.nearRequireSignature, remove)
            case .tokenTor: withMutation(keyPath: \.tokenTor, remove)
            case .boundlessAttribution: withMutation(keyPath: \.boundlessAttribution, remove)
            case .nearShareTraces: withMutation(keyPath: \.nearShareTraces, remove)
            case .proofFreshness: withMutation(keyPath: \.proofFreshness, remove)
            case .answerModel: withMutation(keyPath: \.answerModel, remove)
            case .unfilteredLocal: withMutation(keyPath: \.unfilteredLocal, remove)
            case .autoWithdrawBeforeExpiry: withMutation(keyPath: \.autoWithdrawBeforeExpiry, remove)
            case .veniceAllTiers: withMutation(keyPath: \.veniceAllTiers, remove)
            case .veniceStakingWatchAddress: withMutation(keyPath: \.veniceStakingWatchAddress, remove)
            case .surplusPrivacyLevel: withMutation(keyPath: \.surplusPrivacyLevel, remove)
            case .surplusRequireZDR: withMutation(keyPath: \.surplusRequireZDR, remove)
            case .surplusTrustedOnly: withMutation(keyPath: \.surplusTrustedOnly, remove)
            case .surplusRouteObjective: withMutation(keyPath: \.surplusRouteObjective, remove)
            case .surplusMaxTurnMicroUSD: withMutation(keyPath: \.surplusMaxTurnMicroUSD, remove)
            case .surplusPreferExactUsage: withMutation(keyPath: \.surplusPreferExactUsage, remove)
            case .localShareMacInfo: withMutation(keyPath: \.localShareMacInfo, remove)
            case .localUseMemory: withMutation(keyPath: \.localUseMemory, remove)
            case .localSyncHermesMemory: withMutation(keyPath: \.localSyncHermesMemory, remove)
            case .localUseAIProfile: withMutation(keyPath: \.localUseAIProfile, remove)
            case .localSharedProfileCategories: withMutation(keyPath: \.localSharedProfileCategories, remove)
            case .localUseAppleFoundationModels: withMutation(keyPath: \.localUseAppleFoundationModels, remove)
            case .contextAPIPromptOnAccess: withMutation(keyPath: \.contextAPIPromptOnAccess, remove)
            case .localApprovedFolders: withMutation(keyPath: \.localApprovedFolders, remove)
            case .localUseCalendar: withMutation(keyPath: \.localUseCalendar, remove)
            case .localUseReminders: withMutation(keyPath: \.localUseReminders, remove)
            case .localUseContacts: withMutation(keyPath: \.localUseContacts, remove)
            case .doorPayment: withMutation(keyPath: \.doorPayment, remove)
            case .doorModel: withMutation(keyPath: \.doorModel, remove)
            case .doorBlockSecrets: withMutation(keyPath: \.doorBlockSecrets, remove)
            case .doorTripwireHUD: withMutation(keyPath: \.doorTripwireHUD, remove)
            case .clipboardSecretGuard: withMutation(keyPath: \.clipboardSecretGuard, remove)
            case .doorMaskEntities: withMutation(keyPath: \.doorMaskEntities, remove)
            case .doorNeuralPII: withMutation(keyPath: \.doorNeuralPII, remove)
            case .doorNeuralPIIFailurePolicy: withMutation(keyPath: \.doorNeuralPIIFailurePolicy, remove)
            case .doorPrivateTerms: withMutation(keyPath: \.doorPrivateTerms, remove)
            case .localVoiceAutoSpeak: withMutation(keyPath: \.localVoiceAutoSpeak, remove)
            case .localUseDownloadedVoice: withMutation(keyPath: \.localUseDownloadedVoice, remove)
            case .spendGuardEnabled: withMutation(keyPath: \.spendGuardEnabled, remove)
            case .spendDailyLimitUSD: withMutation(keyPath: \.spendDailyLimitUSD, remove)
            case .spendMonthlyLimitUSD: withMutation(keyPath: \.spendMonthlyLimitUSD, remove)
            case .spendPerCallLimitUSD: withMutation(keyPath: \.spendPerCallLimitUSD, remove)
            case .spendAllowedNetworks: withMutation(keyPath: \.spendAllowedNetworks, remove)
            case .localReasoningEffort: withMutation(keyPath: \.localReasoningEffort, remove)
            case .externalLocalServerURL, .externalLocalModelID, .externalLocalServerName:
                withMutation(keyPath: \.externalLocalSelection, remove)
            case .smartPrivatePreset: withMutation(keyPath: \.smartPrivatePreset, remove)
            case .smartAutoFailover: withMutation(keyPath: \.smartAutoFailover, remove)
            case .servingPauseOnBattery: withMutation(keyPath: \.servingPauseOnBattery, remove)
            case .servingPauseOnHighThermal: withMutation(keyPath: \.servingPauseOnHighThermal, remove)
            case .servingQuietHoursEnabled: withMutation(keyPath: \.servingQuietHoursEnabled, remove)
            case .servingQuietStartHour: withMutation(keyPath: \.servingQuietStartHour, remove)
            case .servingQuietEndHour: withMutation(keyPath: \.servingQuietEndHour, remove)
            case .servingInUseComputePercent: withMutation(keyPath: \.servingInUseComputePercent, remove)
            case .servingInUseMaxRAMGB: withMutation(keyPath: \.servingInUseMaxRAMGB, remove)
            case .servingIdleComputePercent: withMutation(keyPath: \.servingIdleComputePercent, remove)
            case .servingIdleMaxRAMGB: withMutation(keyPath: \.servingIdleMaxRAMGB, remove)
            case .servingIdleAfterMinutes: withMutation(keyPath: \.servingIdleAfterMinutes, remove)
            case .darkbloomLocalHandoff: withMutation(keyPath: \.darkbloomLocalHandoff, remove)
            case .activeProjectProfileID: withMutation(keyPath: \.activeProjectProfileID, remove)
            case .securityProfile: withMutation(keyPath: \.securityProfile, remove)
            case .doorPaused: withMutation(keyPath: \.doorPaused, remove)
            case .notifyWhenReady: withMutation(keyPath: \.notifyWhenReady, remove)
            case .projectProfiles, .vModel, .depositExpires, .payProvider, .veniceModel, .venicePays,
                .surplusModel, .surplusPays,
                .walletTermsVersion, .walletTermsAcceptedAt, .lastChatMode, .betterModelOfferClosed,
                .quickBarOffered, .completedCodingAgentQuickstart, .pinnedChats, .lastChat, .releaseNotesSeen: break
            }
        }
    }
}

/// Payment / inference rail for Connected Apps (Claude Code, Codex, Grok Build, OpenCode, Goose, Hermes, Cline, Aider, etc.).
enum DoorPayment: String, CaseIterable, Identifiable, Sendable {
    case local
    case near
    case venice
    case surplus
    case tempo
    case zkapi

    var id: Self { self }

    var payment: Payment {
        switch self {
        case .local, .near, .zkapi: .zkapi
        case .venice, .surplus, .tempo: .tempo
        }
    }

    var macRoute: Door.MacRoute {
        switch self {
        case .local: .local
        case .near: .near
        case .venice: .venice
        case .surplus: .surplus
        case .tempo: .tempo
        case .zkapi: .zkapi
        }
    }

    var title: String {
        switch self {
        case .local: "Local · Free"
        case .near: "NEAR AI"
        case .venice: "Venice · Base USDC / Key"
        case .surplus: "Surplus · Base USDC x402 / Key"
        case .tempo: "Boundless · Tempo USDC.e"
        case .zkapi: "Anon Inference · Unlinkable ETH"
        }
    }

    var shortTitle: String {
        switch self {
        case .local: "Local"
        case .near: "NEAR AI"
        case .venice: "Venice"
        case .surplus: "Surplus"
        case .tempo: "Boundless"
        case .zkapi: "Anon Inference"
        }
    }

    func isAllowed(in profile: SecurityProfile) -> Bool {
        switch self {
        case .local: true
        case .zkapi: profile.allowsZkAPI
        case .near: profile.allowsNear
        case .venice, .surplus, .tempo: profile.allowsTokenInference
        }
    }
}

/// Providers available under Private Cloud (Decision N5.1b).
enum PayProvider: String, CaseIterable, Identifiable {
    case venice
    case surplus
    case boundless

    var id: Self { self }

    var title: String {
        switch self {
        case .venice: "Venice (Base USDC)"
        case .surplus: "Surplus (Base USDC / Key)"
        case .boundless: "Boundless (Tempo USDC.e)"
        }
    }

    var shortTitle: String {
        switch self {
        case .venice: "Venice"
        case .surplus: "Surplus"
        case .boundless: "Boundless"
        }
    }
}

/// The selected Surplus model saved in defaults.
struct SurplusChoice: Codable, Equatable, Sendable {
    let id: String
    let name: String
}

/// The selected Venice model saved in defaults.
struct VeniceChoice: Codable, Equatable, Sendable {
    let id: String
    let name: String
    let tier: VeniceTier
}

/// How Chat rewrites prompts before sending them to remote AI services.
enum PromptRewriting: String, CaseIterable, Identifiable {
    case review
    case automatic
    case off

    var id: Self { self }

    var title: String {
        switch self {
        case .review: "Review before sending"
        case .automatic: "Automatic"
        case .off: "Off (reduces privacy)"
        }
    }
}

/// How long the model may go with nothing to reword before it leaves memory.
enum FreeMemory: String, CaseIterable, Identifiable {
    case twoMinutes, fiveMinutes, fifteenMinutes, oneHour, never

    var id: Self { self }

    var title: String {
        switch self {
        case .twoMinutes: "After 2 minutes"
        case .fiveMinutes: "After 5 minutes"
        case .fifteenMinutes: "After 15 minutes"
        case .oneHour: "After 1 hour"
        case .never: "Never"
        }
    }

    /// Nil: the model stays in memory while Cloak runs.
    var after: Duration? {
        switch self {
        case .twoMinutes: .seconds(2 * 60)
        case .fiveMinutes: .seconds(5 * 60)
        case .fifteenMinutes: .seconds(15 * 60)
        case .oneHour: .seconds(60 * 60)
        case .never: nil
        }
    }
}

/// A key pressed with at least one of Command, Option and Control: the key's
/// code and Carbon's modifier bits, which the system registers, and the key
/// as shown. Shift alone is not enough, since it would take a capital letter
/// from every app.
struct Shortcut: Codable, Equatable {
    let keyCode: UInt32
    let modifiers: UInt32
    let key: String

    /// The shortcut `flags` and the key make; nil without Command, Option or
    /// Control.
    init?(keyCode: UInt16, flags: NSEvent.ModifierFlags, key: String) {
        let flags = flags.intersection([.command, .option, .control, .shift])
        guard !flags.intersection([.command, .option, .control]).isEmpty else { return nil }
        self.keyCode = UInt32(keyCode)
        modifiers = [(NSEvent.ModifierFlags.command, cmdKey), (.option, optionKey), (.control, controlKey), (.shift, shiftKey)]
            .reduce(0) { flags.contains($1.0) ? $0 | UInt32($1.1) : $0 }
        self.key = Self.names[Int(keyCode)] ?? key.uppercased()
    }

    /// The shortcut `event` presses.
    init?(_ event: NSEvent) {
        self.init(keyCode: event.keyCode, flags: event.modifierFlags, key: event.characters(byApplyingModifiers: []) ?? "")
    }

    /// As the Mac's menus show one: Control, Option, Shift, Command, then the
    /// key.
    var title: String {
        [(controlKey, "⌃"), (optionKey, "⌥"), (shiftKey, "⇧"), (cmdKey, "⌘")]
            .filter { modifiers & UInt32($0.0) != 0 }.map(\.1).joined() + key
    }

    // Both hold Command or Option, which is all the initializer asks.
    static let optionSpace = Shortcut(keyCode: UInt16(kVK_Space), flags: [.option], key: " ")!
    static let commandShiftK = Shortcut(keyCode: UInt16(kVK_ANSI_K), flags: [.command, .shift], key: "K")!

    /// Keys whose character is blank or a control code.
    private static let names: [Int: String] = [
        kVK_Space: "Space", kVK_Return: "↩", kVK_Tab: "⇥", kVK_Delete: "⌫", kVK_ForwardDelete: "⌦", kVK_Escape: "⎋",
        kVK_LeftArrow: "←", kVK_RightArrow: "→", kVK_UpArrow: "↑", kVK_DownArrow: "↓",
        kVK_Home: "↖", kVK_End: "↘", kVK_PageUp: "⇞", kVK_PageDown: "⇟",
        kVK_F1: "F1", kVK_F2: "F2", kVK_F3: "F3", kVK_F4: "F4", kVK_F5: "F5", kVK_F6: "F6",
        kVK_F7: "F7", kVK_F8: "F8", kVK_F9: "F9", kVK_F10: "F10", kVK_F11: "F11", kVK_F12: "F12",
    ]
}

/// Whether the app opens at login: the system's login item.
@MainActor
enum LoginItem {
    /// The login item as macOS has it, or as the last change left it.
    enum Stage: Equatable {
        case on
        case off
        /// Added, and waiting for its owner's approval in Login Items, as
        /// one they turned off there before does.
        case needsApproval
        /// macOS didn't add it (`adding`) or take it out, so it is as it was.
        case refused(adding: Bool)

        /// What the switch shows.
        var isOn: Bool { self == .on || self == .refused(adding: false) }

        /// What happened, for beside the switch, whose way on is Login
        /// Items (`openSettings`); nil while it is as asked.
        var words: String? {
            switch self {
            case .on, .off: nil
            case .needsApproval: "Needs your approval in Login Items."
            case .refused(adding: true): "macOS didn't add Cloak to Login Items."
            case .refused(adding: false): "macOS didn't take Cloak out of Login Items."
            }
        }
    }

    /// As macOS had it when last asked. Asking takes macOS about a tenth of
    /// a second, too long for the main thread each time a view is made, so
    /// Cloak asks off the main thread (`fresh`), and a view shows the cached
    /// value immediately without ever blocking on `SMAppService.mainApp.status`.
    static var stage: Stage { known ?? .off }

    private static var known: Stage?

    /// Asks macOS now, off the main thread, and keeps the answer as `stage`.
    static func fresh() async -> Stage {
        let stage = await Self.ask()
        known = stage
        return stage
    }

    /// Asks macOS now, on this thread, and keeps the answer as `stage`: for
    /// a change just made, whose result the switch shows at once.
    private static func read() -> Stage {
        let stage = asked
        known = stage
        return stage
    }

    @concurrent
    private static func ask() async -> Stage { asked }

    private nonisolated static var asked: Stage {
        switch SMAppService.mainApp.status {
        case .enabled: .on
        case .requiresApproval: .needsApproval
        default: .off
        }
    }

    /// Adds the app to the login items, or takes it out, and returns the
    /// stage after.
    static func set(_ on: Bool) -> Stage {
        let app = SMAppService.mainApp
        do {
            try on ? app.register() : app.unregister()
        } catch {
            Logger(subsystem: "sh.regents.cloak.app", category: "app").error("cannot change the login item: \(String(describing: error), privacy: .public)")
        }
        return switch (read(), on) {
        case (.off, true): .refused(adding: true)
        case (.on, false): .refused(adding: false)
        case (let now, _): now
        }
    }

    /// System Settings' Login Items, where its owner approves the app, or
    /// adds or removes it themselves.
    static func openSettings() {
        SMAppService.openSystemSettingsLoginItems()
    }
}
