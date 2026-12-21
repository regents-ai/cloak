import CloakChat
import CloakControl
import SwiftUI

struct ModeSetupRequirement: Equatable {
    enum Destination: Equatable { case funds, nearSettings, localModels, cloudSettings(SettingsView.CloudProviderTab), pearlWorkspace }
    let badge: String; let tone: Tone; let headline, detail, buttonTitle: String; let destination: Destination

    private static func key(_ headline: String, _ detail: String, _ destination: Destination) -> Self {
        Self(badge: "Key needed", tone: .attention, headline: headline, detail: detail, buttonTitle: "Add Key…", destination: destination)
    }
    private static func funds(_ headline: String, _ detail: String, button: String = "Add Funds…") -> Self {
        Self(badge: "Funds needed", tone: .attention, headline: headline, detail: detail, buttonTitle: button, destination: .funds)
    }

    @MainActor
    static func evaluate(chat: Chat, mode: Chat.Kind, agent: Bool, conversation: Conversation?) -> ModeSetupRequirement? {
        switch mode {
        case .llama: return nil
        case .near:
            if chat.nearMode.hasKey == false { return key("\(Chat.Kind.near.name) key", "Add your key from cloud.near.ai to chat on NEAR's checked hardware. No crypto needed.", .nearSettings) }
            if chat.nearMode.keyVerification == .rejected {
                return Self(badge: "Key rejected", tone: .blocked, headline: "\(Chat.Kind.near.name) key rejected", detail: "NEAR AI Cloud rejected your saved API key. Update your key in NEAR AI settings.", buttonTitle: "Update Key…", destination: .nearSettings)
            }
            return nil
        case .token:
            let activePay = chat.activePayProvider(for: conversation)
            let skipsBaseRewriter = chat.usesBoundlessBase(conversation) && !chat.requiresLocalRewrite(for: .token)
            if !agent, !skipsBaseRewriter, !chat.tokenUsesTor(for: conversation), !chat.settings.neverReword, !chat.canRewordLocally {
                if !chat.rewordingDownload.fits {
                    return Self(badge: "Too large", tone: .blocked, headline: "Prompt rewriter", detail: "This Mac can't run the prompt rewriter. Turn rewriting off in Settings, or use \(Chat.Kind.llama.name) or \(Chat.Kind.near.name).", buttonTitle: "Local Models…", destination: .localModels)
                }
                if chat.rewordingDownload.isUnderWay {
                    let progress = DownloadSection.progress(chat.rewordingDownload)
                    return Self(
                        badge: chat.rewordingDownload.stateWord.text,
                        tone: .working,
                        headline: "Downloading model…",
                        detail: "\(chat.rewordingDownload.model.label) · \(progress). "
                            + "You can send once it finishes.",
                        buttonTitle: "Local Models…",
                        destination: .localModels
                    )
                }
                return Self(badge: "Not downloaded", tone: .off, headline: "Prompt rewriter", detail: "\(Chat.Kind.token.name) rewrites each prompt on this Mac first. Download the rewriter, or turn rewriting off.", buttonTitle: "Local Models…", destination: .localModels)
            }
            if agent ? chat.usesVeniceForAgent(in: conversation) : chat.usesVenice(for: conversation) {
                switch conversation?.venice?.pays ?? chat.settings.venicePays {
                case .wallet:
                    if chat.veniceMode.presence == .absent { return funds("Venice wallet", "Create a Base USDC wallet on this Mac and add $5–$10, or use a Venice account key (DIEM / credits) instead.", button: "Set Up Venice…") }
                    if let c = chat.veniceMode.credit, !c.canSpend { return funds("Venice credit", "Add $5–$10 from your Base USDC wallet to start chatting over Tor.") }
                    return nil
                case .key:
                    switch chat.veniceMode.accountReadiness() {
                    case .noKey: return key("Venice account key", "Save a Venice Inference key to use daily DIEM credits or account credits, or switch to a Base USDC wallet in Funds.", .funds)
                    case .expired: return Self(badge: "Key expired", tone: .blocked, headline: "Venice API key expired", detail: "Replace your expired Venice Inference key in Funds, or switch to a Base USDC wallet.", buttonTitle: "Manage Funds…", destination: .funds)
                    case .accessDenied: return Self(badge: "Access denied", tone: .blocked, headline: "Venice key access paused", detail: "Venice reported that this API key cannot spend right now. Check key permissions on venice.ai or open Funds.", buttonTitle: "Manage Funds…", destination: .funds)
                    case .checkFailed(let s) where s.kind == .key: return Self(badge: "Invalid key", tone: .blocked, headline: "Venice rejected your key", detail: "Update your Venice Inference API key in Funds to use DIEM or account credits.", buttonTitle: "Manage Funds…", destination: .funds)
                    case .zeroCredit: return funds("Venice account credits", "No DIEM or USD credits are available right now. Wait for daily DIEM refresh, add credits on venice.ai, or switch to a Base USDC wallet.", button: "Manage Funds…")
                    case .keychainUnreadable, .uncheckedSaved, .checkFailed, .ready: return nil
                    }
                }
            }
            if !agent && chat.usesSurplus(for: conversation) {
                switch chat.settings.surplusPays {
                case .wallet:
                    if chat.surplusMode.presence == .absent { return funds("Surplus wallet", "Create a Base USDC wallet on this Mac to pay per prompt via gasless x402, or add a Surplus API key in Funds.", button: "Set Up Surplus…") }
                    if let f = chat.surplusMode.funds, f.units == 0 { return funds("Surplus balance", "Add Base USDC to your Surplus wallet in Funds, or switch to a Surplus API key.") }
                    return nil
                case .key:
                    if chat.surplusMode.hasKey == false { return key("Surplus API key", "Save a Surplus buyer API key (`inf_…`) in Funds, or switch to a Base USDC wallet.", .funds) }
                    if let stop = chat.surplusMode.keyAccountStop, stop.kind == .badKey {
                        return Self(badge: "Invalid key", tone: .blocked, headline: "Surplus rejected your key", detail: "Update your Surplus API key in Funds, or switch to a Base USDC wallet.", buttonTitle: "Manage Funds…", destination: .funds)
                    }
                    return nil
                }
            }
            if !agent && activePay == .pearl {
                if chat.compatKeyPresent[.pearl] == false {
                    return Self(
                        badge: "Key needed", tone: .attention, headline: "Pearl API key",
                        detail: "Create a prepaid account at platform.pearlresearch.ai (no crypto wallet) and save your Pearl key.",
                        buttonTitle: "Set Up Pearl…", destination: .pearlWorkspace
                    )
                }
                if chat.settings.pearlTor && chat.supervisor.torSocket == nil {
                    return Self(
                        badge: "Tor stopped", tone: .attention, headline: "Pearl Tor routing paused",
                        detail: "Pearl is set to route through Tor, and Tor isn't running. Start Tor or use Direct HTTPS.",
                        buttonTitle: "Open Pearl…", destination: .pearlWorkspace
                    )
                }
                if chat.settings.compatModel(for: .pearl).trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                    return Self(
                        badge: "Model needed", tone: .attention, headline: "Choose a Pearl model",
                        detail: "Refresh live models and choose a Pearl model in Cloud → Pearl before chatting.",
                        buttonTitle: "Choose Model…", destination: .pearlWorkspace
                    )
                }
                return nil
            }
            if activePay != .boundless {
                if activePay.isCompat, chat.compatKeyPresent[activePay] == false {
                    return Self(
                        badge: "Key needed", tone: .attention, headline: "\(activePay.shortTitle) API key",
                        detail: "Save a \(activePay.shortTitle) API key in Cloud settings before chatting.",
                        buttonTitle: "Set Up \(activePay.shortTitle)…", destination: .cloudSettings(activePay.cloudTab)
                    )
                }
                return nil
            }
            if chat.usesBoundlessBase(conversation) {
                if let payments = chat.basePayments, let reason = payments.setupHint {
                    let badge: String
                    let tone: Tone
                    if payments.refreshing || payments.busy || (payments.loadingModels && payments.models.isEmpty) {
                        badge = "Checking…"
                        tone = .working
                    } else if payments.settings.tokenTor && payments.supervisor.phase != .running {
                        badge = "Tor stopped"
                        tone = .attention
                    } else if payments.payer == nil {
                        badge = payments.walletMissing ? "Wallet needed" : "Refresh needed"
                        tone = .attention
                    } else if payments.balance == nil {
                        badge = "Refresh needed"
                        tone = .attention
                    } else if (payments.balance ?? 0) < 1_000 {
                        badge = "Funds needed"
                        tone = .attention
                    } else if !payments.models.contains(where: { $0.id == payments.model }) {
                        badge = "Model needed"
                        tone = .attention
                    } else {
                        badge = "Base"
                        tone = .attention
                    }
                    return Self(badge: badge, tone: tone, headline: "Boundless", detail: reason,
                                buttonTitle: "Open Boundless…", destination: .cloudSettings(.boundless))
                }
                return nil
            }
            if chat.wallet.presence == .absent { return funds("Tempo wallet", "Create a Tempo wallet on this Mac and add USDC.e to pay each message through Boundless.", button: "Set Up Wallet…") }
            if chat.wallet.lacksFunds { return funds("Tempo balance", "Send USDC.e on Tempo to your Boundless wallet address in Funds to start chatting.") }
            return nil
        case .v:
            switch chat.payer.state {
            case .none: return funds("ETH deposit", "Send ETH on Ethereum and make a $5–$10 deposit to pay each message with a one-time key.")
            case .taken: return funds("Deposit closed", "Your earlier deposit was closed on-chain. Make a new $5–$10 deposit in Funds to keep chatting.")
            case .unread: return chat.payer.savedExpiry == nil ? funds("ETH deposit", "Start Cloak, then make a $5–$10 ETH deposit to pay each message with a one-time key.", button: "Open Funds…") : nil
            case .depositing, .ready, .settling, .withdrawing, .failed:
                return chat.payer.band(at: .now) == .due
                    ? Self(badge: "Expired", tone: .blocked, headline: "ETH deposit expired", detail: "Your 30-day Anon Inference deposit expired. Withdraw or create a new deposit in Funds.", buttonTitle: "Open Funds…", destination: .funds)
                    : nil
            }
        }
    }

    @MainActor
    func open(funds: () -> Void, nearSettings: () -> Void, localModels: () -> Void) {
        switch destination {
        case .funds: funds()
        case .nearSettings: nearSettings()
        case .localModels: localModels()
        case .cloudSettings(let tab):
            AppDelegate.current?.showPrivateCloudSettings(tab, returnTo: CloakReturnLink(sphere: .chat, label: "Chat"))
        case .pearlWorkspace:
            AppDelegate.current?.mainSelection.localWorkTab = .pearl
            AppDelegate.current?.mainSelection.navigate(to: .localWork)
        }
    }
}

struct ModeSetupCard: View {
    let requirement: ModeSetupRequirement; let openFunds, openNearSettings, openLocalModels: () -> Void
    var body: some View {
        Card {
            Text(requirement.headline).font(.headline).frame(maxWidth: .infinity, alignment: .leading)
            Text(requirement.detail).font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            Button(requirement.buttonTitle) { requirement.open(funds: openFunds, nearSettings: openNearSettings, localModels: openLocalModels) }.buttonStyle(.cloakProminent)
        }
    }
}

struct ModeSetupPill: View {
    let requirement: ModeSetupRequirement; let openFunds, openNearSettings, openLocalModels: () -> Void
    @ScaledMetric(relativeTo: .caption) private var chevronSize: CGFloat = 9
    var body: some View {
        Button { requirement.open(funds: openFunds, nearSettings: openNearSettings, localModels: openLocalModels) } label: {
            HStack(spacing: 4) {
                CalmStatusLabel(requirement.badge, requirement.tone, truncatable: false)
                Image(systemName: "chevron.right").font(.system(size: chevronSize, weight: .semibold)).foregroundStyle(.secondary)
            }.contentShape(Rectangle())
        }.buttonStyle(.plain).tip(requirement.detail).accessibilityLabel("\(requirement.badge). \(requirement.buttonTitle)")
    }
}
