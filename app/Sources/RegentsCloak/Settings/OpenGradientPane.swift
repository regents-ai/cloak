import AppKit
import CloakChat
import CloakControl
import SwiftUI

struct OpenGradientPane: View {
    @Bindable var og: OpenGradientMode
    let settings: AppSettings
    var previewTab: Int? = nil

    @State private var tab = 0
    @State private var apiKeyDraft = ""
    @FocusState private var apiKeyFocused: Bool
    @State private var pcrPinDraft = ""
    @State private var opgCapDraft = "2.0"
    @State private var selectedModel = "anthropic/claude-haiku-4-5"
    @State private var promptDraft = ""
    @State private var teeQuery = ""
    @State private var shownTees = 20
    @State private var shownReceipts = 20
    @State private var showExistingWallet = false

    private static let maxPromptChars = 32_000

    private var opgCapError: String? {
        let t = opgCapDraft.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !t.isEmpty else { return "Enter a positive $OPG cap." }
        guard let v = Double(t), v.isFinite, v > 0, v <= 1_000_000 else { return "Cap must be a positive number up to 1,000,000 OPG." }
        return nil
    }
    private var filteredTees: [OpenGradientTeeSummaryDTO] {
        let q = teeQuery.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return q.isEmpty ? og.activeTees : og.activeTees.filter { $0.endpoint.lowercased().contains(q) || $0.teeId.lowercased().contains(q) || $0.pcrHash.lowercased().contains(q) || $0.paymentAddress.lowercased().contains(q) }
    }

    var body: some View {
        Section {
            HStack(spacing: 10) {
                CloudProviderLogo(provider: .openGradient, size: 20).frame(width: 32, height: 32).background(Color.primary.opacity(0.06), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                VStack(alignment: .leading, spacing: 2) {
                    Text("OpenGradient").font(.headline)
                    Text("Confidential OHTTP (no wallet) & Direct Base $OPG x402 · Registry-attested AWS Nitro TEEs").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                }
                Spacer(); Button("Doctor") { og.runDoctor() }.controlSize(.small).disabled(og.busyMessage != nil)
            }
            let shownTab = previewTab ?? tab
            let trackBinding = Binding(get: { shownTab }, set: { tab = $0 })
            let trackItems = Group { Text("OHTTP").tag(0); Text("$OPG x402").tag(1); Text("Receipts").tag(2) }
            ViewThatFits(in: .horizontal) {
                Picker("Track", selection: trackBinding) { trackItems }.pickerStyle(.segmented)
                Picker("Track", selection: trackBinding) { trackItems }.pickerStyle(.menu)
            }
        }.onChange(of: settings.securityProfile) { _, _ in og.refreshStatus() }

        if let notice = og.status?.profileNotice { Section { Label(notice, systemImage: "lock.shield").foregroundStyle(.orange).font(.callout).fixedSize(horizontal: false, vertical: true) } }
        if settings.tokenTor && Launch.supervisor.torSocket == nil { Section { InlineStartTorBanner(message: "OpenGradient requires Tor while Tor routing is enabled.", settings: settings) } }
        if let busy = og.busyMessage { Section { HStack(spacing: 8) { ProgressView().controlSize(.small); Text(busy).font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) } } }
        if let err = og.errorMessage { Section { Label(err, systemImage: "exclamationmark.triangle.fill").foregroundStyle(.red).font(.callout).fixedSize(horizontal: false, vertical: true).textSelection(.enabled) } }
        if let summary = og.doctorSummary {
            Section("OpenGradient Status") {
                ScrollView { Text(summary).font(.caption.monospaced()).foregroundStyle(.secondary).frame(maxWidth: .infinity, alignment: .leading).textSelection(.enabled).fixedSize(horizontal: false, vertical: true) }.frame(maxHeight: 130)
                HStack(spacing: 8) { Button("Copy") { copyToPasteboard(summary) }.controlSize(.small); Button("Dismiss") { og.doctorSummary = nil }.controlSize(.small) }
            }
        }
        let shownTab = previewTab ?? tab
        if shownTab == 0 { privateOhttpSections } else if shownTab == 1 { verifiedX402Sections } else { receiptsAndEnclavesSections }
        if let res = og.lastResult {
            Section("Latest Verified Reply") {
                ScrollView { Text(res.text).frame(maxWidth: .infinity, alignment: .leading).textSelection(.enabled) }.frame(maxHeight: 220)
                LabeledContent("Verified Locally", value: res.receipt.verifiedLocally ? "RSA-PSS-SHA256 Verified" : "Unverified")
                copyableMonoRow("TEE Enclave", value: res.receipt.teeId); copyableMonoRow("PCR Measurement", value: res.receipt.pcrHash)
                if let sm = res.receipt.settlementMode { LabeledContent("Settlement Mode", value: sm) }
                if let tx = res.receipt.paymentTxHash { copyableMonoRow("Base $OPG Payment Tx", value: tx) }
                if let stx = res.receipt.settlementTxHash { copyableMonoRow("Settlement Tx", value: stx) }
            }
        }
    }

    @ViewBuilder private var privateOhttpSections: some View {
        Section("Track 1 · OpenGradient Private (Confidential OHTTP · No Wallet)") {
            Text("HPKE-encrypts your prompt client-side to an on-chain registered TEE (`DHKEM-X25519 + ChaCha20-Poly1305`) and verifies the enclave's RSA-PSS signature locally before releasing plaintext. Relay sees account/IP + ciphertext only; commercial upstream LLM providers (OpenAI, Anthropic, Google, xAI) still receive plaintext from the proxy enclave.").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            LabeledContent("Auth Status", value: authStatusLabel(og.status?.authKind))
            if let email = og.status?.accountEmail, !email.isEmpty { copyableMonoRow("Account", value: email) }
            copyableMonoRow("OHTTP Relay", value: og.status?.relayUrl ?? "https://chat-api.memchat.io/api/v1/developer/ohttp")
            let keyField = SecureField("Developer API Key", text: $apiKeyDraft, prompt: Text("Paste key (df_sk_…)")).labelsHidden().textFieldStyle(.roundedBorder).focused($apiKeyFocused)
                .onSubmit { guard og.busyMessage == nil, !apiKeyDraft.trimmingCharacters(in: .whitespaces).isEmpty else { return }; og.saveApiKey(apiKeyDraft); apiKeyDraft = "" }
            let saveBtn = Button("Save Key") { og.saveApiKey(apiKeyDraft); apiKeyDraft = "" }.buttonStyle(.cloakProminent).controlSize(.small).fixedSize().disabled(og.busyMessage != nil || apiKeyDraft.trimmingCharacters(in: .whitespaces).isEmpty)
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 8) {
                    HStack(spacing: 0) { Text("Developer API Key").fixedSize(); Spacer(minLength: 8) }.contentShape(Rectangle()).onTapGesture { apiKeyFocused = true }
                    keyField.frame(minWidth: 140, maxWidth: 220); saveBtn
                }
                VStack(alignment: .leading, spacing: 6) {
                    Text("Developer API Key").onTapGesture { apiKeyFocused = true }
                    HStack(spacing: 8) { keyField; saveBtn }
                }
            }
            HStack(spacing: 8) {
                Button("Sign in via Browser (/cli-auth)…") { og.openBrowserCliAuth() }.controlSize(.small).disabled(og.busyMessage != nil || !(og.status?.allowedInCurrentProfile ?? true))
                if og.isPrivateConfigured { Button("Disconnect", role: .destructive) { og.disconnectPrivate() }.controlSize(.small).disabled(og.busyMessage != nil) }
            }
        }
        Section("Test Verified OHTTP Prompt") { modelAndPromptControls(verifiedX402: false) }
    }

    @ViewBuilder private var verifiedX402Sections: some View {
        Section("Track 2 · OpenGradient Verified (Direct Base $OPG x402)") {
            Text("Connects directly to an on-chain registered TEE with strict X.509 DER TLS certificate pinning, pays `$OPG` on Base via bounded Permit2 x402 from a dedicated isolated wallet, and verifies RSA-PSS locally.")
                .font(.caption).foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            if !settings.walletTermsAccepted {
                VStack(alignment: .leading, spacing: 6) {
                    Label("Accept Beta Wallet Terms to create or spend from an isolated OpenGradient Base $OPG wallet.", systemImage: "exclamationmark.shield")
                        .font(.callout).foregroundStyle(.orange)
                        .fixedSize(horizontal: false, vertical: true)
                    Button("Accept Beta Wallet Terms") { settings.acceptWalletTerms() }
                        .buttonStyle(.cloakProminent).controlSize(.small)
                }
            } else {
                if og.status?.paymentUncertainPending == true {
                    VStack(alignment: .leading, spacing: 6) {
                        Label("Previous Base $OPG x402 payment status is pending reconciliation. Verify your Base $OPG balance before clearing this guard so Cloak never double-signs an ambiguous charge.", systemImage: "exclamationmark.triangle.fill")
                            .font(.callout).foregroundStyle(.orange)
                            .fixedSize(horizontal: false, vertical: true)
                        Button("I Checked My Balance — Clear Guard") { og.clearPaymentGuard() }
                            .controlSize(.small)
                            .disabled(og.busyMessage != nil)
                    }
                }
                if let addr = og.walletAddress {
                    copyableMonoRow("Isolated Base Wallet", value: addr)
                    HStack(spacing: 8) { ExportPrivateKeyButton(title: "OpenGradient Wallet", address: addr, loadKey: { try OpenGradientWalletKeychain.key() }); Spacer(minLength: 0) }
                    if let w = og.opgWallet {
                        LabeledContent("$OPG Balance", value: w.opgBalanceDisplay)
                        let allowance = formatPermit2Allowance(w.permit2AllowanceDisplay)
                        if allowance.isUnlimited {
                            copyableMonoRow("Permit2 Allowance", value: w.permit2AllowanceDisplay, display: "Unlimited", tooltip: "Raw allowance: \(w.permit2AllowanceDisplay) OPG")
                        } else {
                            LabeledContent("Permit2 Allowance", value: allowance.display)
                        }
                        LabeledContent("Base ETH Gas", value: w.hasMinimumGas ? "Ready" : "Low ETH for Permit2 gas")
                    }
                    VStack(alignment: .leading, spacing: 6) {
                        HStack(spacing: 8) {
                            Text("Bounded $OPG cap:").font(.caption).foregroundStyle(.secondary)
                            TextField("2.0", text: $opgCapDraft, prompt: Text("2.0"))
                                .labelsHidden()
                                .textFieldStyle(.roundedBorder)
                                .frame(minWidth: 90, maxWidth: 130)
                            Spacer(minLength: 0)
                        }
                        if let capErr = opgCapError {
                            Text(capErr).font(.caption).foregroundStyle(.red)
                        }
                        HStack(spacing: 8) {
                            Button("Approve Permit2 Cap") { og.approvePermit2(opgCap: opgCapDraft.trimmingCharacters(in: .whitespacesAndNewlines)) }
                                .controlSize(.small)
                                .disabled(og.busyMessage != nil || opgCapError != nil || og.status?.paymentUncertainPending == true)
                            Button("Refresh Balances") { og.refreshOpgWalletStatus() }
                                .controlSize(.small)
                                .disabled(og.busyMessage != nil)
                        }
                    }
                } else {
                    HStack(spacing: 8) {
                        Button("Create Isolated OpenGradient Base Wallet") { og.createIsolatedBaseWallet() }.buttonStyle(.cloakProminent).controlSize(.small).disabled(og.busyMessage != nil)
                        Button("Use Existing…") { showExistingWallet = true }.controlSize(.small).disabled(og.busyMessage != nil)
                    }.sheet(isPresented: $showExistingWallet) {
                        ExistingWalletSheet(targetName: "OpenGradient", excludeSlot: "OpenGradient", onImportHex: { try await og.importWallet(privateKeyHex: $0) }, onImportData: { try await og.importWallet(keyData: $0) })
                    }
                }
            }
            Picker("Proof Settlement Mode", selection: Binding(
                get: { og.status?.settlementMode ?? "private" },
                set: { og.setSettlementMode($0) }
            )) {
                Text("PRIVATE (payment only · no on-chain hashes — default)").tag("private")
                Text("BATCH_HASHED (Merkle hashes & signatures on-chain)").tag("batchHashed")
            }
        }
        Section("Test Verified $OPG x402 Prompt") {
            modelAndPromptControls(verifiedX402: true)
        }
    }

    @ViewBuilder private var receiptsAndEnclavesSections: some View {
        Section("Optional Enclave PCR Pinning") {
            Text("Leave blank to accept any active enclave from `TEERegistry`. Pin a 32-byte AWS Nitro `pcrHash` to refuse any enclave whose code measurement differs.")
                .font(.caption).foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            let pcrField = TextField("0x… 64-hex PCR hash (optional)", text: $pcrPinDraft, prompt: Text("0x… 64-hex PCR hash (optional)")).labelsHidden().textFieldStyle(.roundedBorder)
            let pcrBtns = HStack(spacing: 6) {
                Button("Save Pin") { og.savePcrPin(pcrPinDraft) }.controlSize(.small).fixedSize().disabled(og.busyMessage != nil)
                if og.status?.expectedPcrHash != nil { Button("Clear") { pcrPinDraft = ""; og.savePcrPin("") }.controlSize(.small).fixedSize().disabled(og.busyMessage != nil) }
            }
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 8) { pcrField.frame(minWidth: 180); pcrBtns }
                VStack(alignment: .leading, spacing: 6) { pcrField; HStack { Spacer(minLength: 0); pcrBtns } }
            }
            if let activePin = og.status?.expectedPcrHash {
                copyableMonoRow("Active PCR Pin", value: activePin)
            }
        }
        if !og.activeTees.isEmpty {
            let matching = filteredTees
            let visible = Array(matching.prefix(shownTees))
            Section("Active On-Chain TEEs (\(og.activeTees.count.formatted()))") {
                if og.activeTees.count > 5 {
                    TextField("Filter enclaves by endpoint, ID, or PCR…", text: $teeQuery, prompt: Text("Filter enclaves by endpoint, ID, or PCR…"))
                        .labelsHidden().textFieldStyle(.roundedBorder)
                        .onChange(of: teeQuery) { _, _ in shownTees = 20 }
                }
                if visible.isEmpty {
                    Text("No active enclaves match your filter.").font(.caption).foregroundStyle(.secondary)
                } else {
                    ForEach(visible) { tee in
                        VStack(alignment: .leading, spacing: 3) {
                            HStack(spacing: 6) {
                                Text(tee.endpoint)
                                    .font(.callout.weight(.medium))
                                    .lineLimit(1).truncationMode(.middle)
                                    .help(tee.endpoint)
                                Spacer(minLength: 4)
                                Button("Copy PCR") { copyToPasteboard(tee.pcrHash) }
                                    .controlSize(.mini)
                                    .help(tee.pcrHash)
                            }
                            Text("TEE \(shortMiddle(tee.teeId)) · PCR \(shortMiddle(tee.pcrHash)) · OHTTP: \(tee.hasOhttp ? "yes" : "no") · TLS pin: \(tee.hasTlsPin ? "yes" : "no")")
                                .font(.caption.monospaced()).foregroundStyle(.secondary)
                                .lineLimit(1).truncationMode(.middle)
                                .help("TEE: \(tee.teeId)\nPCR: \(tee.pcrHash)\nPayTo: \(tee.paymentAddress)")
                        }
                    }
                    if matching.count > visible.count {
                        let remaining = matching.count - visible.count
                        Button("Show \(min(20, remaining).formatted()) more (\(remaining.formatted()) left)") {
                            shownTees += 20
                        }
                        .controlSize(.small)
                    }
                }
            }
        }
        let allReceipts = og.status?.recentReceipts ?? []
        Section("Recent Verified Receipts (\(allReceipts.count.formatted()))") {
            if allReceipts.isEmpty {
                Text("No verified OpenGradient receipts yet.").font(.caption).foregroundStyle(.secondary)
            } else {
                let visible = Array(allReceipts.prefix(shownReceipts))
                ForEach(visible) { r in
                    VStack(alignment: .leading, spacing: 2) {
                        HStack(spacing: 8) {
                            Text("\(r.model) · \(r.mode)")
                                .font(.callout.weight(.medium))
                                .lineLimit(1).truncationMode(.middle)
                                .help("\(r.model) · \(r.mode)")
                            Spacer(minLength: 4)
                            Text(r.verifiedLocally ? "RSA-PSS Verified" : "Unverified")
                                .font(.caption)
                                .foregroundStyle(r.verifiedLocally ? .green : .red)
                                .fixedSize()
                        }
                        Text("TEE \(shortMiddle(r.teeId)) · req \(shortMiddle(r.requestHash)) · out \(shortMiddle(r.outputHash))")
                            .font(.caption2.monospaced()).foregroundStyle(.secondary)
                            .lineLimit(1).truncationMode(.middle)
                            .help("TEE: \(r.teeId)\nReq: \(r.requestHash)\nOut: \(r.outputHash)")
                    }
                }
                if allReceipts.count > visible.count {
                    let remaining = allReceipts.count - visible.count
                    Button("Show \(min(20, remaining).formatted()) more (\(remaining.formatted()) left)") {
                        shownReceipts += 20
                    }
                    .controlSize(.small)
                }
            }
        }
    }

    @ViewBuilder private func modelAndPromptControls(verifiedX402: Bool) -> some View {
        if og.models.isEmpty {
            HStack(spacing: 8) {
                Text("No OpenGradient models loaded yet.").font(.caption).foregroundStyle(.secondary)
                Spacer()
                Button("Reload Models") { og.loadModels() }.controlSize(.small)
            }
        } else {
            let capped = Array(og.models.prefix(50))
            let modelBinding = Binding(get: { capped.contains(where: { $0.id == selectedModel }) ? selectedModel : capped[0].id }, set: { selectedModel = $0 })
            Picker("Model", selection: modelBinding) {
                ForEach(capped) { m in Text("\(m.name) (\(m.upstreamProvider))").tag(m.id) }
            }
            if og.models.count > 50 { Text("Showing first 50 of \(og.models.count.formatted()) models.").font(.caption2).foregroundStyle(.secondary) }
        }
        TextField("Ask OpenGradient…", text: $promptDraft, prompt: Text("Ask OpenGradient…"), axis: .vertical).labelsHidden().textFieldStyle(.roundedBorder).lineLimit(2...5)
        if promptDraft.count > Self.maxPromptChars {
            Text("Prompt exceeds \(Self.maxPromptChars.formatted()) characters (\(promptDraft.count.formatted())).")
                .font(.caption).foregroundStyle(.red)
        }
        Button(verifiedX402 ? "Send via Pinned TLS + $OPG x402" : "Send via Confidential OHTTP") {
            og.runTestPrompt(verifiedX402: verifiedX402, model: selectedModel, prompt: promptDraft)
        }
        .buttonStyle(.cloakProminent).controlSize(.small)
        .disabled(
            og.busyMessage != nil
                || og.models.isEmpty
                || promptDraft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                || promptDraft.count > Self.maxPromptChars
                || (verifiedX402 && (!settings.walletTermsAccepted || og.walletAddress == nil || og.status?.paymentUncertainPending == true))
        )
    }

    @ViewBuilder private func copyableMonoRow(_ label: String, value: String, display: String? = nil, tooltip: String? = nil) -> some View {
        LabeledContent(label) {
            HStack(spacing: 6) {
                Text(display ?? value)
                    .font(.caption.monospaced())
                    .lineLimit(1).truncationMode(.middle)
                    .textSelection(.enabled)
                    .help(tooltip ?? value)
                Button("Copy") { copyToPasteboard(value) }
                    .controlSize(.mini)
            }
        }
    }

    private func authStatusLabel(_ kind: String?) -> String {
        switch kind {
        case "developerApiKey": return "Developer API Key"
        case "chatSession": return "CLI-Auth Session"
        case "refreshUncertain": return "Session Needs Re-Auth"
        default: return "Not Configured"
        }
    }

    private func formatPermit2Allowance(_ raw: String) -> (display: String, isUnlimited: Bool) {
        let cleaned = raw.trimmingCharacters(in: .whitespacesAndNewlines).replacingOccurrences(of: ",", with: "")
        let token = cleaned.split(separator: " ").first.map(String.init) ?? cleaned
        let intPart = token.split(separator: ".").first.map(String.init) ?? token
        if intPart.count >= 19 || (Double(token).map { $0.isFinite && $0 >= 1e18 } ?? false) {
            return ("Unlimited", true)
        }
        return (raw, false)
    }

    private func shortMiddle(_ s: String, head: Int = 10, tail: Int = 6) -> String {
        guard s.count > head + tail + 3 else { return s }
        return "\(s.prefix(head))…\(s.suffix(tail))"
    }

    private func copyToPasteboard(_ text: String) {
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(text, forType: .string)
    }
}
