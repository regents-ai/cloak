import CloakChat
import SwiftUI

/// What a cloud mode needs before it can send: a key, funds, or the prompt
/// rewriter. Shown as a card under `EmptyChatHeader`, whose state word is
/// `badge`, and as a pill beside the message box, mid-chat too.
struct ModeSetupRequirement: Equatable {
    enum Destination: Equatable {
        case funds
        case nearSettings
        case localModels
    }

    let badge: String
    let tone: Tone
    let headline: String
    let detail: String
    let buttonTitle: String
    let destination: Destination

    private static func key(_ headline: String, _ detail: String, _ destination: Destination) -> Self {
        Self(badge: "Key needed", tone: .attention, headline: headline, detail: detail, buttonTitle: "Add Key…", destination: destination)
    }

    private static func funds(_ headline: String, _ detail: String, button: String = "Add Funds…") -> Self {
        Self(badge: "Funds needed", tone: .attention, headline: headline, detail: detail, buttonTitle: button, destination: .funds)
    }

    @MainActor
    static func evaluate(
        chat: Chat, mode: Chat.Kind, agent: Bool, conversation: Conversation?
    ) -> ModeSetupRequirement? {
        switch mode {
        case .llama:
            return nil

        case .near:
            if chat.nearMode.hasKey == false {
                return key(
                    "\(Chat.Kind.near.name) key", "Add your key from cloud.near.ai to chat on NEAR's checked hardware. No crypto needed.",
                    .nearSettings)
            }
            if chat.nearMode.keyVerification == .rejected {
                return ModeSetupRequirement(
                    badge: "Key rejected", tone: .blocked, headline: "\(Chat.Kind.near.name) key rejected",
                    detail: "NEAR AI Cloud rejected your saved API key. Update your key in NEAR AI settings.",
                    buttonTitle: "Update Key…", destination: .nearSettings)
            }
            return nil

        case .token:
            // With prompt rewriting on, a direct Private Cloud message never
            // goes without the rewriter on this Mac.
            if !agent, !chat.settings.tokenTor, !chat.settings.neverReword, !chat.canRewordLocally {
                if !chat.rewordingDownload.fits {
                    return ModeSetupRequirement(
                        badge: "Too large", tone: .blocked, headline: "Prompt rewriter",
                        detail:
                            "This Mac can't run the prompt rewriter. Turn rewriting off in Settings, or use \(Chat.Kind.llama.name) or \(Chat.Kind.near.name).",
                        buttonTitle: "Local Models…", destination: .localModels)
                }
                return ModeSetupRequirement(
                    badge: "Not downloaded", tone: .off, headline: "Prompt rewriter",
                    detail: "\(Chat.Kind.token.name) rewrites each prompt on this Mac first. Download the rewriter, or turn rewriting off.",
                    buttonTitle: "Local Models…", destination: .localModels)
            }
            // Built-in agent supports both Venice (DIEM/account credits or Base USDC x402)
            // and Boundless (Tempo USDC.e).
            let veniceActive = agent ? chat.usesVeniceForAgent(in: conversation) : chat.usesVenice(for: conversation)
            if veniceActive {
                let pays = conversation?.venice?.pays ?? chat.settings.venicePays
                switch pays {
                case .wallet:
                    if chat.veniceMode.presence == .absent {
                        return funds(
                            "Venice wallet", "Create a Base USDC wallet on this Mac and add $5–$10, or use a Venice account key (DIEM / credits) instead.",
                            button: "Set Up Venice…")
                    }
                    if let credit = chat.veniceMode.credit, !credit.canSpend {
                        return funds("Venice credit", "Add $5–$10 from your Base USDC wallet to start chatting over Tor.")
                    }
                    return nil
                case .key:
                    switch chat.veniceMode.accountReadiness() {
                    case .noKey:
                        return key(
                            "Venice account key",
                            "Save a Venice Inference key to use daily DIEM credits or account credits, or switch to a Base USDC wallet in Funds.",
                            .funds)
                    case .expired:
                        return ModeSetupRequirement(
                            badge: "Key expired", tone: .blocked, headline: "Venice API key expired",
                            detail: "Replace your expired Venice Inference key in Funds, or switch to a Base USDC wallet.",
                            buttonTitle: "Manage Funds…", destination: .funds)
                    case .accessDenied:
                        return ModeSetupRequirement(
                            badge: "Access denied", tone: .blocked, headline: "Venice key access paused",
                            detail: "Venice reported that this API key cannot spend right now. Check key permissions on venice.ai or open Funds.",
                            buttonTitle: "Manage Funds…", destination: .funds)
                    case .checkFailed(let stop) where stop.kind == .key:
                        return ModeSetupRequirement(
                            badge: "Invalid key", tone: .blocked, headline: "Venice rejected your key",
                            detail: "Update your Venice Inference API key in Funds to use DIEM or account credits.",
                            buttonTitle: "Manage Funds…", destination: .funds)
                    case .zeroCredit:
                        return funds(
                            "Venice account credits",
                            "No DIEM or USD credits are available right now. Wait for daily DIEM refresh, add credits on venice.ai, or switch to a Base USDC wallet.",
                            button: "Manage Funds…")
                    case .keychainUnreadable, .uncheckedSaved, .checkFailed, .ready:
                        return nil
                    }
                }
            } else {
                if chat.wallet.presence == .absent {
                    return funds(
                        "Tempo wallet", "Create a Tempo wallet on this Mac and add USDC.e to pay each message through Boundless.",
                        button: "Set Up Wallet…")
                }
                if chat.wallet.lacksFunds {
                    return funds("Tempo balance", "Send USDC.e on Tempo to your Boundless wallet address in Funds to start chatting.")
                }
                return nil
            }

        case .v:
            switch chat.payer.state {
            case .none:
                return funds("ETH deposit", "Send ETH on Ethereum and make a $5–$10 deposit to pay each message with a one-time key.")
            case .taken:
                return funds("Deposit closed", "Your earlier deposit was closed on-chain. Make a new $5–$10 deposit in Funds to keep chatting.")
            case .unread:
                guard chat.payer.savedExpiry == nil else { return nil }
                return funds(
                    "ETH deposit", "Start Cloak, then make a $5–$10 ETH deposit to pay each message with a one-time key.",
                    button: "Open Funds…")
            case .depositing, .ready, .settling, .withdrawing, .failed:
                if chat.payer.band(at: .now) == .due {
                    return ModeSetupRequirement(
                        badge: "Expired", tone: .blocked, headline: "ETH deposit expired",
                        detail: "Your 30-day Anon Inference deposit expired. Withdraw or create a new deposit in Funds.",
                        buttonTitle: "Open Funds…", destination: .funds)
                }
                return nil
            }
        }
    }
}

struct ModeSetupCard: View {
    let requirement: ModeSetupRequirement
    let openFunds: () -> Void
    let openNearSettings: () -> Void
    let openLocalModels: () -> Void

    var body: some View {
        Card {
            Text(requirement.headline)
                .font(.headline)
            Text(requirement.detail)
                .font(.callout)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            Button(requirement.buttonTitle) {
                switch requirement.destination {
                case .funds: openFunds()
                case .nearSettings: openNearSettings()
                case .localModels: openLocalModels()
                }
            }
            .buttonStyle(.borderedProminent)
        }
        .padding(.top, 8)
    }
}

struct ModeSetupPill: View {
    let requirement: ModeSetupRequirement
    let openFunds: () -> Void
    let openNearSettings: () -> Void
    let openLocalModels: () -> Void
    /// The chevron, which grows with the pill beside it.
    @ScaledMetric(relativeTo: .caption) private var chevronSize: CGFloat = 9

    var body: some View {
        Button {
            switch requirement.destination {
            case .funds: openFunds()
            case .nearSettings: openNearSettings()
            case .localModels: openLocalModels()
            }
        } label: {
            HStack(spacing: 4) {
                StatusPill(requirement.badge, requirement.tone)
                Image(systemName: "chevron.right")
                    .font(.system(size: chevronSize, weight: .semibold))
                    .foregroundStyle(.secondary)
            }
            .contentShape(.capsule)
        }
        .buttonStyle(.plain)
        .tip(requirement.detail)
        .accessibilityLabel("\(requirement.badge). \(requirement.buttonTitle)")
    }
}
