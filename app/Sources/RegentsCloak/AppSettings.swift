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
        case boundlessRail, baseModel, sepoliaModel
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
        case externalLocalServerName, externalLocalEngine, externalLocalSupportsVideo
        case customLocalServerEndpoints, smartPrivatePreset, smartAutoFailover
        case servingPauseOnBattery, servingPauseOnHighThermal, servingQuietHoursEnabled
        case servingQuietStartHour, servingQuietEndHour, servingInUseComputePercent
        case servingInUseMaxRAMGB, servingIdleComputePercent, servingIdleMaxRAMGB
        case servingIdleAfterMinutes, darkbloomLocalHandoff, projectProfiles
        case activeProjectProfileID, securityProfile, doorPaused, lastChatMode
        case betterModelOfferClosed, trioOnboardingClosed, notifyWhenReady, quickBarOffered
        case completedCodingAgentQuickstart, pinnedChats, lastChat, releaseNotesSeen
        case pinnedLocalModels, persistEncryptedKVCache, yukonRunnerConfig, offlineSessionEnforced, compatChatModels
        case updateChannel, deviceLabel, remoteControlEnabled, appIconVisibility
        case colorSchemePreference, interfaceStyle, tintWithTheme, lightTheme, darkTheme
        case paneDensity, sidebarBehavior, hiddenSpheres, pinnedSphereApps
        case notifySecurityAlerts, notifyModelDownloads, notifyChatReplies, notifyWorkUpdates, notifySound
        case remoteHosts, remoteSSHAgent
        case primeTor, primeTeamID, primeShowGatewayModels, openrouterRequireZDR, openrouterAllowedHosts, openrouterAttribution, malibuAttribution
        case engyRequireZDR, engyAllowedRegions, engyRequestTOPLOC, chutesE2EEEnabled
        case lastIMDSection
        case pearlResidency, pearlCustomBaseURL, pearlStorePrompts, pearlTor
        case blackthornConnectionMode, blackthornPort, blackthornTor, blackthornRequireAttestation
        case grayRoutingMode, grayTrustedHosts, grayExcludeRelayChanges, grayViaTor, grayPinRef
        case preferredMlxEngine, configuredCloudModels
        case showAgentTooltips
        case paranoidModeEnabled, paranoidSavedProfile, paranoidSavedTokenTor, paranoidSavedCover
        case paranoidSavedNeverReword, paranoidSavedReview, paranoidSavedBoundlessAttribution, paranoidSavedDoorPayment
        case cloudAgentRoute, cloudAgentRoutingEnabled, cloudSavedDoorPayment, cloudSuspendedAppIDs
        case cloudWaterfallRoutes, cloudWaterfallTiers, cloudWaterfallLocalFallback
        case cloudWaterfallWeights, cloudWaterfallDisabledRoutes
        case cloudWaterfallMode, cloudSessionAffinity, cloudSessionAffinityMinutes
        case doorGatewayPolicy, routingBudgetAlphaPct, nimbusLocalOffload
        case localSpeculativeStrategy, kvSpillSsdReadMbS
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
    @ObservationIgnored private var projectProfilesCache: (Data, [ProjectProfile])?
    @ObservationIgnored private var decodedCache: [String: Any?] = [:]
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
        access(keyPath: kp)
        if let entry = decodedCache[key] {
            return entry as? T
        }
        let decoded = defaults.data(forKey: key).flatMap { try? JSONDecoder().decode(T.self, from: $0) }
        decodedCache[key] = decoded
        return decoded
    }
    private func writeCodable<T: Encodable>(_ kp: KeyPath<AppSettings, T?>, key: String, _ value: T?) {
        withMutation(keyPath: kp) {
            decodedCache[key] = value
            if let value, let data = try? JSONEncoder().encode(value) { defaults.set(data, forKey: key) } else { defaults.removeObject(forKey: key) }
        }
    }
    private func reset<T>(_ key: Key, _ kp: KeyPath<AppSettings, T>) {
        withMutation(keyPath: kp) {
            decodedCache.removeValue(forKey: key.rawValue)
            defaults.removeObject(forKey: key.rawValue)
        }
    }
    // MARK: - Core & Security Profile
    var freeMemory: FreeMemory { get { read(\.freeMemory, Self.freeMemory(in:)) } set { write(\.freeMemory, .freeMemory, newValue.rawValue) } }
    nonisolated static func freeMemory(in defaults: UserDefaults) -> FreeMemory {
        defaults.string(forKey: Key.freeMemory.rawValue).flatMap(FreeMemory.init) ?? defaultFreeMemory
    }
    var shortcut: Shortcut? {
        get {
            access(keyPath: \.shortcut)
            let k = Key.shortcut.rawValue
            if let entry = decodedCache[k] { return entry as? Shortcut }
            let decoded = defaults.data(forKey: k).flatMap { try? PropertyListDecoder().decode(Shortcut.self, from: $0) }
            decodedCache[k] = decoded
            return decoded
        }
        set {
            withMutation(keyPath: \.shortcut) {
                decodedCache[Key.shortcut.rawValue] = newValue
                defaults.set(try! newValue.map(PropertyListEncoder().encode), forKey: Key.shortcut.rawValue)
            }
        }
    }
    var doorPort: UInt16 {
        access(keyPath: \.doorPort)
        return (defaults.object(forKey: Key.doorPort.rawValue) as? Int).flatMap(UInt16.init(exactly:)) ?? Self.defaultDoorPort
    }
    var neverReword: Bool {
        get {
            access(keyPath: \.neverReword)
            return (paranoidModeEnabled || securityProfile.enforcesPromptRewriting) ? false : defaults.bool(forKey: Key.neverReword.rawValue)
        }
        set {
            let effective = (paranoidModeEnabled || securityProfile.enforcesPromptRewriting) ? false : newValue
            write(\.neverReword, .neverReword, effective)
            if effective { review = false }
        }
    }
    var cover: Bool {
        get {
            access(keyPath: \.cover)
            return (paranoidModeEnabled || securityProfile.enforcesTorAndCover) ? true : (defaults.object(forKey: Key.cover.rawValue) as? Bool ?? true)
        }
        set {
            write(\.cover, .cover, (paranoidModeEnabled || securityProfile.enforcesTorAndCover) ? true : newValue)
        }
    }
    var paranoidModeEnabled: Bool {
        get { read(\.paranoidModeEnabled, Self.paranoidModeEnabled(in:)) }
        set {
            let currentlyEnabled = Self.paranoidModeEnabled(in: defaults)
            if newValue {
                if !currentlyEnabled {
                    defaults.set(Self.securityProfile(in: defaults).rawValue, forKey: Key.paranoidSavedProfile.rawValue)
                    defaults.set(defaults.object(forKey: Key.tokenTor.rawValue) as? Bool ?? Self.defaultTokenTor, forKey: Key.paranoidSavedTokenTor.rawValue)
                    defaults.set(defaults.object(forKey: Key.cover.rawValue) as? Bool ?? true, forKey: Key.paranoidSavedCover.rawValue)
                    defaults.set(defaults.bool(forKey: Key.neverReword.rawValue), forKey: Key.paranoidSavedNeverReword.rawValue)
                    defaults.set(defaults.object(forKey: Key.review.rawValue) as? Bool ?? true, forKey: Key.paranoidSavedReview.rawValue)
                    defaults.set(defaults.bool(forKey: Key.boundlessAttribution.rawValue), forKey: Key.paranoidSavedBoundlessAttribution.rawValue)
                    defaults.set(Self.doorPayment(in: defaults).rawValue, forKey: Key.paranoidSavedDoorPayment.rawValue)
                }
                write(\.paranoidModeEnabled, .paranoidModeEnabled, true)
                write(\.securityProfile, .securityProfile, SecurityProfile.anonCloud.rawValue)
                write(\.tokenTor, .tokenTor, true)
                write(\.cover, .cover, true)
                write(\.neverReword, .neverReword, false)
                write(\.review, .review, true)
                write(\.boundlessAttribution, .boundlessAttribution, false)
                if !doorPayment.isAllowed(in: .anonCloud) { doorPayment = .zkapi }
                PrivateFundsLifecycle.shared.handleSecurityOrProfileChange(reason: .securityProfileChanged) {
                    AppDelegate.current?.mainSelection.privateRail = .defaultRail
                }
                NotificationCenter.default.post(name: .cloakSecurityProfileChanged, object: nil)
            } else {
                write(\.paranoidModeEnabled, .paranoidModeEnabled, false)
                if currentlyEnabled,
                   let savedProfileRaw = defaults.string(forKey: Key.paranoidSavedProfile.rawValue),
                   let savedProfile = SecurityProfile(rawValue: savedProfileRaw) {
                    let savedTokenTor = defaults.object(forKey: Key.paranoidSavedTokenTor.rawValue) as? Bool ?? Self.defaultTokenTor
                    let savedCover = defaults.object(forKey: Key.paranoidSavedCover.rawValue) as? Bool ?? true
                    let savedNeverReword = defaults.bool(forKey: Key.paranoidSavedNeverReword.rawValue)
                    let savedReview = defaults.object(forKey: Key.paranoidSavedReview.rawValue) as? Bool ?? true
                    let savedBoundless = defaults.bool(forKey: Key.paranoidSavedBoundlessAttribution.rawValue)
                    let savedDoorPayment = defaults.string(forKey: Key.paranoidSavedDoorPayment.rawValue).flatMap(DoorPayment.init)
                    for savedKey in [
                        Key.paranoidSavedProfile, Key.paranoidSavedTokenTor, Key.paranoidSavedCover,
                        Key.paranoidSavedNeverReword, Key.paranoidSavedReview, Key.paranoidSavedBoundlessAttribution,
                        Key.paranoidSavedDoorPayment,
                    ] {
                        defaults.removeObject(forKey: savedKey.rawValue)
                    }
                    write(\.securityProfile, .securityProfile, savedProfile.rawValue)
                    write(\.tokenTor, .tokenTor, savedProfile.enforcesTorAndCover ? true : savedTokenTor)
                    write(\.cover, .cover, savedProfile.enforcesTorAndCover ? true : savedCover)
                    write(\.neverReword, .neverReword, savedProfile.enforcesPromptRewriting ? false : savedNeverReword)
                    write(\.review, .review, savedNeverReword && !savedProfile.enforcesPromptRewriting ? false : savedReview)
                    write(\.boundlessAttribution, .boundlessAttribution, savedProfile.allowsBoundlessAttribution ? savedBoundless : false)
                    if let savedDoorPayment {
                        let restoredPayment: DoorPayment = savedDoorPayment.isAllowed(in: savedProfile)
                            ? savedDoorPayment
                            : (savedProfile == .localOnly ? .local : .zkapi)
                        write(\.doorPayment, .doorPayment, restoredPayment.rawValue)
                    }
                    PrivateFundsLifecycle.shared.handleSecurityOrProfileChange(reason: .securityProfileChanged) {
                        AppDelegate.current?.mainSelection.privateRail = .defaultRail
                    }
                    NotificationCenter.default.post(name: .cloakSecurityProfileChanged, object: nil)
                }
            }
        }
    }
    nonisolated static func paranoidModeEnabled(in defaults: UserDefaults) -> Bool {
        defaults.bool(forKey: Key.paranoidModeEnabled.rawValue)
    }
    var securityProfile: SecurityProfile {
        get { read(\.securityProfile, Self.securityProfile(in:)) }
        set {
            let applied: SecurityProfile = paranoidModeEnabled ? .anonCloud : newValue
            write(\.securityProfile, .securityProfile, applied.rawValue)
            PrivateFundsLifecycle.shared.handleSecurityOrProfileChange(reason: .securityProfileChanged) {
                AppDelegate.current?.mainSelection.privateRail = .defaultRail
            }
            switch applied {
            case .localOnly:
                doorPayment = .local
                boundlessAttribution = false
                cloudAgentRoutingEnabled = false
            case .anonCloud:
                cover = true; neverReword = false; boundlessAttribution = false
                if !doorPayment.isAllowed(in: .anonCloud) { doorPayment = .zkapi }
                if cloudAgentRoutingEnabled && Self.doorRouteRefusal(for: cloudAgentRoute, in: defaults) != nil {
                    cloudAgentRoutingEnabled = false
                }
            case .privateCloud: break
            }
            NotificationCenter.default.post(name: .cloakSecurityProfileChanged, object: nil)
        }
    }
    var effectiveSecurityProfile: SecurityProfile {
        if offlineSessionEnforced { return .localOnly }
        if paranoidModeEnabled { return .anonCloud }
        return securityProfile
    }
    nonisolated static func securityProfile(in defaults: UserDefaults) -> SecurityProfile {
        if paranoidModeEnabled(in: defaults) { return .anonCloud }
        return defaults.string(forKey: Key.securityProfile.rawValue).flatMap(SecurityProfile.init(rawValue:)) ?? (Places.isWalletPreview ? .localOnly : .privateCloud)
    }
    nonisolated static func effectiveSecurityProfile(in defaults: UserDefaults) -> SecurityProfile {
        if defaults.bool(forKey: Key.offlineSessionEnforced.rawValue) { return .localOnly }
        if paranoidModeEnabled(in: defaults) { return .anonCloud }
        return securityProfile(in: defaults)
    }
    var doorPaused: Bool { get { read(\.doorPaused, Self.doorPaused(in:)) } set { write(\.doorPaused, .doorPaused, newValue) } }
    nonisolated static func doorPaused(in defaults: UserDefaults) -> Bool { defaults.object(forKey: Key.doorPaused.rawValue) as? Bool ?? Places.isWalletPreview }
    nonisolated static func doorRouteRefusal(for route: Door.MacRoute, in defaults: UserDefaults) -> String? {
        if route != .local, offlineSessionEnforced(in: defaults) {
            return "Strict Offline Session is active — only Local models are allowed until you end the offline session."
        }
        let profile = effectiveSecurityProfile(in: defaults)
        return switch route {
        case .local: nil
        case .zkapi: profile.allowsZkAPI ? nil : profile.refusalMessage(for: "Anon Inference")
        case .near: profile.allowsNear ? nil : profile.refusalMessage(for: "NEAR AI")
        case .venice: profile.allowsTokenInference ? nil : profile.refusalMessage(for: "Venice")
        case .surplus: profile.allowsTokenInference ? nil : profile.refusalMessage(for: "Surplus")
        case .tempo, .boundlessX402, .boundlessKey: profile.allowsTokenInference ? nil : profile.refusalMessage(for: "Boundless")
        case .primeInference, .openRouter, .engy, .deepInfra, .akashMl, .malibu, .antseed, .chutes,
             .orbioIncognito, .orbioGateway, .openGradientPrivate, .openGradientVerified, .phala, .pearl, .blackthorn, .gray:
            profile.allowsTokenInference ? nil : profile.refusalMessage(for: route.providerName)
        }
    }
    var review: Bool {
        get {
            if paranoidModeEnabled { access(keyPath: \.review); return true }
            return neverReword ? false : bool(\.review, .review, default: true)
        }
        set {
            let effective = paranoidModeEnabled ? true : newValue
            write(\.review, .review, effective)
            if effective { neverReword = false }
        }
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
    var tokenTor: Bool {
        get {
            if paranoidModeEnabled || securityProfile.enforcesTorAndCover { access(keyPath: \.tokenTor); return true }
            return bool(\.tokenTor, .tokenTor, default: Self.defaultTokenTor)
        }
        set { write(\.tokenTor, .tokenTor, (paranoidModeEnabled || securityProfile.enforcesTorAndCover) ? true : newValue) }
    }
    var orbioTor: Bool { get { bool(\.orbioTor, .orbioTor) } set { write(\.orbioTor, .orbioTor, newValue) } }
    var primeTor: Bool { get { bool(\.primeTor, .primeTor) } set { write(\.primeTor, .primeTor, newValue) } }
    var primeTeamID: String { get { string(\.primeTeamID, .primeTeamID) } set { write(\.primeTeamID, .primeTeamID, newValue.trimmingCharacters(in: .whitespacesAndNewlines)) } }
    var primeShowGatewayModels: Bool { get { bool(\.primeShowGatewayModels, .primeShowGatewayModels, default: true) } set { write(\.primeShowGatewayModels, .primeShowGatewayModels, newValue) } }
    var openrouterRequireZDR: Bool { get { bool(\.openrouterRequireZDR, .openrouterRequireZDR) } set { write(\.openrouterRequireZDR, .openrouterRequireZDR, newValue) } }
    var openrouterAllowedHosts: [String] { get { access(keyPath: \.openrouterAllowedHosts); return defaults.stringArray(forKey: Key.openrouterAllowedHosts.rawValue) ?? [] } set { write(\.openrouterAllowedHosts, .openrouterAllowedHosts, newValue) } }
    var openrouterAttribution: Bool { get { bool(\.openrouterAttribution, .openrouterAttribution) } set { write(\.openrouterAttribution, .openrouterAttribution, newValue) } }
    var malibuAttribution: Bool {
        get { read(\.malibuAttribution, Self.malibuAttribution(in:)) }
        set { write(\.malibuAttribution, .malibuAttribution, securityProfile.allowsTokenInference ? newValue : false) }
    }
    nonisolated static func malibuAttribution(in defaults: UserDefaults) -> Bool {
        effectiveSecurityProfile(in: defaults).allowsTokenInference && defaults.bool(forKey: Key.malibuAttribution.rawValue)
    }
    var engyRequireZDR: Bool { get { bool(\.engyRequireZDR, .engyRequireZDR, default: true) } set { write(\.engyRequireZDR, .engyRequireZDR, newValue) } }
    var engyAllowedRegions: [String] { get { access(keyPath: \.engyAllowedRegions); return defaults.stringArray(forKey: Key.engyAllowedRegions.rawValue) ?? [] } set { write(\.engyAllowedRegions, .engyAllowedRegions, newValue) } }
    var engyRequestTOPLOC: Bool { get { bool(\.engyRequestTOPLOC, .engyRequestTOPLOC) } set { write(\.engyRequestTOPLOC, .engyRequestTOPLOC, newValue) } }
    var chutesE2EEEnabled: Bool { get { bool(\.chutesE2EEEnabled, .chutesE2EEEnabled) } set { write(\.chutesE2EEEnabled, .chutesE2EEEnabled, newValue) } }
    var pearlResidency: String { get { string(\.pearlResidency, .pearlResidency, default: PearlResidency.global.rawValue) } set { write(\.pearlResidency, .pearlResidency, newValue) } }
    var pearlCustomBaseURL: String { get { string(\.pearlCustomBaseURL, .pearlCustomBaseURL) } set { write(\.pearlCustomBaseURL, .pearlCustomBaseURL, newValue.trimmingCharacters(in: .whitespacesAndNewlines)) } }
    var pearlStorePrompts: String { get { string(\.pearlStorePrompts, .pearlStorePrompts, default: PearlStorePromptsPosture.unknownUserDeclared.rawValue) } set { write(\.pearlStorePrompts, .pearlStorePrompts, newValue) } }
    var pearlTor: Bool { get { bool(\.pearlTor, .pearlTor) } set { write(\.pearlTor, .pearlTor, newValue) } }
    var blackthornConnectionMode: String {
        get {
            read(\.blackthornConnectionMode) { d in
                let raw = (d.string(forKey: Key.blackthornConnectionMode.rawValue) ?? "")
                    .trimmingCharacters(in: .whitespacesAndNewlines)
                return raw == "localBridge" ? "localBridge" : "directCvm"
            }
        }
        set {
            let safe = newValue == "localBridge" ? "localBridge" : "directCvm"
            write(\.blackthornConnectionMode, .blackthornConnectionMode, safe)
        }
    }
    var blackthornPort: Int {
        get {
            read(\.blackthornPort) { d in
                let v = d.integer(forKey: Key.blackthornPort.rawValue)
                return v >= 1024 && v <= 65535 ? v : 8000
            }
        }
        set {
            let safe = (newValue >= 1024 && newValue <= 65535) ? newValue : 8000
            write(\.blackthornPort, .blackthornPort, safe)
        }
    }
    var blackthornTor: Bool {
        get { bool(\.blackthornTor, .blackthornTor) }
        set { write(\.blackthornTor, .blackthornTor, newValue) }
    }
    var blackthornRequireAttestation: Bool {
        get { bool(\.blackthornRequireAttestation, .blackthornRequireAttestation, default: true) }
        set { write(\.blackthornRequireAttestation, .blackthornRequireAttestation, newValue) }
    }
    var grayRoutingMode: String {
        get { string(\.grayRoutingMode, .grayRoutingMode, default: "standard") }
        set { write(\.grayRoutingMode, .grayRoutingMode, newValue.trimmingCharacters(in: .whitespacesAndNewlines)) }
    }
    var grayTrustedHosts: Bool {
        get { bool(\.grayTrustedHosts, .grayTrustedHosts, default: true) }
        set { write(\.grayTrustedHosts, .grayTrustedHosts, newValue) }
    }
    var grayExcludeRelayChanges: Bool {
        get { bool(\.grayExcludeRelayChanges, .grayExcludeRelayChanges) }
        set { write(\.grayExcludeRelayChanges, .grayExcludeRelayChanges, newValue) }
    }
    var grayViaTor: Bool {
        get { bool(\.grayViaTor, .grayViaTor) }
        set { write(\.grayViaTor, .grayViaTor, newValue) }
    }
    var grayPinRef: String {
        get { string(\.grayPinRef, .grayPinRef) }
        set {
            let trimmed = newValue.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            write(\.grayPinRef, .grayPinRef, trimmed)
        }
    }
    var boundlessAttribution: Bool {
        get { read(\.boundlessAttribution, Self.boundlessAttribution(in:)) }
        set { write(\.boundlessAttribution, .boundlessAttribution, securityProfile.allowsBoundlessAttribution ? newValue : false) }
    }
    nonisolated static func boundlessAttribution(in defaults: UserDefaults) -> Bool {
        effectiveSecurityProfile(in: defaults).allowsBoundlessAttribution && defaults.bool(forKey: Key.boundlessAttribution.rawValue)
    }
    var nearShareTraces: Bool { get { bool(\.nearShareTraces, .nearShareTraces) } set { write(\.nearShareTraces, .nearShareTraces, newValue) } }
    var proofFreshness: ProofFreshness {
        get { access(keyPath: \.proofFreshness); return (defaults.object(forKey: Key.proofFreshness.rawValue) as? Int).flatMap(ProofFreshness.init) ?? Self.defaultProofFreshness }
        set { write(\.proofFreshness, .proofFreshness, newValue.rawValue) }
    }
    var answerModel: String? { get { optString(\.answerModel, .answerModel) } set { write(\.answerModel, .answerModel, newValue) } }
    var lastChatMode: String? { get { optString(\.lastChatMode, .lastChatMode) } set { write(\.lastChatMode, .lastChatMode, newValue) } }
    var lastIMDSection: String? { get { optString(\.lastIMDSection, .lastIMDSection) } set { write(\.lastIMDSection, .lastIMDSection, newValue) } }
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
    var effectiveRemoteControlEnabled: Bool { effectiveSecurityProfile.allowsCloudIntegrations && remoteControlEnabled }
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
    var pinnedSphereApps: Set<String> {
        get { access(keyPath: \.pinnedSphereApps); return Set(defaults.stringArray(forKey: Key.pinnedSphereApps.rawValue) ?? []) }
        set { write(\.pinnedSphereApps, .pinnedSphereApps, Array(newValue).sorted()) }
    }
    func isSphereAppPinned(_ appKey: String) -> Bool { pinnedSphereApps.contains(appKey) }
    func toggleSphereAppPin(_ appKey: String) {
        var next = pinnedSphereApps
        if next.contains(appKey) { next.remove(appKey) } else { next.insert(appKey) }
        pinnedSphereApps = next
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
    func togglePinnedLocalModel(_ id: String) {
        var list = pinnedLocalModels
        if let idx = list.firstIndex(of: id) { list.remove(at: idx) } else { list.append(id) }
        pinnedLocalModels = list
    }
    /// Cloud `"<provider>:<modelID>"` keys whose first-selection serving choice has been confirmed.
    var configuredCloudModels: [String] {
        get { access(keyPath: \.configuredCloudModels); return defaults.stringArray(forKey: Key.configuredCloudModels.rawValue) ?? [] }
        set { write(\.configuredCloudModels, .configuredCloudModels, (Array(NSOrderedSet(array: newValue)) as? [String]) ?? newValue) }
    }
    func hasConfiguredCloudModel(provider: String, modelID: String) -> Bool {
        let key = "\(provider.lowercased())::\(modelID)"
        return configuredCloudModels.contains(key)
    }
    func markCloudModelConfigured(provider: String, modelID: String) {
        let key = "\(provider.lowercased())::\(modelID)"
        var list = configuredCloudModels
        guard !list.contains(key) else { return }
        list.append(key)
        if list.count > 400 { list.removeFirst(list.count - 400) }
        configuredCloudModels = list
    }
    var persistEncryptedKVCache: Bool {
        get { bool(\.persistEncryptedKVCache, .persistEncryptedKVCache, default: false) }
        set { write(\.persistEncryptedKVCache, .persistEncryptedKVCache, newValue) }
    }
    var offlineSessionEnforced: Bool {
        get { read(\.offlineSessionEnforced, Self.offlineSessionEnforced(in:)) }
        set {
            write(\.offlineSessionEnforced, .offlineSessionEnforced, newValue)
            NotificationCenter.default.post(name: .cloakSecurityProfileChanged, object: nil)
            PrivateFundsLifecycle.shared.handleSecurityOrProfileChange(reason: .offlineEnforced) {
                AppDelegate.current?.mainSelection.privateRail = .defaultRail
            }
        }
    }
    nonisolated static func offlineSessionEnforced(in defaults: UserDefaults) -> Bool { defaults.bool(forKey: Key.offlineSessionEnforced.rawValue) }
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
    var preferredMlxEngine: ManagedMlxEnginePreference {
        get { raw(\.preferredMlxEngine, .preferredMlxEngine, default: .vmlxWorker) }
        set { write(\.preferredMlxEngine, .preferredMlxEngine, newValue.rawValue) }
    }
    var showAgentTooltips: Bool {
        get { bool(\.showAgentTooltips, .showAgentTooltips, default: false) }
        set { write(\.showAgentTooltips, .showAgentTooltips, newValue) }
    }
    struct ExternalLocalSelection: Equatable, Sendable {
        let serverName: String
        let baseURL: URL
        let modelID: String
        let supportsVideo: Bool
        var displayName: String {
            DiscoveredLocalModel.cleanDisplayName(for: modelID)
        }
    }
    var externalLocalSelection: ExternalLocalSelection? { read(\.externalLocalSelection, Self.externalLocalSelection(in:)) }
    var customLocalServerEndpoints: [String] {
        get { access(keyPath: \.customLocalServerEndpoints); return defaults.stringArray(forKey: Key.customLocalServerEndpoints.rawValue) ?? [] }
        set {
            let cleaned = newValue.compactMap {
                URL(string: $0).flatMap(LocalServerDiscovery.numericLoopbackURL)?
                    .absoluteString.trimmingCharacters(in: CharacterSet(charactersIn: "/"))
            }
            let unique = (Array(NSOrderedSet(array: cleaned)) as? [String]) ?? cleaned
            write(\.customLocalServerEndpoints, .customLocalServerEndpoints, Array(unique.prefix(8)))
        }
    }
    @discardableResult
    func addCustomLocalServerEndpoint(_ raw: String) -> Bool {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return false }
        let candidate = (trimmed.hasPrefix("http://") || trimmed.hasPrefix("https://")) ? trimmed : "http://\(trimmed)"
        guard let url = URL(string: candidate), let numeric = LocalServerDiscovery.numericLoopbackURL(url) else { return false }
        let canonical = numeric.absoluteString.trimmingCharacters(in: CharacterSet(charactersIn: "/"))
        var list = customLocalServerEndpoints
        if list.contains(canonical) { return true }
        guard list.count < 8 else { return false }
        list.append(canonical)
        customLocalServerEndpoints = list
        return true
    }
    func removeCustomLocalServerEndpoint(_ endpoint: String) {
        customLocalServerEndpoints = customLocalServerEndpoints.filter { $0 != endpoint }
    }
    func selectExternalLocal(_ model: DiscoveredLocalModel?) {
        withMutation(keyPath: \.externalLocalSelection) {
            if let model, LocalServerDiscovery.isLoopback(model.baseURL) {
                defaults.set(model.baseURL.absoluteString, forKey: Key.externalLocalServerURL.rawValue)
                defaults.set(model.modelID, forKey: Key.externalLocalModelID.rawValue)
                defaults.set(model.server.rawValue, forKey: Key.externalLocalEngine.rawValue)
                defaults.set(model.supportsVideo, forKey: Key.externalLocalSupportsVideo.rawValue)
                defaults.removeObject(forKey: Key.externalLocalServerName.rawValue)
            } else {
                let keys: [Key] = [
                    .externalLocalServerURL,
                    .externalLocalModelID,
                    .externalLocalServerName,
                    .externalLocalEngine,
                    .externalLocalSupportsVideo,
                ]
                for k in keys {
                    defaults.removeObject(forKey: k.rawValue)
                }
            }
        }
    }
    nonisolated static func externalLocalSelection(in defaults: UserDefaults) -> ExternalLocalSelection? {
        guard let urlText = defaults.string(forKey: Key.externalLocalServerURL.rawValue),
              let url = URL(string: urlText), LocalServerDiscovery.isLoopback(url),
              let modelID = defaults.string(forKey: Key.externalLocalModelID.rawValue), !modelID.isEmpty
        else { return nil }
        // Older versions used TensorFold as the fallback for every unrecognized server.
        let legacy = defaults.string(forKey: Key.externalLocalServerName.rawValue)
        let name = defaults.string(forKey: Key.externalLocalEngine.rawValue) ?? (legacy == "TensorFold" ? nil : legacy)
        let resolvedName = name ?? "Local server"
        let supportsVideo = defaults.bool(forKey: Key.externalLocalSupportsVideo.rawValue)
            || resolvedName.caseInsensitiveCompare(DiscoveredLocalModel.ServerKind.museInference.rawValue) == .orderedSame
        return ExternalLocalSelection(serverName: resolvedName, baseURL: url, modelID: modelID, supportsVideo: supportsVideo)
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
        get {
            if paranoidModeEnabled { return .review }
            return neverReword ? .off : (review ? .review : .automatic)
        }
        set {
            if paranoidModeEnabled {
                neverReword = false
                review = true
                return
            }
            switch newValue {
            case .review: neverReword = false; review = true
            case .automatic: neverReword = false; review = false
            case .off: neverReword = true
            }
        }
    }
    var autoWithdrawBeforeExpiry: Bool { get { bool(\.autoWithdrawBeforeExpiry, .autoWithdrawBeforeExpiry) } set { write(\.autoWithdrawBeforeExpiry, .autoWithdrawBeforeExpiry, newValue) } }
    var boundlessRail: BoundlessRail {
        get { raw(\.boundlessRail, .boundlessRail, default: .tempo) }
        set { write(\.boundlessRail, .boundlessRail, newValue.rawValue) }
    }
    var baseModel: String { get { string(\.baseModel, .baseModel) } set { write(\.baseModel, .baseModel, newValue) } }
    var sepoliaModel: String { get { string(\.sepoliaModel, .sepoliaModel) } set { write(\.sepoliaModel, .sepoliaModel, newValue) } }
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
    var surplusRequireZDR: Bool { get { bool(\.surplusRequireZDR, .surplusRequireZDR, default: true) } set { write(\.surplusRequireZDR, .surplusRequireZDR, newValue) } }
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
        get {
            access(keyPath: \.projectProfiles)
            guard let data = defaults.data(forKey: Key.projectProfiles.rawValue) else { projectProfilesCache = nil; return [] }
            if let cached = projectProfilesCache, cached.0 == data { return cached.1 }
            let decoded = (try? JSONDecoder().decode([ProjectProfile].self, from: data)) ?? []
            projectProfilesCache = (data, decoded); return decoded
        }
        set { withMutation(keyPath: \.projectProfiles) { if let d = try? JSONEncoder().encode(newValue) { defaults.set(d, forKey: Key.projectProfiles.rawValue); projectProfilesCache = (d, newValue) } } }
    }
    nonisolated static func projectProfiles(in defaults: UserDefaults) -> [ProjectProfile] {
        defaults.data(forKey: Key.projectProfiles.rawValue).flatMap { try? JSONDecoder().decode([ProjectProfile].self, from: $0) } ?? []
    }
    var activeProjectProfileID: UUID? {
        get { read(\.activeProjectProfileID, Self.activeProjectProfileID(in:)) }
        set {
            let prev = activeProjectProfileID
            write(\.activeProjectProfileID, .activeProjectProfileID, newValue?.uuidString)
            if prev != newValue {
                PrivateFundsLifecycle.shared.deactivateAll(reason: .projectProfileSwitched) {
                    AppDelegate.current?.mainSelection.privateRail = .defaultRail
                }
            }
        }
    }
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
    var cloudAgentRoute: Door.MacRoute {
        get { read(\.cloudAgentRoute, Self.cloudAgentRoute(in:)) }
        set { write(\.cloudAgentRoute, .cloudAgentRoute, newValue.rawValue) }
    }
    nonisolated static func cloudAgentRoute(in defaults: UserDefaults) -> Door.MacRoute {
        if let raw = defaults.string(forKey: Key.cloudAgentRoute.rawValue),
           let route = Door.MacRoute(rawValue: raw),
           route.isCloud {
            return route
        }
        let fallback = doorPayment(in: defaults).macRoute
        return fallback.isCloud ? fallback : BoundlessRail.selected(in: defaults).route
    }
    var cloudAgentRoutingEnabled: Bool {
        get { read(\.cloudAgentRoutingEnabled, Self.cloudAgentRoutingEnabled(in:)) }
        set { write(\.cloudAgentRoutingEnabled, .cloudAgentRoutingEnabled, newValue) }
    }
    nonisolated static func cloudAgentRoutingEnabled(in defaults: UserDefaults) -> Bool {
        if let explicit = defaults.object(forKey: Key.cloudAgentRoutingEnabled.rawValue) as? Bool {
            return explicit
        }
        return doorPayment(in: defaults).macRoute.isCloud && !doorPaused(in: defaults)
    }
    nonisolated static func activeDefaultMacRoute(in defaults: UserDefaults) -> Door.MacRoute {
        if cloudAgentRoutingEnabled(in: defaults) {
            let disabled = cloudWaterfallDisabledRoutes(in: defaults)
            let waterfall = cloudWaterfallRoutes(in: defaults)
            if let primary = waterfall.first(where: {
                $0.isCloud && !disabled.contains($0) && doorRouteRefusal(for: $0, in: defaults) == nil
            }) {
                return primary
            }
            if let fallback = waterfall.first(where: { $0.isCloud && doorRouteRefusal(for: $0, in: defaults) == nil }) {
                return fallback
            }
        }
        return doorPayment(in: defaults).macRoute
    }
    var cloudWaterfallRoutes: [Door.MacRoute] {
        get { read(\.cloudWaterfallRoutes, Self.cloudWaterfallRoutes(in:)) }
        set {
            var seen = Set<Door.MacRoute>()
            let clean = newValue.filter { $0.isCloud && seen.insert($0).inserted }
            let existingTiers = Self.cloudWaterfallTiers(in: defaults)
            let allowed = Set(clean)
            var nextTiers = existingTiers.map { $0.filter { allowed.contains($0) } }.filter { !$0.isEmpty }
            let placed = Set(nextTiers.flatMap { $0 })
            let added = clean.filter { !placed.contains($0) }
            if !added.isEmpty {
                if nextTiers.isEmpty {
                    nextTiers = [added]
                } else {
                    nextTiers[0].insert(contentsOf: added, at: 0)
                }
            }
            cloudWaterfallTiers = nextTiers.isEmpty ? (clean.isEmpty ? [] : [clean]) : nextTiers
        }
    }
    nonisolated static func cloudWaterfallRoutes(in defaults: UserDefaults) -> [Door.MacRoute] {
        let tiers = cloudWaterfallTiers(in: defaults)
        if !tiers.isEmpty { return tiers.flatMap { $0 } }
        let primary = cloudAgentRoute(in: defaults)
        var seen = Set<Door.MacRoute>()
        return [primary, .tempo, .near, .venice].filter { $0.isCloud && seen.insert($0).inserted }
    }
    var cloudWaterfallTiers: [[Door.MacRoute]] {
        get { read(\.cloudWaterfallTiers, Self.cloudWaterfallTiers(in:)) }
        set {
            let clean = Self.sanitizeWaterfallTiers(newValue)
            let rawTiers = clean.map { $0.map(\.rawValue) }
            let data = rawTiers.isEmpty ? nil : (try? JSONEncoder().encode(rawTiers))
            write(\.cloudWaterfallTiers, .cloudWaterfallTiers, data)
            let flat = clean.flatMap { $0 }
            let flatRaw = flat.isEmpty ? nil : flat.map(\.rawValue)
            write(\.cloudWaterfallRoutes, .cloudWaterfallRoutes, flatRaw)
            if let first = flat.first, !flat.contains(cloudAgentRoute) {
                cloudAgentRoute = first
            }
        }
    }
    nonisolated static func cloudWaterfallTiers(in defaults: UserDefaults) -> [[Door.MacRoute]] {
        if let data = defaults.data(forKey: Key.cloudWaterfallTiers.rawValue),
           let raw = try? JSONDecoder().decode([[String]].self, from: data)
        {
            let parsed = sanitizeWaterfallTiers(raw.map { $0.compactMap(Door.MacRoute.init(rawValue:)) })
            if !parsed.isEmpty { return parsed }
        }
        if let raw = defaults.stringArray(forKey: Key.cloudWaterfallRoutes.rawValue) {
            let parsed = sanitizeWaterfallTiers([raw.compactMap(Door.MacRoute.init(rawValue:))])
            if !parsed.isEmpty { return parsed }
        }
        let primary = cloudAgentRoute(in: defaults)
        var seen = Set<Door.MacRoute>()
        let defaultsList = [primary, .tempo, .near, .venice].filter { $0.isCloud && seen.insert($0).inserted }
        return defaultsList.isEmpty ? [] : [defaultsList]
    }
    private nonisolated static func sanitizeWaterfallTiers(_ tiers: [[Door.MacRoute]]) -> [[Door.MacRoute]] {
        var seen = Set<Door.MacRoute>()
        return tiers.compactMap { tier in
            let cleaned = tier.filter { $0.isCloud && seen.insert($0).inserted }
            return cleaned.isEmpty ? nil : cleaned
        }
    }
    var cloudWaterfallLocalFallback: Bool {
        get { read(\.cloudWaterfallLocalFallback, Self.cloudWaterfallLocalFallback(in:)) }
        set { write(\.cloudWaterfallLocalFallback, .cloudWaterfallLocalFallback, newValue) }
    }
    nonisolated static func cloudWaterfallLocalFallback(in defaults: UserDefaults) -> Bool {
        defaults.bool(forKey: Key.cloudWaterfallLocalFallback.rawValue)
    }
    var cloudWaterfallWeights: [Door.MacRoute: Int] {
        get { read(\.cloudWaterfallWeights, Self.cloudWaterfallWeights(in:)) }
        set {
            var encoded: [String: Int] = [:]
            for (route, w) in newValue where route.isCloud {
                encoded[route.rawValue] = min(max(w, 1), 100)
            }
            write(\.cloudWaterfallWeights, .cloudWaterfallWeights, encoded.isEmpty ? nil : encoded)
        }
    }
    nonisolated static func cloudWaterfallWeights(in defaults: UserDefaults) -> [Door.MacRoute: Int] {
        guard let raw = defaults.dictionary(forKey: Key.cloudWaterfallWeights.rawValue) as? [String: Int] else {
            return [:]
        }
        var out: [Door.MacRoute: Int] = [:]
        for (k, v) in raw {
            if let route = Door.MacRoute(rawValue: k), route.isCloud {
                out[route] = min(max(v, 1), 100)
            }
        }
        return out
    }
    var cloudWaterfallDisabledRoutes: Set<Door.MacRoute> {
        get { read(\.cloudWaterfallDisabledRoutes, Self.cloudWaterfallDisabledRoutes(in:)) }
        set {
            let encoded = newValue.filter(\.isCloud).map(\.rawValue).sorted()
            write(\.cloudWaterfallDisabledRoutes, .cloudWaterfallDisabledRoutes, encoded.isEmpty ? nil : encoded)
        }
    }
    nonisolated static func cloudWaterfallDisabledRoutes(in defaults: UserDefaults) -> Set<Door.MacRoute> {
        guard let raw = defaults.stringArray(forKey: Key.cloudWaterfallDisabledRoutes.rawValue) else { return [] }
        return Set(raw.compactMap(Door.MacRoute.init(rawValue:)).filter(\.isCloud))
    }
    nonisolated static func waterfallPolicy(in defaults: UserDefaults) -> Door.WaterfallPolicy {
        let tiers = cloudWaterfallTiers(in: defaults)
        let disabled = cloudWaterfallDisabledRoutes(in: defaults)
        let weights = cloudWaterfallWeights(in: defaults)
        let mode = cloudWaterfallMode(in: defaults)
        let strategy: Door.WaterfallPolicy.Strategy = switch mode {
        case .waterfall: .fillFirst
        case .roundRobin: .roundRobin
        case .weightedRoundRobin: .weightedRoundRobin
        }
        let localFallback = cloudWaterfallLocalFallback(in: defaults)
        let affinityOn = cloudSessionAffinity(in: defaults)
        let ttl = TimeInterval(cloudSessionAffinityMinutes(in: defaults) * 60)
        var hasher = Hasher()
        for tier in tiers {
            hasher.combine(tier.map(\.rawValue))
            hasher.combine("|")
        }
        hasher.combine(disabled.map(\.rawValue).sorted())
        for key in weights.keys.sorted(by: { $0.rawValue < $1.rawValue }) {
            hasher.combine(key.rawValue)
            hasher.combine(weights[key] ?? 1)
        }
        hasher.combine(strategy.rawValue)
        hasher.combine(localFallback)
        hasher.combine(affinityOn)
        let gatewayPol = doorGatewayPolicy(in: defaults)
        let alphaPct = routingBudgetAlphaPct(in: defaults)
        let nimbusOn = nimbusLocalOffload(in: defaults)
        hasher.combine(gatewayPol.rawValue)
        hasher.combine(alphaPct)
        hasher.combine(nimbusOn)
        hasher.combine(effectiveSecurityProfile(in: defaults).rawValue)
        hasher.combine(offlineSessionEnforced(in: defaults))
        return Door.WaterfallPolicy(
            tiers: tiers,
            disabled: disabled,
            weights: weights,
            strategy: strategy,
            localFallback: localFallback,
            affinityEnabled: affinityOn,
            affinityTTLSeconds: ttl,
            configEpoch: hasher.finalize(),
            gatewayPolicy: gatewayPol,
            routingBudgetAlphaPct: alphaPct,
            nimbusLocalOffload: nimbusOn
        )
    }
    var doorGatewayPolicy: DoorGatewayPolicy {
        get { read(\.doorGatewayPolicy, Self.doorGatewayPolicy(in:)) }
        set { write(\.doorGatewayPolicy, .doorGatewayPolicy, newValue.rawValue) }
    }
    nonisolated static func doorGatewayPolicy(in defaults: UserDefaults) -> DoorGatewayPolicy {
        defaults.string(forKey: Key.doorGatewayPolicy.rawValue).flatMap(DoorGatewayPolicy.init) ?? .auto
    }
    var routingBudgetAlphaPct: Int {
        get { read(\.routingBudgetAlphaPct, Self.routingBudgetAlphaPct(in:)) }
        set { write(\.routingBudgetAlphaPct, .routingBudgetAlphaPct, min(max(newValue, 0), 100)) }
    }
    nonisolated static func routingBudgetAlphaPct(in defaults: UserDefaults) -> Int {
        let raw = defaults.object(forKey: Key.routingBudgetAlphaPct.rawValue) as? Int ?? 25
        return min(max(raw, 0), 100)
    }
    var nimbusLocalOffload: Bool {
        get { read(\.nimbusLocalOffload, Self.nimbusLocalOffload(in:)) }
        set { write(\.nimbusLocalOffload, .nimbusLocalOffload, newValue) }
    }
    nonisolated static func nimbusLocalOffload(in defaults: UserDefaults) -> Bool {
        defaults.object(forKey: Key.nimbusLocalOffload.rawValue) as? Bool ?? true
    }
    var localSpeculativeStrategy: LocalSpeculativeStrategy {
        get { read(\.localSpeculativeStrategy, Self.localSpeculativeStrategy(in:)) }
        set { write(\.localSpeculativeStrategy, .localSpeculativeStrategy, newValue.rawValue) }
    }
    nonisolated static func localSpeculativeStrategy(in defaults: UserDefaults) -> LocalSpeculativeStrategy {
        defaults.string(forKey: Key.localSpeculativeStrategy.rawValue)
            .flatMap(LocalSpeculativeStrategy.init)?.normalized ?? .dflashMtp
    }
    var kvSpillSsdReadMbS: Int {
        get { int(\.kvSpillSsdReadMbS, .kvSpillSsdReadMbS, default: 0) }
        set { write(\.kvSpillSsdReadMbS, .kvSpillSsdReadMbS, max(0, newValue)) }
    }
    var cloudWaterfallMode: CloudWaterfallMode {
        get { read(\.cloudWaterfallMode, Self.cloudWaterfallMode(in:)) }
        set { write(\.cloudWaterfallMode, .cloudWaterfallMode, newValue.rawValue) }
    }
    nonisolated static func cloudWaterfallMode(in defaults: UserDefaults) -> CloudWaterfallMode {
        defaults.string(forKey: Key.cloudWaterfallMode.rawValue).flatMap(CloudWaterfallMode.init) ?? .waterfall
    }
    var cloudSessionAffinity: Bool {
        get { read(\.cloudSessionAffinity, Self.cloudSessionAffinity(in:)) }
        set { write(\.cloudSessionAffinity, .cloudSessionAffinity, newValue) }
    }
    nonisolated static func cloudSessionAffinity(in defaults: UserDefaults) -> Bool {
        defaults.object(forKey: Key.cloudSessionAffinity.rawValue) as? Bool ?? true
    }
    var cloudSessionAffinityMinutes: Int {
        get { read(\.cloudSessionAffinityMinutes, Self.cloudSessionAffinityMinutes(in:)) }
        set {
            let clamped = min(max(newValue, 5), 1_440)
            write(\.cloudSessionAffinityMinutes, .cloudSessionAffinityMinutes, clamped)
        }
    }
    nonisolated static func cloudSessionAffinityMinutes(in defaults: UserDefaults) -> Int {
        let raw = defaults.object(forKey: Key.cloudSessionAffinityMinutes.rawValue) as? Int ?? 60
        return min(max(raw, 5), 1_440)
    }
    var cloudSavedDoorPayment: DoorPayment? {
        get {
            read(\.cloudSavedDoorPayment) {
                $0.string(forKey: Key.cloudSavedDoorPayment.rawValue).flatMap(DoorPayment.init)
            }
        }
        set { write(\.cloudSavedDoorPayment, .cloudSavedDoorPayment, newValue?.rawValue) }
    }
    var cloudSuspendedAppIDs: [UUID] {
        get {
            read(\.cloudSuspendedAppIDs) {
                ($0.stringArray(forKey: Key.cloudSuspendedAppIDs.rawValue) ?? []).compactMap(UUID.init(uuidString:))
            }
        }
        set {
            let encoded = newValue.isEmpty ? nil : newValue.map(\.uuidString)
            write(\.cloudSuspendedAppIDs, .cloudSuspendedAppIDs, encoded)
        }
    }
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
    func doorPrivacyPolicy(includeActiveProject: Bool) -> PrivacyShieldPolicy { Self.doorPrivacyPolicy(forProjectID: nil, includeActiveProject: includeActiveProject, in: defaults).policy }
    nonisolated static func doorPrivacyPolicy(in defaults: UserDefaults) -> PrivacyShieldPolicy { doorPrivacyPolicy(forProjectID: nil, in: defaults).policy }
    nonisolated static func doorPrivacyPolicy(forProjectID projectID: UUID?, includeActiveProject: Bool = true, in defaults: UserDefaults) -> (policy: PrivacyShieldPolicy, projectName: String?) {
        let selectedProject = projectID.flatMap { id in projectProfiles(in: defaults).first { $0.id == id } } ?? (includeActiveProject ? activeProjectProfile(in: defaults) : nil)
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
    nonisolated static func smartAutoFailover(in defaults: UserDefaults) -> Bool { effectiveSecurityProfile(in: defaults) == .privateCloud && defaults.bool(forKey: Key.smartAutoFailover.rawValue) }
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
            case .localReasoningEffort: reset(key, \.localReasoningEffort); case .preferredMlxEngine: reset(key, \.preferredMlxEngine); case .showAgentTooltips: reset(key, \.showAgentTooltips); case .externalLocalServerURL, .externalLocalModelID, .externalLocalServerName, .externalLocalEngine: reset(key, \.externalLocalSelection); case .customLocalServerEndpoints: reset(key, \.customLocalServerEndpoints)
            case .externalLocalSupportsVideo:
                reset(key, \.externalLocalSelection)
            case .smartPrivatePreset: reset(key, \.smartPrivatePreset); case .smartAutoFailover: reset(key, \.smartAutoFailover); case .servingPauseOnBattery: reset(key, \.servingPauseOnBattery)
            case .servingPauseOnHighThermal: reset(key, \.servingPauseOnHighThermal); case .servingQuietHoursEnabled: reset(key, \.servingQuietHoursEnabled); case .servingQuietStartHour: reset(key, \.servingQuietStartHour)
            case .servingQuietEndHour: reset(key, \.servingQuietEndHour); case .servingInUseComputePercent: reset(key, \.servingInUseComputePercent); case .servingInUseMaxRAMGB: reset(key, \.servingInUseMaxRAMGB)
            case .servingIdleComputePercent: reset(key, \.servingIdleComputePercent); case .servingIdleMaxRAMGB: reset(key, \.servingIdleMaxRAMGB); case .servingIdleAfterMinutes: reset(key, \.servingIdleAfterMinutes)
            case .darkbloomLocalHandoff: reset(key, \.darkbloomLocalHandoff); case .activeProjectProfileID: reset(key, \.activeProjectProfileID); PrivateFundsLifecycle.shared.deactivateAll(reason: .projectProfileSwitched) { AppDelegate.current?.mainSelection.privateRail = .defaultRail }; case .securityProfile: reset(key, \.securityProfile); PrivateFundsLifecycle.shared.handleSecurityOrProfileChange(reason: .securityProfileChanged) { AppDelegate.current?.mainSelection.privateRail = .defaultRail }; NotificationCenter.default.post(name: .cloakSecurityProfileChanged, object: self)
            case .doorPaused: reset(key, \.doorPaused); case .notifyWhenReady: reset(key, \.notifyWhenReady); case .persistEncryptedKVCache: reset(key, \.persistEncryptedKVCache); case .yukonRunnerConfig: reset(key, \.yukonRunnerConfig); case .offlineSessionEnforced: reset(key, \.offlineSessionEnforced); PrivateFundsLifecycle.shared.handleSecurityOrProfileChange(reason: .offlineEnforced) { AppDelegate.current?.mainSelection.privateRail = .defaultRail }; NotificationCenter.default.post(name: .cloakSecurityProfileChanged, object: self)
            case .updateChannel: reset(key, \.updateChannel); case .deviceLabel: reset(key, \.deviceLabel); case .remoteControlEnabled: reset(key, \.remoteControlEnabled)
            case .appIconVisibility: reset(key, \.appIconVisibility); case .colorSchemePreference: reset(key, \.colorSchemePreference); AppWindow.applyPresentationPreferences(settings: self)
            case .interfaceStyle: reset(key, \.interfaceStyle); case .tintWithTheme: reset(key, \.tintWithTheme); case .lightTheme: reset(key, \.lightTheme); case .darkTheme: reset(key, \.darkTheme)
            case .paneDensity: reset(key, \.paneDensity); case .sidebarBehavior: reset(key, \.sidebarBehavior); case .hiddenSpheres: reset(key, \.hiddenSpheres); case .pinnedSphereApps: reset(key, \.pinnedSphereApps)
            case .notifySecurityAlerts: reset(key, \.notifySecurityAlerts); case .notifyModelDownloads: reset(key, \.notifyModelDownloads); case .notifyChatReplies: reset(key, \.notifyChatReplies); case .notifyWorkUpdates: reset(key, \.notifyWorkUpdates); case .notifySound: reset(key, \.notifySound)
            case .remoteHosts: reset(key, \.remoteHosts); case .remoteSSHAgent: reset(key, \.remoteSSHAgent)
            case .primeTor: reset(key, \.primeTor); case .primeTeamID: reset(key, \.primeTeamID); case .primeShowGatewayModels: reset(key, \.primeShowGatewayModels)
            case .openrouterRequireZDR: reset(key, \.openrouterRequireZDR); case .openrouterAllowedHosts: reset(key, \.openrouterAllowedHosts); case .openrouterAttribution: reset(key, \.openrouterAttribution); case .malibuAttribution: reset(key, \.malibuAttribution)
            case .engyRequireZDR: reset(key, \.engyRequireZDR); case .engyAllowedRegions: reset(key, \.engyAllowedRegions); case .engyRequestTOPLOC: reset(key, \.engyRequestTOPLOC); case .chutesE2EEEnabled: reset(key, \.chutesE2EEEnabled)
            case .pearlResidency:
                reset(key, \.pearlResidency)
            case .pearlCustomBaseURL:
                reset(key, \.pearlCustomBaseURL)
            case .pearlStorePrompts:
                reset(key, \.pearlStorePrompts)
            case .pearlTor:
                reset(key, \.pearlTor)
            case .blackthornConnectionMode:
                reset(key, \.blackthornConnectionMode)
            case .blackthornPort:
                reset(key, \.blackthornPort)
            case .blackthornTor:
                reset(key, \.blackthornTor)
            case .blackthornRequireAttestation:
                reset(key, \.blackthornRequireAttestation)
            case .grayRoutingMode:
                reset(key, \.grayRoutingMode)
            case .grayTrustedHosts:
                reset(key, \.grayTrustedHosts)
            case .grayExcludeRelayChanges:
                reset(key, \.grayExcludeRelayChanges)
            case .grayViaTor:
                reset(key, \.grayViaTor)
            case .grayPinRef:
                reset(key, \.grayPinRef)
            case .configuredCloudModels: reset(key, \.configuredCloudModels)
            case .paranoidModeEnabled: reset(key, \.paranoidModeEnabled)
            case .paranoidSavedProfile, .paranoidSavedTokenTor, .paranoidSavedCover, .paranoidSavedNeverReword, .paranoidSavedReview, .paranoidSavedBoundlessAttribution, .paranoidSavedDoorPayment:
                defaults.removeObject(forKey: key.rawValue)
            case .boundlessRail: reset(key, \.boundlessRail)
            case .cloudAgentRoute: reset(key, \.cloudAgentRoute)
            case .cloudAgentRoutingEnabled: reset(key, \.cloudAgentRoutingEnabled)
            case .cloudWaterfallRoutes: reset(key, \.cloudWaterfallRoutes)
            case .cloudWaterfallTiers: reset(key, \.cloudWaterfallTiers)
            case .cloudWaterfallLocalFallback: reset(key, \.cloudWaterfallLocalFallback)
            case .cloudWaterfallWeights: reset(key, \.cloudWaterfallWeights)
            case .cloudWaterfallDisabledRoutes: reset(key, \.cloudWaterfallDisabledRoutes)
            case .cloudWaterfallMode: reset(key, \.cloudWaterfallMode)
            case .cloudSessionAffinity: reset(key, \.cloudSessionAffinity)
            case .cloudSessionAffinityMinutes: reset(key, \.cloudSessionAffinityMinutes)
            case .doorGatewayPolicy: reset(key, \.doorGatewayPolicy)
            case .routingBudgetAlphaPct: reset(key, \.routingBudgetAlphaPct)
            case .nimbusLocalOffload: reset(key, \.nimbusLocalOffload)
            case .localSpeculativeStrategy: reset(key, \.localSpeculativeStrategy)
            case .kvSpillSsdReadMbS: reset(key, \.kvSpillSsdReadMbS)
            case .cloudSavedDoorPayment, .cloudSuspendedAppIDs:
                defaults.removeObject(forKey: key.rawValue)
            case .baseModel: reset(key, \.baseModel)
            case .sepoliaModel: reset(key, \.sepoliaModel)
            case .projectProfiles, .vModel, .depositExpires, .payProvider, .compatChatModels, .veniceModel, .venicePays, .surplusModel, .surplusPays, .walletTermsVersion, .walletTermsAcceptedAt, .anonFundsTermsVersion, .anonFundsTermsAcceptedAt, .lastChatMode, .lastIMDSection, .betterModelOfferClosed, .trioOnboardingClosed, .quickBarOffered, .completedCodingAgentQuickstart, .pinnedChats, .pinnedLocalModels, .lastChat, .releaseNotesSeen: break
            }
        }
    }
}
private extension String { var nilIfEmpty: String? { isEmpty ? nil : self } }
enum CloudWaterfallMode: String, CaseIterable, Identifiable, Sendable {
    case waterfall
    case roundRobin = "round_robin"
    case weightedRoundRobin = "weighted_round_robin"
    var id: Self { self }
    var title: String {
        switch self {
        case .waterfall: "Waterfall"
        case .roundRobin: "Round-robin"
        case .weightedRoundRobin: "Weighted"
        }
    }
    var summary: String {
        switch self {
        case .waterfall: "Try providers in order"
        case .roundRobin: "Rotate evenly within each tier"
        case .weightedRoundRobin: "Share traffic by weight within each tier"
        }
    }
}

enum DoorPayment: String, CaseIterable, Identifiable, Sendable {
    case local, near, venice, surplus, tempo, boundlessX402 = "boundless_x402", boundlessKey = "boundless_key", zkapi, malibu
    var id: Self { self }
    var isBoundless: Bool { self == .tempo || self == .boundlessX402 || self == .boundlessKey }
    init(boundlessRail: BoundlessRail) {
        switch boundlessRail {
        case .tempo: self = .tempo
        case .key: self = .boundlessKey
        case .base, .sepolia: self = .boundlessX402
        }
    }
    var payment: Payment {
        switch self {
        case .local, .near, .zkapi: .zkapi
        case .venice, .surplus, .tempo, .boundlessX402, .boundlessKey, .malibu: .tempo
        }
    }
    var macRoute: Door.MacRoute {
        switch self {
        case .local: .local
        case .near: .near
        case .venice: .venice
        case .surplus: .surplus
        case .tempo: .tempo
        case .boundlessX402: .boundlessX402
        case .boundlessKey: .boundlessKey
        case .zkapi: .zkapi
        case .malibu: .malibu
        }
    }
    var title: String {
        switch self {
        case .local: "Local · Free"
        case .near: "NEAR AI"
        case .venice: "Venice · Base USDC / Key"
        case .surplus: "Surplus · Base USDC x402 / Key"
        case .tempo: "Boundless · Tempo USDC.e"
        case .boundlessX402: "Boundless · Base USDC x402"
        case .boundlessKey: "Boundless · API key"
        case .zkapi: "Anon Inference · Unlinkable ETH"
        case .malibu: "Malibu · Apple Silicon Pool"
        }
    }
    var shortTitle: String {
        switch self {
        case .local: "Local"
        case .near: "NEAR AI"
        case .venice: "Venice"
        case .surplus: "Surplus"
        case .tempo: "Boundless"
        case .boundlessX402: "Boundless · Base"
        case .boundlessKey: "Boundless · Key"
        case .zkapi: "Anon Inference"
        case .malibu: "Malibu"
        }
    }
    func isAllowed(in profile: SecurityProfile) -> Bool {
        switch self {
        case .local: true
        case .zkapi: profile.allowsZkAPI
        case .near: profile.allowsNear
        case .venice, .surplus, .tempo, .boundlessX402, .boundlessKey, .malibu: profile.allowsTokenInference
        }
    }
}
enum PayProvider: String, CaseIterable, Identifiable, Sendable {
    case venice, surplus, boundless, boundlessKey, phala
    case orbioIncognito, orbioGateway, openGradientPrivate, openGradientVerified
    case primeInference, openRouter, engy, deepInfra, akashMl, malibu, gray, chutes, pearl, blackthorn
    var id: Self { self }
    var isCompat: Bool { ![.venice, .surplus, .boundless, .phala].contains(self) }
    var usesOrbioTor: Bool { self == .orbioIncognito || self == .orbioGateway }
    var usesPearlTor: Bool { self == .pearl }
    var usesGrayTor: Bool { self == .gray }
    var usesTokenTor: Bool { !isCompat || self == .boundlessKey || self == .openGradientPrivate || self == .openGradientVerified }
    private typealias Meta = (route: Door.MacRoute, tab: SettingsView.CloudProviderTab, kc: ProviderKeychain?, model: String, title: String, short: String, sub: String)
    private var meta: Meta {
        switch self {
        case .venice: (.venice, .venice, nil, "", "Venice (Base USDC)", "Venice", "Zero-retention")
        case .surplus: (.surplus, .surplus, nil, "", "Surplus (Base USDC / Key)", "Surplus", "Order-book")
        case .boundlessKey: (.boundlessKey, .boundless, .boundless, "", "Boundless (API key)", "Boundless", "API key · Credits")
        case .boundless: (.tempo, .boundless, nil, "", "Boundless (Tempo or Base)", "Boundless", "Tempo or Base USDC")
        case .phala: (.phala, .phala, .phala, PhalaModel.defaultID, "Phala", "Phala", "Verified TEE · API key")
        case .orbioIncognito: (.orbioIncognito, .orbio, nil, "phala/deepseek/deepseek-v3.2", "Orbio Incognito (TEE)", "Orbio Incognito", "Attested TEE · Orbio OAuth")
        case .orbioGateway: (.orbioGateway, .orbio, nil, "anthropic/claude-sonnet-4-5", "Orbio Gateway", "Orbio Gateway", "Model gateway · Orbio OAuth")
        case .openGradientPrivate: (.openGradientPrivate, .openGradient, nil, "anthropic/claude-haiku-4-5", "OpenGradient Private (OHTTP)", "OpenGradient Private", "Confidential OHTTP · Nitro TEE")
        case .openGradientVerified: (.openGradientVerified, .openGradient, nil, "anthropic/claude-haiku-4-5", "OpenGradient Verified ($OPG)", "OpenGradient Verified", "Pinned TLS · Base $OPG x402")
        case .primeInference: (.primeInference, .primeInference, .prime, "qwen/qwen3-235b-a22b-instruct-2507", "Prime Intellect", "Prime", "Prime Hosted & Gateway · API key")
        case .openRouter: (.openRouter, .openRouter, .openrouter, "anthropic/claude-sonnet-4", "OpenRouter", "OpenRouter", "Allowlisted routing · API key")
        case .engy: (.engy, .engy, .engy, "meta-llama/Llama-3.3-70B-Instruct", "Engy", "Engy", "ZDR & TOPLOC toggles · API key")
        case .deepInfra: (.deepInfra, .deepInfra, .deepinfra, "deepseek-ai/DeepSeek-V3", "DeepInfra", "DeepInfra", "Direct OpenAI host · API key")
        case .akashMl: (.akashMl, .akashMl, .akashml, "Meta-Llama-3-3-70B-Instruct", "AkashML", "AkashML", "Direct AkashML host · API key")
        case .malibu: (.malibu, .malibu, .malibu, "glm-5.3-flash-uncensored", "Malibu", "Malibu", "1M free tokens/day · API key")
        case .gray:
            (
                .gray,
                .gray,
                .gray,
                "deepseek/deepseek-v4.1-flash",
                "MegaETH Gray.ai",
                "Gray.ai",
                "TDX gateway · gCREDIT on MegaETH"
            )
        case .chutes: (.chutes, .chutes, .chutes, "deepseek-ai/DeepSeek-V3-0324", "Chutes", "Chutes", "HTTPS serving · API key")
        case .pearl: (.pearl, .pearl, .pearl, "", "Pearl Inference", "Pearl", "Prepaid USD · Dynamic /models")
        case .blackthorn:
            (
                .blackthorn,
                .blackthorn,
                .blackthorn,
                "deepseek-ai/DeepSeek-V4.1-Flash-1214",
                "Arcium Blackthorn",
                "Blackthorn",
                "Direct CVM (TDX + Blackwell B300) · or Local Sealed Bridge"
            )
        }
    }
    var macRoute: Door.MacRoute { meta.route }
    var cloudTab: SettingsView.CloudProviderTab { meta.tab }
    var providerKeychain: ProviderKeychain? { meta.kc }
    var defaultModelID: String { meta.model }
    var title: String { meta.title }
    var shortTitle: String { meta.short }
    var pickerSubtitle: String { meta.sub }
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
