import CloakChat
import CloakControl
import CloakSupervisor
import SwiftUI

/// In-app combined Taskmarket Terms of Service document (all 4 SHA-256 verified policies in one reader, with offline cache + upgrade notice).
struct CombinedLegalTosView: View {
    @Bindable var store: TaskmarketStore; var showAcceptControls = true; @State private var selectedSectionKey = "__all__"
    private var activeMarkdown: String { guard let doc = store.combinedLegalDoc else { return "" }; return selectedSectionKey == "__all__" ? doc.combinedMarkdown : (doc.sections.first(where: { $0.key == selectedSectionKey })?.markdown ?? doc.combinedMarkdown) }
    var body: some View {
        let st = store.legalStatus, doc = store.combinedLegalDoc, isDraft = (doc?.isDraftNotRequired == true) || (st?.isDraftNotRequired == true)
        let version = doc?.bundleVersion ?? st?.currentBundleVersion ?? "2026-10-draft-5", digest = doc?.bundleDigest ?? st?.currentBundleDigest ?? "—"
        let sections = doc?.sections ?? [], allVerified = !sections.isEmpty && sections.allSatisfy(\.sha256Verified)
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                Text("Version \(version)").font(.caption.monospaced()).foregroundStyle(.secondary)
                if isDraft { StatusPill("Draft · Counsel Review", .off) } else if st?.accepted == true { StatusPill("Accepted", .ready) } else { StatusPill("Signature Required", .attention) }
                if allVerified { StatusPill("SHA-256 Verified", .ready, symbol: "checkmark.shield") }
                if doc?.fromCache == true { StatusPill("Offline Cache", .off) }
                Spacer(); if store.loadingLegalDoc { ProgressView().controlSize(.small) } else { Button("Refresh") { Task { await store.loadLegalStatus(); await store.loadCombinedLegalDocument() } }.controlSize(.small) }
            }
            if doc?.versionChangedSinceCache == true || doc?.enforcementActivatedSinceCache == true || st?.versionChanged == true || st?.enforcementActivated == true {
                Label("Taskmarket updated its legal bundle to \(version)\(doc?.enforcementEnabled == true || st?.isEnforcementEnabled == true ? " and activated signing enforcement" : ""). Review the updated terms below.", systemImage: "bell.badge.fill")
                    .font(.caption).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true).padding(10).frame(maxWidth: .infinity, alignment: .leading).background(Color.orange.opacity(0.10), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
            }
            if isDraft { Label("Preview Draft — Taskmarket is finalizing counsel review on \(version). Signing is not required yet and activates automatically once published.", systemImage: "info.circle.fill").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true).padding(10).frame(maxWidth: .infinity, alignment: .leading).background(Color.primary.opacity(0.045), in: RoundedRectangle(cornerRadius: 8, style: .continuous)) }
            if !sections.isEmpty { Picker("Policy Section", selection: $selectedSectionKey) { Text("All (\(sections.count))").tag("__all__"); ForEach(sections) { Text(shortTitle($0.title)).tag($0.key) } }.pickerStyle(.segmented).labelsHidden() }
            if store.loadingLegalDoc && doc == nil {
                HStack(spacing: 8) { ProgressView().controlSize(.small); Text("Fetching & SHA-256 verifying all 4 legal documents over Tor…").font(.caption).foregroundStyle(.secondary) }.frame(maxWidth: .infinity, minHeight: 180)
            } else if let doc, !doc.combinedMarkdown.isEmpty {
                ScrollView {
                    VStack(alignment: .leading, spacing: 8) {
                        ForEach(Array(activeMarkdown.components(separatedBy: .newlines).enumerated()), id: \.offset) { _, line in
                            let t = line.trimmingCharacters(in: .whitespaces)
                            if t == "---" { Divider().padding(.vertical, 4) }
                            else if t.hasPrefix("# ") { Text(t.dropFirst(2)).font(.title3.weight(.semibold)).padding(.top, 6) }
                            else if t.hasPrefix("## ") { Text(t.dropFirst(3)).font(.headline).padding(.top, 4) }
                            else if t.hasPrefix("### ") { Text(t.dropFirst(4)).font(.subheadline.weight(.semibold)).padding(.top, 2) }
                            else if !t.isEmpty { Text((try? AttributedString(markdown: t, options: .init(interpretedSyntax: .inlineOnlyPreservingWhitespace))) ?? AttributedString(t)).font(.callout).foregroundStyle(.primary.opacity(0.90)).fixedSize(horizontal: false, vertical: true) }
                        }
                    }.padding(14).frame(maxWidth: .infinity, alignment: .leading)
                }.frame(minHeight: 220, maxHeight: 340).background(Color.primary.opacity(0.03), in: RoundedRectangle(cornerRadius: 8, style: .continuous)).overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(Color.primary.opacity(0.08), lineWidth: 1)).textSelection(.enabled)
            } else {
                VStack(alignment: .leading, spacing: 6) {
                    Text("Combined Terms of Service unavailable while offline (no cached SHA-256 bundle yet).").font(.caption).foregroundStyle(.secondary)
                    if let st, !st.policies.isEmpty { Text("Includes: " + st.policies.map(\.key).joined(separator: " · ")).font(.caption2).foregroundStyle(.secondary) }
                }.padding(12).frame(maxWidth: .infinity, alignment: .leading).background(Color.primary.opacity(0.03), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
            }
            Text("Bundle digest: \(digest)").font(.caption2.monospaced()).foregroundStyle(.tertiary).lineLimit(1).truncationMode(.middle)
            if showAcceptControls && !isDraft { Toggle(doc?.acceptanceStatement ?? st?.acceptanceStatement ?? "I have read and agree to the combined Taskmarket Terms of Service, Acceptable Use Policy, Risk Disclosure, and Privacy Policy.", isOn: $store.legalHumanConfirmed).toggleStyle(.checkbox).font(.callout) }
        }
    }
    private func shortTitle(_ raw: String) -> String { let l = raw.lowercased(); return l.contains("term") ? "Terms" : l.contains("privacy") ? "Privacy" : l.contains("risk") ? "Risks" : l.contains("accept") ? "Acceptable Use" : raw }
}

/// Single-modal First-Time Taskmarket Setup Tour: Welcome & Work↔Cloud↔Private flow → Base Wallet → Network & Enable → Combined Legal ToS.
struct TaskmarketTourSheet: View {
    @Bindable var store: TaskmarketStore; @State private var step = 0; @State private var showKeyImport = false
    private let stepTitles = ["Welcome", "Base Wallet", "Network", "Legal Terms"]
    var body: some View {
        ActionSheetChrome(title: "Set Up Taskmarket", subtitle: "Step \(step + 1) of \(stepTitles.count) · \(stepTitles[step])", symbol: "briefcase.fill", width: 640, height: 610) {
            VStack(spacing: 0) {
                HStack(spacing: 6) {
                    ForEach(stepTitles.indices, id: \.self) { idx in
                        Button { step = idx } label: {
                            HStack(spacing: 5) {
                                Text("\(idx + 1)").font(.caption2.weight(.bold)).frame(width: 17, height: 17).background(idx <= step ? Color.accentColor : Color.primary.opacity(0.12), in: Circle()).foregroundStyle(idx <= step ? Color.white : Color.secondary)
                                Text(stepTitles[idx]).font(.caption.weight(idx == step ? .semibold : .regular)).foregroundStyle(idx == step ? .primary : .secondary)
                            }.padding(.horizontal, 8).padding(.vertical, 4).background(idx == step ? Color.accentColor.opacity(0.10) : Color.clear, in: Capsule())
                        }.buttonStyle(.plain)
                    }; Spacer()
                }.padding(.horizontal, 20).padding(.vertical, 10)
                Divider()
                ScrollView {
                    VStack(alignment: .leading, spacing: 14) {
                        if let err = store.errorText { Label(err, systemImage: "exclamationmark.triangle.fill").font(.caption).foregroundStyle(.red).fixedSize(horizontal: false, vertical: true) }
                        switch step { case 0: welcomeStep; case 1: walletStep; case 2: networkStep; default: CombinedLegalTosView(store: store, showAcceptControls: true) }
                    }.padding(20)
                }
            }
        } footer: {
            Button("Skip") { store.markTourCompleted(); store.activeSheet = nil }.controlSize(.small); Spacer()
            if step > 0 { Button("Back") { step -= 1 } }
            if step < stepTitles.count - 1 { Button("Continue") { step += 1 }.buttonStyle(.cloakProminent).keyboardShortcut(.defaultAction) }
            else if (store.combinedLegalDoc?.isDraftNotRequired == true) || (store.legalStatus?.isDraftNotRequired == true) || store.legalAccepted { Button("Finish Setup") { store.markTourCompleted(); store.activeSheet = nil }.buttonStyle(.cloakProminent).keyboardShortcut(.defaultAction) }
            else { Button("Sign & Finish") { Task { await store.acceptLegalBundle(); if store.legalAccepted { store.markTourCompleted() } } }.buttonStyle(.cloakProminent).disabled(!store.legalHumanConfirmed || !store.vaultWalletSealed || store.isBusy) }
        }.task { await store.discoverExistingCloakBaseWallets(); if store.combinedLegalDoc == nil { await store.loadCombinedLegalDocument() } }
    }
    private var welcomeStep: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Earn USDC on Base locally — connected across Cloak").font(.title3.weight(.semibold))
            Text("Complete supervised agent tasks with your $0 local models, keep keys sealed in macOS Keychain, and route earnings anywhere in Cloak:").font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            tourCard("arrow.triangle.2.circlepath.circle.fill", .blue, "Share a Wallet with Cloud AI", "Designate an existing Venice, Surplus, or OpenGradient Base wallet so Taskmarket earnings pay for Cloud inference directly — zero transfers.")
            tourCard("lock.shield.fill", .green, "Deposit Earnings into Private Funds (2 Steps, Tor)", "Step 1 moves Base USDC or ETH to your Private Funds 0x staging address over Tor (public). Step 2 shields into Privacy Pools v2 (Base) or RAILGUN (Ethereum) — required for privacy.")
            tourCard("touchid", .orange, "Supervised by Default", "Local agent harnesses (Claude Code, Codex, OpenCode, Goose, Hermes) can browse, stage, and propose — never sign or move funds without your Touch ID approval.")
        }
    }
    private var walletStep: some View {
        VStack(alignment: .leading, spacing: 12) {
            if let addr = store.walletAddr, store.vaultWalletSealed {
                HStack(spacing: 8) { Image(systemName: "checkmark.circle.fill").foregroundStyle(.green); VStack(alignment: .leading, spacing: 2) { Text("Base Wallet Ready").font(.subheadline.weight(.semibold)); Text(addr).font(.caption.monospaced()).foregroundStyle(.secondary).textSelection(.enabled) }; Spacer(); StatusPill(store.snap?.walletStatus?.secretBacking ?? "Keychain", .ready) }.padding(12).background(Color.green.opacity(0.08), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
            } else {
                Text("Choose a Base wallet for Taskmarket").font(.headline)
                Text("Create a fresh dedicated wallet, designate an existing Cloak Cloud wallet so earnings immediately fund Cloud AI, or import an external Base key.").font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
            HStack(spacing: 8) {
                Button(store.vaultWalletSealed ? "Wallet Created" : "Create Dedicated Base Wallet") { Task { await store.createDedicatedWallet() } }.buttonStyle(.cloakProminent).disabled(store.vaultWalletSealed || store.isBusy)
                Button(showKeyImport ? "Hide Key Import" : "Import External Base Key…") { showKeyImport.toggle() }
            }
            if !store.existingCloakBaseWallets.isEmpty {
                VStack(alignment: .leading, spacing: 6) {
                    Text("Or designate an existing Cloak Cloud wallet (shared Base address)").font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                    Text("Privacy note: sharing a Cloud wallet links Taskmarket payouts and Cloud top-ups on-chain. Create a dedicated wallet to keep them separate.").font(.caption2).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    ForEach(store.existingCloakBaseWallets) { cand in
                        let isActive = store.walletAddr?.caseInsensitiveCompare(cand.address) == .orderedSame
                        HStack(spacing: 8) { VStack(alignment: .leading, spacing: 2) { Text(cand.label).font(.callout.weight(.medium)); Text(cand.address).font(.caption2.monospaced()).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle) }; Spacer(); if isActive { StatusPill("Selected", .ready) } else { Button("Use This Wallet") { Task { await store.reuseExistingCloakBaseWallet(cand) } }.controlSize(.small).disabled(store.isBusy) } }.padding(10).background(Color.primary.opacity(0.035), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                    }
                }
            }
            if case .ready(let opened) = ShieldedWallet.shared.phase, let pub = opened.publicAddress {
                HStack(alignment: .top, spacing: 8) { Image(systemName: "lock.shield").foregroundStyle(.secondary).padding(.top, 1); Text("Private Funds detected (\(ShieldedWalletAddress.short(pub))). Cloak keeps your public Taskmarket identity separate from your Private seed, and guides you through a 2-step deposit (public staging transfer → shield into pool).").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) }.padding(10).background(Color.primary.opacity(0.03), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
            }
            if showKeyImport { HStack(spacing: 8) { SecureField("", text: $store.importKeyHex, prompt: Text("0x… 64-hex private key")).labelsHidden().font(.caption.monospaced()).textFieldStyle(.roundedBorder); Button("Import & Seal") { Task { await store.importDedicatedWallet() } }.buttonStyle(.cloakProminent).controlSize(.small).disabled(store.importKeyHex.trimmingCharacters(in: .whitespaces).isEmpty || store.isBusy) } }
        }
    }
    private var networkStep: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("Network & Activation").font(.headline)
            if store.settings.securityProfile != .privateCloud { HStack(spacing: 10) { Label("Taskmarket requires All modes in Settings → General (currently \(store.settings.securityProfile.title)).", systemImage: "exclamationmark.triangle.fill").font(.callout).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true); Spacer(); Button("Open Settings") { AppDelegate.current?.showSettings(on: .general) }.controlSize(.small) }.padding(10).background(Color.orange.opacity(0.10), in: RoundedRectangle(cornerRadius: 8, style: .continuous)) }
            Toggle(isOn: Binding(get: { store.snap?.config.enabled == true }, set: { v in Task { await store.patchConfig(enabled: v) } })) { VStack(alignment: .leading, spacing: 2) { Text("Enable Taskmarket").font(.callout.weight(.medium)); Text("Allows live browsing, supervised claims, and local agent MCP tool proposals.").font(.caption).foregroundStyle(.secondary) } }.toggleStyle(.switch).disabled(store.isBusy)
            Divider()
            Toggle(isOn: Binding(get: { store.isBaseSepoliaTesting }, set: { v in Task { await store.setBaseSepoliaTesting(v) } })) { VStack(alignment: .leading, spacing: 2) { Text("Base Sepolia Testnet (84532)").font(.callout.weight(.medium)); Text("Off uses Base Mainnet (8453 · live USDC). Turn on only for testnet experiments.").font(.caption).foregroundStyle(.secondary) } }.toggleStyle(.switch).disabled(store.isBusy)
        }
    }
    private func tourCard(_ symbol: String, _ tint: Color, _ title: String, _ detail: String) -> some View {
        HStack(alignment: .top, spacing: 10) { Image(systemName: symbol).font(.title3).foregroundStyle(tint).frame(width: 24).padding(.top, 1); VStack(alignment: .leading, spacing: 2) { Text(title).font(.callout.weight(.semibold)); Text(detail).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) } }.padding(10).frame(maxWidth: .infinity, alignment: .leading).background(Color.primary.opacity(0.035), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
    }
}
