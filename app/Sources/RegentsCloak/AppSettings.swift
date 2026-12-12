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
/// Cloak's settings in `UserDefaults`: every key, default, `@Observable`
/// notification, and `SecurityProfile` lock lives here.
@MainActor
@Observable
final class AppSettings {
    static let standard = AppSettings(.standard)
    enum Key: String, CaseIterable {
        case freeMemory, shortcut, doorPort, neverReword, cover, review, savedChats
        case nearTor, nearModel, nearRequireSignature, tokenTor, orbioTor, boundlessAttribution
        case nearShareTraces, proofFreshness, answerModel, unfilteredLocal, vModel
        case depositExpires, autoWithdrawBeforeExpiry, payProvider, veniceModel
        case veniceAllTiers, venicePays, veniceStakingWatchAddress, surplusModel
        case surplusPays, surplusPrivacyLevel, surplusRequireZDR, surplusTrustedOnly
        case surplusRouteObjective, surplusMaxTurnMicroUSD, surplusPreferExactUsage
        case localShareMacInfo, localUseMemory, localSyncHermesMemory, localUseAIProfile
        case localSharedProfileCategories, localUseAppleFoundationModels
        case contextAPIPromptOnAccess, localApprovedFolders, localUseCalendar
        case localUseReminders, localUseContacts, walletTermsVersion
        case walletTermsAcceptedAt, anonFundsTermsVersion, anonFundsTermsAcceptedAt
        case doorPayment, doorModel, doorBlockSecrets
        case doorTripwireHUD, clipboardSecretGuard, doorMaskEntities, doorNeuralPII
        case doorNeuralPIIFailurePolicy, doorPrivateTerms, localVoiceAutoSpeak
        case localUseDownloadedVoice, spendGuardEnabled, spendDailyLimitUSD
        case spendMonthlyLimitUSD, spendPerCallLimitUSD, spendAllowedNetworks
        case localReasoningEffort, externalLocalServerURL, externalLocalModelID
        case externalLocalServerName, smartPrivatePreset, smartAutoFailover
        case servingPauseOnBattery, servingPauseOnHighThermal, servingQuietHoursEnabled
        case servingQuietStartHour, servingQuietEndHour, servingInUseComputePercent
        case servingInUseMaxRAMGB, servingIdleComputePercent, servingIdleMaxRAMGB
        case servingIdleAfterMinutes, darkbloomLocalHandoff, projectProfiles
        case activeProjectProfileID, securityProfile, doorPaused, lastChatMode
        case betterModelOfferClosed, trioOnboardingClosed, notifyWhenReady, quickBarOffered
        case completedCodingAgentQuickstart, pinnedChats, lastChat, releaseNotesSeen
        case pinnedLocalModels, persistEncryptedKVCache, yukonRunnerConfig, offlineSessionEnforced, compatChatModels
        case updateChannel, deviceLabel, remoteControlEnabled, appIconStyle, appIconVisibility
        case colorSchemePreference, interfaceStyle, tintWithTheme, lightTheme, darkTheme
        case paneDensity, sidebarBehavior, hiddenSpheres
        case notifySecurityAlerts, notifyModelDownloads, notifyChatReplies, notifyWorkUpdates, notifySound
        case remoteHosts, remoteSSHAgent
        case primeTeamID, primeShowGatewayModels, openrouterRequireZDR, openrouterAllowedHosts, openrouterAttribution
        case engyRequireZDR, engyAllowedRegions, engyRequestTOPLOC, chutesE2EEEnabled
    }
    nonisolated static let currentWalletTermsVersion = 1
    nonisolated static let currentAnonFundsTermsVersion = 1
    nonisolated static let defaultFreeMemory = FreeMemory.twoMinutes
    nonisolated static let defaultProofFreshness = ProofFreshness.tenMinutes
    nonisolated static let defaultTokenTor = true
    nonisolated static let defaultDoorPort: UInt16 = Places.isDev ? 8743 : 8742
    nonisolated static let doorPorts: ClosedRange<Int> = 1024...65535
    private static let veniceUncertainTopUpKey = "veniceUncertainTopUp"
    private static let surplusUncertainPaymentKey = "surplusUncertainPayment"
    @ObservationIgnored private let defaults: UserDefaults
    init(_ defaults: UserDefaults) { self.defaults = defaults }
    // MARK: - Typed UserDefaults Helpers
    private func read<T>(_ kp: KeyPath<AppSettings, T>, _ load: (UserDefaults) -> T) -> T { access(keyPath: kp); return load(defaults) }
    private func bool(_ kp: KeyPath<AppSettings, Bool>, _ key: Key, default fallback: Bool = false) -> Bool { access(keyPath: kp); return defaults.object(forKey: key.rawValue) as? Bool ?? fallback }
    private func int(_ kp: KeyPath<AppSettings, Int>, _ key: Key, default fallback: Int = 0) -> Int { access(keyPath: kp); return defaults.object(forKey: key.rawValue) as? Int ?? fallback }
    private func string(_ kp: KeyPath<AppSettings, String>, _ key: Key, default fallback: String = "") -> String { access(keyPath: kp); return defaults.string(forKey: key.rawValue) ?? fallback }
    private func optString(_ kp: KeyPath<AppSettings, String?>, _ key: Key) -> String? { access(keyPath: kp); return defaults.string(forKey: key.rawValue) }
    private func raw<T: RawRepresentable>(_ kp: KeyPath<AppSettings, T>, _ key: Key, default fallback: T) -> T where T.RawValue == String {
        access(keyPath: kp)
        return defaults.string(forKey: key.rawValue).flatMap { T(rawValue: $0) } ?? fallback
    }
    private func write<T>(_ kp: KeyPath<AppSettings, T>, _ key: Key, _ value: Any?) {
        withMutation(keyPath: kp) {
            if let value { defaults.set(value, forKey: key.rawValue) } else { defaults.removeObject(forKey: key.rawValue) }
        }
    }
    private func codable<T: Decodable>(_ kp: KeyPath<AppSettings, T?>, key: String) -> T? {
        access(keyPath: kp); return defaults.data(forKey: key).flatMap { try? JSONDecoder().decode(T.self, from: $0) }
    }
    private func writeCodable<T: Encodable>(_ kp: KeyPath<AppSettings, T?>, key: String, _ value: T?) {
        withMutation(keyPath: kp) {
            if let value, let data = try? JSONEncoder().encode(value) { defaults.set(data, forKey: key) } else { defaults.removeObject(forKey: key) }
        }
    }
    private func reset<T>(_ key: Key, _ kp: KeyPath<AppSettings, T>) {
        withMutation(keyPath: kp) { defaults.removeObject(forKey: key.rawValue) }
    }
    // MARK: - Core & Security Profile
    var freeMemory: FreeMemory { get { read(\.freeMemory, Self.freeMemory(in:)) } set { write(\.freeMemory, .freeMemory, newValue.rawValue) } }
    nonisolated static func freeMemory(in defaults: UserDefaults) -> FreeMemory {
        defaults.string(forKey: Key.freeMemory.rawValue).flatMap(FreeMemory.init) ?? defaultFreeMemory
    }
    var shortcut: Shortcut? {
        get { access(keyPath: \.shortcut); return defaults.data(forKey: Key.shortcut.rawValue).flatMap { try? PropertyListDecoder().decode(Shortcut.self, from: $0) } }
        set { withMutation(keyPath: \.shortcut) { defaults.set(try! newValue.map(PropertyListEncoder().encode), forKey: Key.shortcut.rawValue) } }
    }
    var doorPort: UInt16 {
        access(keyPath: \.doorPort)
        return (defaults.object(forKey: Key.doorPort.rawValue) as? Int).flatMap(UInt16.init(exactly:)) ?? Self.defaultDoorPort
    }
    var neverReword: Bool {
        get { access(keyPath: \.neverReword); return securityProfile.enforcesPromptRewriting ? false : defaults.bool(forKey: Key.neverReword.rawValue) }
        set {
            let effective = securityProfile.enforcesPromptRewriting ? false : newValue
            write(\.neverReword, .neverReword, effective)
            if effective { review = false }
        }
    }
    var cover: Bool {
        get { access(keyPath: \.cover); return securityProfile.enforcesTorAndCover ? true : (defaults.object(forKey: Key.cover.rawValue) as? Bool ?? true) }
        set { write(\.cover, .cover, securityProfile.enforcesTorAndCover ? true : newValue) }
    }
    var securityProfile: SecurityProfile {
        get { read(\.securityProfile, Self.securityProfile(in:)) }
        set {
            write(\.securityProfile, .securityProfile, newValue.rawValue)
            ShieldedWallet.shared.securityProfileChanged()
            ZcashWallet.shared.securityProfileChanged()
            switch newValue {
            case .localOnly:
                doorPayment = .local; boundlessAttribution = false
            case .anonCloud:
                cover = true; neverReword = false; boundlessAttribution = false
                if !doorPayment.isAllowed(in: .anonCloud) { doorPayment = .zkapi }
            case .privateCloud: break
            }
            NotificationCenter.default.post(name: .cloakSecurityProfileChanged, object: nil)
        }
    }
    nonisolated static func securityProfile(in defaults: UserDefaults) -> SecurityProfile {
        defaults.string(forKey: Key.securityProfile.rawValue).flatMap(SecurityProfile.init(rawValue:)) ?? (Places.isWalletPreview ? .localOnly : .privateCloud)
    }
    var doorPaused: Bool { get { read(\.doorPaused, Self.doorPaused(in:)) } set { write(\.doorPaused, .doorPaused, newValue) } }
    nonisolated static func doorPaused(in defaults: UserDefaults) -> Bool { defaults.object(forKey: Key.doorPaused.rawValue) as? Bool ?? Places.isWalletPreview }
    nonisolated static func doorRouteRefusal(for route: Door.MacRoute, in defaults: UserDefaults) -> String? {
        let profile = securityProfile(in: defaults)
        return switch route {
        case .local: nil
        case .zkapi: profile.allowsZkAPI ? nil : profile.refusalMessage(for: "Anon Inference")
        case .near: profile.allowsNear ? nil : profile.refusalMessage(for: "NEAR AI")
        case .venice: profile.allowsTokenInference ? nil : profile.refusalMessage(for: "Venice")
        case .surplus: profile.allowsTokenInference ? nil : profile.refusalMessage(for: "Surplus")
        case .tempo: profile.allowsTokenInference ? nil : profile.refusalMessage(for: "Boundless")
        case .primeInference, .openRouter, .engy, .deepInfra, .akashMl, .chutes, .orbioIncognito, .orbioGateway, .openGradientPrivate, .openGradientVerified, .phala:
            profile.allowsTokenInference ? nil : profile.refusalMessage(for: route.providerName)
        }
    }
    var review: Bool {
        get { neverReword ? false : bool(\.review, .review, default: true) }
        set { write(\.review, .review, newValue); if newValue { neverReword = false } }
    }
    var savedChats: Bool { get { bool(\.savedChats, .savedChats, default: true) } set { write(\.savedChats, .savedChats, newValue) } }
    var nearTor: Bool { get { bool(\.nearTor, .nearTor) } set { write(\.nearTor, .nearTor, newValue) } }
    var nearModel: String {
        get { read(\.nearModel, Self.nearModel(in:)) }
        set { let t = newValue.trimmingCharacters(in: .whitespacesAndNewlines); write(\.nearModel, .nearModel, t.isEmpty ? Near.model : t) }
    }
    nonisolated static func nearModel(in defaults: UserDefaults) -> String {
        defaults.string(forKey: Key.nearModel.rawValue)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty ?? Near.model
    }
    var nearRequireSignature: Bool { get { read(\.nearRequireSignature, Self.nearRequireSignature(in:)) } set { write(\.nearRequireSignature, .nearRequireSignature, newValue) } }
    nonisolated static func nearRequireSignature(in defaults: UserDefaults) -> Bool { defaults.bool(forKey: Key.nearRequireSignature.rawValue) }
    var tokenTor: Bool { get { bool(\.tokenTor, .tokenTor, default: Self.defaultTokenTor) } set { write(\.tokenTor, .tokenTor, newValue) } }
    var orbioTor: Bool { get { bool(\.orbioTor, .orbioTor) } set { write(\.orbioTor, .orbioTor, newValue) } }
    var primeTeamID: String { get { string(\.primeTeamID, .primeTeamID) } set { write(\.primeTeamID, .primeTeamID, newValue.trimmingCharacters(in: .whitespacesAndNewlines)) } }
    var primeShowGatewayModels: Bool { get { bool(\.primeShowGatewayModels, .primeShowGatewayModels, default: true) } set { write(\.primeShowGatewayModels, .primeShowGatewayModels, newValue) } }
    var openrouterRequireZDR: Bool { get { bool(\.openrouterRequireZDR, .openrouterRequireZDR) } set { write(\.openrouterRequireZDR, .openrouterRequireZDR, newValue) } }
    var openrouterAllowedHosts: [String] { get { access(keyPath: \.openrouterAllowedHosts); return defaults.stringArray(forKey: Key.openrouterAllowedHosts.rawValue) ?? [] } set { write(\.openrouterAllowedHosts, .openrouterAllowedHosts, newValue) } }
    var openrouterAttribution: Bool { get { bool(\.openrouterAttribution, .openrouterAttribution) } set { write(\.openrouterAttribution, .openrouterAttribution, newValue) } }
    var engyRequireZDR: Bool { get { bool(\.engyRequireZDR, .engyRequireZDR, default: true) } set { write(\.engyRequireZDR, .engyRequireZDR, newValue) } }
    var engyAllowedRegions: [String] { get { access(keyPath: \.engyAllowedRegions); return defaults.stringArray(forKey: Key.engyAllowedRegions.rawValue) ?? [] } set { write(\.engyAllowedRegions, .engyAllowedRegions, newValue) } }
    var engyRequestTOPLOC: Bool { get { bool(\.engyRequestTOPLOC, .engyRequestTOPLOC) } set { write(\.engyRequestTOPLOC, .engyRequestTOPLOC, newValue) } }
    var chutesE2EEEnabled: Bool { get { bool(\.chutesE2EEEnabled, .chutesE2EEEnabled) } set { write(\.chutesE2EEEnabled, .chutesE2EEEnabled, newValue) } }
    var boundlessAttribution: Bool {
        get { read(\.boundlessAttribution, Self.boundlessAttribution(in:)) }
        set { write(\.boundlessAttribution, .boundlessAttribution, securityProfile.allowsBoundlessAttribution ? newValue : false) }
    }
    nonisolated static func boundlessAttribution(in defaults: UserDefaults) -> Bool {
        securityProfile(in: defaults).allowsBoundlessAttribution && defaults.bool(forKey: Key.boundlessAttribution.rawValue)
    }
    var nearShareTraces: Bool { get { bool(\.nearShareTraces, .nearShareTraces) } set { write(\.nearShareTraces, .nearShareTraces, newValue) } }
    var proofFreshness: ProofFreshness {
        get { access(keyPath: \.proofFreshness); return (defaults.object(forKey: Key.proofFreshness.rawValue) as? Int).flatMap(ProofFreshness.init) ?? Self.defaultProofFreshness }
        set { write(\.proofFreshness, .proofFreshness, newValue.rawValue) }
    }
    var answerModel: String? { get { optString(\.answerModel, .answerModel) } set { write(\.answerModel, .answerModel, newValue) } }
    var lastChatMode: String? { get { optString(\.lastChatMode, .lastChatMode) } set { write(\.lastChatMode, .lastChatMode, newValue) } }
    var releaseNotesSeen: String? { get { optString(\.releaseNotesSeen, .releaseNotesSeen) } set { write(\.releaseNotesSeen, .releaseNotesSeen, newValue) } }
    var betterModelOfferClosed: Bool { get { bool(\.betterModelOfferClosed, .betterModelOfferClosed) } set { write(\.betterModelOfferClosed, .betterModelOfferClosed, newValue) } }
    var trioOnboardingClosed: Bool { get { bool(\.trioOnboardingClosed, .trioOnboardingClosed) } set { write(\.trioOnboardingClosed, .trioOnboardingClosed, newValue) } }
    var notifyWhenReady: Bool { get { bool(\.notifyWhenReady, .notifyWhenReady, default: true) } set { write(\.notifyWhenReady, .notifyWhenReady, newValue) } }
    var notifySecurityAlerts: Bool { get { bool(\.notifySecurityAlerts, .notifySecurityAlerts, default: true) } set { write(\.notifySecurityAlerts, .notifySecurityAlerts, newValue) } }
    var notifyModelDownloads: Bool { get { bool(\.notifyModelDownloads, .notifyModelDownloads, default: true) } set { write(\.notifyModelDownloads, .notifyModelDownloads, newValue) } }
    var notifyChatReplies: Bool { get { bool(\.notifyChatReplies, .notifyChatReplies, default: true) } set { write(\.notifyChatReplies, .notifyChatReplies, newValue) } }
    var notifyWorkUpdates: Bool { get { bool(\.notifyWorkUpdates, .notifyWorkUpdates, default: true) } set { write(\.notifyWorkUpdates, .notifyWorkUpdates, newValue) } }
    var notifySound: Bool { get { bool(\.notifySound, .notifySound, default: true) } set { write(\.notifySound, .notifySound, newValue) } }
    var updateChannel: UpdateChannel { get { raw(\.updateChannel, .updateChannel, default: .stable) } set { write(\.updateChannel, .updateChannel, newValue.rawValue) } }
    var deviceLabel: String { get { string(\.deviceLabel, .deviceLabel) } set { write(\.deviceLabel, .deviceLabel, newValue.trimmingCharacters(in: .whitespacesAndNewlines)) } }
    var effectiveDeviceLabel: String { deviceLabel.isEmpty ? (Host.current().localizedName ?? "Cloak on Mac") : deviceLabel }
    var remoteControlEnabled: Bool { get { bool(\.remoteControlEnabled, .remoteControlEnabled, default: true) } set { write(\.remoteControlEnabled, .remoteControlEnabled, newValue) } }
    var effectiveRemoteControlEnabled: Bool { securityProfile != .localOnly && remoteControlEnabled }
    var appIconStyle: CloakAppIconStyle { get { raw(\.appIconStyle, .appIconStyle, default: .dynamic) } set { write(\.appIconStyle, .appIconStyle, newValue.rawValue); CloakAppIconRenderer.apply(style: newValue) } }
    var appIconVisibility: AppIconVisibility { get { raw(\.appIconVisibility, .appIconVisibility, default: .dockAndMenuBar) } set { write(\.appIconVisibility, .appIconVisibility, newValue.rawValue); AppWindow.applyPresentationPreferences(settings: self) } }
    var colorSchemePreference: ColorSchemePreference { get { raw(\.colorSchemePreference, .colorSchemePreference, default: .auto) } set { write(\.colorSchemePreference, .colorSchemePreference, newValue.rawValue); AppWindow.applyPresentationPreferences(settings: self) } }
    var interfaceStyle: InterfaceStyle { get { raw(\.interfaceStyle, .interfaceStyle, default: .glass) } set { write(\.interfaceStyle, .interfaceStyle, newValue.rawValue) } }
    var tintWithTheme: Bool { get { bool(\.tintWithTheme, .tintWithTheme, default: true) } set { write(\.tintWithTheme, .tintWithTheme, newValue) } }
    var lightTheme: CloakSurfaceTheme { get { raw(\.lightTheme, .lightTheme, default: .neutral) } set { write(\.lightTheme, .lightTheme, newValue.rawValue) } }
    var darkTheme: CloakSurfaceTheme { get { raw(\.darkTheme, .darkTheme, default: .neutral) } set { write(\.darkTheme, .darkTheme, newValue.rawValue) } }
    var paneDensity: PaneDensity { get { raw(\.paneDensity, .paneDensity, default: .comfortable) } set { write(\.paneDensity, .paneDensity, newValue.rawValue) } }
    var sidebarBehavior: SidebarBehavior { get { raw(\.sidebarBehavior, .sidebarBehavior, default: .alwaysShow) } set { write(\.sidebarBehavior, .sidebarBehavior, newValue.rawValue) } }
    var hiddenSpheres: Set<CloakSphere> {
        get { access(keyPath: \.hiddenSpheres); return Set((defaults.stringArray(forKey: Key.hiddenSpheres.rawValue) ?? []).compactMap(CloakSphere.init(rawValue:)).filter { $0 != .chat }) }
        set { write(\.hiddenSpheres, .hiddenSpheres, newValue.filter { $0 != .chat }.map(\.rawValue).sorted()) }
    }
    func isSphereVisible(_ sphere: CloakSphere) -> Bool { sphere == .chat || !hiddenSpheres.contains(sphere) }
    func setSphereVisible(_ sphere: CloakSphere, visible: Bool) {
        guard sphere != .chat else { return }
        var next = hiddenSpheres; if visible { next.remove(sphere) } else { next.insert(sphere) }; hiddenSpheres = next
    }
    var remoteHosts: [RemoteHost] {
        get { access(keyPath: \.remoteHosts); return defaults.data(forKey: Key.remoteHosts.rawValue).flatMap { try? JSONDecoder().decode([RemoteHost].self, from: $0) } ?? [] }
        set { withMutation(keyPath: \.remoteHosts) { if !newValue.isEmpty, let d = try? JSONEncoder().encode(newValue) { defaults.set(d, forKey: Key.remoteHosts.rawValue) } else { defaults.removeObject(forKey: Key.remoteHosts.rawValue) } } }
    }
    var remoteSSHAgent: RemoteSSHAgent { get { raw(\.remoteSSHAgent, .remoteSSHAgent, default: .system) } set { write(\.remoteSSHAgent, .remoteSSHAgent, newValue.rawValue) } }
    func shouldNotify(_ category: Notifier.Category) -> Bool {
        guard notifyWhenReady else { return false }
        switch category {
        case .security: return notifySecurityAlerts
        case .download: return notifyModelDownloads
        case .chat: return notifyChatReplies
        case .work: return notifyWorkUpdates
        case .general: return true
        }
    }
    var quickBarOffered: Bool { get { bool(\.quickBarOffered, .quickBarOffered) } set { write(\.quickBarOffered, .quickBarOffered, newValue) } }
    var completedCodingAgentQuickstart: Bool {
        get { read(\.completedCodingAgentQuickstart, Self.completedCodingAgentQuickstart(in:)) }
        set { withMutation(keyPath: \.completedCodingAgentQuickstart) { CodingAgentQuickstart.setCompleted(newValue, in: defaults) } }
    }
    nonisolated static func completedCodingAgentQuickstart(in defaults: UserDefaults) -> Bool { CodingAgentQuickstart.isCompleted(in: defaults) }
    var pinnedChats: [UUID] {
        get { access(keyPath: \.pinnedChats); return (defaults.stringArray(forKey: Key.pinnedChats.rawValue) ?? []).compactMap(UUID.init(uuidString:)) }
        set { write(\.pinnedChats, .pinnedChats, newValue.map(\.uuidString)) }
    }
    var pinnedLocalModels: [String] {
        get { access(keyPath: \.pinnedLocalModels); return defaults.stringArray(forKey: Key.pinnedLocalModels.rawValue) ?? [] }
        set { write(\.pinnedLocalModels, .pinnedLocalModels, (Array(NSOrderedSet(array: newValue)) as? [String]) ?? newValue) }
    }
    func isLocalModelPinned(_ id: String) -> Bool { pinnedLocalModels.contains(id) }
    func togglePinnedLocalModel(_ id: String) {
        var list = pinnedLocalModels
        if let idx = list.firstIndex(of: id) { list.remove(at: idx) } else { list.append(id) }
        pinnedLocalModels = list
    }
    var persistEncryptedKVCache: Bool {
        get { bool(\.persistEncryptedKVCache, .persistEncryptedKVCache, default: false) }
        set { write(\.persistEncryptedKVCache, .persistEncryptedKVCache, newValue) }
    }
    var offlineSessionEnforced: Bool {
        get { bool(\.offlineSessionEnforced, .offlineSessionEnforced, default: false) }
        set { write(\.offlineSessionEnforced, .offlineSessionEnforced, newValue) }
    }
    var lastChat: (id: UUID, at: Date)? {
        get {
            access(keyPath: \.lastChat)
            guard let kept = defaults.dictionary(forKey: Key.lastChat.rawValue),
                  let id = (kept["id"] as? String).flatMap(UUID.init(uuidString:)), let at = kept["at"] as? Date
            else { return nil }
            return (id, at)
        }
        set { write(\.lastChat, .lastChat, newValue.map { ["id": $0.id.uuidString, "at": $0.at] }) }
    }
    var unfilteredLocal: Bool { get { bool(\.unfilteredLocal, .unfilteredLocal) } set { write(\.unfilteredLocal, .unfilteredLocal, newValue) } }
    var localReasoningEffort: LocalReasoningEffort {
        get { read(\.localReasoningEffort, Self.localReasoningEffort(in:)) }
        set { write(\.localReasoningEffort, .localReasoningEffort, newValue.rawValue) }
    }
    nonisolated static func localReasoningEffort(in defaults: UserDefaults) -> LocalReasoningEffort {
        defaults.string(forKey: Key.localReasoningEffort.rawValue).flatMap(LocalReasoningEffort.init(rawValue:)) ?? .balanced
    }
    struct ExternalLocalSelection: Equatable, Sendable {
        let serverName: String; let baseURL: URL; let modelID: String
        var displayName: String {
            (modelID.split(separator: "/").last.map(String.init) ?? modelID)
                .replacingOccurrences(of: ".gguf", with: "", options: .caseInsensitive)
                .replacingOccurrences(of: "_", with: " ")
        }
    }
    var externalLocalSelection: ExternalLocalSelection? { read(\.externalLocalSelection, Self.externalLocalSelection(in:)) }
    func selectExternalLocal(_ model: DiscoveredLocalModel?) {
        withMutation(keyPath: \.externalLocalSelection) {
            if let model, LocalServerDiscovery.isLoopback(model.baseURL) {
                defaults.set(model.baseURL.absoluteString, forKey: Key.externalLocalServerURL.rawValue)
                defaults.set(model.modelID, forKey: Key.externalLocalModelID.rawValue)
                defaults.set(model.server.rawValue, forKey: Key.externalLocalServerName.rawValue)
            } else {
                for k in [Key.externalLocalServerURL, .externalLocalModelID, .externalLocalServerName] { defaults.removeObject(forKey: k.rawValue) }
            }
        }
    }
    nonisolated static func externalLocalSelection(in defaults: UserDefaults) -> ExternalLocalSelection? {
        guard let urlText = defaults.string(forKey: Key.externalLocalServerURL.rawValue),
              let url = URL(string: urlText), LocalServerDiscovery.isLoopback(url),
              let modelID = defaults.string(forKey: Key.externalLocalModelID.rawValue), !modelID.isEmpty
        else { return nil }
        return ExternalLocalSelection(serverName: defaults.string(forKey: Key.externalLocalServerName.rawValue) ?? "Local Server", baseURL: url, modelID: modelID)
    }
    var smartPrivatePreset: SmartPrivatePreset { get { raw(\.smartPrivatePreset, .smartPrivatePreset, default: .fast) } set { write(\.smartPrivatePreset, .smartPrivatePreset, newValue.rawValue) } }
    // MARK: - Inference Serving QoS Guardrails
    var servingPauseOnBattery: Bool { get { bool(\.servingPauseOnBattery, .servingPauseOnBattery, default: true) } set { write(\.servingPauseOnBattery, .servingPauseOnBattery, newValue) } }
    var servingPauseOnHighThermal: Bool { get { bool(\.servingPauseOnHighThermal, .servingPauseOnHighThermal, default: true) } set { write(\.servingPauseOnHighThermal, .servingPauseOnHighThermal, newValue) } }
    var servingQuietHoursEnabled: Bool { get { bool(\.servingQuietHoursEnabled, .servingQuietHoursEnabled) } set { write(\.servingQuietHoursEnabled, .servingQuietHoursEnabled, newValue) } }
    var servingQuietStartHour: Int { get { int(\.servingQuietStartHour, .servingQuietStartHour, default: 9) } set { write(\.servingQuietStartHour, .servingQuietStartHour, max(0, min(23, newValue))) } }
    var servingQuietEndHour: Int { get { int(\.servingQuietEndHour, .servingQuietEndHour, default: 18) } set { write(\.servingQuietEndHour, .servingQuietEndHour, max(0, min(23, newValue))) } }
    var servingInUseComputePercent: Int { get { int(\.servingInUseComputePercent, .servingInUseComputePercent, default: 0) } set { write(\.servingInUseComputePercent, .servingInUseComputePercent, max(0, min(100, newValue))) } }
    var servingInUseMaxRAMGB: Int { get { int(\.servingInUseMaxRAMGB, .servingInUseMaxRAMGB, default: 0) } set { write(\.servingInUseMaxRAMGB, .servingInUseMaxRAMGB, max(0, newValue)) } }
    var servingIdleComputePercent: Int { get { int(\.servingIdleComputePercent, .servingIdleComputePercent, default: 100) } set { write(\.servingIdleComputePercent, .servingIdleComputePercent, max(25, min(100, newValue))) } }
    var servingIdleMaxRAMGB: Int { get { int(\.servingIdleMaxRAMGB, .servingIdleMaxRAMGB, default: 0) } set { write(\.servingIdleMaxRAMGB, .servingIdleMaxRAMGB, max(0, newValue)) } }
    var servingIdleAfterMinutes: Int { get { int(\.servingIdleAfterMinutes, .servingIdleAfterMinutes, default: 2) } set { write(\.servingIdleAfterMinutes, .servingIdleAfterMinutes, max(1, min(120, newValue))) } }
    var darkbloomLocalHandoff: Bool { get { bool(\.darkbloomLocalHandoff, .darkbloomLocalHandoff, default: true) } set { write(\.darkbloomLocalHandoff, .darkbloomLocalHandoff, newValue) } }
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
    // MARK: - Providers & Funding Rails
    var vModel: String? { get { optString(\.vModel, .vModel) } set { write(\.vModel, .vModel, newValue) } }
    nonisolated static func vModel(in defaults: UserDefaults) -> String? { defaults.string(forKey: Key.vModel.rawValue) }
    var promptRewriting: PromptRewriting {
        get { neverReword ? .off : (review ? .review : .automatic) }
        set {
            switch newValue {
            case .review: neverReword = false; review = true
            case .automatic: neverReword = false; review = false
            case .off: neverReword = true
            }
        }
    }
    var autoWithdrawBeforeExpiry: Bool { get { bool(\.autoWithdrawBeforeExpiry, .autoWithdrawBeforeExpiry) } set { write(\.autoWithdrawBeforeExpiry, .autoWithdrawBeforeExpiry, newValue) } }
    var payProvider: PayProvider { get { raw(\.payProvider, .payProvider, default: .boundless) } set { write(\.payProvider, .payProvider, newValue.rawValue) } }
    var compatChatModels: [String: String] {
        get { access(keyPath: \.compatChatModels); return defaults.dictionary(forKey: Key.compatChatModels.rawValue) as? [String: String] ?? [:] }
        set { write(\.compatChatModels, .compatChatModels, newValue) }
    }
    func compatModel(for provider: PayProvider) -> String { compatChatModels[provider.rawValue] ?? provider.defaultModelID }
    func setCompatModel(_ modelID: String, for provider: PayProvider) {
        var map = compatChatModels; map[provider.rawValue] = modelID; compatChatModels = map
    }
    var veniceModel: VeniceChoice? { get { codable(\.veniceModel, key: Key.veniceModel.rawValue) } set { writeCodable(\.veniceModel, key: Key.veniceModel.rawValue, newValue) } }
    var veniceAllTiers: Bool { get { bool(\.veniceAllTiers, .veniceAllTiers) } set { write(\.veniceAllTiers, .veniceAllTiers, newValue) } }
    var venicePays: VeniceChat.Pays { get { raw(\.venicePays, .venicePays, default: .wallet) } set { write(\.venicePays, .venicePays, newValue.rawValue) } }
    var veniceStakingWatchAddress: String {
        get { string(\.veniceStakingWatchAddress, .veniceStakingWatchAddress) }
        set { write(\.veniceStakingWatchAddress, .veniceStakingWatchAddress, newValue.trimmingCharacters(in: .whitespacesAndNewlines)) }
    }
    var veniceUncertainTopUp: VeniceTopUpGuard? { get { codable(\.veniceUncertainTopUp, key: Self.veniceUncertainTopUpKey) } set { writeCodable(\.veniceUncertainTopUp, key: Self.veniceUncertainTopUpKey, newValue) } }
    var surplusModel: SurplusChoice? { get { codable(\.surplusModel, key: Key.surplusModel.rawValue) } set { writeCodable(\.surplusModel, key: Key.surplusModel.rawValue, newValue) } }
    var surplusPays: SurplusChat.Pays { get { raw(\.surplusPays, .surplusPays, default: .wallet) } set { write(\.surplusPays, .surplusPays, newValue.rawValue) } }
    var surplusPrivacyLevel: SurplusPrivacyLevel { get { raw(\.surplusPrivacyLevel, .surplusPrivacyLevel, default: .default) } set { write(\.surplusPrivacyLevel, .surplusPrivacyLevel, newValue.rawValue) } }
    var surplusRequireZDR: Bool { get { bool(\.surplusRequireZDR, .surplusRequireZDR) } set { write(\.surplusRequireZDR, .surplusRequireZDR, newValue) } }
    var surplusTrustedOnly: Bool { get { bool(\.surplusTrustedOnly, .surplusTrustedOnly, default: true) } set { write(\.surplusTrustedOnly, .surplusTrustedOnly, newValue) } }
    var surplusRouteObjective: SurplusRouteObjective { get { raw(\.surplusRouteObjective, .surplusRouteObjective, default: .price) } set { write(\.surplusRouteObjective, .surplusRouteObjective, newValue.rawValue) } }
    var surplusMaxTurnMicroUSD: UInt64 {
        get { access(keyPath: \.surplusMaxTurnMicroUSD); return max(10_000, min((defaults.object(forKey: Key.surplusMaxTurnMicroUSD.rawValue) as? NSNumber)?.uint64Value ?? SurplusWallet.defaultMaxTurnMicroUSD, 25_000_000)) }
        set { write(\.surplusMaxTurnMicroUSD, .surplusMaxTurnMicroUSD, NSNumber(value: max(10_000, min(newValue, 25_000_000)))) }
    }
    var surplusPreferExactUsage: Bool { get { bool(\.surplusPreferExactUsage, .surplusPreferExactUsage, default: true) } set { write(\.surplusPreferExactUsage, .surplusPreferExactUsage, newValue) } }
    var surplusUncertainPayment: SurplusPaymentGuard? { get { codable(\.surplusUncertainPayment, key: Self.surplusUncertainPaymentKey) } set { writeCodable(\.surplusUncertainPayment, key: Self.surplusUncertainPaymentKey, newValue) } }
    // MARK: - Local Access (opt-in, Local Mode only)
    var localShareMacInfo: Bool { get { bool(\.localShareMacInfo, .localShareMacInfo) } set { write(\.localShareMacInfo, .localShareMacInfo, newValue) } }
    var localUseMemory: Bool { get { read(\.localUseMemory, Self.localUseMemory(in:)) } set { write(\.localUseMemory, .localUseMemory, newValue) } }
    nonisolated static func localUseMemory(in defaults: UserDefaults) -> Bool { defaults.bool(forKey: Key.localUseMemory.rawValue) }
    var localSyncHermesMemory: Bool { get { read(\.localSyncHermesMemory, Self.localSyncHermesMemory(in:)) } set { write(\.localSyncHermesMemory, .localSyncHermesMemory, newValue) } }
    nonisolated static func localSyncHermesMemory(in defaults: UserDefaults) -> Bool { defaults.bool(forKey: Key.localSyncHermesMemory.rawValue) }
    var localUseAIProfile: Bool { get { bool(\.localUseAIProfile, .localUseAIProfile) } set { write(\.localUseAIProfile, .localUseAIProfile, newValue) } }
    var localSharedProfileCategories: Set<AIProfileCategory> {
        get { read(\.localSharedProfileCategories, Self.localSharedProfileCategories(in:)) }
        set { write(\.localSharedProfileCategories, .localSharedProfileCategories, AIProfileCategory.allCases.filter(newValue.contains).map(\.rawValue)) }
    }
    nonisolated static func localSharedProfileCategories(in defaults: UserDefaults) -> Set<AIProfileCategory> {
        defaults.stringArray(forKey: Key.localSharedProfileCategories.rawValue).map { Set($0.compactMap(AIProfileCategory.init(rawValue:))) } ?? Set(AIProfileCategory.allCases)
    }
    var localUseAppleFoundationModels: Bool { get { bool(\.localUseAppleFoundationModels, .localUseAppleFoundationModels) } set { write(\.localUseAppleFoundationModels, .localUseAppleFoundationModels, newValue) } }
    var contextAPIPromptOnAccess: Bool { get { bool(\.contextAPIPromptOnAccess, .contextAPIPromptOnAccess, default: true) } set { write(\.contextAPIPromptOnAccess, .contextAPIPromptOnAccess, newValue) } }
    var localApprovedFolders: [String] {
        get { read(\.localApprovedFolders, Self.localApprovedFolders(in:)) }
        set { write(\.localApprovedFolders, .localApprovedFolders, (Array(NSOrderedSet(array: newValue)) as? [String]) ?? newValue) }
    }
    nonisolated static func localApprovedFolders(in defaults: UserDefaults) -> [String] { defaults.stringArray(forKey: Key.localApprovedFolders.rawValue) ?? [] }
    var localUseCalendar: Bool { get { bool(\.localUseCalendar, .localUseCalendar) } set { write(\.localUseCalendar, .localUseCalendar, newValue) } }
    var localUseReminders: Bool { get { bool(\.localUseReminders, .localUseReminders) } set { write(\.localUseReminders, .localUseReminders, newValue) } }
    var localUseContacts: Bool { get { bool(\.localUseContacts, .localUseContacts) } set { write(\.localUseContacts, .localUseContacts, newValue) } }
    var localContextOptions: LocalContextOptions {
        LocalContextOptions(
            shareMacInfo: localShareMacInfo, useMemory: localUseMemory, syncHermesMemory: localSyncHermesMemory,
            useAIProfile: localUseAIProfile, sharedProfileCategories: localSharedProfileCategories,
            approvedFolders: ProjectProfileResolver.effectiveApprovedFolders(active: activeProjectProfile, globalFolders: localApprovedFolders),
            useCalendar: localUseCalendar, useReminders: localUseReminders, useContacts: localUseContacts)
    }
    var activeLocalContextSummary: [String] {
        var names: [String] = []
        if let project = activeProjectProfile { names.append("Project: \(project.name)") }
        if localShareMacInfo { names.append("Mac info") }
        if localUseAIProfile && !localSharedProfileCategories.isEmpty {
            let total = AIProfileCategory.allCases.count, count = localSharedProfileCategories.count
            names.append(count == total ? "AI Profile" : "AI Profile (\(count)/\(total))")
        }
        if localUseMemory { names.append("Memory") }
        let folders = ProjectProfileResolver.effectiveApprovedFolders(active: activeProjectProfile, globalFolders: localApprovedFolders)
        if !folders.isEmpty { names.append(folders.count == 1 ? "1 folder" : "\(folders.count) folders") }
        if localUseCalendar { names.append("Calendar") }
        if localUseReminders { names.append("Reminders") }
        if localUseContacts { names.append("Contacts") }
        return names
    }
    // MARK: - Saved Project Profiles
    var projectProfiles: [ProjectProfile] {
        get { read(\.projectProfiles, Self.projectProfiles(in:)) }
        set { withMutation(keyPath: \.projectProfiles) { if let d = try? JSONEncoder().encode(newValue) { defaults.set(d, forKey: Key.projectProfiles.rawValue) } } }
    }
    nonisolated static func projectProfiles(in defaults: UserDefaults) -> [ProjectProfile] {
        defaults.data(forKey: Key.projectProfiles.rawValue).flatMap { try? JSONDecoder().decode([ProjectProfile].self, from: $0) } ?? []
    }
    var activeProjectProfileID: UUID? { get { read(\.activeProjectProfileID, Self.activeProjectProfileID(in:)) } set { write(\.activeProjectProfileID, .activeProjectProfileID, newValue?.uuidString) } }
    nonisolated static func activeProjectProfileID(in defaults: UserDefaults) -> UUID? { defaults.string(forKey: Key.activeProjectProfileID.rawValue).flatMap(UUID.init(uuidString:)) }
    var activeProjectProfile: ProjectProfile? { activeProjectProfileID.flatMap { id in projectProfiles.first { $0.id == id } } }
    nonisolated static func activeProjectProfile(in defaults: UserDefaults) -> ProjectProfile? { activeProjectProfileID(in: defaults).flatMap { id in projectProfiles(in: defaults).first { $0.id == id } } }
    func saveProjectProfile(_ profile: ProjectProfile) {
        var next = projectProfiles, updated = profile; updated.updatedAt = .now
        if let idx = next.firstIndex(where: { $0.id == updated.id }) { next[idx] = updated } else { next.append(updated) }
        projectProfiles = next
    }
    func deleteProjectProfile(_ id: UUID) { if activeProjectProfileID == id { activeProjectProfileID = nil }; projectProfiles = projectProfiles.filter { $0.id != id } }
    func activateProjectProfile(_ id: UUID?) {
        activeProjectProfileID = id
        guard let profile = id.flatMap({ target in projectProfiles.first { $0.id == target } }) else { return }
        switch profile.route {
        case .local: doorPayment = .local
        case .near where securityProfile.allowsNear: doorPayment = .near
        case .venice where securityProfile.allowsTokenInference: doorPayment = .venice
        case .surplus where securityProfile.allowsTokenInference: doorPayment = .surplus
        case .boundless where securityProfile.allowsTokenInference: doorPayment = .tempo
        case .zkapi where securityProfile.allowsZkAPI: doorPayment = .zkapi
        case .keepCurrent, .near, .venice, .surplus, .boundless, .zkapi: break
        }
    }
    var depositExpires: Date? { get { access(keyPath: \.depositExpires); return defaults.object(forKey: Key.depositExpires.rawValue) as? Date } set { write(\.depositExpires, .depositExpires, newValue) } }
    enum PortRefusal: Error, Equatable {
        case outOfRange, taken
        var words: String { self == .outOfRange ? "Use a number from 1024 to 65535." : "Another app is using this port." }
    }
    func choose(port text: String, open: UInt16?) throws(PortRefusal) {
        guard let number = Int(text.trimmingCharacters(in: .whitespaces)), Self.doorPorts.contains(number) else { throw .outOfRange }
        let port = UInt16(number)
        guard port == doorPort || port == open || Self.isFree(port) else { throw .taken }
        write(\.doorPort, .doorPort, number)
    }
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
    var walletTermsVersion: Int { get { int(\.walletTermsVersion, .walletTermsVersion) } set { write(\.walletTermsVersion, .walletTermsVersion, newValue) } }
    var walletTermsAcceptedAt: Date? { get { access(keyPath: \.walletTermsAcceptedAt); return defaults.object(forKey: Key.walletTermsAcceptedAt.rawValue) as? Date } set { write(\.walletTermsAcceptedAt, .walletTermsAcceptedAt, newValue) } }
    var walletTermsAccepted: Bool { walletTermsVersion >= Self.currentWalletTermsVersion }
    func acceptWalletTerms() { walletTermsVersion = Self.currentWalletTermsVersion; walletTermsAcceptedAt = .now }
    var anonFundsTermsVersion: Int { get { int(\.anonFundsTermsVersion, .anonFundsTermsVersion) } set { write(\.anonFundsTermsVersion, .anonFundsTermsVersion, newValue) } }
    var anonFundsTermsAcceptedAt: Date? { get { access(keyPath: \.anonFundsTermsAcceptedAt); return defaults.object(forKey: Key.anonFundsTermsAcceptedAt.rawValue) as? Date } set { write(\.anonFundsTermsAcceptedAt, .anonFundsTermsAcceptedAt, newValue) } }
    var anonFundsTermsAccepted: Bool { anonFundsTermsVersion >= Self.currentAnonFundsTermsVersion }
    func acceptAnonFundsTerms() { anonFundsTermsVersion = Self.currentAnonFundsTermsVersion; anonFundsTermsAcceptedAt = .now }
    // MARK: - Connected Apps & Firewall
    var doorPayment: DoorPayment { get { read(\.doorPayment, Self.doorPayment(in:)) } set { write(\.doorPayment, .doorPayment, newValue.rawValue) } }
    nonisolated static func doorPayment(in defaults: UserDefaults) -> DoorPayment { defaults.string(forKey: Key.doorPayment.rawValue).flatMap(DoorPayment.init) ?? .zkapi }
    var doorModel: String {
        get { read(\.doorModel) { Self.doorModel(in: $0) ?? "" } }
        set { write(\.doorModel, .doorModel, newValue.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty) }
    }
    nonisolated static func doorModel(in defaults: UserDefaults) -> String? {
        ProjectProfileResolver.effectiveDoorModel(active: activeProjectProfile(in: defaults), globalModel: defaults.string(forKey: Key.doorModel.rawValue))
    }
    var doorBlockSecrets: Bool { get { read(\.doorBlockSecrets, Self.doorBlockSecrets(in:)) } set { write(\.doorBlockSecrets, .doorBlockSecrets, newValue) } }
    nonisolated static func doorBlockSecrets(in defaults: UserDefaults) -> Bool { defaults.object(forKey: Key.doorBlockSecrets.rawValue) as? Bool ?? true }
    var doorTripwireHUD: Bool { get { read(\.doorTripwireHUD, Self.doorTripwireHUD(in:)) } set { write(\.doorTripwireHUD, .doorTripwireHUD, newValue) } }
    nonisolated static func doorTripwireHUD(in defaults: UserDefaults) -> Bool { defaults.object(forKey: Key.doorTripwireHUD.rawValue) as? Bool ?? true }
    var clipboardSecretGuard: Bool { get { bool(\.clipboardSecretGuard, .clipboardSecretGuard) } set { write(\.clipboardSecretGuard, .clipboardSecretGuard, newValue) } }
    var doorMaskEntities: Bool { get { read(\.doorMaskEntities, Self.doorMaskEntities(in:)) } set { write(\.doorMaskEntities, .doorMaskEntities, newValue) } }
    nonisolated static func doorMaskEntities(in defaults: UserDefaults) -> Bool { defaults.object(forKey: Key.doorMaskEntities.rawValue) as? Bool ?? true }
    var doorNeuralPII: Bool { get { read(\.doorNeuralPII, Self.doorNeuralPII(in:)) } set { write(\.doorNeuralPII, .doorNeuralPII, newValue) } }
    nonisolated static func doorNeuralPII(in defaults: UserDefaults) -> Bool { defaults.bool(forKey: Key.doorNeuralPII.rawValue) }
    var doorNeuralPIIFailurePolicy: NeuralPIIFailurePolicy { get { read(\.doorNeuralPIIFailurePolicy, Self.doorNeuralPIIFailurePolicy(in:)) } set { write(\.doorNeuralPIIFailurePolicy, .doorNeuralPIIFailurePolicy, newValue.rawValue) } }
    nonisolated static func doorNeuralPIIFailurePolicy(in defaults: UserDefaults) -> NeuralPIIFailurePolicy {
        defaults.string(forKey: Key.doorNeuralPIIFailurePolicy.rawValue).flatMap(NeuralPIIFailurePolicy.init(rawValue:)) ?? .block
    }
    var doorPrivateTerms: String { get { string(\.doorPrivateTerms, .doorPrivateTerms) } set { write(\.doorPrivateTerms, .doorPrivateTerms, newValue) } }
    var firewallSnapshot: FirewallSettingsSnapshot {
        let rewriteMode: FirewallRewriteMode = switch promptRewriting { case .review: .review; case .automatic: .automatic; case .off: .off }
        return FirewallSettingsSnapshot(
            securityProfile: securityProfile, blockSecrets: doorBlockSecrets, tripwireHUD: doorTripwireHUD,
            maskEntities: doorMaskEntities, neuralPIIFailurePolicyIsBlock: doorNeuralPIIFailurePolicy == .block,
            spendGuardEnabled: spendGuardEnabled, rewriteMode: rewriteMode, tokenTor: tokenTor, nearTor: nearTor,
            nearRequireSignature: nearRequireSignature, cover: cover, clipboardSecretGuard: clipboardSecretGuard,
            boundlessAttribution: boundlessAttribution)
    }
    var firewallLevel: FirewallLevel { FirewallLevel.detect(from: firewallSnapshot) }
    func applyFirewallPreset(_ preset: FirewallPreset) {
        let next = FirewallLevel.applying(preset, to: firewallSnapshot)
        if next.securityProfile != securityProfile { securityProfile = next.securityProfile }
        doorBlockSecrets = next.blockSecrets; doorTripwireHUD = next.tripwireHUD; doorMaskEntities = next.maskEntities
        doorNeuralPIIFailurePolicy = next.neuralPIIFailurePolicyIsBlock ? .block : .allowDegradedRegexOnly
        spendGuardEnabled = next.spendGuardEnabled
        promptRewriting = switch next.rewriteMode { case .review: .review; case .automatic: .automatic; case .off: .off }
        tokenTor = next.tokenTor; nearTor = next.nearTor; nearRequireSignature = next.nearRequireSignature
        cover = next.cover; clipboardSecretGuard = next.clipboardSecretGuard; boundlessAttribution = next.boundlessAttribution
        let neural = NeuralPIIManager.shared
        switch preset {
        case .standard: if doorNeuralPII { doorNeuralPII = false; neural.unloadModel() }
        case .strict, .paranoid: if neural.isInstalledOnDisk { doorNeuralPII = true; neural.refreshInstallState(loadIfPresent: true) }
        }
    }
    var doorPrivacyPolicy: PrivacyShieldPolicy { Self.doorPrivacyPolicy(in: defaults) }
    nonisolated static func doorPrivacyPolicy(in defaults: UserDefaults) -> PrivacyShieldPolicy { doorPrivacyPolicy(forProjectID: nil, in: defaults).policy }
    nonisolated static func doorPrivacyPolicy(forProjectID projectID: UUID?, in defaults: UserDefaults) -> (policy: PrivacyShieldPolicy, projectName: String?) {
        let selectedProject = projectID.flatMap { id in projectProfiles(in: defaults).first { $0.id == id } } ?? activeProjectProfile(in: defaults)
        let rawTerms = ProjectProfileResolver.mergedPrivateTermsRaw(active: selectedProject, globalTermsRaw: defaults.string(forKey: Key.doorPrivateTerms.rawValue) ?? "")
        let policy = PrivacyShieldPolicy(
            blockSecrets: doorBlockSecrets(in: defaults), maskEntities: doorMaskEntities(in: defaults),
            neuralPII: doorNeuralPII(in: defaults), neuralPIIFailurePolicy: doorNeuralPIIFailurePolicy(in: defaults),
            privateTerms: PrivacyShieldPolicy.parsePrivateTerms(rawTerms))
        return (policy, selectedProject?.name)
    }
    // MARK: - Local Voice & Spend Guardrails
    var localVoiceAutoSpeak: Bool { get { bool(\.localVoiceAutoSpeak, .localVoiceAutoSpeak) } set { write(\.localVoiceAutoSpeak, .localVoiceAutoSpeak, newValue) } }
    var yukonRunnerConfig: YukonRunnerConfig {
        get { access(keyPath: \.yukonRunnerConfig); return defaults.data(forKey: Key.yukonRunnerConfig.rawValue).flatMap { try? JSONDecoder().decode(YukonRunnerConfig.self, from: $0) } ?? YukonRunnerConfig() }
        set { withMutation(keyPath: \.yukonRunnerConfig) { if let d = try? JSONEncoder().encode(newValue) { defaults.set(d, forKey: Key.yukonRunnerConfig.rawValue) } } }
    }
    var localUseDownloadedVoice: Bool { get { bool(\.localUseDownloadedVoice, .localUseDownloadedVoice) } set { write(\.localUseDownloadedVoice, .localUseDownloadedVoice, newValue) } }
    var spendGuardEnabled: Bool { get { bool(\.spendGuardEnabled, .spendGuardEnabled) } set { write(\.spendGuardEnabled, .spendGuardEnabled, newValue) } }
    var spendDailyLimitUSD: String { get { string(\.spendDailyLimitUSD, .spendDailyLimitUSD, default: "5.00") } set { write(\.spendDailyLimitUSD, .spendDailyLimitUSD, newValue) } }
    var spendMonthlyLimitUSD: String { get { string(\.spendMonthlyLimitUSD, .spendMonthlyLimitUSD, default: "50.00") } set { write(\.spendMonthlyLimitUSD, .spendMonthlyLimitUSD, newValue) } }
    var smartAutoFailover: Bool { get { read(\.smartAutoFailover, Self.smartAutoFailover(in:)) } set { write(\.smartAutoFailover, .smartAutoFailover, newValue) } }
    nonisolated static func smartAutoFailover(in defaults: UserDefaults) -> Bool { securityProfile(in: defaults) == .privateCloud && defaults.bool(forKey: Key.smartAutoFailover.rawValue) }
    var spendPerCallLimitUSD: String { get { string(\.spendPerCallLimitUSD, .spendPerCallLimitUSD, default: "0.50") } set { write(\.spendPerCallLimitUSD, .spendPerCallLimitUSD, newValue) } }
    var spendAllowedNetworks: Set<PaymentNetwork.ID> {
        get { read(\.spendAllowedNetworks, Self.spendAllowedNetworks(in:)) }
        set { write(\.spendAllowedNetworks, .spendAllowedNetworks, newValue.map(\.rawValue).sorted()) }
    }
    nonisolated static func spendAllowedNetworks(in defaults: UserDefaults) -> Set<PaymentNetwork.ID> {
        defaults.stringArray(forKey: Key.spendAllowedNetworks.rawValue).map { Set($0.compactMap(PaymentNetwork.ID.init(rawValue:))) } ?? Set(PaymentNetwork.ID.allCases)
    }
    nonisolated static func spendPolicy(in defaults: UserDefaults) -> SpendPolicy {
        let daily = defaults.string(forKey: Key.spendDailyLimitUSD.rawValue).map { ArcUSDC.parseUSD($0)?.microUnits ?? 0 } ?? SpendPolicy.defaultDailyLimitMicroUSD
        let monthly: UInt64? = if let raw = defaults.string(forKey: Key.spendMonthlyLimitUSD.rawValue) {
            raw.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? nil : (ArcUSDC.parseUSD(raw)?.microUnits ?? 0)
        } else { SpendPolicy.defaultMonthlyLimitMicroUSD }
        let perCall = defaults.string(forKey: Key.spendPerCallLimitUSD.rawValue).map { ArcUSDC.parseUSD($0)?.microUnits ?? 0 } ?? SpendPolicy.defaultPerCallLimitMicroUSD
        return SpendPolicy(enabled: defaults.bool(forKey: Key.spendGuardEnabled.rawValue), dailyLimitMicroUSD: daily, monthlyLimitMicroUSD: monthly, perCallLimitMicroUSD: perCall, allowedNetworks: spendAllowedNetworks(in: defaults))
    }
    func restore() {
        for key in Key.allCases {
            switch key {
            case .freeMemory: reset(key, \.freeMemory); case .shortcut: reset(key, \.shortcut); case .doorPort: reset(key, \.doorPort); case .neverReword: reset(key, \.neverReword)
            case .cover: reset(key, \.cover); case .review: reset(key, \.review); case .savedChats: reset(key, \.savedChats); case .nearTor: reset(key, \.nearTor)
            case .nearModel: reset(key, \.nearModel); case .nearRequireSignature: reset(key, \.nearRequireSignature); case .tokenTor: reset(key, \.tokenTor); case .orbioTor: reset(key, \.orbioTor); case .boundlessAttribution: reset(key, \.boundlessAttribution)
            case .nearShareTraces: reset(key, \.nearShareTraces); case .proofFreshness: reset(key, \.proofFreshness); case .answerModel: reset(key, \.answerModel); case .unfilteredLocal: reset(key, \.unfilteredLocal)
            case .autoWithdrawBeforeExpiry: reset(key, \.autoWithdrawBeforeExpiry); case .veniceAllTiers: reset(key, \.veniceAllTiers); case .veniceStakingWatchAddress: reset(key, \.veniceStakingWatchAddress)
            case .surplusPrivacyLevel: reset(key, \.surplusPrivacyLevel); case .surplusRequireZDR: reset(key, \.surplusRequireZDR); case .surplusTrustedOnly: reset(key, \.surplusTrustedOnly)
            case .surplusRouteObjective: reset(key, \.surplusRouteObjective); case .surplusMaxTurnMicroUSD: reset(key, \.surplusMaxTurnMicroUSD); case .surplusPreferExactUsage: reset(key, \.surplusPreferExactUsage)
            case .localShareMacInfo: reset(key, \.localShareMacInfo); case .localUseMemory: reset(key, \.localUseMemory); case .localSyncHermesMemory: reset(key, \.localSyncHermesMemory)
            case .localUseAIProfile: reset(key, \.localUseAIProfile); case .localSharedProfileCategories: reset(key, \.localSharedProfileCategories); case .localUseAppleFoundationModels: reset(key, \.localUseAppleFoundationModels)
            case .contextAPIPromptOnAccess: reset(key, \.contextAPIPromptOnAccess); case .localApprovedFolders: reset(key, \.localApprovedFolders); case .localUseCalendar: reset(key, \.localUseCalendar)
            case .localUseReminders: reset(key, \.localUseReminders); case .localUseContacts: reset(key, \.localUseContacts); case .doorPayment: reset(key, \.doorPayment)
            case .doorModel: reset(key, \.doorModel); case .doorBlockSecrets: reset(key, \.doorBlockSecrets); case .doorTripwireHUD: reset(key, \.doorTripwireHUD)
            case .clipboardSecretGuard: reset(key, \.clipboardSecretGuard); case .doorMaskEntities: reset(key, \.doorMaskEntities); case .doorNeuralPII: reset(key, \.doorNeuralPII)
            case .doorNeuralPIIFailurePolicy: reset(key, \.doorNeuralPIIFailurePolicy); case .doorPrivateTerms: reset(key, \.doorPrivateTerms); case .localVoiceAutoSpeak: reset(key, \.localVoiceAutoSpeak)
            case .localUseDownloadedVoice: reset(key, \.localUseDownloadedVoice); case .spendGuardEnabled: reset(key, \.spendGuardEnabled); case .spendDailyLimitUSD: reset(key, \.spendDailyLimitUSD)
            case .spendMonthlyLimitUSD: reset(key, \.spendMonthlyLimitUSD); case .spendPerCallLimitUSD: reset(key, \.spendPerCallLimitUSD); case .spendAllowedNetworks: reset(key, \.spendAllowedNetworks)
            case .localReasoningEffort: reset(key, \.localReasoningEffort); case .externalLocalServerURL, .externalLocalModelID, .externalLocalServerName: reset(key, \.externalLocalSelection)
            case .smartPrivatePreset: reset(key, \.smartPrivatePreset); case .smartAutoFailover: reset(key, \.smartAutoFailover); case .servingPauseOnBattery: reset(key, \.servingPauseOnBattery)
            case .servingPauseOnHighThermal: reset(key, \.servingPauseOnHighThermal); case .servingQuietHoursEnabled: reset(key, \.servingQuietHoursEnabled); case .servingQuietStartHour: reset(key, \.servingQuietStartHour)
            case .servingQuietEndHour: reset(key, \.servingQuietEndHour); case .servingInUseComputePercent: reset(key, \.servingInUseComputePercent); case .servingInUseMaxRAMGB: reset(key, \.servingInUseMaxRAMGB)
            case .servingIdleComputePercent: reset(key, \.servingIdleComputePercent); case .servingIdleMaxRAMGB: reset(key, \.servingIdleMaxRAMGB); case .servingIdleAfterMinutes: reset(key, \.servingIdleAfterMinutes)
            case .darkbloomLocalHandoff: reset(key, \.darkbloomLocalHandoff); case .activeProjectProfileID: reset(key, \.activeProjectProfileID); case .securityProfile: reset(key, \.securityProfile); ShieldedWallet.shared.securityProfileChanged(); ZcashWallet.shared.securityProfileChanged(); NotificationCenter.default.post(name: .cloakSecurityProfileChanged, object: self)
            case .doorPaused: reset(key, \.doorPaused); case .notifyWhenReady: reset(key, \.notifyWhenReady); case .persistEncryptedKVCache: reset(key, \.persistEncryptedKVCache); case .yukonRunnerConfig: reset(key, \.yukonRunnerConfig); case .offlineSessionEnforced: reset(key, \.offlineSessionEnforced)
            case .updateChannel: reset(key, \.updateChannel); case .deviceLabel: reset(key, \.deviceLabel); case .remoteControlEnabled: reset(key, \.remoteControlEnabled)
            case .appIconStyle: reset(key, \.appIconStyle); CloakAppIconRenderer.apply(style: .dynamic)
            case .appIconVisibility: reset(key, \.appIconVisibility); case .colorSchemePreference: reset(key, \.colorSchemePreference); AppWindow.applyPresentationPreferences(settings: self)
            case .interfaceStyle: reset(key, \.interfaceStyle); case .tintWithTheme: reset(key, \.tintWithTheme); case .lightTheme: reset(key, \.lightTheme); case .darkTheme: reset(key, \.darkTheme)
            case .paneDensity: reset(key, \.paneDensity); case .sidebarBehavior: reset(key, \.sidebarBehavior); case .hiddenSpheres: reset(key, \.hiddenSpheres)
            case .notifySecurityAlerts: reset(key, \.notifySecurityAlerts); case .notifyModelDownloads: reset(key, \.notifyModelDownloads); case .notifyChatReplies: reset(key, \.notifyChatReplies); case .notifyWorkUpdates: reset(key, \.notifyWorkUpdates); case .notifySound: reset(key, \.notifySound)
            case .remoteHosts: reset(key, \.remoteHosts); case .remoteSSHAgent: reset(key, \.remoteSSHAgent)
            case .primeTeamID: reset(key, \.primeTeamID); case .primeShowGatewayModels: reset(key, \.primeShowGatewayModels)
            case .openrouterRequireZDR: reset(key, \.openrouterRequireZDR); case .openrouterAllowedHosts: reset(key, \.openrouterAllowedHosts); case .openrouterAttribution: reset(key, \.openrouterAttribution)
            case .engyRequireZDR: reset(key, \.engyRequireZDR); case .engyAllowedRegions: reset(key, \.engyAllowedRegions); case .engyRequestTOPLOC: reset(key, \.engyRequestTOPLOC); case .chutesE2EEEnabled: reset(key, \.chutesE2EEEnabled)
            case .projectProfiles, .vModel, .depositExpires, .payProvider, .compatChatModels, .veniceModel, .venicePays, .surplusModel, .surplusPays, .walletTermsVersion, .walletTermsAcceptedAt, .anonFundsTermsVersion, .anonFundsTermsAcceptedAt, .lastChatMode, .betterModelOfferClosed, .trioOnboardingClosed, .quickBarOffered, .completedCodingAgentQuickstart, .pinnedChats, .pinnedLocalModels, .lastChat, .releaseNotesSeen: break
            }
        }
    }
}
private extension String { var nilIfEmpty: String? { isEmpty ? nil : self } }
enum DoorPayment: String, CaseIterable, Identifiable, Sendable {
    case local, near, venice, surplus, tempo, zkapi
    var id: Self { self }
    var payment: Payment { switch self { case .local, .near, .zkapi: .zkapi; case .venice, .surplus, .tempo: .tempo } }
    var macRoute: Door.MacRoute { switch self { case .local: .local; case .near: .near; case .venice: .venice; case .surplus: .surplus; case .tempo: .tempo; case .zkapi: .zkapi } }
    var title: String {
        switch self {
        case .local: "Local · Free"; case .near: "NEAR AI"; case .venice: "Venice · Base USDC / Key"
        case .surplus: "Surplus · Base USDC x402 / Key"; case .tempo: "Boundless · Tempo USDC.e"; case .zkapi: "Anon Inference · Unlinkable ETH"
        }
    }
    var shortTitle: String { switch self { case .local: "Local"; case .near: "NEAR AI"; case .venice: "Venice"; case .surplus: "Surplus"; case .tempo: "Boundless"; case .zkapi: "Anon Inference" } }
    func isAllowed(in profile: SecurityProfile) -> Bool {
        switch self { case .local: true; case .zkapi: profile.allowsZkAPI; case .near: profile.allowsNear; case .venice, .surplus, .tempo: profile.allowsTokenInference }
    }
}
enum PayProvider: String, CaseIterable, Identifiable, Sendable {
    case venice, surplus, boundless, phala
    case orbioIncognito, orbioGateway, openGradientPrivate, openGradientVerified
    case primeInference, openRouter, engy, deepInfra, akashMl, chutes
    var id: Self { self }
    var isCompat: Bool { ![.venice, .surplus, .boundless, .phala].contains(self) }
    var usesOrbioTor: Bool { self == .orbioIncognito || self == .orbioGateway }
    var usesTokenTor: Bool { !isCompat || self == .openGradientPrivate || self == .openGradientVerified }
    var macRoute: Door.MacRoute {
        switch self {
        case .venice: .venice; case .surplus: .surplus; case .boundless: .tempo; case .phala: .phala
        case .orbioIncognito: .orbioIncognito; case .orbioGateway: .orbioGateway
        case .openGradientPrivate: .openGradientPrivate; case .openGradientVerified: .openGradientVerified
        case .primeInference: .primeInference; case .openRouter: .openRouter; case .engy: .engy
        case .deepInfra: .deepInfra; case .akashMl: .akashMl; case .chutes: .chutes
        }
    }
    var cloudTab: SettingsView.CloudProviderTab {
        switch self {
        case .venice: .venice; case .surplus: .surplus; case .boundless: .boundless; case .phala: .phala
        case .orbioIncognito, .orbioGateway: .orbio
        case .openGradientPrivate, .openGradientVerified: .openGradient
        case .primeInference: .primeInference; case .openRouter: .openRouter; case .engy: .engy
        case .deepInfra: .deepInfra; case .akashMl: .akashMl; case .chutes: .chutes
        }
    }
    var providerKeychain: ProviderKeychain? {
        switch self {
        case .primeInference: .prime; case .openRouter: .openrouter; case .engy: .engy
        case .deepInfra: .deepinfra; case .akashMl: .akashml; case .chutes: .chutes; case .phala: .phala
        default: nil
        }
    }
    var defaultModelID: String {
        switch self {
        case .phala: PhalaModel.defaultID
        case .orbioIncognito: "phala/deepseek/deepseek-v3.2"
        case .orbioGateway: "anthropic/claude-sonnet-4-5"
        case .openGradientPrivate, .openGradientVerified: "anthropic/claude-haiku-4-5"
        case .primeInference: "qwen/qwen3-235b-a22b-instruct-2507"
        case .openRouter: "anthropic/claude-sonnet-4"
        case .engy: "meta-llama/Llama-3.3-70B-Instruct"
        case .deepInfra: "deepseek-ai/DeepSeek-V3"
        case .akashMl: "Meta-Llama-3-3-70B-Instruct"
        case .chutes: "deepseek-ai/DeepSeek-V3-0324"
        case .venice, .surplus, .boundless: ""
        }
    }
    var title: String {
        switch self {
        case .venice: "Venice (Base USDC)"; case .surplus: "Surplus (Base USDC / Key)"; case .boundless: "Boundless (Tempo USDC.e)"; case .phala: "Phala"
        case .orbioIncognito: "Orbio Incognito (TEE)"; case .orbioGateway: "Orbio Gateway"
        case .openGradientPrivate: "OpenGradient Private (OHTTP)"; case .openGradientVerified: "OpenGradient Verified ($OPG)"
        case .primeInference: "Prime Intellect"; case .openRouter: "OpenRouter"; case .engy: "Engy"
        case .deepInfra: "DeepInfra"; case .akashMl: "AkashML"; case .chutes: "Chutes"
        }
    }
    var shortTitle: String {
        switch self {
        case .venice: "Venice"; case .surplus: "Surplus"; case .boundless: "Boundless"; case .phala: "Phala"
        case .orbioIncognito: "Orbio Incognito"; case .orbioGateway: "Orbio Gateway"
        case .openGradientPrivate: "OpenGradient Private"; case .openGradientVerified: "OpenGradient Verified"
        case .primeInference: "Prime"; case .openRouter: "OpenRouter"; case .engy: "Engy"
        case .deepInfra: "DeepInfra"; case .akashMl: "AkashML"; case .chutes: "Chutes"
        }
    }
    var pickerSubtitle: String {
        switch self {
        case .orbioIncognito: "Attested TEE · Orbio OAuth"; case .orbioGateway: "Model gateway · Orbio OAuth"
        case .openGradientPrivate: "Confidential OHTTP · Nitro TEE"; case .openGradientVerified: "Pinned TLS · Base $OPG x402"
        case .primeInference: "Prime Hosted & Gateway · API key"; case .openRouter: "Allowlisted routing · API key"
        case .engy: "ZDR & TOPLOC toggles · API key"; case .deepInfra: "Direct OpenAI host · API key"
        case .akashMl: "Direct AkashML host · API key"; case .chutes: "HTTPS serving · API key"
        case .venice: "Zero-retention"; case .surplus: "Order-book"; case .boundless: "Tempo USDC.e"; case .phala: "Verified TEE · API key"
        }
    }
}
struct SurplusChoice: Codable, Equatable, Sendable { let id: String; let name: String }
struct VeniceChoice: Codable, Equatable, Sendable { let id: String; let name: String; let tier: VeniceTier }
enum PromptRewriting: String, CaseIterable, Identifiable {
    case review, automatic, off
    var id: Self { self }
    var title: String { switch self { case .review: "Review before sending"; case .automatic: "Automatic"; case .off: "Off (reduces privacy)" } }
}
enum FreeMemory: String, CaseIterable, Identifiable {
    case twoMinutes, fiveMinutes, fifteenMinutes, oneHour, never
    var id: Self { self }
    var title: String { switch self { case .twoMinutes: "After 2 minutes"; case .fiveMinutes: "After 5 minutes"; case .fifteenMinutes: "After 15 minutes"; case .oneHour: "After 1 hour"; case .never: "Never" } }
    var after: Duration? { switch self { case .twoMinutes: .seconds(120); case .fiveMinutes: .seconds(300); case .fifteenMinutes: .seconds(900); case .oneHour: .seconds(3600); case .never: nil } }
}
struct Shortcut: Codable, Equatable {
    let keyCode: UInt32; let modifiers: UInt32; let key: String
    init?(keyCode: UInt16, flags: NSEvent.ModifierFlags, key: String) {
        let flags = flags.intersection([.command, .option, .control, .shift])
        guard !flags.intersection([.command, .option, .control]).isEmpty else { return nil }
        self.keyCode = UInt32(keyCode)
        modifiers = [(NSEvent.ModifierFlags.command, cmdKey), (.option, optionKey), (.control, controlKey), (.shift, shiftKey)].reduce(0) { flags.contains($1.0) ? $0 | UInt32($1.1) : $0 }
        self.key = Self.names[Int(keyCode)] ?? key.uppercased()
    }
    init?(_ event: NSEvent) { self.init(keyCode: event.keyCode, flags: event.modifierFlags, key: event.characters(byApplyingModifiers: []) ?? "") }
    var title: String { [(controlKey, "⌃"), (optionKey, "⌥"), (shiftKey, "⇧"), (cmdKey, "⌘")].filter { modifiers & UInt32($0.0) != 0 }.map(\.1).joined() + key }
    static let optionSpace = Shortcut(keyCode: UInt16(kVK_Space), flags: [.option], key: " ")!
    static let commandShiftK = Shortcut(keyCode: UInt16(kVK_ANSI_K), flags: [.command, .shift], key: "K")!
    private static let names: [Int: String] = [
        kVK_Space: "Space", kVK_Return: "↩", kVK_Tab: "⇥", kVK_Delete: "⌫", kVK_ForwardDelete: "⌦", kVK_Escape: "⎋",
        kVK_LeftArrow: "←", kVK_RightArrow: "→", kVK_UpArrow: "↑", kVK_DownArrow: "↓", kVK_Home: "↖", kVK_End: "↘", kVK_PageUp: "⇞", kVK_PageDown: "⇟",
        kVK_F1: "F1", kVK_F2: "F2", kVK_F3: "F3", kVK_F4: "F4", kVK_F5: "F5", kVK_F6: "F6", kVK_F7: "F7", kVK_F8: "F8", kVK_F9: "F9", kVK_F10: "F10", kVK_F11: "F11", kVK_F12: "F12",
    ]
}
@MainActor
enum LoginItem {
    enum Stage: Equatable {
        case on, off, needsApproval, refused(adding: Bool)
        var isOn: Bool { self == .on || self == .refused(adding: false) }
        var words: String? {
            switch self {
            case .on, .off: nil
            case .needsApproval: "Needs your approval in Login Items."
            case .refused(adding: true): "macOS didn't add Cloak to Login Items."
            case .refused(adding: false): "macOS didn't take Cloak out of Login Items."
            }
        }
    }
    static var stage: Stage { known ?? .off }
    private static var known: Stage?
    static func fresh() async -> Stage { let s = await Self.ask(); known = s; return s }
    private static func read() -> Stage { let s = asked; known = s; return s }
    @concurrent private static func ask() async -> Stage { asked }
    private nonisolated static var asked: Stage { switch SMAppService.mainApp.status { case .enabled: .on; case .requiresApproval: .needsApproval; default: .off } }
    static func set(_ on: Bool) -> Stage {
        do { try on ? SMAppService.mainApp.register() : SMAppService.mainApp.unregister() } catch {
            Logger(subsystem: "sh.regents.cloak.app", category: "app").error("cannot change the login item: \(String(describing: error), privacy: .public)")
        }
        return switch (read(), on) { case (.off, true): .refused(adding: true); case (.on, false): .refused(adding: false); case (let now, _): now }
    }
    static func openSettings() { SMAppService.openSystemSettingsLoginItems() }
}

enum UpdateChannel: String, CaseIterable, Identifiable, Sendable {
    case stable, beta
    var id: Self { self }
    var title: String { self == .stable ? "Stable" : "Beta" }
    var summary: String { self == .stable ? "Releases for everyone." : "Early previews with new models and features." }
    var detail: String { self == .stable ? "Checks the public release feed. Switching back to Stable keeps your installed version until a newer public update is available." : "Checks a separate feed for beta releases. You can switch back to Stable at any time." }
}
enum CloakAppIconStyle: String, CaseIterable, Identifiable, Sendable {
    case dynamic, classic, stealth, obsidian
    var id: Self { self }
    var title: String { switch self { case .dynamic: "Cloak"; case .classic: "Bright"; case .stealth: "Stealth"; case .obsidian: "Obsidian" } }
    var subtitle: String? { self == .dynamic ? "Default" : nil }
}
enum AppIconVisibility: String, CaseIterable, Identifiable, Sendable {
    case dockAndMenuBar, menuBarOnly, dockOnly
    var id: Self { self }
    var title: String { switch self { case .dockAndMenuBar: "Dock and menu bar"; case .menuBarOnly: "Menu bar only"; case .dockOnly: "Dock only" } }
}
enum ColorSchemePreference: String, CaseIterable, Identifiable, Sendable {
    case auto, light, dark
    var id: Self { self }
    var title: String { switch self { case .auto: "Auto"; case .light: "Light"; case .dark: "Dark" } }
    var nsAppearance: NSAppearance? { switch self { case .auto: nil; case .light: NSAppearance(named: .aqua); case .dark: NSAppearance(named: .darkAqua) } }
}
enum InterfaceStyle: String, CaseIterable, Identifiable, Sendable {
    case classic, glass
    var id: Self { self }
    var title: String { self == .classic ? "Classic" : "Glass" }
}
enum PaneDensity: String, CaseIterable, Identifiable, Sendable {
    case comfortable, compact
    var id: Self { self }
    var title: String { self == .comfortable ? "Comfortable" : "Compact" }
    var symbol: String { self == .comfortable ? "square.grid.2x2" : "rectangle.split.2x2" }
}
enum SidebarBehavior: String, CaseIterable, Identifiable, Sendable {
    case alwaysShow, autoCollapse
    var id: Self { self }
    var title: String { self == .alwaysShow ? "Always show" : "Collapse when narrow" }
}
enum CloakSurfaceTheme: String, CaseIterable, Identifiable, Sendable {
    case neutral, warmPaper, coastalLinen, highContrast, abyssalSlate, warmCharcoal, oledMidnight
    var id: Self { self }
    static let lightOptions: [Self] = [.neutral, .warmPaper, .coastalLinen, .highContrast]
    static let darkOptions: [Self] = [.neutral, .abyssalSlate, .warmCharcoal, .oledMidnight]
    var title: String {
        switch self {
        case .neutral: "Default"; case .warmPaper: "Warm Paper"; case .coastalLinen: "Coastal Linen"; case .highContrast: "Alpine Crisp"
        case .abyssalSlate: "Abyssal Slate"; case .warmCharcoal: "Warm Charcoal"; case .oledMidnight: "OLED Midnight"
        }
    }
    var previewCanvas: (r: Double, g: Double, b: Double) {
        switch self {
        case .neutral: (0.96, 0.96, 0.97); case .warmPaper: (0.98, 0.95, 0.89); case .coastalLinen: (0.94, 0.96, 0.97); case .highContrast: (1.0, 1.0, 1.0)
        case .abyssalSlate: (0.07, 0.11, 0.16); case .warmCharcoal: (0.13, 0.11, 0.10); case .oledMidnight: (0.04, 0.04, 0.05)
        }
    }
    var darkDefaultCanvas: (r: Double, g: Double, b: Double) { self == .neutral ? (0.11, 0.12, 0.14) : previewCanvas }
    var accentRGB: (r: Double, g: Double, b: Double) {
        switch self {
        case .neutral: (0.08, 0.49, 0.98); case .warmPaper: (0.82, 0.39, 0.19); case .coastalLinen: (0.08, 0.56, 0.62); case .highContrast: (0.12, 0.42, 0.92)
        case .abyssalSlate: (0.16, 0.78, 0.62); case .warmCharcoal: (0.92, 0.60, 0.22); case .oledMidnight: (0.36, 0.62, 1.0)
        }
    }
}
enum RemoteSSHAgent: String, CaseIterable, Identifiable, Sendable {
    case system, none
    var id: Self { self }
    var title: String { self == .system ? "System" : "Disabled" }
}
struct RemoteHost: Codable, Equatable, Identifiable, Sendable {
    enum Kind: String, Codable, CaseIterable, Identifiable, Sendable {
        case http, https, ssh
        var id: Self { self }
        var title: String { rawValue.uppercased() }
    }
    var id = UUID(); var name: String; var address: String; var kind: Kind; var enabled = true
    var lastModelCount: Int?; var lastModelID: String?; var lastCheckedAt: Date?
    var normalizedURL: URL? {
        let trimmed = address.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        if trimmed.contains("://") { return URL(string: trimmed) }
        return URL(string: "\(kind == .ssh ? "ssh" : kind.rawValue)://\(trimmed)")
    }
}
