import CloakAntseed
import SwiftUI

/// Selling inference: list a local model on Antseed, free or paid, and run Antseed's seller.
struct AntseedServeSection: View {
    let mode: AntseedMode; let confirm: (AntseedConfirm) -> Void
    @State private var modelID: String?; @State private var payments: Bool?; @State private var input = "0"; @State private var output = "0"
    @State private var listLimit = 20
    private var saving: Bool { mode.sellerUpdate != nil }
    @State private var check: Task<Void, Never>?
    @State private var checkFailure: AntseedFailure?
    @State private var publicAddress = ""

    private static let plugin = URL(string: "https://www.npmjs.com/package/@antseed/provider-local-llm")!
    private static let sellerPage = URL(string: "http://127.0.0.1:3120")!
    private var paid: Bool { payments ?? (mode.servingActive && !mode.sellerPaymentsOff) }
    private var chosen: AntseedLocalModel? { mode.localModels.first { $0.id == modelID } }
    private var listed: [String: AntseedSellerConfig.Service] { mode.sellerConfig?.providers?["local-llm"]?.services ?? [:] }
    private var otherServices: [String] {
        (mode.sellerConfig?.providers ?? [:]).flatMap { name, provider in
            name == "local-llm" ? [] : (provider.services ?? [:]).keys.map { "\(name) · \($0)" }
        }.sorted()
    }
    private var nothingListed: Bool { listed.isEmpty && otherServices.isEmpty }
    private var validPrices: Bool {
        !paid || (AntseedAction.decimal(input, decimals: 6) != nil && AntseedAction.decimal(output, decimals: 6) != nil)
    }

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
                }.disabled(saving)
                if let chosen {
                    Text("\(chosen.model) · \(chosen.baseURL)").font(.callout).textSelection(.enabled)
                }
            }
            if mode.restoredSeller {
                Text("Payment mode unknown. Stop the restored seller before choosing how to charge.")
            } else {
                Picker("Payments", selection: Binding(get: { paid }, set: { payments = $0 })) { Text("Off").tag(false); Text("On").tag(true) }.pickerStyle(.segmented).disabled(saving || mode.servingActive)
            }
            if paid && !mode.restoredSeller {
                price("Input", $input); price("Output", $output)
                if !validPrices {
                    Text("Use nonnegative prices with up to six decimal places.").font(.caption).foregroundStyle(.secondary)
                }
            } else if !mode.restoredSeller {
                AntseedBullets(["Anyone on the Antseed network can use this model for free.", "No wallet steps.", "New sellers rank low until they build trust, so buyers reach you mostly when they pick you."])
            }
            if mode.savingPlugin || mode.sellerConfig?.providers?["local-llm"] == nil {
                Text("The Antseed command installs its local model plugin when you save. Cloak cannot verify the package separately.")
                    .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                DownloadSourceLink(url: Self.plugin)
            }
            HStack {
                if let update = mode.sellerUpdate {
                    ProgressView().controlSize(.small)
                    Spacer()
                    Button("Cancel", action: mode.cancelSellerUpdate).disabled(update.isCancelled)
                } else {
                    if chosen == nil { Text("Choose a model").font(.caption).foregroundStyle(.secondary) }
                    Spacer()
                    Button("Save") { save() }.buttonStyle(.cloakProminent).controlSize(.small)
                        .disabled(chosen == nil || !validPrices || mode.restoredSeller)
                }
            }
            if let saved = mode.sellerMessage { Text(saved).font(.callout).foregroundStyle(.secondary) }
            if let failure = mode.sellerFailure { AntseedFailureRow(failure: failure, action: "Dismiss") { mode.sellerFailure = nil } }
        }
        .onChange(of: mode.localModels) { if chosen == nil { modelID = nil } }
        .onDisappear { check?.cancel() }
        if !otherServices.isEmpty {
            Section("Other configured services") { Text(otherServices.joined(separator: "\n")).fixedSize(horizontal: false, vertical: true) }
        }
        if !listed.isEmpty {
            Section("Listed") {
                ForEach(listed.keys.sorted().prefix(listLimit), id: \.self) { id in
                    let pricing = listed[id]?.pricing
                    VStack(alignment: .leading, spacing: 5) {
                        Text(id).fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
                        HStack {
                            if let input = pricing?.inputUsdPerMillion, let output = pricing?.outputUsdPerMillion {
                                Text(AntseedFormat.price(input, output)).font(.caption).foregroundStyle(.secondary).monospacedDigit()
                            } else {
                                Text("Price unavailable").font(.caption).foregroundStyle(.secondary)
                            }
                            Spacer()
                            Button("Remove", role: .destructive) {
                                mode.changeSeller("Removed \(id).") { await mode.removeService(id) }
                            }.controlSize(.small).disabled(saving)
                        }
                    }
                }
                if listLimit < listed.count { Button("Show more services") { listLimit += 20 } }
            }
        }
        serving
        if paid && !mode.restoredSeller { readiness }
        reach
    }

    private var serving: some View {
        Section("Serving") {
            AntseedProcessRow(mode: mode, role: .seller, canStart: !nothingListed && !saving) {
                mode.startSeller(paymentsOff: !paid)
            }
            if nothingListed && !mode.servingActive && mode.seller != .outside { Text("Save a model first.").font(.caption) }
            if mode.servingActive && !mode.canUseWallet { Text("Seller health is unavailable without a readable wallet.").font(.caption) }
            if mode.seller == .outside { Text("Antseed is already serving outside Cloak. Cloak leaves it alone.").font(.callout).foregroundStyle(.secondary) }
            if let status = mode.sellerStatus, mode.seller == .on || mode.seller == .outside {
                LabeledContent("State") { Text(status.state?.capitalized ?? "—") }
                LabeledContent("Peers") { Text(status.peerCount?.formatted() ?? "—").monospacedDigit() }
                LabeledContent("Earned today") { Text(status.earningsToday.flatMap(Double.init).map(AntseedFormat.usd) ?? "—").monospacedDigit() }
                LabeledContent("Tokens today") { Text(status.tokensToday?.formatted() ?? "—").monospacedDigit() }
                LabeledContent("Channels") { Text(status.activeChannels?.formatted() ?? "—").monospacedDigit() }
                ForEach(Array((status.health?.models ?? []).enumerated()), id: \.offset) { _, model in
                    LabeledContent(model.service ?? "Model") {
                        VStack(alignment: .trailing, spacing: 2) {
                            health(model.status)
                            if let reason = model.reason { Text(reason).font(.caption).foregroundStyle(.secondary) }
                        }
                    }
                }
            }
            if mode.servingActive && mode.sellerStatus?.health?.running == true {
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
                }.controlSize(.small).disabled(!mode.canUseWallet)
            }
            if !mode.canUseWallet { Text("Registration requires an available Antseed wallet.").font(.caption) }
        }
    }

    private var reach: some View {
        Section("Reach") {
            if !mode.canUseWallet { Text("An available Antseed wallet is required to check reach.").font(.caption) }
            LabeledContent("Buyers") {
                HStack(spacing: 8) {
                    if check != nil { ProgressView().controlSize(.small).accessibilityLabel("Checking") }
                    else if let reach = mode.reach { flag(reach.publiclyRoutable, yes: "Reachable", no: "Not reachable") }
                    Button("Check") {
                        check = Task {
                            let failure = await mode.checkReach()
                            if !Task.isCancelled { checkFailure = failure }
                            check = nil
                        }
                    }.controlSize(.small).disabled(check != nil || saving || !mode.canUseWallet)
                }
            }
            if let checkFailure, check == nil { AntseedFailureRow(failure: checkFailure, action: "Dismiss") { self.checkFailure = nil } }
            if mode.reach?.publiclyRoutable == false { Text("Set a public address, or forward a port on your router to this Mac.").font(.caption).foregroundStyle(.secondary) }
            LabeledContent("Public address") {
                HStack(spacing: 8) {
                    TextField("Public address", text: $publicAddress, prompt: Text(mode.sellerConfig?.publicAddress ?? "example.com:8080"), axis: .vertical).labelsHidden()
                    Button("Save") {
                        let address = publicAddress
                        checkFailure = nil
                        mode.changeSeller("Saved the public address.") { await mode.setPublicAddress(address) }
                    }.controlSize(.small).disabled(!AntseedMode.validPublicAddress(publicAddress) || saving || check != nil)
                }
            }
            if !AntseedMode.validPublicAddress(publicAddress) {
                Text("Enter a host and port from 1 to 65535.").font(.caption).foregroundStyle(.secondary)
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
        let rates = paid ? (input, output) : ("0", "0")
        mode.changeSeller("Saved \(chosen.model).", plugin: mode.sellerConfig?.providers?["local-llm"] == nil) {
            await mode.saveService(model: chosen, inputUsd: rates.0, outputUsd: rates.1)
        }
    }
}
