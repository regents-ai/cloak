import CloakControl
import SwiftUI

struct OpenGradientPane: View {
    @Bindable var og: OpenGradientMode
    let settings: AppSettings

    @State private var tab = 0
    @State private var apiKeyDraft = ""
    @State private var pcrPinDraft = ""
    @State private var opgCapDraft = "2.0"
    @State private var selectedModel = "anthropic/claude-haiku-4-5"
    @State private var promptDraft = ""

    var body: some View {
        Section {
            HStack(spacing: 10) {
                CloudProviderLogo(provider: .openGradient, size: 20)
                    .frame(width: 32, height: 32)
                    .background(Color.primary.opacity(0.06), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                VStack(alignment: .leading, spacing: 2) {
                    Text("OpenGradient").font(.headline)
                    Text("Confidential OHTTP (no wallet) & Direct Base $OPG x402 · Registry-attested AWS Nitro TEEs")
                        .font(.caption).foregroundStyle(.secondary)
                }
                Spacer()
                Button("Doctor") { og.runDoctor() }.controlSize(.small).disabled(og.busyMessage != nil)
            }
            Picker("Track", selection: $tab) {
                Text("Private (OHTTP)").tag(0)
                Text("Verified ($OPG x402)").tag(1)
                Text("Receipts & Enclaves").tag(2)
            }
            .pickerStyle(.segmented)
        }

        if let notice = og.status?.profileNotice {
            Section { Label(notice, systemImage: "lock.shield").foregroundStyle(.orange).font(.callout) }
        }
        if let busy = og.busyMessage {
            Section { HStack(spacing: 8) { ProgressView().controlSize(.small); Text(busy).font(.callout).foregroundStyle(.secondary) } }
        }
        if let err = og.errorMessage {
            Section { Label(err, systemImage: "exclamationmark.triangle.fill").foregroundStyle(.red).font(.callout) }
        }

        if tab == 0 { privateOhttpSections }
        else if tab == 1 { verifiedX402Sections }
        else { receiptsAndEnclavesSections }

        if let res = og.lastResult {
            Section("Latest Verified Reply") {
                Text(res.text).textSelection(.enabled)
                LabeledContent("Verified Locally", value: res.receipt.verifiedLocally ? "RSA-PSS-SHA256 Verified" : "Unverified")
                LabeledContent("TEE Enclave", value: res.receipt.teeId)
                LabeledContent("PCR Measurement", value: res.receipt.pcrHash)
                if let sm = res.receipt.settlementMode { LabeledContent("Settlement Mode", value: sm) }
                if let tx = res.receipt.paymentTxHash { LabeledContent("Base $OPG Payment Tx", value: tx) }
                if let stx = res.receipt.settlementTxHash { LabeledContent("Settlement Tx", value: stx) }
            }
        }
    }

    @ViewBuilder private var privateOhttpSections: some View {
        Section("Track 1 · OpenGradient Private (Confidential OHTTP · No Wallet)") {
            Text("HPKE-encrypts your prompt client-side to an on-chain registered TEE (`DHKEM-X25519 + ChaCha20-Poly1305`) and verifies the enclave's RSA-PSS signature locally before releasing plaintext. Relay sees account/IP + ciphertext only; commercial upstream LLM providers (OpenAI, Anthropic, Google, xAI) still receive plaintext from the proxy enclave.")
                .font(.caption).foregroundStyle(.secondary)
            LabeledContent("Auth Status", value: og.status?.authKind ?? "none")
            LabeledContent("OHTTP Relay", value: og.status?.relayUrl ?? "https://chat-api.memchat.io/api/v1/developer/ohttp")
            HStack {
                SecureField("Developer API Key (df_sk_…)", text: $apiKeyDraft)
                Button("Save Key") { og.saveApiKey(apiKeyDraft); apiKeyDraft = "" }.buttonStyle(.cloakProminent).controlSize(.small).disabled(apiKeyDraft.trimmingCharacters(in: .whitespaces).isEmpty)
            }
            HStack(spacing: 8) {
                Button("Sign in via Browser (/cli-auth)…") { og.openBrowserCliAuth() }.controlSize(.small)
                if og.isPrivateConfigured {
                    Button("Disconnect", role: .destructive) { og.disconnectPrivate() }.controlSize(.small)
                }
            }
        }
        Section("Test Verified OHTTP Prompt") {
            modelAndPromptControls(verifiedX402: false)
        }
    }

    @ViewBuilder private var verifiedX402Sections: some View {
        Section("Track 2 · OpenGradient Verified (Direct Base $OPG x402)") {
            Text("Connects directly to an on-chain registered TEE with strict X.509 DER TLS certificate pinning, pays `$OPG` on Base via bounded Permit2 x402 from a dedicated isolated wallet, and verifies RSA-PSS locally.")
                .font(.caption).foregroundStyle(.secondary)
            if let addr = og.walletAddress {
                LabeledContent("Isolated Base Wallet", value: addr)
                if let w = og.opgWallet {
                    LabeledContent("$OPG Balance", value: w.opgBalanceDisplay)
                    LabeledContent("Permit2 Allowance", value: w.permit2AllowanceDisplay)
                    LabeledContent("Base ETH Gas", value: w.hasMinimumGas ? "Ready" : "Low ETH for Permit2 gas")
                }
                HStack(spacing: 8) {
                    TextField("Bounded $OPG cap", text: $opgCapDraft).frame(width: 90)
                    Button("Approve Permit2 Cap") { og.approvePermit2(opgCap: opgCapDraft) }.controlSize(.small)
                    Button("Refresh Balances") { og.refreshOpgWalletStatus() }.controlSize(.small)
                }
            } else {
                Button("Create Isolated OpenGradient Base Wallet") { og.createIsolatedBaseWallet() }
                    .buttonStyle(.cloakProminent).controlSize(.small)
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
            HStack {
                TextField("0x… 64-hex PCR hash (optional)", text: $pcrPinDraft)
                Button("Save Pin") { og.savePcrPin(pcrPinDraft) }.controlSize(.small)
                if og.status?.expectedPcrHash != nil { Button("Clear") { pcrPinDraft = ""; og.savePcrPin("") }.controlSize(.small) }
            }
            if let activePin = og.status?.expectedPcrHash { LabeledContent("Active PCR Pin", value: activePin) }
        }
        if !og.activeTees.isEmpty {
            Section("Active On-Chain TEEs (\(og.activeTees.count))") {
                ForEach(og.activeTees) { tee in
                    VStack(alignment: .leading, spacing: 2) {
                        Text(tee.endpoint).font(.callout.weight(.medium))
                        Text("TEE: \(tee.teeId.prefix(18))… · PCR: \(tee.pcrHash.prefix(18))… · OHTTP: \(tee.hasOhttp ? "yes" : "no") · TLS pin: \(tee.hasTlsPin ? "yes" : "no")")
                            .font(.caption).foregroundStyle(.secondary)
                    }
                }
            }
        }
        Section("Recent Verified Receipts (\(og.status?.recentReceipts.count ?? 0))") {
            let list = og.status?.recentReceipts ?? []
            if list.isEmpty {
                Text("No verified OpenGradient receipts yet.").font(.caption).foregroundStyle(.secondary)
            } else {
                ForEach(list.prefix(12)) { r in
                    VStack(alignment: .leading, spacing: 2) {
                        HStack {
                            Text("\(r.model) · \(r.mode)").font(.callout.weight(.medium))
                            Spacer()
                            Text(r.verifiedLocally ? "RSA-PSS Verified" : "Unverified").font(.caption).foregroundStyle(r.verifiedLocally ? .green : .red)
                        }
                        Text("TEE \(r.teeId.prefix(16))… · req \(r.requestHash.prefix(12))… · out \(r.outputHash.prefix(12))…")
                            .font(.caption2).foregroundStyle(.secondary)
                    }
                }
            }
        }
    }

    @ViewBuilder private func modelAndPromptControls(verifiedX402: Bool) -> some View {
        Picker("Model", selection: $selectedModel) {
            ForEach(og.models) { m in Text("\(m.name) (\(m.upstreamProvider))").tag(m.id) }
        }
        TextField("Ask OpenGradient…", text: $promptDraft, axis: .vertical).lineLimit(2...5)
        Button(verifiedX402 ? "Send via Pinned TLS + $OPG x402" : "Send via Confidential OHTTP") {
            og.runTestPrompt(verifiedX402: verifiedX402, model: selectedModel, prompt: promptDraft)
        }
        .buttonStyle(.cloakProminent).controlSize(.small)
        .disabled(og.busyMessage != nil || promptDraft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || (verifiedX402 && og.walletAddress == nil))
    }
}
