import AppKit
import CloakChat
import CloakDoor
import SwiftUI

extension AgentsView {
    // MARK: - Card 2: Firewall (Level Preset, Private Words, Daily Cap & Rules)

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
                VStack(alignment: .leading, spacing: 8) {
                    HStack(alignment: .top, spacing: 8) {
                        Image(systemName: "exclamationmark.triangle.fill")
                            .foregroundStyle(.orange)
                            .accessibilityHidden(true)
                        VStack(alignment: .leading, spacing: 3) {
                            Text("Spending Blocked")
                                .font(.callout.weight(.semibold))
                            Text(
                                "Cloak couldn't check your spending history on this Mac (\(corruption.reason)). "
                                    + (corruption.quarantinedFile.map { "The unreadable file was kept as \($0.lastPathComponent). " } ?? "")
                                    + "Paid cloud requests stay blocked until you reset the ledger."
                            )
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                        }
                    }
                    HStack(spacing: 8) {
                        if let backup = corruption.quarantinedFile {
                            Button("Reveal Backup") {
                                NSWorkspace.shared.activateFileViewerSelecting([backup])
                            }
                            .controlSize(.small)
                        }
                        Button("Reset Ledger & Resume") {
                            Task { await door.recoverCorruptSpendLedger() }
                        }
                        .controlSize(.small)
                        .buttonStyle(.borderedProminent)
                    }
                }
                .padding(10)
                .background(.orange.opacity(0.10), in: RoundedRectangle(cornerRadius: 8))
            }

            // 1. Firewall Level (Standard / Strict / Paranoid / Custom)
            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 8) {
                    Picker(
                        "Firewall level",
                        selection: Binding<FirewallPreset?>(
                            get: { firewall.preset },
                            set: { picked in
                                if let picked {
                                    settings.applyFirewallPreset(picked)
                                }
                            }
                        )
                    ) {
                        ForEach(FirewallPreset.allCases) { preset in
                            Text(preset.title).tag(Optional(preset))
                        }
                    }
                    .pickerStyle(.segmented)
                    .labelsHidden()
                    if firewall == .custom {
                        StatusPill("Custom", .attention)
                        Button("Reset") {
                            settings.applyFirewallPreset(.standard)
                        }
                        .controlSize(.small)
                    }
                }
                Text(firewall.summary)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                HStack(spacing: 8) {
                    Button {
                        firewallDemoReport = SecretFirewallDemo.run()
                    } label: {
                        Label("Test Secret Block", systemImage: "shield.lefthalf.filled")
                    }
                    .controlSize(.small)
                    if let report = firewallDemoReport {
                        StatusPill(
                            report.passed
                                ? "Blocked \(report.detectedSecretKinds.joined(separator: " + ")) · 0 bytes sent"
                                : "Firewall check failed",
                            report.passed ? .ready : .blocked
                        )
                    }
                }
                if !customNotes.isEmpty {
                    Label(customNotes.joined(separator: " · "), systemImage: "slider.horizontal.3")
                        .font(.caption)
                        .foregroundStyle(.orange)
                        .fixedSize(horizontal: false, vertical: true)
                }
                if (firewall == .strict || firewall == .paranoid) && !settings.doorNeuralPII && !neural.isInstalledOnDisk {
                    HStack(spacing: 8) {
                        Label("Add the \(neural.formattedSize) name detector to catch unfamiliar names of people and companies.", systemImage: "cpu")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                        Spacer()
                        Button("Download") {
                            settings.doorNeuralPII = true
                            neural.downloadAndLoad()
                        }
                        .controlSize(.mini)
                    }
                }
            }
            .padding(.vertical, 2)

            // 2. Private Words (always 1 click away)
            LabeledContent {
                TextField(
                    "Private words",
                    text: $settings.doorPrivateTerms,
                    prompt: Text("e.g. Acme Labs, cedar-relay, alice.eth"))
                    .labelsHidden()
                    .textFieldStyle(.roundedBorder)
                    .font(.callout)
                    .frame(maxWidth: 280)
            } label: {
                HStack(spacing: 2) {
                    Text("Private words")
                    InfoButton(
                        "About Private Words",
                        note: "Names, companies or private repos, separated by commas. Swapped for placeholders before anything leaves this Mac."
                    )
                }
            }
            if let project = settings.activeProjectProfile, !project.parsedPrivateTerms.isEmpty {
                let count = project.parsedPrivateTerms.count
                Label(
                    "“\(project.name)” adds \(count) private \(count == 1 ? "word" : "words").",
                    systemImage: "folder.badge.gearshape"
                )
                .font(.caption)
                .foregroundStyle(.secondary)
            }

            // 3. Single Daily Spend Cap (Monthly, per-call, networks & receipts collapsed underneath)
            LabeledContent {
                HStack(spacing: 8) {
                    if settings.spendGuardEnabled {
                        HStack(spacing: 4) {
                            Text("$")
                                .foregroundStyle(.secondary)
                            TextField("Daily cap", text: $settings.spendDailyLimitUSD, prompt: Text("5.00"))
                                .labelsHidden()
                                .textFieldStyle(.roundedBorder)
                                .font(.callout.monospaced())
                                .frame(width: 82)
                            Text("/ day")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                            if !dailyValid {
                                Image(systemName: "exclamationmark.triangle.fill")
                                    .foregroundStyle(.orange)
                                    .tip("Enter a valid USD amount like 5.00")
                                    .accessibilityLabel("Invalid amount")
                            }
                        }
                    }
                    Toggle("Daily spend cap", isOn: $settings.spendGuardEnabled)
                        .toggleStyle(.switch)
                        .labelsHidden()
                }
            } label: {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Daily spend cap")
                    if snapshot.corruption != nil {
                        StatusPill("Blocked", .blocked)
                    } else {
                        Text(
                            SpendSnapshot.formatTodayLine(
                                spentMicroUSD: snapshot.spentTodayMicroUSD,
                                limitMicroUSD: settings.spendGuardEnabled ? dailyLimit : nil,
                                pendingMicroUSD: snapshot.reservedMicroUSD)
                        )
                        .font(.caption.monospacedDigit())
                        .foregroundStyle(.secondary)
                    }
                }
            }

            DisclosureGroup(
                "Limits & Receipts",
                isExpanded: Binding(
                    get: { showMoreSpendLimits || !monthlyValid || !perCallValid },
                    set: { showMoreSpendLimits = $0 }
                )
            ) {
                LabeledContent("This month") {
                    if snapshot.corruption != nil {
                        StatusPill("Blocked", .blocked)
                    } else {
                        Text(
                            SpendSnapshot.formatMonthLine(
                                spentMicroUSD: snapshot.spentThisMonthMicroUSD,
                                limitMicroUSD: settings.spendGuardEnabled ? monthlyLimit : nil,
                                pendingMicroUSD: snapshot.reservedThisMonthMicroUSD)
                        )
                        .font(.callout.monospacedDigit())
                        .foregroundStyle(.secondary)
                    }
                }
                if settings.spendGuardEnabled {
                    LabeledContent("Monthly cap") {
                        HStack(spacing: 6) {
                            Text("$")
                                .foregroundStyle(.secondary)
                            TextField("Monthly cap", text: $settings.spendMonthlyLimitUSD, prompt: Text("50.00"))
                                .labelsHidden()
                                .textFieldStyle(.roundedBorder)
                                .font(.callout.monospaced())
                                .frame(width: 96)
                            if !monthlyValid {
                                Image(systemName: "exclamationmark.triangle.fill")
                                    .foregroundStyle(.orange)
                                    .tip("Enter a valid USD amount like 50.00, or leave blank for no monthly cap")
                                    .accessibilityLabel("Invalid amount")
                            }
                        }
                    }
                    LabeledContent("Per request") {
                        HStack(spacing: 6) {
                            Text("$")
                                .foregroundStyle(.secondary)
                            TextField("Max per request", text: $settings.spendPerCallLimitUSD, prompt: Text("0.50"))
                                .labelsHidden()
                                .textFieldStyle(.roundedBorder)
                                .font(.callout.monospaced())
                                .frame(width: 96)
                            if !perCallValid {
                                Image(systemName: "exclamationmark.triangle.fill")
                                    .foregroundStyle(.orange)
                                    .tip("Enter a valid USD amount like 0.50")
                                    .accessibilityLabel("Invalid amount")
                            }
                        }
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
                                    Text(net.name)
                                        .font(.caption.weight(.medium))
                                        .padding(.horizontal, 9)
                                        .padding(.vertical, 4)
                                        .background(
                                            Capsule().fill(allowed ? Color.accentColor.opacity(0.18) : Color.primary.opacity(0.05))
                                        )
                                        .overlay(
                                            Capsule().strokeBorder(
                                                allowed ? Color.accentColor.opacity(0.6) : Color.primary.opacity(0.12),
                                                lineWidth: 0.75)
                                        )
                                        .foregroundStyle(allowed ? Color.primary : Color.secondary)
                                }
                                .buttonStyle(.plain)
                                .accessibilityAddTraits(allowed ? .isSelected : [])
                                .tip("\(net.name) (chain \(net.chainID)\(net.circleDomain.map { ", Circle domain \($0)" } ?? "")): \(net.roleSummary)")
                            }
                        }
                    } label: {
                        HStack(spacing: 2) {
                            Text("Networks")
                            InfoButton(
                                "About Payment Networks",
                                note: "Ethereum (1), Base (8453), Tempo (4217), and Arc (5042). Arc uses USDC gas with public settlement (not anonymous)."
                            )
                        }
                    }
                }
                if settings.securityProfile.allowsAnyCloud {
                    LabeledContent("Funds") {
                        Button("Manage Funds…", action: showFunds)
                    }
                }
                if !snapshot.recentReceipts.isEmpty {
                    ForEach(snapshot.recentReceipts.prefix(5)) { receipt in
                        HStack(alignment: .firstTextBaseline, spacing: 8) {
                            VStack(alignment: .leading, spacing: 2) {
                                Text(receipt.service)
                                    .fontWeight(.medium)
                                Text("\(receipt.railLabel) · \(receipt.leavesThisMac)")
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                                if let detail = receipt.usageDetailSummary {
                                    Text(detail)
                                        .font(.caption2)
                                        .foregroundStyle(.secondary)
                                }
                            }
                            Spacer()
                            VStack(alignment: .trailing, spacing: 2) {
                                if receipt.actualChargeMicroUSD == nil && receipt.costSource == .unknown {
                                    Text("≤ \(ArcUSDC(microUnits: receipt.authorizedMaxMicroUSD).formattedUSD)")
                                        .font(.callout.monospacedDigit())
                                        .foregroundStyle(.secondary)
                                        .tip("Exact provider cost was not reported; conservative budget ceiling reserved.")
                                } else {
                                    let micro = receipt.actualChargeMicroUSD ?? receipt.authorizedMaxMicroUSD
                                    let prefix = receipt.costSource == .estimated ? "~" : ""
                                    Text("\(prefix)\(ArcUSDC(microUnits: micro).formattedUSD)")
                                        .font(.callout.monospacedDigit())
                                }
                                Self.receiptPill(receipt.status)
                            }
                        }
                    }
                    HStack {
                        Spacer()
                        Button("Clear Receipts") {
                            Task { await door.clearSpendReceipts() }
                        }
                        .buttonStyle(.borderless)
                        .font(.caption)
                    }
                }
            }

            // 4. All granular privacy/transport toggles in one Firewall Rules disclosure
            DisclosureGroup("Firewall Rules", isExpanded: $showCustomFirewallRules) {
                firewallRulesRows
            }
        } header: {
            Text("Firewall")
        } footer: {
            Text("The Firewall blocks secrets and masks private details before anything leaves this Mac. Your files and notes stay here.")
        }
    }

    /// A spending receipt's standing, as the Limits & Receipts list shows it.
    private static func receiptPill(_ status: SpendReceipt.Status) -> StatusPill {
        switch status {
        case .reserved: StatusPill("Pending", .working)
        case .settled: StatusPill("Settled", .ready)
        case .ambiguous: StatusPill("Ambiguous", .attention)
        case .released: StatusPill("Released", .off)
        case .failed: StatusPill("Failed", .off)
        }
    }

    // MARK: - Firewall Rules (collapsed inside Card 2)

    @ViewBuilder
    private var firewallRulesRows: some View {
        LabeledContent {
            Toggle("Block secrets", isOn: $settings.doorBlockSecrets)
                .toggleStyle(.switch)
                .labelsHidden()
        } label: {
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 2) {
                    Text("Block secrets")
                    InfoButton(
                        "About Block secrets",
                        hint: "Stops a request when Cloak detects a credential or recovery phrase."
                    ) {
                        BulletNote(
                            "Block secrets",
                            bullets: [
                                "Checks messages, system prompts, tool definitions, and tool results locally before sending or paying.",
                                "Blocks PEM private keys, AWS/OpenAI/Anthropic/GitHub/Stripe/Slack tokens, JWTs, wallet private keys, and .env secrets before dispatch.",
                                "Secrets are never logged, persisted, or restored in replies.",
                            ])
                    }
                }
                Text("Stops a request when Cloak detects a credential or recovery phrase.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
        }
        if settings.doorBlockSecrets {
            LabeledContent {
                HStack(spacing: 8) {
                    Button("Preview Alert") {
                        PrivacyTripwireHUDController.shared.preview()
                    }
                    .controlSize(.small)
                    Toggle("Alert banner", isOn: $settings.doorTripwireHUD)
                        .toggleStyle(.switch)
                        .labelsHidden()
                }
            } label: {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Alert banner")
                    Text("A short banner offers Block, Scrub & Send or Reroute Local if a secret is caught. No answer blocks it.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
        }
        LabeledContent {
            Toggle("Mask details", isOn: $settings.doorMaskEntities)
                .toggleStyle(.switch)
                .labelsHidden()
        } label: {
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 2) {
                    Text("Mask details")
                    InfoButton(
                        "About Mask details",
                        hint: "Replaces detected details and your private words with placeholders."
                    ) {
                        BulletNote(
                            "Mask details",
                            bullets: [
                                "Replaces emails, Ethereum addresses, ENS names, /Users/... paths, IP addresses, optional Smart masking finds, and your Private words with placeholders ([PERSON_1], [ORG_1], [PATH_1]).",
                                "Alias maps stay strictly in memory and are wiped when a conversation ends or Cloak stops.",
                                "Restores recognized placeholders in replies you see; secret values and tool-call arguments are never restored.",
                            ])
                    }
                }
                Text("Swaps emails, addresses, file paths and your private words for placeholders.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
        }
        if settings.doorMaskEntities {
            neuralPIIRow
        }
        VStack(alignment: .leading, spacing: 2) {
            SettingsMenuRow(
                "Rewrite wording", value: settings.promptRewriting.title,
                selection: $settings.promptRewriting
            ) {
                ForEach(PromptRewriting.allCases.filter { !settings.securityProfile.enforcesPromptRewriting || $0 != .off }) {
                    Text($0.title).tag($0)
                }
            }
            Text(
                settings.securityProfile.enforcesPromptRewriting
                    ? "Always on under \(settings.securityProfile.title). Rewords prompts on this Mac so your writing style is harder to recognize."
                    : "Rewords prompts on this Mac, keeping code, paths, links and meaning."
            )
            .font(.caption)
            .foregroundStyle(.secondary)
        }
        if settings.securityProfile.allowsAnyCloud {
            LabeledContent {
                Toggle("Route Boundless & Venice through Tor", isOn: $settings.tokenTor)
                    .toggleStyle(.switch)
                    .labelsHidden()
            } label: {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Tor for Boundless & Venice")
                    Text("Hides your IP address from Boundless and Venice. Off is faster.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
            }
            LabeledContent {
                Toggle("Route NEAR through Tor", isOn: $settings.nearTor)
                    .toggleStyle(.switch)
                    .labelsHidden()
            } label: {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Tor for NEAR AI")
                    Text("Hides your IP address from NEAR and Intel's check servers. The hardware check takes about 30 s.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
            }
            LabeledContent {
                Toggle("Cover traffic", isOn: $settings.cover)
                    .toggleStyle(.switch)
                    .labelsHidden()
                    .disabled(settings.securityProfile.enforcesTorAndCover)
            } label: {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Cover traffic")
                    Text(
                        settings.securityProfile.enforcesTorAndCover
                            ? "Always on under \(settings.securityProfile.title). Visits random public pages over Tor to blur when you send."
                            : "Visits random public pages over Tor while Cloak runs."
                    )
                    .font(.caption)
                    .foregroundStyle(.secondary)
                }
            }
        }
        LabeledContent {
            Toggle("Clipboard Guard", isOn: $settings.clipboardSecretGuard)
                .toggleStyle(.switch)
                .labelsHidden()
        } label: {
            VStack(alignment: .leading, spacing: 2) {
                Text("Clipboard Guard")
                Text("Watches on this Mac for copied API or private keys, skipping password managers, and offers Scrub or Clear.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        LabeledContent {
            StatusPill(settings.doorMaskEntities ? "On" : "Off", settings.doorMaskEntities ? .ready : .off)
        } label: {
            VStack(alignment: .leading, spacing: 2) {
                Text("Restore names")
                Text("Restores recognized placeholders in replies you see. Secret values and tool-call arguments are never restored.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
        }
    }

    @ViewBuilder
    private var neuralPIIRow: some View {
        let neural = NeuralPIIManager.shared
        VStack(alignment: .leading, spacing: 6) {
            LabeledContent {
                Toggle(
                    "Smart masking",
                    isOn: Binding(
                        get: { settings.doorNeuralPII },
                        set: { enabled in
                            settings.doorNeuralPII = enabled
                            if enabled {
                                if neural.isInstalledOnDisk {
                                    neural.refreshInstallState(loadIfPresent: true)
                                } else {
                                    neural.downloadAndLoad()
                                }
                            } else {
                                neural.unloadModel()
                            }
                        })
                )
                .toggleStyle(.switch)
                .labelsHidden()
            } label: {
                HStack(spacing: 2) {
                    Text("Smart masking")
                    InfoButton(
                        "About Smart Masking",
                        hint: "A small name detector on this Mac that masks and restores people, companies, phone numbers, addresses and IDs."
                    ) {
                        BulletNote(
                            "Smart masking (NewmeanPII)",
                            bullets: [
                                "Runs a pure-C quantized transformer (~12.1 MB, Apache-2.0) 100% locally on your Mac's CPU in ~10–15 ms — zero cloud calls, Python, or external daemons.",
                                "Automatically masks people, organizations, phone numbers, street addresses, IDs, financial accounts, and dates of birth into reversible aliases ([PERSON_1], [ORG_1], [PHONE_1], [ADDRESS_1]) before sending.",
                                "Rehydrates aliases back to original text in human-facing assistant replies while intentionally never rehydrating model-generated tool_calls arguments or blocked secrets.",
                                "Downloaded only when you choose, checked against a pinned fingerprint, into Cloak's Application Support folder. Never downloaded silently.",
                            ])
                    }
                }
            }
            HStack(spacing: 8) {
                switch neural.status {
                case .notDownloaded:
                    StatusPill("Not downloaded", .off)
                    Spacer()
                    Button("Download \(neural.formattedSize)") {
                        settings.doorNeuralPII = true
                        neural.downloadAndLoad()
                    }
                    .controlSize(.small)
                case .installed:
                    StatusPill("Off", .off)
                    Spacer()
                    Button("Remove", role: .destructive) {
                        settings.doorNeuralPII = false
                        neural.removeModel()
                    }
                    .controlSize(.small)
                case .downloading:
                    StatusPill("Downloading", .working)
                    Spacer()
                case .loading:
                    StatusPill("Loading", .working)
                    Spacer()
                case .ready:
                    StatusPill(settings.doorNeuralPII ? "On" : "Off", settings.doorNeuralPII ? .ready : .off)
                    Spacer()
                    Button("Remove", role: .destructive) {
                        settings.doorNeuralPII = false
                        neural.removeModel()
                    }
                    .controlSize(.small)
                case .failed(let message):
                    StatusPill("Failed", .attention)
                    Text(message)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .lineLimit(2)
                    Spacer()
                    Button("Try Again") {
                        settings.doorNeuralPII = true
                        neural.downloadAndLoad()
                    }
                    .controlSize(.small)
                }
            }
            if settings.doorNeuralPII {
                DisclosureGroup(
                    "On failure · \(settings.doorNeuralPIIFailurePolicy == .block ? "Block" : "Use basic checks")",
                    isExpanded: Binding(
                        get: { showNeuralPIIFailurePolicy || settings.doorNeuralPIIFailurePolicy != .block },
                        set: { showNeuralPIIFailurePolicy = $0 }
                    )
                ) {
                    Picker("On failure", selection: $settings.doorNeuralPIIFailurePolicy) {
                        Text("Block cloud requests").tag(NeuralPIIFailurePolicy.block)
                        Text("Use basic checks").tag(NeuralPIIFailurePolicy.allowDegradedRegexOnly)
                    }
                    .labelsHidden()
                    .pickerStyle(.segmented)
                    .frame(maxWidth: 310)
                    Text(
                        settings.doorNeuralPIIFailurePolicy == .block
                            ? "Cloak blocks cloud requests if Smart masking can’t check them."
                            : "Cloak goes on with basic checks and masks your Private words."
                    )
                    .font(.caption)
                    .foregroundStyle(.secondary)
                }
                .padding(.top, 2)
            }
        }
        .onAppear {
            neural.refreshInstallState(loadIfPresent: settings.doorNeuralPII)
        }
    }
}
