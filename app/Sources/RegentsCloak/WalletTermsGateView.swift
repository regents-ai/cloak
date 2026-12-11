import SwiftUI

struct WalletTermsGateView: View {
    let settings: AppSettings; var readOnly = false; var embeddedInForm = false; var onCancel: (() -> Void)? = nil
    @Environment(\.dismiss) private var dismiss
    @State private var acceptedTerms = false; @State private var acceptedPrivacy = false
    private static let walletGuideURL = URL(string: "https://regents.sh/docs/cloak/wallets")!

    private static let termsBullets: [LocalizedStringKey] = [
        "**Beta software (\"as is\"):** Regents Cloak is open-source beta software offered by Regents Labs without warranties or guarantees of any kind.",
        "**Funds are not guaranteed:** Regents Labs never custodies your keys, cannot recover lost keys or deposits, and does not guarantee the safety or availability of any funds you transfer.",
        "**Blockchains are not always safe:** Public blockchains, smart contracts, payment channels, RPC nodes, and bridges carry inherent technical and financial risks, including bugs, exploits, failed transactions, or permanent loss of funds.",
        "**Unaudited contracts & bridging:** Neither Cloak's wallet integrations nor the underlying third-party smart contracts and bridges (Tempo / MPP, Base / x402 / USDC, Ethereum L1 / zkAPI, Arc / Circle Gateway & CCTP V2) have been audited by Regents Labs.",
        "**Self-custody & limits:** Keys stay strictly on this Mac and never sync to iCloud. Keep balances small ($5–$20), withdraw or back up before wiping or switching Macs, and note the 30-day protocol limit on untouched zkAPI deposits.",
    ]
    private static let privacyBullets: [LocalizedStringKey] = [
        "**Zero data sent to Regents Labs (local storage only):** Regents Labs has no servers in your chat or payment path and never collects, logs, stores, or sells your prompts, chats, wallet addresses, private keys, IP address, or telemetry. Cloak stores your saved chats (encrypted), settings, local spend receipts, and self-custodial wallet keys (in macOS Keychain, never synced to iCloud) **exclusively on this Mac**.",
        "**Third-party integrations:** External services Cloak connects to (Boundless, Venice AI, NEAR AI Cloud, zkAPI, Tempo, Base, Ethereum, and Arc RPCs, Circle Gateway/IRIS, Hugging Face model hosts, and Darkbloom) are chosen to avoid storing or sharing data where possible, **but they are independent third parties** outside Regents Labs' control and governed by their own terms and privacy policies.",
        "**Tor vs. direct connections:** When Tor is enabled, your IP is masked through Tor relays. When you turn Tor off (direct NEAR or direct Private Cloud), the selected provider and RPC see your Mac's IP address.",
        "**Opt-in NEAR AI Traces:** Trace export is off by default. If you enable **Share traces** and upload exported chats to NEAR AI Gateway / Trace Commons, those chats are shared with that entity under its terms.",
    ]

    private var canSign: Bool { acceptedTerms && acceptedPrivacy }
    private var headerSubtitle: String {
        readOnly ? (settings.walletTermsAcceptedAt.map { "Signed locally on this Mac on \($0.formatted(date: .abbreviated, time: .shortened))." } ?? "Signed locally on this Mac.")
                 : "Review and sign before viewing Cloak's wallets and funding screens."
    }

    private func closeSheet() { if let onCancel { onCancel() } else { dismiss() } }

    var body: some View {
        if embeddedInForm {
            Form {
                Section { headerRow.padding(.vertical, 2) }
                Section { TermsBulletList(bullets: Self.termsBullets) } header: { Label("Terms", systemImage: "exclamationmark.shield") }
                Section { TermsBulletList(bullets: Self.privacyBullets) } header: { Label("Privacy Policy", systemImage: "hand.raised") }
                if !readOnly {
                    Section("Sign Locally") {
                        consentToggles
                        let lockNote = Label("Signed on this Mac only.", systemImage: "lock.fill").font(.caption).foregroundStyle(.secondary)
                        let signBtn = Button("Sign & Continue") { settings.acceptWalletTerms() }.buttonStyle(.cloakProminent).disabled(!canSign).fixedSize()
                        ViewThatFits(in: .horizontal) {
                            HStack(spacing: 10) { lockNote.fixedSize(horizontal: true, vertical: false); Spacer(minLength: 8); signBtn }
                            VStack(alignment: .leading, spacing: 8) { lockNote.fixedSize(horizontal: false, vertical: true); HStack { Spacer(minLength: 0); signBtn } }
                        }
                    }
                }
            }
        } else {
            VStack(spacing: 0) {
                headerRow.padding(.horizontal, 22).padding(.vertical, 16)
                Divider()
                ScrollView {
                    VStack(alignment: .leading, spacing: 16) {
                        SectionGroup("Terms", symbol: "exclamationmark.shield") { TermsBulletList(bullets: Self.termsBullets) }
                        Divider()
                        SectionGroup("Privacy Policy", symbol: "hand.raised") { TermsBulletList(bullets: Self.privacyBullets) }
                        if !readOnly {
                            Divider()
                            VStack(alignment: .leading, spacing: 10) { consentToggles }
                        }
                    }.padding(.horizontal, 22).padding(.vertical, 16)
                }.frame(maxWidth: .infinity, maxHeight: .infinity).textSelection(.enabled)
                Divider()
                if readOnly {
                    let lockNote = Label("Stored on this Mac only.", systemImage: "lock.fill").font(.caption).foregroundStyle(.secondary)
                    let doneBtn = Button("Done", action: closeSheet).keyboardShortcut(.cancelAction).fixedSize()
                    ViewThatFits(in: .horizontal) {
                        HStack(spacing: 10) { lockNote.fixedSize(horizontal: true, vertical: false); Spacer(minLength: 8); doneBtn }
                        VStack(alignment: .leading, spacing: 8) { lockNote.fixedSize(horizontal: false, vertical: true); HStack { Spacer(minLength: 0); doneBtn } }
                    }.padding(.horizontal, 22).padding(.vertical, 14)
                } else {
                    let lockNote = Label("Signed on this Mac only.", systemImage: "lock.fill").font(.caption).foregroundStyle(.secondary)
                    let actions = HStack(spacing: 10) {
                        if let onCancel { Button("Cancel", action: onCancel).keyboardShortcut(.cancelAction).fixedSize() }
                        Button("Sign & Continue") { settings.acceptWalletTerms() }.buttonStyle(.cloakProminent).disabled(!canSign).keyboardShortcut(.defaultAction).fixedSize()
                    }
                    ViewThatFits(in: .horizontal) {
                        HStack(spacing: 10) { lockNote.fixedSize(horizontal: true, vertical: false); Spacer(minLength: 8); actions }
                        VStack(alignment: .leading, spacing: 8) { lockNote.fixedSize(horizontal: false, vertical: true); HStack { Spacer(minLength: 0); actions } }
                    }.padding(.horizontal, 22).padding(.vertical, 14)
                }
            }
            .frame(minWidth: 320, idealWidth: 640, maxWidth: 680, minHeight: 420, idealHeight: 580)
            .onExitCommand { closeSheet() }
            .dismissOnSheetRequest { closeSheet() }
        }
    }

    private var headerRow: some View {
        let titleBlock = HStack(alignment: .top, spacing: 10) {
            Image(systemName: "doc.text.magnifyingglass").font(.title2).foregroundStyle(.orange).accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 8) {
                        Text("Terms & Privacy").font(.headline).fixedSize(horizontal: true, vertical: false)
                        StatusPill("Beta", .attention).fixedSize()
                    }
                    VStack(alignment: .leading, spacing: 4) {
                        Text("Terms & Privacy").font(.headline).fixedSize(horizontal: false, vertical: true)
                        StatusPill("Beta", .attention).fixedSize()
                    }
                }
                Text(headerSubtitle).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }.frame(minWidth: 0, maxWidth: .infinity, alignment: .leading)
        }
        let guideLink = Link(destination: Self.walletGuideURL) {
            HStack(spacing: 3) { Text("Wallet guide"); Image(systemName: "arrow.up.right").font(.caption2).accessibilityHidden(true) }.font(.caption)
        }.fixedSize()
        return ViewThatFits(in: .horizontal) {
            HStack(alignment: .center, spacing: 10) { titleBlock.frame(minWidth: 160, idealWidth: 220, maxWidth: .infinity, alignment: .leading); guideLink }
            VStack(alignment: .leading, spacing: 8) { titleBlock; HStack { Spacer(minLength: 0); guideLink } }
        }
    }

    @ViewBuilder private var consentToggles: some View {
        Toggle(isOn: $acceptedTerms) {
            Text("I accept the Beta Terms of Service and understand that funds are not guaranteed and smart contracts/bridges have not been audited by Regents Labs.").font(.callout).fixedSize(horizontal: false, vertical: true)
        }.toggleStyle(.checkbox)
        Toggle(isOn: $acceptedPrivacy) {
            Text("I have read the Privacy Policy, including third-party integration boundaries and opt-in NEAR AI Traces sharing.").font(.callout).fixedSize(horizontal: false, vertical: true)
        }.toggleStyle(.checkbox)
    }
}

private struct TermsBulletList: View {
    let bullets: [LocalizedStringKey]
    var body: some View {
        VStack(alignment: .leading, spacing: 7) {
            ForEach(Array(bullets.enumerated()), id: \.offset) { _, b in
                HStack(alignment: .top, spacing: 8) {
                    Text("•").foregroundStyle(.secondary).accessibilityHidden(true)
                    Text(b).font(.callout).foregroundStyle(.primary.opacity(0.9)).fixedSize(horizontal: false, vertical: true)
                }
            }
        }.padding(.vertical, 2)
    }
}
