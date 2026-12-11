import CloakAntseed
import SwiftUI

/// Selling inference: list a local model on Antseed, free or paid, and run Antseed's seller.
struct AntseedServeSection: View {
    let mode: AntseedMode; let confirm: (AntseedConfirm) -> Void
    @State private var modelID: String?; @State private var payments: Bool?; @State private var input = "0"; @State private var output = "0"
    @State private var saving = false; @State private var checking = false; @State private var failure: AntseedFailure?; @State private var publicAddress = ""

    private static let plugin = URL(string: "https://www.npmjs.com/package/@antseed/provider-local-llm")!
    private static let sellerPage = URL(string: "http://127.0.0.1:3120")!
    private var paid: Bool { payments ?? (mode.servingActive && !mode.sellerPaymentsOff) }
    private var chosen: AntseedLocalModel? { mode.localModels.first { $0.id == modelID } }
    private var listed: [String: AntseedSellerConfig.Service] { mode.sellerConfig?.providers?["local-llm"]?.services ?? [:] }
    private var nothingListed: Bool { mode.sellerConfig?.providers.map { $0.values.allSatisfy { ($0.services ?? [:]).isEmpty } } ?? false }

    var body: some View {
        Section("Model") {
            if mode.localModels.isEmpty {
                HStack(spacing: 8) {
                    Text("No local models found. Start Ollama or LM Studio, then Refresh.").font(.callout).foregroundStyle(.secondary)
                    Spacer(); Button("Refresh") { Task { await mode.recheck() } }.controlSize(.small)
                }
            } else {
                Picker("Model", selection: $modelID) {
                    Text("Choose").tag(String?.none)
                    ForEach(mode.localModels) { Text("\($0.model) · \($0.server)").tag(Optional($0.id)) }
                }
            }
            Picker("Payments", selection: Binding(get: { paid }, set: { payments = $0 })) { Text("Off").tag(false); Text("On").tag(true) }.pickerStyle(.segmented)
            if paid {
                price("Input", $input); price("Output", $output)
            } else {
                AntseedBullets(["Anyone on the Antseed network can use this model for free.", "No wallet steps.", "New sellers rank low until they build trust, so buyers reach you mostly when they pick you."])
            }
            HStack(spacing: 8) {
                if mode.sellerConfig?.providers?["local-llm"] == nil {
                    VStack(alignment: .leading, spacing: 2) { Text("Saving downloads Antseed's local model plugin.").font(.caption).foregroundStyle(.secondary); DownloadSourceLink(url: Self.plugin) }
                }
                Spacer()
                if saving { ProgressView().controlSize(.small).accessibilityLabel("Saving") }
                if chosen == nil { Text("Choose a model").font(.caption).foregroundStyle(.secondary) }
                Button("Save") { save() }.buttonStyle(.cloakProminent).controlSize(.small).disabled(chosen == nil)
            }
            if let failure { AntseedFailureRow(failure: failure, action: "Dismiss") { self.failure = nil } }
        }
        if !listed.isEmpty {
            Section("Listed") {
                ForEach(listed.keys.sorted(), id: \.self) { id in
                    let pricing = listed[id]?.pricing
                    HStack(spacing: 8) {
                        Text(id).lineLimit(1)
                        Spacer()
                        Text(AntseedFormat.price(pricing?.inputUsdPerMillion ?? 0, pricing?.outputUsdPerMillion ?? 0)).font(.caption).foregroundStyle(.secondary).monospacedDigit()
                        Button("Remove", role: .destructive) { Task { failure = await mode.removeService(id) } }.controlSize(.small)
                    }
                }
            }
        }
        serving
        if paid { readiness }
        reach
    }

    private var serving: some View {
        Section("Serving") {
            LabeledContent("Antseed") {
                HStack(spacing: 8) {
                    StatusPill(mode.seller)
                    if mode.servingActive, mode.sellerPaymentsOff { StatusPill("Payments off", .off) }
                    if mode.servingActive {
                        Button("Stop") { Task { await mode.stopSeller() } }.controlSize(.small)
                    } else if mode.seller == .off {
                        if nothingListed { Text("Save a model first").font(.caption).foregroundStyle(.secondary) }
                        Button("Start") { mode.startSeller(paymentsOff: !paid) }.buttonStyle(.cloakProminent).controlSize(.small).disabled(nothingListed)
                    }
                }
            }
            if case .failed(let failure) = mode.seller { AntseedFailureRow(failure: failure, action: "Start Again") { mode.startSeller(paymentsOff: !paid) } }
            if mode.seller == .outside { Text("Antseed is already serving outside Cloak. Cloak leaves it alone.").font(.callout).foregroundStyle(.secondary) }
            if let status = mode.sellerStatus, mode.seller == .on || mode.seller == .outside {
                LabeledContent("State") { Text(status.state?.capitalized ?? "—") }
                LabeledContent("Peers") { Text(status.peerCount ?? 0, format: .number).monospacedDigit() }
                LabeledContent("Earned today") { Text(status.earningsToday.flatMap(Double.init).map(AntseedFormat.usd) ?? "—").monospacedDigit() }
                LabeledContent("Tokens today") { Text(status.tokensToday ?? 0, format: .number).monospacedDigit() }
                LabeledContent("Channels") { Text(status.activeChannels ?? 0, format: .number).monospacedDigit() }
                ForEach(Array((status.health?.models ?? []).enumerated()), id: \.offset) { _, model in
                    LabeledContent(model.service ?? "Model") {
                        VStack(alignment: .trailing, spacing: 2) {
                            health(model.status)
                            if let reason = model.reason { Text(reason).font(.caption).foregroundStyle(.secondary) }
                        }
                    }
                }
            }
            if mode.servingActive {
                LabeledContent("Dashboard") { Link(destination: Self.sellerPage) { Text(verbatim: Self.sellerPage.absoluteString).monospaced() } }
            }
            AntseedLog(lines: mode.log[.seller] ?? [])
        }
    }

    private var readiness: some View {
        Section("Readiness") {
            let health = mode.sellerStatus?.health, chain = mode.sellerStatus?.onChain
            LabeledContent("Gas") {
                if health?.gas?.depleted == true { StatusPill("Empty", .blocked) }
                else if let eth = health?.gas?.balanceEth { StatusPill("\(eth.formatted(.number.precision(.fractionLength(0...5)))) ETH", .ready) }
                else { StatusPill("Unknown", .off) }
            }
            LabeledContent("Registration") { flag(chain?.registryBound, yes: "Registered", no: "Not registered") }
            LabeledContent("Eligibility") { flag(chain?.eligible, yes: "Eligible", no: "Not eligible") }
            HStack(spacing: 8) {
                Text("Paid serving also needs staked ANTS. See ANTS.").font(.caption).foregroundStyle(.secondary)
                Spacer()
                AntseedPressPill(mode: mode) { $0 == .sellerRegister }
                Button("Register") {
                    confirm(AntseedConfirm(title: "Register as a seller?", message: "Antseed records this Mac as a seller on Base. The transaction needs a little ETH for gas.", button: "Register", action: .sellerRegister, reason: "Authenticate to register as an Antseed seller."))
                }.controlSize(.small)
            }
        }
    }

    private var reach: some View {
        Section("Reach") {
            LabeledContent("Buyers") {
                HStack(spacing: 8) {
                    if checking { ProgressView().controlSize(.small).accessibilityLabel("Checking") }
                    else if let reach = mode.reach { reach.publiclyRoutable == true ? StatusPill("Reachable", .ready) : StatusPill("Not reachable", .attention) }
                    Button("Check") { Task { checking = true; failure = await mode.checkReach(); checking = false } }.controlSize(.small)
                }
            }
            if mode.reach.map({ $0.publiclyRoutable != true }) == true { Text("Set a public address, or forward a port on your router to this Mac.").font(.caption).foregroundStyle(.secondary) }
            HStack(spacing: 8) {
                TextField("Public address", text: $publicAddress, prompt: Text(mode.sellerConfig?.publicAddress ?? "example.com:8080"))
                Button("Save") { Task { failure = await mode.setPublicAddress(publicAddress) } }.controlSize(.small)
            }
        }
    }

    private func price(_ title: String, _ value: Binding<String>) -> some View {
        LabeledContent(title) {
            HStack(spacing: 6) { Text("$").foregroundStyle(.secondary); TextField(title, text: value).labelsHidden().multilineTextAlignment(.trailing).frame(width: 90); Text("per 1M tokens").foregroundStyle(.secondary) }
        }
    }

    private func health(_ status: String?) -> StatusPill {
        switch status { case "healthy": StatusPill("Healthy", .ready); case "failing": StatusPill("Failing", .blocked); default: StatusPill("Unknown", .off) }
    }

    private func flag(_ value: Bool?, yes: String, no: String) -> StatusPill {
        value.map { $0 ? StatusPill(yes, .ready) : StatusPill(no, .attention) } ?? StatusPill("Unknown", .off)
    }

    private func save() {
        guard let chosen else { return }
        Task { saving = true; failure = await mode.saveService(model: chosen, inputUsd: paid ? input : "0", outputUsd: paid ? output : "0"); saving = false }
    }
}
