import AppIntents
import CloakChat
import CloakControl
import CloakSupervisor
import Foundation

/// Privacy-safe Spotlight, Shortcuts, and macOS 27 Search-or-Ask control actions.
///
/// Strictly limited to state-control and navigation commands: Cloak NEVER accepts
/// prompt text through Spotlight/Siri and NEVER indexes sealed chats or screen
/// content into OS search/Siri pipelines.
enum CloakModeOption: String, AppEnum {
    case local
    case near
    case token
    case anonV

    static let typeDisplayRepresentation = TypeDisplayRepresentation(name: "Cloak Mode")

    static let caseDisplayRepresentations: [CloakModeOption: DisplayRepresentation] = [
        .local: DisplayRepresentation(title: "Local", subtitle: "Offline on this Mac"),
        .near: DisplayRepresentation(title: "NEAR AI", subtitle: "Verified secure hardware"),
        .token: DisplayRepresentation(title: "Private Cloud", subtitle: "Over Tor, paid per prompt in USDC"),
        .anonV: DisplayRepresentation(title: "Anon Inference", subtitle: "Over Tor, with unlinkable payments"),
    ]

    var chatKind: Chat.Kind {
        switch self {
        case .local: .llama
        case .near: .near
        case .token: .token
        case .anonV: .v
        }
    }
}

struct StartCloakIntent: AppIntent {
    static let title: LocalizedStringResource = "Start Cloak"
    static let description = IntentDescription(
        "Starts Cloak's Tor connection, rewriter and sandbox.",
        categoryName: "Privacy Controls"
    )
    static let supportedModes: IntentModes = .background

    @MainActor
    func perform() async throws -> some IntentResult & ProvidesDialog {
        AppDelegate.current?.handleWidgetCommand(.start)
        let phase = AppDelegate.current?.supervisor.phase
        let dialog: String = switch phase {
        case .running: "Cloak is running."
        case .preparing: "Cloak is starting."
        case .needsAttention(let reason): "Cloak needs attention: \(reason.title)."
        default: "Requested Cloak start."
        }
        return .result(dialog: "\(dialog)")
    }
}

struct PauseCloakIntent: AppIntent {
    static let title: LocalizedStringResource = "Pause Cloak"
    static let description = IntentDescription(
        "Pauses Cloak's Tor connection and sandbox to save memory and battery.",
        categoryName: "Privacy Controls"
    )
    static let supportedModes: IntentModes = .background

    @MainActor
    func perform() async throws -> some IntentResult & ProvidesDialog {
        AppDelegate.current?.handleWidgetCommand(.pause)
        let phase = AppDelegate.current?.supervisor.phase
        let dialog: String = switch phase {
        case .paused, .ready: "Cloak is paused."
        case .stopping: "Pausing Cloak."
        default: "Requested Cloak pause."
        }
        return .result(dialog: "\(dialog)")
    }
}

struct ToggleCoverTrafficIntent: AppIntent {
    static let title: LocalizedStringResource = "Toggle Cover Traffic"
    static let description = IntentDescription(
        "Turns Cloak's background Tor cover traffic on or off.",
        categoryName: "Privacy Controls"
    )
    static let supportedModes: IntentModes = .background

    @MainActor
    func perform() async throws -> some IntentResult & ProvidesDialog {
        AppDelegate.current?.handleWidgetCommand(.toggleCover)
        let on = AppSettings.standard.cover
        return .result(dialog: on ? "Cover traffic is on." : "Cover traffic is off.")
    }
}

struct NewPrivateChatIntent: AppIntent {
    static let title: LocalizedStringResource = "New Chat"
    static let description = IntentDescription(
        "Opens a new chat in Cloak without sharing any prompt text with Spotlight or Siri.",
        categoryName: "Chat"
    )
    static let supportedModes: IntentModes = .foreground

    @Parameter(title: "Mode")
    var mode: CloakModeOption?

    static var parameterSummary: some ParameterSummary {
        Summary("Open a new \(\.$mode) chat in Cloak")
    }

    @MainActor
    func perform() async throws -> some IntentResult {
        AppDelegate.current?.openNewChat(mode: mode?.chatKind)
        return .result()
    }
}

struct OpenCloakFundsIntent: AppIntent {
    static let title: LocalizedStringResource = "Open Cloak Funds"
    static let description = IntentDescription(
        "Opens Cloak's Funds for Private Cloud, Anon Inference and NEAR AI.",
        categoryName: "Navigation"
    )
    static let supportedModes: IntentModes = .foreground

    @MainActor
    func perform() async throws -> some IntentResult {
        AppDelegate.current?.showFunds()
        return .result()
    }
}

struct TakeCloakTourIntent: AppIntent {
    static let title: LocalizedStringResource = "Open Cloak Welcome"
    static let description = IntentDescription(
        "Opens Cloak's Welcome.",
        categoryName: "Navigation"
    )
    static let supportedModes: IntentModes = .foreground

    @MainActor
    func perform() async throws -> some IntentResult {
        AppDelegate.current?.showTour()
        return .result()
    }
}

struct OpenCloakSettingsIntent: AppIntent {
    static let title: LocalizedStringResource = "Open Cloak Settings"
    static let description = IntentDescription(
        "Opens Cloak's Settings window.",
        categoryName: "Navigation"
    )
    static let supportedModes: IntentModes = .foreground

    @MainActor
    func perform() async throws -> some IntentResult {
        AppDelegate.current?.showSettings()
        return .result()
    }
}

struct GetCloakStatusIntent: AppIntent {
    static let title: LocalizedStringResource = "Get Cloak Status"
    static let description = IntentDescription(
        "Returns Cloak's status (Running, Starting or Paused) for Shortcuts automations. Never reads chats or keys.",
        categoryName: "Privacy Controls"
    )
    static let supportedModes: IntentModes = .background

    @MainActor
    func perform() async throws -> some IntentResult & ReturnsValue<String> & ProvidesDialog {
        let supervisor = AppDelegate.current?.supervisor
        let phase = supervisor?.phase
        let status: String
        if let phase, phase.state == .preparing {
            status = supervisor?.startStep?.menuTitle ?? "Starting…"
        } else {
            status = phase?.title ?? "Paused"
        }
        let cover = AppSettings.standard.cover ? "Cover traffic on" : "Cover traffic off"
        return .result(value: status, dialog: "Cloak is \(status). \(cover).")
    }
}

struct IsCloakRunningIntent: AppIntent {
    static let title: LocalizedStringResource = "Is Cloak Running"
    static let description = IntentDescription(
        "Returns true while Cloak is running, for Shortcuts automations.",
        categoryName: "Privacy Controls"
    )
    static let supportedModes: IntentModes = .background

    @MainActor
    func perform() async throws -> some IntentResult & ReturnsValue<Bool> {
        let running = AppDelegate.current?.supervisor.phase == .running
        return .result(value: running)
    }
}

enum CloakSecurityProfileOption: String, AppEnum {
    case localOnly
    case anonPrivateCloud
    case privateCloud

    static let typeDisplayRepresentation = TypeDisplayRepresentation(name: "Security Profile")

    static let caseDisplayRepresentations: [CloakSecurityProfileOption: DisplayRepresentation] = [
        .localOnly: DisplayRepresentation(title: "Local only", subtitle: "Blocks all cloud AI, wallets and serving"),
        .anonPrivateCloud: DisplayRepresentation(title: "Anon only", subtitle: "Local plus Anon Inference over Tor"),
        .privateCloud: DisplayRepresentation(title: "All modes", subtitle: "Local plus every cloud mode"),
    ]

    var profile: SecurityProfile {
        switch self {
        case .localOnly: .localOnly
        case .anonPrivateCloud: .anonCloud
        case .privateCloud: .privateCloud
        }
    }
}

struct SwitchSecurityProfileIntent: AppIntent {
    static let title: LocalizedStringResource = "Switch Cloak Security Profile"
    static let description = IntentDescription(
        "Changes Cloak's security profile (Local only, Anon only or All modes) for Focus and Shortcuts automations.",
        categoryName: "Privacy Controls"
    )
    static let supportedModes: IntentModes = .background

    @Parameter(title: "Security Profile")
    var profile: CloakSecurityProfileOption

    static var parameterSummary: some ParameterSummary {
        Summary("Switch Cloak to \(\.$profile)")
    }

    @MainActor
    func perform() async throws -> some IntentResult & ProvidesDialog {
        let target = profile.profile
        AppSettings.standard.securityProfile = target
        return .result(dialog: "Switched Cloak Security Profile to \(target.title).")
    }
}

struct ScrubSecretsIntent: AppIntent {
    static let title: LocalizedStringResource = "Scrub Secrets with Cloak"
    static let description = IntentDescription(
        "Replaces API keys, private keys and passwords in text with a placeholder, on this Mac.",
        categoryName: "Privacy Controls"
    )
    static let supportedModes: IntentModes = .background

    @Parameter(title: "Text")
    var text: String

    static var parameterSummary: some ParameterSummary {
        Summary("Scrub secrets from \(\.$text)")
    }

    @MainActor
    func perform() async throws -> some IntentResult & ReturnsValue<String> & ProvidesDialog {
        let (scrubbed, count) = ClipboardSecretGuard.scrubText(text)
        let dialog = count == 0
            ? "No secrets detected."
            : "Scrubbed \(count) secret\(count == 1 ? "" : "s") locally."
        return .result(value: scrubbed, dialog: "\(dialog)")
    }
}

struct OpenQuickBarIntent: AppIntent {
    static let title: LocalizedStringResource = "Open Cloak Quick Bar"
    static let description = IntentDescription(
        "Opens Cloak's Quick Bar over any app.",
        categoryName: "Chat"
    )
    static let supportedModes: IntentModes = .foreground

    @MainActor
    func perform() async throws -> some IntentResult {
        AppDelegate.current?.toggleQuickBar()
        return .result()
    }
}

struct UnloadLocalModelsIntent: AppIntent {
    static let title: LocalizedStringResource = "Unload Local Models"
    static let description = IntentDescription(
        "Frees the memory local models are using.",
        categoryName: "Privacy Controls"
    )
    static let supportedModes: IntentModes = .background

    @MainActor
    func perform() async throws -> some IntentResult & ProvidesDialog {
        AppDelegate.current?.unloadLocalModels()
        return .result(dialog: "Local models unloaded.")
    }
}

struct OpenVoiceNotesIntent: AppIntent {
    static let title: LocalizedStringResource = "Open Cloak Voice Notes"
    static let description = IntentDescription(
        "Opens Cloak's voice notes, transcribed on this Mac.",
        categoryName: "Navigation"
    )
    static let supportedModes: IntentModes = .foreground

    @MainActor
    func perform() async throws -> some IntentResult {
        AppDelegate.current?.showVoiceNotes()
        return .result()
    }
}

struct CloakAppShortcuts: AppShortcutsProvider {
    static var appShortcuts: [AppShortcut] {
        AppShortcut(
            intent: OpenQuickBarIntent(),
            phrases: [
                "Open \(.applicationName) quick bar",
                "Ask \(.applicationName)",
            ],
            shortTitle: "Open Quick Bar",
            systemImageName: "sparkles.rectangle.stack"
        )
        AppShortcut(
            intent: NewPrivateChatIntent(),
            phrases: [
                "New private chat in \(.applicationName)",
                "Start a private chat in \(.applicationName)",
                "Open \(.applicationName) chat",
            ],
            shortTitle: "New Chat",
            systemImageName: "bubble.left.and.text.bubble.right"
        )
        AppShortcut(
            intent: SwitchSecurityProfileIntent(),
            phrases: [
                "Switch \(.applicationName) security profile",
                "Change \(.applicationName) security profile",
            ],
            shortTitle: "Switch Security Profile",
            systemImageName: "lock.shield"
        )
        AppShortcut(
            intent: UnloadLocalModelsIntent(),
            phrases: [
                "Unload local models in \(.applicationName)",
                "Free \(.applicationName) memory",
            ],
            shortTitle: "Unload Local Models",
            systemImageName: "memorychip"
        )
        AppShortcut(
            intent: StartCloakIntent(),
            phrases: [
                "Start \(.applicationName)",
                "Connect \(.applicationName) to Tor",
            ],
            shortTitle: "Start Cloak",
            systemImageName: "lock.shield.fill"
        )
        AppShortcut(
            intent: PauseCloakIntent(),
            phrases: [
                "Pause \(.applicationName)",
                "Stop \(.applicationName) Tor",
            ],
            shortTitle: "Pause Cloak",
            systemImageName: "pause.circle"
        )
        AppShortcut(
            intent: ToggleCoverTrafficIntent(),
            phrases: [
                "Toggle cover traffic in \(.applicationName)",
                "Switch cover traffic in \(.applicationName)",
            ],
            shortTitle: "Toggle Cover Traffic",
            systemImageName: "waveform.path"
        )
        AppShortcut(
            intent: OpenCloakFundsIntent(),
            phrases: [
                "Open funds in \(.applicationName)",
                "Check \(.applicationName) funds",
            ],
            shortTitle: "Open Funds",
            systemImageName: "creditcard"
        )
        AppShortcut(
            intent: TakeCloakTourIntent(),
            phrases: [
                "Open \(.applicationName) welcome",
                "Show \(.applicationName) welcome",
            ],
            shortTitle: "Welcome",
            systemImageName: "sparkles"
        )
    }
}
