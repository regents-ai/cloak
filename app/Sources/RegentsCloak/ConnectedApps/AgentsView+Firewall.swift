import AppKit
import CloakChat
import CloakDoor
import SwiftUI

extension AgentsView {
    @ViewBuilder
    func firewallSection(snapshot: SpendSnapshot) -> some View {
        let firewall = settings.firewallLevel
        let customNotes = firewall == .custom ? FirewallLevel.customHighlights(from: settings.firewallSnapshot) : []
        let neural = NeuralPIIManager.shared
        let dailyLimit = ArcUSDC.parseUSD(settings.spendDailyLimitUSD)?.microUnits ?? SpendPolicy.defaultDailyLimitMicroUSD
        let monthlyTrimmed = settings.spendMonthlyLimitUSD.trimmingCharacters(in: .whitespacesAndNewlines)
        let monthlyLimit: UInt64? = monthlyTrimmed.isEmpty ? nil : ArcUSDC.parseUSD(monthlyTrimmed)?.microUnits
        let monthlyValid = monthlyTrimmed.isEmpty || monthlyLimit != nil
        let perCallValid = ArcUSDC.parseUSD(settings.spendPerCallLimitUSD) != nil
        let dailyValid = ArcUSDC.parseUSD(settings.spendDailyLimitUSD) != nil

        Section {
            if let corruption = snapshot.corruption {
                InlineNoticeBanner(
                    text: "Cloak couldn't check your spending history on this Mac (\(corruption.reason)). "
                        + (corruption.quarantinedFile.map { "The unreadable file was kept as \($0.lastPathComponent). " } ?? "")
                        + "Paid cloud requests stay blocked until you reset the ledger.",
                    title: "Spending Blocked", tone: .attention
                ) {
                    if let backup = corruption.quarantinedFile {
                        Button("Reveal Backup") { NSWorkspace.shared.activateFileViewerSelecting([backup]) }.controlSize(.small)
                    }
                    Button("Reset Ledger & Resume") { Task { await door.recoverCorruptSpendLedger() } }
                        .controlSize(.small).buttonStyle(.borderedProminent)
                }
            }

            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 8) {
                    Picker("Firewall level", selection: Binding<FirewallPreset?>(
                        get: { firewall.preset },
                        set: { if let picked = $0 { settings.applyFirewallPreset(picked) } }
                    )) { ForEach(FirewallPreset.allCases) { Text($0.title).tag(Optional($0)) } }
                        .pickerStyle(.segmented).labelsHidden()
                    if firewall == .custom {
                        StatusPill("Custom", .attention)
                        Button("Reset") { settings.applyFirewallPreset(.standard) }.controlSize(.small)
                    }
                }
                Text(firewall.summary).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                HStack(spacing: 8) {
                    Button { showingFirewallTest = true } label: { Label("Test Firewall…", systemImage: "shield.lefthalf.filled") }
                        .controlSize(.small)
                        .tip("Open the interactive local Firewall tester using your active rules (0 bytes leave this Mac).")
                }
                if !customNotes.isEmpty {
                    Label(customNotes.joined(separator: " · "), systemImage: "slider.horizontal.3").font(.caption).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
                }
                if (firewall == .strict || firewall == .paranoid) && !settings.doorNeuralPII && !neural.isInstalledOnDisk {
                    HStack(spacing: 8) {
                        Label("Add the \(neural.formattedSize) name detector to catch unfamiliar names of people and companies.", systemImage: "cpu").font(.caption).foregroundStyle(.secondary)
                        Spacer()
                        Button("Download") { settings.doorNeuralPII = true; neural.downloadAndLoad(allowsClearnetDownload: settings.securityProfile == .privateCloud) }.controlSize(.mini)
                    }
                }
            }.padding(.vertical, 2)

            LabeledContent {
                TextField("Private words", text: $settings.doorPrivateTerms, prompt: Text("e.g. Acme Labs, cedar-relay, alice.eth"))
                    .labelsHidden().textFieldStyle(.roundedBorder).font(.callout).frame(maxWidth: 280)
            } label: {
                HStack(spacing: 2) {
                    Text("Private words")
                    InfoButton("About Private Words", note: "Names, companies or private repos, separated by commas. Swapped for placeholders before anything leaves this Mac.")
                }
            }
            if let project = settings.activeProjectProfile, !project.parsedPrivateTerms.isEmpty {
                let count = project.parsedPrivateTerms.count
                Label("“\(project.name)” adds \(count) private \(count == 1 ? "word" : "words").", systemImage: "folder.badge.gearshape").font(.caption).foregroundStyle(.secondary)
            }

            LabeledContent {
                HStack(spacing: 8) {
                    if settings.spendGuardEnabled {
                        usdField("Daily cap", text: $settings.spendDailyLimitUSD, prompt: "5.00", width: 82, valid: dailyValid, suffix: "/ day", tip: "Enter a valid USD amount like 5.00")
                    }
                    Toggle("Daily spend cap", isOn: $settings.spendGuardEnabled).toggleStyle(.switch).labelsHidden()
                }
            } label: {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Daily spend cap")
                    if snapshot.corruption != nil { StatusPill("Blocked", .blocked) }
                    else {
                        Text(SpendSnapshot.formatTodayLine(spentMicroUSD: snapshot.spentTodayMicroUSD, limitMicroUSD: settings.spendGuardEnabled ? dailyLimit : nil, pendingMicroUSD: snapshot.reservedMicroUSD))
                            .font(.caption.monospacedDigit()).foregroundStyle(.secondary)
                    }
                }
            }

            DisclosureGroup("Limits & Receipts", isExpanded: Binding(get: { showMoreSpendLimits || !monthlyValid || !perCallValid }, set: { showMoreSpendLimits = $0 })) {
                LabeledContent("This month") {
                    if snapshot.corruption != nil { StatusPill("Blocked", .blocked) }
                    else {
                        Text(SpendSnapshot.formatMonthLine(spentMicroUSD: snapshot.spentThisMonthMicroUSD, limitMicroUSD: settings.spendGuardEnabled ? monthlyLimit : nil, pendingMicroUSD: snapshot.reservedThisMonthMicroUSD))
                            .font(.callout.monospacedDigit()).foregroundStyle(.secondary)
                    }
                }
                if settings.spendGuardEnabled {
                    LabeledContent("Monthly cap") {
                        usdField("Monthly cap", text: $settings.spendMonthlyLimitUSD, prompt: "50.00", width: 96, valid: monthlyValid, tip: "Enter a valid USD amount like 50.00, or leave blank for no monthly cap")
                    }
                    LabeledContent("Per request") {
                        usdField("Max per request", text: $settings.spendPerCallLimitUSD, prompt: "0.50", width: 96, valid: perCallValid, tip: "Enter a valid USD amount like 0.50")
                    }
                    LabeledContent {
                        HStack(spacing: 6) {
                            ForEach(PaymentNetwork.all) { net in
                                let allowed = settings.spendAllowedNetworks.contains(net.id)
                                Button {
                                    var next = settings.spendAllowedNetworks
                                    if allowed { next.remove(net.id) } else { next.insert(net.id) }
                                    settings.spendAllowedNetworks = next
                                } label: {
                                    Text(net.name).font(.caption.weight(.medium)).padding(.horizontal, 9).padding(.vertical, 4)
                                        .background(Capsule().fill(allowed ? Color.accentColor.opacity(0.18) : Color.primary.opacity(0.05)))
                                        .overlay(Capsule().strokeBorder(allowed ? Color.accentColor.opacity(0.6) : Color.primary.opacity(0.12), lineWidth: 0.75))
                                        .foregroundStyle(allowed ? Color.primary : Color.secondary)
                                }
                                .buttonStyle(.plain).accessibilityAddTraits(allowed ? .isSelected : [])
                                .tip("\(net.name) (chain \(net.chainID)\(net.circleDomain.map { ", Circle domain \($0)" } ?? "")): \(net.roleSummary)")
                            }
                        }
                    } label: {
                        HStack(spacing: 2) {
                            Text("Networks")
                            InfoButton("About Payment Networks", note: "Ethereum (1), Base (8453), Tempo (4217), and Arc (5042). Arc uses USDC gas with public settlement (not anonymous).")
                        }
                    }
                }
                if settings.securityProfile.allowsAnyCloud { LabeledContent("Funds") { Button("Manage Funds…", action: showFunds) } }
                if !snapshot.recentReceipts.isEmpty {
                    ForEach(snapshot.recentReceipts.prefix(5)) { receipt in
                        HStack(alignment: .firstTextBaseline, spacing: 8) {
                            VStack(alignment: .leading, spacing: 2) {
                                Text(receipt.service).fontWeight(.medium)
                                Text("\(receipt.railLabel) · \(receipt.leavesThisMac)").font(.caption).foregroundStyle(.secondary)
                                if let detail = receipt.usageDetailSummary { Text(detail).font(.caption2).foregroundStyle(.secondary) }
                            }
                            Spacer()
                            VStack(alignment: .trailing, spacing: 2) {
                                if receipt.actualChargeMicroUSD == nil && receipt.costSource == .unknown {
                                    Text("≤ \(ArcUSDC(microUnits: receipt.authorizedMaxMicroUSD).formattedUSD)").font(.callout.monospacedDigit()).foregroundStyle(.secondary)
                                        .tip("Exact provider cost was not reported; conservative budget ceiling reserved.")
                                } else {
                                    let micro = receipt.actualChargeMicroUSD ?? receipt.authorizedMaxMicroUSD
                                    Text("\(receipt.costSource == .estimated ? "~" : "")\(ArcUSDC(microUnits: micro).formattedUSD)").font(.callout.monospacedDigit())
                                }
                                Self.receiptPill(receipt.status)
                            }
                        }
                    }
                    HStack { Spacer(); Button("Clear Receipts") { Task { await door.clearSpendReceipts() } }.buttonStyle(.borderless).font(.caption) }
                }
            }

            DisclosureGroup("Firewall Rules", isExpanded: $showCustomFirewallRules) { firewallRulesRows }
                .id("firewall-rules")
                .arrivalPulse(.firewallRules, cornerRadius: 8)
        } header: { Text("Firewall") } footer: {
            Text("The Firewall blocks secrets and masks private details before anything leaves this Mac. Your files and notes stay here.")
        }
    }

    private func usdField(_ title: String, text: Binding<String>, prompt: String, width: CGFloat, valid: Bool, suffix: String? = nil, tip: String) -> some View {
        HStack(spacing: 4) {
            Text("$").foregroundStyle(.secondary)
            TextField(title, text: text, prompt: Text(prompt)).labelsHidden().textFieldStyle(.roundedBorder).font(.callout.monospaced()).frame(width: width)
            if let suffix { Text(suffix).font(.caption).foregroundStyle(.secondary) }
            if !valid { Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(.orange).tip(tip).accessibilityLabel("Invalid amount") }
        }
    }

    private static func receiptPill(_ status: SpendReceipt.Status) -> StatusPill {
        switch status {
        case .reserved: StatusPill("Pending", .working)
        case .settled: StatusPill("Settled", .ready)
        case .ambiguous: StatusPill("Ambiguous", .attention)
        case .released: StatusPill("Released", .off)
        case .failed: StatusPill("Failed", .off)
        }
    }

    private func ruleToggle(_ title: String, subtitle: String, isOn: Binding<Bool>, disabled: Bool = false, info: (title: String, hint: String, bullets: [String])? = nil) -> some View {
        LabeledContent {
            Toggle(title, isOn: isOn).toggleStyle(.switch).labelsHidden().disabled(disabled)
        } label: {
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 2) {
                    Text(title)
                    if let info {
                        InfoButton("About \(info.title)", hint: info.hint) { BulletNote(info.title, bullets: info.bullets) }
                    }
                }
                Text(subtitle).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
        }
    }

    @ViewBuilder
    private var firewallRulesRows: some View {
        ruleToggle("Block secrets", subtitle: "Stops a request when Cloak detects a credential or recovery phrase.", isOn: $settings.doorBlockSecrets, info: (
            "Block secrets", "Stops a request when Cloak detects a credential or recovery phrase.", [
                "Checks messages, system prompts, tool definitions, and tool results on this Mac before sending or paying.",
                "Blocks PEM private keys, AWS/OpenAI/Anthropic/GitHub/Stripe/Slack tokens, JWTs, wallet private keys, and .env secrets before dispatch.",
                "Secrets are never logged, persisted, or restored in replies.",
            ]))
        if settings.doorBlockSecrets {
            LabeledContent {
                HStack(spacing: 8) {
                    Button("Preview Alert") { PrivacyTripwireHUDController.shared.preview() }.controlSize(.small)
                    Toggle("Alert banner", isOn: $settings.doorTripwireHUD).toggleStyle(.switch).labelsHidden()
                }
            } label: {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Alert banner")
                    Text("A short banner offers Block, Scrub & Send or Reroute Local if a secret is caught. No answer blocks it.")
                        .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                }
            }
        }
        ruleToggle("Mask details", subtitle: "Swaps emails, addresses, file paths and your private words for placeholders.", isOn: $settings.doorMaskEntities, info: (
            "Mask details", "Replaces detected details and your private words with placeholders.", [
                "Replaces emails, Ethereum addresses, ENS names, /Users/... paths, IP addresses, optional Smart masking finds, and your Private words with placeholders ([PERSON_1], [ORG_1], [PATH_1]).",
                "Alias maps stay in memory and are wiped when a conversation ends or Cloak stops.",
                "Restores recognized placeholders in replies you see; secret values and tool-call arguments are never restored.",
            ]))
        if settings.doorMaskEntities { neuralPIIRow }
        VStack(alignment: .leading, spacing: 2) {
            SettingsMenuRow("Rewrite wording", value: settings.promptRewriting.title, selection: $settings.promptRewriting) {
                ForEach(PromptRewriting.allCases.filter { !settings.securityProfile.enforcesPromptRewriting || $0 != .off }) { Text($0.title).tag($0) }
            }
            Text(settings.securityProfile.enforcesPromptRewriting
                 ? "Always on under \(settings.securityProfile.title). Rewords prompts on this Mac so your writing style is harder to recognize."
                 : "Rewords prompts on this Mac, keeping code, paths, links and meaning.")
                .font(.caption).foregroundStyle(.secondary)
        }
        if settings.securityProfile.allowsAnyCloud {
            ruleToggle("Tor for Boundless & Venice", subtitle: "Hides your IP address from Boundless and Venice. Off is faster.", isOn: $settings.tokenTor)
            ruleToggle("Tor for NEAR AI", subtitle: "Hides your IP address from NEAR and Intel's check servers. The hardware check takes about 30 s.", isOn: $settings.nearTor)
            ruleToggle("Cover traffic", subtitle: settings.securityProfile.enforcesTorAndCover ? "Always on under \(settings.securityProfile.title). Visits random public pages over Tor to blur when you send." : "Visits random public pages over Tor while Cloak runs.", isOn: $settings.cover, disabled: settings.securityProfile.enforcesTorAndCover)
        }
        ruleToggle("Clipboard Guard", subtitle: "Watches on this Mac for copied API or private keys, skipping password managers, and offers Scrub or Clear.", isOn: $settings.clipboardSecretGuard)
        LabeledContent { StatusPill(settings.doorMaskEntities ? "On" : "Off", settings.doorMaskEntities ? .ready : .off) } label: {
            VStack(alignment: .leading, spacing: 2) {
                Text("Restore names")
                Text("Restores recognized placeholders in replies you see. Secret values and tool-call arguments are never restored.").font(.caption).foregroundStyle(.secondary)
            }
        }
    }

    @ViewBuilder
    private var neuralPIIRow: some View {
        let neural = NeuralPIIManager.shared
        VStack(alignment: .leading, spacing: 6) {
            LabeledContent {
                Toggle("Smart masking", isOn: Binding(get: { settings.doorNeuralPII }, set: { enabled in
                    settings.doorNeuralPII = enabled
                    if enabled { if neural.isInstalledOnDisk { neural.refreshInstallState(loadIfPresent: true) } else { neural.downloadAndLoad(allowsClearnetDownload: settings.securityProfile == .privateCloud) } }
                    else { neural.unloadModel() }
                })).toggleStyle(.switch).labelsHidden()
            } label: {
                HStack(spacing: 2) {
                    Text("Smart masking")
                    InfoButton("About Smart Masking", hint: "Detects names, emails, and IDs on this Mac before sending.") {
                        BulletNote("Smart masking (NewmeanPII)", bullets: [
                            "Detects names, emails, and IDs on this Mac before sending.",
                            "Replaces people, organizations, phone numbers, street addresses, IDs, financial accounts, and dates of birth with reversible aliases ([PERSON_1], [ORG_1], [PHONE_1], [ADDRESS_1]).",
                            "Restores aliases in replies you read while never restoring model tool-call arguments or blocked secrets.",
                            "Downloaded only when you choose, checked against a pinned fingerprint, into Cloak's Application Support folder.",
                        ])
                    }
                }
            }
            HStack(spacing: 8) {
                switch neural.status {
                case .notDownloaded:
                    StatusPill("Not downloaded", .off); Spacer()
                    Button("Download \(neural.formattedSize)") { settings.doorNeuralPII = true; neural.downloadAndLoad(allowsClearnetDownload: settings.securityProfile == .privateCloud) }.controlSize(.small)
                case .installed:
                    StatusPill("Off", .off); Spacer()
                    Button("Remove", role: .destructive) { settings.doorNeuralPII = false; neural.removeModel() }.controlSize(.small)
                case .downloading: StatusPill("Downloading", .working); Spacer()
                case .loading: StatusPill("Loading", .working); Spacer()
                case .ready:
                    StatusPill(settings.doorNeuralPII ? "On" : "Off", settings.doorNeuralPII ? .ready : .off); Spacer()
                    Button("Remove", role: .destructive) { settings.doorNeuralPII = false; neural.removeModel() }.controlSize(.small)
                case .failed(let message):
                    StatusPill("Failed", .attention)
                    Text(message).font(.caption).foregroundStyle(.secondary).lineLimit(2); Spacer()
                    Button("Try Again") { settings.doorNeuralPII = true; neural.downloadAndLoad(allowsClearnetDownload: settings.securityProfile == .privateCloud) }.controlSize(.small)
                }
            }
            if settings.doorNeuralPII {
                DisclosureGroup(
                    "On failure · \(settings.doorNeuralPIIFailurePolicy == .block ? "Block" : "Use basic checks")",
                    isExpanded: Binding(get: { showNeuralPIIFailurePolicy || settings.doorNeuralPIIFailurePolicy != .block }, set: { showNeuralPIIFailurePolicy = $0 })
                ) {
                    Picker("On failure", selection: $settings.doorNeuralPIIFailurePolicy) {
                        Text("Block cloud requests").tag(NeuralPIIFailurePolicy.block)
                        Text("Use basic checks").tag(NeuralPIIFailurePolicy.allowDegradedRegexOnly)
                    }.labelsHidden().pickerStyle(.segmented).frame(maxWidth: 310)
                    Text(settings.doorNeuralPIIFailurePolicy == .block ? "Cloak blocks cloud requests if Smart masking can’t check them." : "Cloak goes on with basic checks and masks your Private words.")
                        .font(.caption).foregroundStyle(.secondary)
                }.padding(.top, 2)
            }
        }
        .onAppear { neural.refreshInstallState(loadIfPresent: settings.doorNeuralPII) }
    }
}
