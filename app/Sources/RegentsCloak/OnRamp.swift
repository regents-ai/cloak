import AppKit
import Foundation
import SwiftUI

enum CardOnRamp {
    enum PaymentMethod: String, CaseIterable, Identifiable, Sendable {
        case stripeLink = "stripe_link", applePay = "apple_pay", card = "card"
        var id: Self { self }
        var title: String { switch self { case .stripeLink: "Stripe Link"; case .applePay: "Apple Pay"; case .card: "Debit Card" } }
    }

    enum Target: Equatable, Identifiable {
        case baseUSDC(address: String), tempoUSDCe(address: String), ethereumETH(address: String)
        var id: String { "\(network):\(asset):\(address)" }
        var address: String { switch self { case .baseUSDC(let a), .tempoUSDCe(let a), .ethereumETH(let a): a } }
        var network: String { switch self { case .baseUSDC: "base"; case .tempoUSDCe: "tempo"; case .ethereumETH: "ethereum" } }
        var asset: String { switch self { case .baseUSDC: "USDC"; case .tempoUSDCe: "USDC.e"; case .ethereumETH: "ETH" } }
        var title: String { switch self { case .baseUSDC: "Add USDC on Base"; case .tempoUSDCe: "Add USDC.e on Tempo"; case .ethereumETH: "Add ETH on Ethereum" } }
        var subtitle: String {
            switch self {
            case .baseUSDC: "Delivered straight to your local Venice Base wallet via Stripe Link / Apple Pay."
            case .tempoUSDCe: "Delivered straight to your local Boundless Tempo wallet via Stripe Link / Apple Pay."
            case .ethereumETH: "Delivered straight to your local Anon Inference ETH wallet via Stripe Link / Apple Pay."
            }
        }
        var defaultAmount: Int { 10 }
    }

    enum Failure: LocalizedError {
        case invalidAmount, invalidEndpoint, unavailable(String)
        var errorDescription: String? {
            switch self {
            case .invalidAmount: "Enter a whole dollar amount between $5 and $500."
            case .invalidEndpoint: "Card funding endpoint is not configured in this build."
            case .unavailable(let d): d
            }
        }
    }

    static var isConfigured: Bool { coinbaseAppID != nil || configuredSessionEndpoint != nil }
    private static var configuredSessionEndpoint: URL? {
        (Bundle.main.infoDictionary?["CloakOnRampSessionURL"] as? String).flatMap { !$0.isEmpty ? URL(string: $0) : nil }.flatMap { $0.scheme == "https" ? $0 : nil }
    }
    private static var sessionEndpoint: URL? { configuredSessionEndpoint ?? URL(string: "https://regents.sh/api/cloak/onramp/session") }
    private static var coinbaseAppID: String? { (Bundle.main.infoDictionary?["CloakCoinbaseOnRampAppID"] as? String).flatMap { $0.isEmpty ? nil : $0 } }

    private final class NoRedirectDelegate: NSObject, URLSessionTaskDelegate, Sendable {
        func urlSession(_ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse, newRequest request: URLRequest, completionHandler: @escaping (URLRequest?) -> Void) { completionHandler(nil) }
    }

    static func checkoutURL(for target: Target, amountUSD: Int, preferredMethod: PaymentMethod = .stripeLink) async throws(Failure) -> URL {
        let profile = AppSettings.securityProfile(in: .standard)
        guard profile == .privateCloud else { throw .unavailable("Card checkout is disabled in \(profile.title) mode because it connects directly to an external KYC provider.") }
        guard (5...500).contains(amountUSD) else { throw .invalidAmount }
        if target.network != "tempo", let appID = coinbaseAppID {
            var comps = URLComponents(string: "https://pay.coinbase.com/buy/select-asset")!
            comps.queryItems = [
                URLQueryItem(name: "appId", value: appID), URLQueryItem(name: "addresses", value: #"{"\#(target.address)":["\#(target.network)"]}"#),
                URLQueryItem(name: "assets", value: #"["\#(target.asset)"]"#), URLQueryItem(name: "presetFiatAmount", value: String(amountUSD)), URLQueryItem(name: "fiatCurrency", value: "USD"),
            ]
            if let url = comps.url { return url }
        }
        guard let endpoint = sessionEndpoint else { throw .invalidEndpoint }
        var req = URLRequest(url: endpoint); req.httpMethod = "POST"; req.setValue("application/json", forHTTPHeaderField: "Content-Type"); req.timeoutInterval = 15
        req.httpBody = try? JSONSerialization.data(withJSONObject: [
            "address": target.address, "network": target.network, "asset": target.asset, "amount_usd": amountUSD,
            "preferred_method": preferredMethod.rawValue, "payment_methods": PaymentMethod.allCases.map(\.rawValue),
        ])
        let data: Data; let response: URLResponse
        do {
            let cfg = URLSessionConfiguration.ephemeral; cfg.httpCookieStorage = nil; cfg.httpShouldSetCookies = false; cfg.urlCache = nil
            cfg.timeoutIntervalForRequest = 15; cfg.timeoutIntervalForResource = 20
            let session = URLSession(configuration: cfg, delegate: NoRedirectDelegate(), delegateQueue: nil)
            defer { session.finishTasksAndInvalidate() }
            (data, response) = try await session.data(for: req)
        } catch { throw .unavailable("Couldn't reach the card checkout service. Check your connection or send \(target.asset) directly to the wallet address.") }
        guard let http = response as? HTTPURLResponse, (200...299).contains(http.statusCode) else {
            throw .unavailable("Card checkout isn't active on this endpoint yet. You can still send \(target.asset) directly to your local wallet address.")
        }
        struct Reply: Decodable { let url, redirect_url, hosted_url: URL? }
        guard let d = try? JSONDecoder().decode(Reply.self, from: data), let checkout = d.url ?? d.redirect_url ?? d.hosted_url, checkout.scheme == "https" else {
            throw .unavailable("Card checkout returned an unexpected response. You can still fund directly via your wallet address.")
        }
        return checkout
    }
}

struct CardOnRampSheet: View {
    let target: CardOnRamp.Target; let onRefresh: () -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var amountText: String; @State private var paymentMethod: CardOnRamp.PaymentMethod = .stripeLink
    @State private var loading = false; @State private var openedBrowser = false; @State private var errorMessage: String?
    @State private var checkoutTask: Task<Void, Never>?

    init(target: CardOnRamp.Target, onRefresh: @escaping () -> Void) {
        self.target = target; self.onRefresh = onRefresh; _amountText = State(initialValue: String(target.defaultAmount))
    }

    var body: some View {
        ActionSheetChrome(title: target.title, subtitle: target.subtitle, symbol: "creditcard.fill", width: 480, minHeight: 360, height: 470, maxHeight: 640, onDismissRequest: { if !loading { dismiss() } }) {
            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    VStack(alignment: .leading, spacing: 6) {
                        Text("Pay with").font(.subheadline.weight(.semibold))
                        ViewThatFits(in: .horizontal) {
                            paymentPicker.pickerStyle(.segmented).labelsHidden().fixedSize(horizontal: true, vertical: false)
                            paymentPicker.pickerStyle(.menu).labelsHidden()
                        }.disabled(loading)
                    }
                    VStack(alignment: .leading, spacing: 6) {
                        Text("Amount").font(.subheadline.weight(.semibold))
                        TMFlowLayout(spacing: 8) {
                            ForEach([5, 10, 25, 50], id: \.self) { p in
                                Button("$\(p)") { amountText = String(p); errorMessage = nil }
                                    .buttonStyle(.cloakPush).tint(amountText == String(p) ? .accentColor : nil)
                                    .monospacedDigit().disabled(loading).fixedSize()
                            }
                            HStack(spacing: 4) {
                                Text("$").foregroundStyle(.secondary)
                                TextField("Amount", text: $amountText, prompt: Text("10"))
                                    .labelsHidden().textFieldStyle(.roundedBorder).monospacedDigit()
                                    .frame(minWidth: 72, maxWidth: 104).disabled(loading)
                            }
                        }
                    }
                    CopyableAddressRow("Your wallet", value: target.address)
                    let isEth = target.network == "ethereum"
                    InlineNoticeBanner(
                        isEth ? "Warning: Card checkout connects directly in your default browser (not over Tor) and requires external KYC, which links your identity to this Ethereum funding address. For maximum anonymity, fund this wallet directly from a separate source instead."
                              : "Stripe Link & Apple Pay checkout connects directly in your default browser (not through Tor) and requires external KYC to deliver \(target.asset) straight to this Mac's self-custodial wallet. Regents never custodies your keys, and your AI prompts stay separate.",
                        tone: isEth ? .attention : .off, symbol: isEth ? "exclamationmark.triangle.fill" : "lock.shield")
                    if let errorMessage { InlineNoticeBanner(errorMessage, tone: .attention) }
                    if openedBrowser { InlineNoticeBanner("Checkout opened in your browser. Once it finishes, click Check Balance.", tone: .ready) }
                }.padding(18).frame(maxWidth: .infinity, alignment: .leading)
            }
        } footer: {
            Button("Close") { dismiss() }.keyboardShortcut(.cancelAction).disabled(loading).fixedSize(); Spacer(minLength: 0)
            if openedBrowser {
                Button("Check Balance") { onRefresh(); dismiss() }.buttonStyle(.cloakProminent).fixedSize()
            } else {
                Button(action: startCheckout) {
                    HStack(spacing: 6) {
                        if loading { ProgressView().controlSize(.small) }
                        else { Image(systemName: "arrow.up.right").accessibilityHidden(true) }
                        Text(loading ? "Opening \(paymentMethod.title)…" : "Continue with \(paymentMethod.title)")
                    }
                }.buttonStyle(.cloakProminent).disabled(loading).fixedSize()
            }
        }
        .modalEditingGuard(loading)
        .onDisappear { checkoutTask?.cancel(); checkoutTask = nil }
    }

    private var paymentPicker: some View {
        Picker("Payment Method", selection: $paymentMethod) { ForEach(CardOnRamp.PaymentMethod.allCases) { Text($0.title).tag($0) } }
    }

    private func startCheckout() {
        guard !loading else { return }
        guard let amount = Int(amountText.trimmingCharacters(in: .whitespaces)), (5...500).contains(amount) else { errorMessage = CardOnRamp.Failure.invalidAmount.errorDescription; return }
        loading = true; errorMessage = nil
        checkoutTask?.cancel()
        checkoutTask = Task {
            defer { loading = false; checkoutTask = nil }
            do {
                let url = try await CardOnRamp.checkoutURL(for: target, amountUSD: amount, preferredMethod: paymentMethod)
                guard !Task.isCancelled else { return }
                NSWorkspace.shared.open(url)
                openedBrowser = true
            } catch {
                guard !Task.isCancelled else { return }
                errorMessage = error.localizedDescription
            }
        }
    }
}
