import CloakAntseed
import SwiftUI

/// Selling inference: list a local model on Antseed, free or paid, and run Antseed's seller.
struct AntseedServeSection: View {
    let mode: AntseedMode
    let openModels: () -> Void
    let openColony: () -> Void
    let openUse: () -> Void
    let openAnts: () -> Void
    let confirm: (AntseedConfirm) -> Void
    @State private var modelID: String?
    @State private var payments: Bool?
    @State private var input = "0"
    @State private var output = "0"
    private var saving: Bool { mode.sellerUpdate != nil }
    @State private var check: Task<Void, Never>?
    @State private var checkFailure: AntseedFailure?
    @State private var publicAddress = ""

    private static let plugin = URL(string: "https://www.npmjs.com/package/@antseed/provider-local-llm")!
    private static let sellerPage = URL(string: "http://127.0.0.1:3120")!
    private var paid: Bool {
        if mode.servingActive && !mode.restoredSeller { return !mode.sellerPaymentsOff }
        return payments ?? false
    }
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
        AntseedActionGuideSection(steps: AntseedActionGraph.serveSteps(mode: mode, paid: paid, nothingListed: nothingListed)) { intent in
            switch intent {
            case .openLocalModels: openModels()
            case .refreshLocalModels: Task { await mode.recheck() }
            case .switchToColony: openColony()
            case .switchToUse: openUse()
            case .switchToAnts: openAnts()
            case .stopRestoredSeller: Task { await mode.stop(.seller) }
            case .copyWalletAddress:
                if case .ready(let addr) = mode.wallet { _ = Clipboard.copy(addr) }
            case .startDownloadedModel:
                if let first = mode.downloadedModels.first {
                    Task {
                        if let started = await mode.startDownloadedCloakModel(first.id) {
                            modelID = started.id
                        }
                    }
                }
            default: break
            }
        }
        Section("Model") {
            if mode.localModels.isEmpty {
                AntseedAdaptiveRow {
                    Text("No local models found. Start Ollama, LM Studio, llama-server, mlx-serve, Basalt Mac or TensorFold, then Refresh.")
                        .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                } trailing: {
                    TMFlowLayout(spacing: 8) {
                        Button("Open Models", action: openModels).controlSize(.small).fixedSize()
                        Button("Refresh") { Task { await mode.recheck() } }.controlSize(.small).fixedSize()
                    }
                }
            } else {
                Picker("Model", selection: $modelID) {
                    Text("Choose").tag(String?.none)
                    ForEach(mode.localModels) {
                        Text(verbatim: "\($0.model) · \($0.server)")
                            .lineLimit(1)
                            .truncationMode(.middle)
                            .tag(Optional($0.id))
                    }
                }.disabled(saving)
                if let chosen {
                    Text(verbatim: "\(chosen.model) · \(chosen.baseURL)").font(.callout).textSelection(.enabled)
                        .environment(\.layoutDirection, .leftToRight).fixedSize(horizontal: false, vertical: true)
                }
            }
            AntseedDownloadedModelsStrip(mode: mode) { started in
                modelID = started.id
            }
            if mode.restoredSeller {
                AntseedAdaptiveRow {
                    Text("Payment mode unknown. Stop the restored seller before choosing how to charge.")
                        .fixedSize(horizontal: false, vertical: true)
                } trailing: {
                    Button("Stop Restored Seller", role: .destructive) { Task { await mode.stop(.seller) } }
                        .controlSize(.small).fixedSize().disabled(mode.seller == .stopping)
                }
            } else {
                Picker("Payments", selection: Binding(get: { paid }, set: { payments = $0 })) { Text("Off").tag(false); Text("On").tag(true) }.pickerStyle(.segmented).disabled(saving || mode.servingActive)
            }
            if paid && !mode.restoredSeller {
                price("Input", $input); price("Output", $output)
                if !validPrices {
                    Text("Use nonnegative prices with up to six decimal places.")
                        .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                }
            } else if !mode.restoredSeller {
                AntseedBullets(["Anyone on the Antseed network can use this model for free.", "No wallet steps.", "New sellers rank low until they build trust, so buyers reach you mostly when they pick you."])
            }
            if mode.savingPlugin || mode.sellerConfig?.providers?["local-llm"] == nil {
                Text("The Antseed command installs its local model plugin when you save. Cloak cannot verify the package separately.")
                    .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                DownloadSourceLink(url: Self.plugin).environment(\.layoutDirection, .leftToRight)
            }
            HStack {
                if mode.sellerUpdate != nil {
                    ProgressView().controlSize(.small)
                    Spacer()
                    Button("Cancel", action: mode.cancelSellerUpdate).disabled(mode.cancellingSellerUpdate).fixedSize()
                } else {
                    if chosen == nil { Text("Choose a model").font(.caption).foregroundStyle(.secondary) }
                    Spacer()
                    Button("Save") { save() }.buttonStyle(.cloakProminent).controlSize(.small).fixedSize()
                        .disabled(chosen == nil || !validPrices || mode.restoredSeller)
                }
            }
            if let saved = mode.sellerMessage {
                Text(verbatim: saved).font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
            if let failure = mode.sellerFailure { AntseedFailureRow(failure: failure, action: "Dismiss") { mode.sellerFailure = nil } }
        }
        .onChange(of: mode.localModels) { if chosen == nil { modelID = nil } }
        .onChange(of: mode.wallet) { check?.cancel(); check = nil; checkFailure = nil }
        .onChange(of: mode.canUseWallet) { if !mode.canUseWallet { check?.cancel(); check = nil } }
        .onDisappear { check?.cancel(); check = nil }
        if !otherServices.isEmpty {
            Section("Other configured services (\(otherServices.count.formatted()))") {
                AntseedBoundedList(count: otherServices.count, threshold: 8, height: 220, spacing: 6) {
                    ForEach(otherServices, id: \.self) {
                        Text(verbatim: $0).fixedSize(horizontal: false, vertical: true)
                    }
                }
            }
        }
        if !listed.isEmpty {
            let sortedIDs = listed.keys.sorted()
            Section("Listed (\(sortedIDs.count.formatted()))") {
                AntseedBoundedList(count: sortedIDs.count, threshold: 8, height: 260, spacing: 8) {
                    ForEach(sortedIDs, id: \.self) { id in
                        let pricing = listed[id]?.pricing
                        VStack(alignment: .leading, spacing: 5) {
                            Text(verbatim: id).fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
                            AntseedAdaptiveRow {
                                if let input = pricing?.inputUsdPerMillion, let output = pricing?.outputUsdPerMillion {
                                    Text(verbatim: AntseedFormat.price(input, output))
                                        .font(.caption).foregroundStyle(.secondary).monospacedDigit()
                                        .fixedSize(horizontal: false, vertical: true)
                                } else {
                                    Text("Price unavailable").font(.caption).foregroundStyle(.secondary)
                                }
                            } trailing: {
                                Button("Remove", role: .destructive) {
                                    mode.changeSeller("Removed \(id).") { await mode.removeService(id) }
                                }.controlSize(.small).fixedSize().disabled(saving)
                            }
                        }
                    }
                }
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
            if mode.servingActive && !mode.canUseWallet { Text("Seller health is unavailable without a readable wallet.").font(.caption).fixedSize(horizontal: false, vertical: true) }
            if mode.seller == .outside {
                Text("Antseed is already serving outside Cloak. Cloak leaves it alone.")
                    .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
            if let status = mode.sellerStatus, mode.seller == .on || mode.seller == .outside {
                let rawState = status.state?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
                let stateValue = rawState.isEmpty
                    ? "—"
                    : rawState.replacingOccurrences(of: "_", with: " ").capitalized
                AntseedKeyValueRow(title: "State", value: stateValue)
                LabeledContent("Peers") { Text(verbatim: status.peerCount?.formatted() ?? "—").monospacedDigit() }
                LabeledContent("Earned today") { Text(verbatim: status.earningsToday.flatMap(Double.init).map(AntseedFormat.usd) ?? "—").monospacedDigit() }
                LabeledContent("Tokens today") { Text(verbatim: status.tokensToday?.formatted() ?? "—").monospacedDigit() }
                LabeledContent("Channels") { Text(verbatim: status.activeChannels?.formatted() ?? "—").monospacedDigit() }
                let healthModels = status.health?.models ?? []
                AntseedBoundedList(count: healthModels.count, threshold: 8, height: 220, spacing: 6) {
                    ForEach(Array(healthModels.enumerated()), id: \.offset) { _, model in
                        let rawSvc = model.service?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
                        let title = rawSvc.isEmpty ? "Model" : rawSvc
                        VStack(alignment: .leading, spacing: 3) {
                            AntseedAdaptiveRow {
                                Text(verbatim: title).lineLimit(2).truncationMode(.middle).help(title)
                            } trailing: {
                                health(model.status)
                            }
                            if let reason = model.reason?.trimmingCharacters(in: .whitespacesAndNewlines), !reason.isEmpty {
                                Text(verbatim: reason).font(.caption).foregroundStyle(.secondary)
                                    .fixedSize(horizontal: false, vertical: true)
                            }
                        }
                    }
                }
            }
            if mode.servingActive && mode.sellerStatus?.health?.running == true {
                LabeledContent("Dashboard") {
                    CloakExternalLink(url: Self.sellerPage) {
                        Text(verbatim: Self.sellerPage.absoluteString).monospaced()
                    }
                    .buttonStyle(.link)
                    .environment(\.layoutDirection, .leftToRight)
                }
            }
            AntseedLog(lines: mode.log[.seller] ?? [])
        }
    }

    private var readiness: some View {
        Section("Readiness") {
            let health = mode.sellerStatus?.health, chain = mode.sellerStatus?.onChain
            LabeledContent("Gas") {
                if health?.gas?.depleted == true { CalmStatusLabel("Empty", .blocked) }
                else if let eth = health?.gas?.balanceEth, eth.isFinite, eth >= 0 {
                    if eth == 0 { CalmStatusLabel("0 ETH", .attention) }
                    else if eth < 0.00001 { CalmStatusLabel("<0.00001 ETH", .attention) }
                    else { CalmStatusLabel("\(eth.formatted(.number.precision(.fractionLength(0...5)))) ETH", .ready) }
                } else { CalmStatusLabel("Unknown", .off) }
            }
            LabeledContent("Registration") { flag(chain?.registryBound, yes: "Registered", no: "Not registered") }
            LabeledContent("Eligibility") { flag(chain?.eligible, yes: "Eligible", no: "Not eligible") }
            let alreadyReg = chain?.registryBound == true, gasEmpty = health?.gas?.depleted == true
            AntseedAdaptiveRow {
                Text(alreadyReg ? "This Mac is registered on Base." : (gasEmpty ? "Add a little ETH on Base for gas before registering." : "Paid serving also needs staked ANTS. See ANTS."))
                    .font(.caption).foregroundStyle(gasEmpty ? .orange : .secondary).fixedSize(horizontal: false, vertical: true)
            } trailing: {
                HStack(spacing: 8) {
                    AntseedPressPill(mode: mode) { $0 == .sellerRegister }
                    Button("Register") {
                        confirm(AntseedConfirm(title: "Register as a seller?", message: "Antseed records this Mac as a seller on Base. The transaction needs a little ETH for gas.", button: "Register", action: .sellerRegister, reason: "Authenticate to register as an Antseed seller."))
                    }.controlSize(.small).fixedSize().disabled(!mode.canUseWallet || alreadyReg || gasEmpty)
                }
            }
            if !mode.canUseWallet { Text("Registration requires an available Antseed wallet.").font(.caption).fixedSize(horizontal: false, vertical: true) }
        }
    }

    private var reach: some View {
        let trimmedAddress = publicAddress.trimmingCharacters(in: .whitespacesAndNewlines)
        let addressValid = !publicAddress.contains(where: \.isNewline) && AntseedMode.validPublicAddress(trimmedAddress)
        return Section("Reach") {
            if !mode.canUseWallet { Text("An available Antseed wallet is required to check reach.").font(.caption).fixedSize(horizontal: false, vertical: true) }
            LabeledContent("Buyers") {
                TMFlowLayout(spacing: 8) {
                    if check != nil { ProgressView().controlSize(.small).accessibilityLabel("Checking") }
                    else if let reach = mode.reach { flag(reach.publiclyRoutable, yes: "Reachable", no: "Not reachable") }
                    Button("Check") {
                        check = Task {
                            let failure = await mode.checkReach()
                            if !Task.isCancelled { checkFailure = failure }
                            check = nil
                        }
                    }.controlSize(.small).fixedSize().disabled(check != nil || saving || !mode.canUseWallet)
                }
            }
            if let checkFailure, check == nil { AntseedFailureRow(failure: checkFailure, action: "Dismiss") { self.checkFailure = nil } }
            if mode.reach?.publiclyRoutable == false {
                Text("Set a public address, or forward a port on your router to this Mac.")
                    .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
            let addrField = TextField("Public address", text: $publicAddress, prompt: Text(mode.sellerConfig?.publicAddress ?? "example.com:8080"))
                .labelsHidden().environment(\.layoutDirection, .leftToRight)
            let saveBtn = Button("Save") {
                let address = trimmedAddress
                checkFailure = nil
                mode.changeSeller("Saved the public address.") {
                    let failure = await mode.setPublicAddress(address)
                    if failure == nil { publicAddress = "" }
                    return failure
                }
            }.controlSize(.small).fixedSize().disabled(!addressValid || saving || check != nil)
            AntseedAdaptiveRow {
                Text("Public address")
            } trailing: {
                HStack(spacing: 8) {
                    addrField
                    saveBtn
                }
            }
            if !trimmedAddress.isEmpty && !addressValid {
                AntseedNote("Enter a host and port from 1 to 65535.", warning: true)
            }
        }
    }

    private func price(_ title: String, _ value: Binding<String>) -> some View {
        AntseedAdaptiveRow {
            Text(title)
        } trailing: {
            TMFlowLayout(spacing: 6) {
                HStack(spacing: 4) {
                    Text("$").foregroundStyle(.secondary)
                    TextField(title, text: value).labelsHidden().multilineTextAlignment(.trailing)
                        .monospacedDigit().environment(\.layoutDirection, .leftToRight)
                        .frame(minWidth: 70, idealWidth: 110, maxWidth: 180)
                }
                Text("per 1M tokens").foregroundStyle(.secondary).fixedSize()
            }
        }
    }

    private func health(_ status: String?) -> CalmStatusLabel {
        switch status { case "healthy": CalmStatusLabel("Healthy", .ready); case "failing": CalmStatusLabel("Failing", .blocked); default: CalmStatusLabel("Unknown", .off) }
    }

    private func flag(_ value: Bool?, yes: String, no: String) -> CalmStatusLabel {
        value.map { $0 ? CalmStatusLabel(yes, .ready) : CalmStatusLabel(no, .attention) } ?? CalmStatusLabel("Unknown", .off)
    }

    private func save() {
        guard let chosen else { return }
        let rates = paid ? (input, output) : ("0", "0")
        mode.changeSeller("Saved \(chosen.model).", plugin: mode.sellerConfig?.providers?["local-llm"] == nil) {
            await mode.saveService(model: chosen, inputUsd: rates.0, outputUsd: rates.1)
        }
    }
}
