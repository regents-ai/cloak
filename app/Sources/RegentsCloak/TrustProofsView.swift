import AppKit
import CloakChat
import CloakControl
import CloakDoor
import CloakSupervisor
import SwiftUI
import UniformTypeIdentifiers

/// Verifiable Privacy & Trust/Proofs drawer:
/// 1. Live Hardware TEE & Hybrid Post-Quantum TLS Attestation (NEAR AI Intel TDX + NVIDIA GPU)
/// 2. Reproducible Build & Release Verification (SHA-256, Apple CDHash + static validity, Team ID, bundled manifest pins, ML-DSA-65 release key)
/// 3. Repo-Checked Formal Specs & Live Safeguards on This Mac (Everystate TLA+ + OpenShell Z3 honesty, plus live profile/firewall state)
/// 4. Proactive zkAPI 30-Day Expiry Guard & macOS Alert Permission Status (with real pending notification verification)
/// 5. Tamper-Evident Redacted Cloud Audit Receipt Exporter & Integrity Verifier (`0o600` JSON, zero raw PII)
struct TrustProofsSheet: View {
    let supervisor: Supervisor
    let near: NearMode
    let door: Door
    let payer: Payer
    let settings: AppSettings
    let chatReceipts: () -> [SentCloudReceipt]
    let onClose: () -> Void

    @State private var verification: ReleaseVerification?
    @State private var bundledFindings: [Finding] = []
    @State private var checkingIntegrity = false
    @State private var notifPermission: ExpiryNotificationPermission = .notDetermined
    @State private var pendingExpiryAlerts = 0
    @State private var inspectedReceipt: SentCloudReceipt?
    @State private var exportNotice: String?
    @State private var exportError: String?
    @State private var verifyFileNotice: String?
    @State private var verifyFilePassed: Bool?
    @State private var testAlertNotice: String?
    @State private var testAlertPassed: Bool?
    @State private var showFormalSpecs = false
    @State private var showVerifyCommands = false
    @State private var showBundledPins = false
    @State private var regentsAccountStatus: RegentsAccountStatus?

    private var allReceipts: [SentCloudReceipt] {
        let doorReceipts = door.requests.compactMap(\.sentReceipt)
        var seen = Set<UUID>()
        var combined: [SentCloudReceipt] = []
        for item in (chatReceipts() + doorReceipts).sorted(by: { $0.sentAt > $1.sentAt }) {
            if seen.insert(item.turnID).inserted {
                combined.append(item)
            }
        }
        return combined
    }

    private var bundledPinFindings: [Finding] {
        bundledFindings.filter { $0.name != "Mac" && $0.name != "model" }
    }

    private var activeExpiry: Date? {
        payer.expiry ?? settings.depositExpires
    }

    private var regentsAccountTrustValue: String {
        guard let status = regentsAccountStatus, status.connected else {
            return "Not linked · Cloak needs no Regents account"
        }
        let label = status.account?.primaryLabel ?? "Regents account"
        if status.suspendedByProfile {
            return "Linked (\(label)) · Paused outside All modes (zero network)"
        }
        return "Linked (\(label), All modes only) · Disconnect in Settings → General"
    }

    var body: some View {
        VStack(spacing: 0) {
            header
            Divider()
            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    teeAttestationCard
                    buildVerificationCard
                    formalVerificationCard
                    expiryProtectionCard
                    auditReceiptsCard
                }
                .padding(18)
            }
            Divider()
            HStack {
                Text("Zero telemetry · All checks run locally on this Mac")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                Spacer(minLength: 0)
                Button("Done", action: onClose)
                    .buttonStyle(.borderedProminent)
                    .keyboardShortcut(.defaultAction)
            }
            .padding(.horizontal, 18)
            .padding(.vertical, 12)
        }
        .frame(width: 620, height: 660)
        .textSelection(.enabled)
        .task {
            await refreshVerificationAndAlerts()
            for await _ in NotificationCenter.default.notifications(named: NSApplication.didBecomeActiveNotification) {
                await refreshNotifications()
                reloadRegentsAccountStatus()
            }
        }
        .onChange(of: settings.securityProfile) { _, _ in
            reloadRegentsAccountStatus()
        }
        .sheet(item: $inspectedReceipt) { receipt in
            SentCloudReceiptSheet(receipt: receipt) {
                inspectedReceipt = nil
            }
        }
    }

    private func refreshVerificationAndAlerts() async {
        checkingIntegrity = true
        defer { checkingIntegrity = false }
        async let bundleCheck = ReleaseVerification.inspectCurrentBundle()
        async let doctorResponse = supervisor.handle(Request(.doctor))
        verification = await bundleCheck
        bundledFindings = (await doctorResponse).findings ?? []
        reloadRegentsAccountStatus()
        await refreshNotifications()
    }

    private func reloadRegentsAccountStatus() {
        regentsAccountStatus = try? RegentsAccountClient().status(in: settings.securityProfile)
    }

    private func refreshNotifications() async {
        notifPermission = await ExpiryNotificationPermission.check()
        pendingExpiryAlerts = await ExpiryNotificationPermission.pendingReminderCount(for: activeExpiry)
    }

    private var header: some View {
        HStack(spacing: 10) {
            Image(systemName: "checkmark.shield.fill")
                .font(.title2)
                .foregroundStyle(.green)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                Text("Trust & Proofs")
                    .font(.headline)
                Text("Proof of what Cloak runs and what it sends.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            Spacer(minLength: 0)
            StatusPill(settings.securityProfile.title, settings.securityProfile == .localOnly ? .ready : .working)
        }
        .padding(.horizontal, 18)
        .padding(.vertical, 14)
    }

    // MARK: - 1. Live TEE & PQ TLS Attestation

    private var teeAttestationCard: some View {
        TrustCard(title: "Secure Hardware", symbol: "cpu") {
            VStack(alignment: .leading, spacing: 8) {
                if !settings.securityProfile.allowsNear {
                    Label(
                        "\(settings.securityProfile.title) turns off NEAR AI, so Cloak makes no hardware checks.",
                        systemImage: "lock.laptopcomputer"
                    )
                    .font(.callout)
                    .foregroundStyle(.secondary)
                } else {
                    HStack(alignment: .center, spacing: 8) {
                        if let proof = near.proof {
                            VStack(alignment: .leading, spacing: 4) {
                                StatusPill("Verified", .ready)
                                Text(
                                    "\(near.selectedModel.name) · \(proof.modelServers) server\(proof.modelServers == 1 ? "" : "s"), \(proof.gpus) GPU\(proof.gpus == 1 ? "" : "s") · checked \(proof.passedAt.formatted(.relative(presentation: .named)))"
                                )
                                .font(.caption)
                                .foregroundStyle(.secondary)
                            }
                        } else if near.checking != nil {
                            StatusPill("Checking", .working)
                        } else if near.route == nil {
                            VStack(alignment: .leading, spacing: 4) {
                                StatusPill("Tor Stopped", .off)
                                Text("Start Tor to run hardware checks through Tor, or turn off Tor for NEAR AI.")
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                            }
                        } else {
                            VStack(alignment: .leading, spacing: 4) {
                                StatusPill("Not checked", .off)
                                Text(freshnessNote)
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                            }
                        }
                        Spacer(minLength: 8)
                        InfoButton(
                            "Secure Hardware",
                            note: "NEAR AI runs each model inside Intel TDX and NVIDIA GPU enclaves (TEEs). Cloak checks their signed quotes, then encrypts each request end to end (\(Near.encryptionLabel))."
                        )
                        if near.route == nil {
                            Button("Start Tor") {
                                _ = supervisor.send(.start)
                            }
                            .controlSize(.small)
                        } else {
                            Button(near.checking != nil ? "Checking…" : "Check Now") {
                                Task { await near.check(fresh: true) }
                            }
                            .controlSize(.small)
                            .disabled(near.checking != nil)
                        }
                    }

                    if let stop = near.checkStop {
                        Text(stop.text)
                            .font(.caption)
                            .foregroundStyle(.orange)
                    }

                    if let latest = near.cryptoSessions.first {
                        Divider()
                        HStack(spacing: 0) {
                            TrustKVRow(
                                label: "Connection",
                                value: "\(latest.isHybridPostQuantum ? "Post-quantum" : "Standard") encryption · \(latest.routeLabel)")
                            InfoButton(
                                "Connection",
                                note: "\(latest.tlsProtocol) · \(latest.tlsKeyExchange)\(latest.tlsCipherSuite.map { " · \($0)" } ?? "")")
                        }
                    }

                    TrustKVRow(
                        label: "Signatures",
                        value: settings.nearRequireSignature
                            ? "Required: replies without a valid Ed25519 signature are blocked."
                            : "Optional: warns if missing in Chat; blocks if invalid.")
                }
            }
        }
    }

    private var freshnessNote: String {
        switch settings.proofFreshness {
        case .everyMessage:
            "Cloak checks the hardware before every NEAR AI send."
        case .tenMinutes:
            "Cloak checks the hardware on each send unless verified within the last 10 minutes."
        case .oneHour:
            "Cloak checks the hardware on each send unless verified within the last hour."
        }
    }

    // MARK: - 2. Reproducible Build & PQ Release Key

    private var buildVerificationCard: some View {
        TrustCard(title: "Release", symbol: "signature") {
            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 8) {
                    TrustKVRow(
                        label: "Version",
                        value: verification.map { "\($0.releaseVersion) (\($0.buildNumber))" } ?? supervisor.status.release)
                    InfoButton(
                        "Release",
                        note: "Fingerprint is the SHA-256 of the app executable on disk. Apple Signature checks static code validity, CDHash, and Team ID. Bundled Files hashes each embedded binary against manifest.json. Release Key pins Cloak's ML-DSA-65 post-quantum signing key."
                    )
                    Button(checkingIntegrity ? "Checking…" : "Verify Now") {
                        Task { await refreshVerificationAndAlerts() }
                    }
                    .controlSize(.small)
                    .disabled(checkingIntegrity)
                }

                if let v = verification {
                    if let sha = v.binarySHA256 {
                        TrustMonospaceCopyRow(label: "Fingerprint", value: sha, copyTitle: "Copy fingerprint")
                    } else {
                        TrustRow(label: "Fingerprint") {
                            StatusPill("Unavailable", .off)
                        }
                    }

                    TrustRow(label: "Apple Signature") {
                        StatusPill(
                            v.signaturePosture.pillTitle,
                            v.signaturePosture.isTrustedDeveloperID
                                ? .ready
                                : (v.signaturePosture.isSignedAndValid ? .attention : .blocked))
                        if let cdHash = v.cdHash {
                            Text(cdHash)
                                .font(.system(.caption, design: .monospaced))
                                .lineLimit(1)
                                .truncationMode(.middle)
                            Spacer(minLength: 4)
                            CopyButton("Copy signature hash", side: 22, text: cdHash)
                        } else {
                            Spacer(minLength: 0)
                        }
                    }

                    bundledPinsRow

                    TrustRow(label: "Release Key") {
                        if let fp = v.pqPublicKeyFingerprint {
                            StatusPill("Pinned", .ready)
                            Text(fp)
                                .font(.system(.caption, design: .monospaced))
                                .lineLimit(1)
                                .truncationMode(.middle)
                            Spacer(minLength: 4)
                            CopyButton("Copy key fingerprint", side: 22, text: fp)
                        } else {
                            StatusPill("Not enrolled", .off)
                            Text("Dev/pre-release build without an embedded ML-DSA-65 key.")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                            Spacer(minLength: 0)
                        }
                    }

                    TrustRow(label: "Compare") {
                        Button {
                            NSWorkspace.shared.open(ReleaseVerification.githubReleasesURL)
                        } label: {
                            Label("GitHub Releases", systemImage: "arrow.up.right.square")
                        }
                        .controlSize(.small)
                        Button {
                            NSWorkspace.shared.open(ReleaseVerification.websiteInstallURL)
                        } label: {
                            Label("Website", systemImage: "arrow.up.right.square")
                        }
                        .controlSize(.small)
                        Spacer(minLength: 0)
                    }

                    if !bundledPinFindings.isEmpty {
                        DisclosureGroup("Bundled Hashes", isExpanded: $showBundledPins) {
                            VStack(alignment: .leading, spacing: 6) {
                                ForEach(bundledPinFindings, id: \.name) { finding in
                                    let isOnDemand = finding.passed && !finding.detail.contains("matches its pin")
                                    HStack(spacing: 6) {
                                        Image(systemName: !finding.passed ? "xmark.octagon.fill" : (isOnDemand ? "circle.dashed" : "checkmark.circle.fill"))
                                            .foregroundStyle(!finding.passed ? Color.red : (isOnDemand ? Color.secondary : Color.green))
                                            .accessibilityHidden(true)
                                        Text(finding.name)
                                            .font(.caption.monospaced().weight(.semibold))
                                        Text(finding.detail)
                                            .font(.caption)
                                            .foregroundStyle(.secondary)
                                            .lineLimit(1)
                                            .truncationMode(.middle)
                                    }
                                }
                            }
                            .padding(.top, 6)
                        }
                        .font(.caption.weight(.medium))
                    }

                    DisclosureGroup("Terminal Commands", isExpanded: $showVerifyCommands) {
                        VStack(alignment: .leading, spacing: 8) {
                            ForEach(v.verificationCommands, id: \.label) { item in
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(item.label)
                                        .font(.caption2.weight(.semibold))
                                        .foregroundStyle(.secondary)
                                    HStack(spacing: 6) {
                                        Text(item.command)
                                            .font(.system(.subheadline, design: .monospaced))
                                            .lineLimit(1)
                                            .truncationMode(.middle)
                                        Spacer(minLength: 4)
                                        CopyButton("Copy command", side: 22, text: item.command)
                                    }
                                    .padding(.horizontal, 8)
                                    .padding(.vertical, 4)
                                    .background(Color.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 6))
                                }
                            }
                        }
                        .padding(.top, 6)
                    }
                    .font(.caption.weight(.medium))
                } else {
                    Text("Checking this app…")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
            }
        }
    }

    @ViewBuilder
    private var bundledPinsRow: some View {
        let pins = bundledPinFindings
        let failed = pins.filter { !$0.passed }
        let verified = pins.filter { $0.passed && $0.detail.contains("matches its pin") }
        let onDemand = pins.filter { $0.passed && !$0.detail.contains("matches its pin") }
        TrustRow(label: "Bundled Files") {
            if pins.isEmpty {
                StatusPill("Checking", .working)
            } else if failed.isEmpty {
                StatusPill("\(verified.count) Verified", .ready)
                let note = onDemand.isEmpty
                    ? "On-disk SHA-256 matches manifest.json."
                    : "On-disk SHA-256 matches manifest.json (\(onDemand.count) optional not installed)."
                Text(note)
                    .font(.caption)
                    .foregroundStyle(.secondary)
            } else {
                StatusPill("\(failed.count) Mismatch", .blocked)
                Text(failed.map(\.name).joined(separator: ", "))
                    .font(.caption)
                    .foregroundStyle(.red)
            }
            Spacer(minLength: 0)
        }
    }

    // MARK: - 3. Formal Verification & Live Safeguards

    private var formalVerificationCard: some View {
        TrustCard(title: "Formal Proofs", symbol: "function") {
            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 8) {
                    badgePill("\(FormalVerificationCatalog.stateMachines.count) TLA+ models (\(FormalVerificationCatalog.tlaConfigCount) checks)", tint: .teal)
                    let z3Label = FormalVerificationCatalog.z3UnsupportedCount == 0
                        ? "\(FormalVerificationCatalog.z3EvaluatedCount) Z3 checks"
                        : "\(FormalVerificationCatalog.z3EvaluatedCount) Z3 checks · \(FormalVerificationCatalog.z3UnsupportedCount) fs unsupported"
                    badgePill(z3Label, tint: .blue)
                    InfoButton(
                        "Formal Proofs",
                        note: "\(FormalVerificationCatalog.z3SummaryNote) \(FormalVerificationCatalog.scopeDisclaimer)"
                    )
                    Spacer(minLength: 0)
                }

                Text("Design specs checked in formal/ before release, not run inside this app at runtime. They do not prove the whole codebase bug-free or replace an independent audit.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)

                Divider()

                TrustKVRow(
                    label: "Active Safeguards",
                    value: "\(settings.firewallLevel.title) firewall · Secret Tripwire \(settings.doorBlockSecrets ? "on" : "off") · PII \(settings.doorNeuralPII ? "on" : "off")")

                TrustKVRow(
                    label: "Regents Account",
                    value: regentsAccountTrustValue)

                if let guestCheck = supervisor.status.check {
                    TrustKVRow(
                        label: "Linux VM Check",
                        value: "\(guestCheck.passed ? "Verified" : "Failed") · \(guestCheck.at.formatted(.relative(presentation: .named)))")
                }

                DisclosureGroup("Spec Details (Repo-Checked)", isExpanded: $showFormalSpecs) {
                    VStack(alignment: .leading, spacing: 8) {
                        ForEach(FormalVerificationCatalog.stateMachines + FormalVerificationCatalog.containmentPolicies) { spec in
                            VStack(alignment: .leading, spacing: 3) {
                                HStack(spacing: 6) {
                                    Text(spec.name)
                                        .font(.caption.monospaced().weight(.semibold))
                                    Text("· \(spec.engine)")
                                        .font(.caption2)
                                        .foregroundStyle(.secondary)
                                }
                                Text(spec.mappedCode)
                                    .font(.caption2)
                                    .foregroundStyle(.secondary)
                                Text(spec.invariants.joined(separator: " · "))
                                    .font(.system(.caption, design: .monospaced))
                                    .foregroundStyle(Color.accentColor)
                                    .fixedSize(horizontal: false, vertical: true)
                            }
                            .padding(8)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .background(Color.primary.opacity(0.035), in: RoundedRectangle(cornerRadius: 7))
                        }
                    }
                    .padding(.top, 6)
                }
                .font(.caption.weight(.medium))
            }
        }
    }

    // MARK: - 4. Proactive zkAPI 30-Day Expiry Protection

    private var expiryProtectionCard: some View {
        let expiry = activeExpiry
        let reminders = expiry.map { ExpiryGuard.reminders(for: $0, now: .now) } ?? []
        return TrustCard(title: "Expiry Alerts", symbol: "bell.badge") {
            VStack(alignment: .leading, spacing: 8) {
                HStack(alignment: .center, spacing: 8) {
                    VStack(alignment: .leading, spacing: 4) {
                        notifPermission.pill
                        Text(expirySummary(expiry: expiry, reminders: reminders))
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    Spacer(minLength: 8)
                    switch notifPermission {
                    case .authorized:
                        if let expiry, !reminders.isEmpty, pendingExpiryAlerts < reminders.count {
                            Button("Schedule Now") {
                                Task {
                                    pendingExpiryAlerts = await ExpiryNotificationPermission.schedule(for: expiry)
                                }
                            }
                            .controlSize(.small)
                        }
                        Button("Test Alert") {
                            Task {
                                let result = await ExpiryNotificationPermission.sendTestAlert()
                                await refreshNotifications()
                                testAlertPassed = result.ok
                                testAlertNotice = result.ok
                                    ? "Test alert sent to macOS Notification Center."
                                    : (result.error ?? "Couldn't send a test alert.")
                            }
                        }
                        .controlSize(.small)
                    case .notDetermined:
                        Button("Enable Alerts") {
                            Task {
                                notifPermission = await ExpiryNotificationPermission.requestAndSchedule(for: expiry)
                                await refreshNotifications()
                                if notifPermission != .authorized, let err = ExpiryNotificationPermission.lastError {
                                    testAlertPassed = false
                                    testAlertNotice = "Couldn't enable alerts: \(err)"
                                } else if notifPermission == .authorized {
                                    testAlertPassed = true
                                    testAlertNotice = "Expiry alerts enabled."
                                }
                            }
                        }
                        .buttonStyle(.borderedProminent)
                        .controlSize(.small)
                    case .denied:
                        Button("System Settings…") {
                            ExpiryNotificationPermission.openSystemNotificationSettings()
                        }
                        .controlSize(.small)
                    case .unavailable:
                        Button("Retry") {
                            Task {
                                notifPermission = await ExpiryNotificationPermission.requestAndSchedule(for: expiry)
                                await refreshNotifications()
                                if notifPermission != .authorized {
                                    testAlertPassed = false
                                    testAlertNotice = ExpiryNotificationPermission.lastError ?? "Notifications aren't available for this app build."
                                } else {
                                    testAlertPassed = true
                                    testAlertNotice = "Expiry alerts enabled."
                                }
                            }
                        }
                        .controlSize(.small)
                    }
                }
                if let notice = testAlertNotice ?? (notifPermission == .unavailable ? ExpiryNotificationPermission.lastError : nil) {
                    Label(
                        notice,
                        systemImage: testAlertPassed == true ? "checkmark.circle.fill" : "exclamationmark.triangle.fill")
                        .font(.caption)
                        .foregroundStyle(testAlertPassed == true ? .green : .orange)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
        }
    }

    private func expirySummary(expiry: Date?, reminders: [ExpiryReminder]) -> String {
        guard let expiry else {
            return "No Anon Inference deposit. Cloak alerts you 10, 5 and 2 days and 24 hours before a deposit's 30-day limit."
        }
        let formatted = expiry.formatted(date: .abbreviated, time: .shortened)
        let withdrawNote = "Auto-withdraw \(settings.autoWithdrawBeforeExpiry ? "on, 3 days before" : "off")."
        switch notifPermission {
        case .authorized:
            if reminders.isEmpty {
                return "Deposit expires \(formatted). Within the final 24 hours. \(withdrawNote)"
            }
            return "Deposit expires \(formatted). \(pendingExpiryAlerts) of \(reminders.count) alert\(reminders.count == 1 ? "" : "s") scheduled in macOS. \(withdrawNote)"
        case .notDetermined:
            return "Deposit expires \(formatted). Alerts are off — enable them to schedule \(reminders.count) reminder\(reminders.count == 1 ? "" : "s"). \(withdrawNote)"
        case .denied:
            return "Deposit expires \(formatted). Blocked in System Settings — no reminders scheduled. \(withdrawNote)"
        case .unavailable:
            return "Deposit expires \(formatted). Notifications unavailable on this build — no reminders scheduled. \(withdrawNote)"
        }
    }

    // MARK: - 5. Tamper-Evident Redacted Cloud Audit Receipts

    private var auditReceiptsCard: some View {
        TrustCard(title: "Receipts", symbol: "doc.badge.gearshape") {
            let receipts = allReceipts
            VStack(alignment: .leading, spacing: 8) {
                HStack(alignment: .center, spacing: 8) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text("\(receipts.count) cloud \(receipts.count == 1 ? "receipt" : "receipts") this session")
                            .font(.callout.weight(.medium))
                        HStack(alignment: .firstTextBaseline, spacing: 2) {
                            Text("Shows what left this Mac, where it went and its proof. Never your prompts, secrets or private details.")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                                .fixedSize(horizontal: false, vertical: true)
                            InfoButton(
                                "Receipts",
                                note: "A 0600 JSON file with its SHA-256 fingerprint: destinations, TEE and Ed25519 signature proofs, Firewall replacement counts and hashed outbound digests. Receipts stay in memory for this session only."
                            )
                        }
                    }
                    Spacer(minLength: 8)
                    Button("Verify File…") {
                        Task { await verifyExportedFile() }
                    }
                    .controlSize(.small)
                    Button("Export…") {
                        Task { await exportBundle(receipts: receipts) }
                    }
                    .buttonStyle(.borderedProminent)
                    .controlSize(.small)
                }

                if !receipts.isEmpty {
                    Divider()
                    VStack(alignment: .leading, spacing: 6) {
                        ForEach(receipts.prefix(5)) { receipt in
                            HStack(spacing: 8) {
                                VStack(alignment: .leading, spacing: 2) {
                                    Text("\(receipt.providerName) · \(receipt.modelName)")
                                        .font(.caption.weight(.medium))
                                    Text(receiptSubtitle(receipt))
                                        .font(.caption2)
                                        .foregroundStyle(.secondary)
                                        .lineLimit(1)
                                        .truncationMode(.middle)
                                }
                                Spacer(minLength: 6)
                                if let sig = receipt.nearSignature {
                                    StatusPill(sig.badgeLabel, sig.isVerified ? .ready : .attention)
                                }
                                Button("Inspect") {
                                    inspectedReceipt = receipt
                                }
                                .controlSize(.mini)
                            }
                            .padding(.horizontal, 8)
                            .padding(.vertical, 5)
                            .background(Color.primary.opacity(0.035), in: RoundedRectangle(cornerRadius: 7))
                        }
                        if receipts.count > 5 {
                            Text("+ \(receipts.count - 5) earlier receipt\(receipts.count - 5 == 1 ? "" : "s") included in export")
                                .font(.caption2)
                                .foregroundStyle(.secondary)
                        }
                    }
                }

                if let exportNotice {
                    Label(exportNotice, systemImage: "checkmark.circle.fill")
                        .font(.caption)
                        .foregroundStyle(.green)
                        .fixedSize(horizontal: false, vertical: true)
                }
                if let exportError {
                    Label(exportError, systemImage: "exclamationmark.triangle.fill")
                        .font(.caption)
                        .foregroundStyle(.orange)
                        .fixedSize(horizontal: false, vertical: true)
                }
                if let verifyFileNotice {
                    Label(
                        verifyFileNotice,
                        systemImage: verifyFilePassed == true ? "checkmark.seal.fill" : "exclamationmark.octagon.fill")
                        .font(.caption)
                        .foregroundStyle(verifyFilePassed == true ? .green : .red)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
        }
    }

    private func receiptSubtitle(_ receipt: SentCloudReceipt) -> String {
        var parts = [
            receipt.destination,
            receipt.transport,
            receipt.sentAt.formatted(date: .omitted, time: .shortened),
        ]
        if receipt.replacementCount > 0 {
            parts.append("\(receipt.replacementCount) shielded")
        }
        return parts.joined(separator: " · ")
    }

    private func exportBundle(receipts: [SentCloudReceipt]) async {
        exportNotice = nil
        exportError = nil
        let panel = NSSavePanel()
        panel.title = "Export Receipts"
        panel.allowedContentTypes = [.json]
        let stamp = ISO8601DateFormatter().string(from: .now).replacingOccurrences(of: ":", with: "-")
        panel.nameFieldStringValue = "cloak-trust-receipts-\(stamp).json"
        guard await panel.presentAsync() == .OK, let destination = panel.url else { return }

        let posture = CloudReceiptBundle.BuildPosture(
            release: supervisor.status.release,
            securityProfile: settings.securityProfile.title,
            binarySHA256: verification?.binarySHA256,
            appleCDHash: verification?.cdHash,
            appleTeamID: verification?.teamID,
            pqKeyFingerprint: verification?.pqPublicKeyFingerprint)
        let tee: CloudReceiptBundle.AttestationSummary? = near.proof.map { proof in
            CloudReceiptBundle.AttestationSummary(
                modelID: near.selectedModelID,
                checkedAt: proof.passedAt,
                tlsProtocol: proof.tlsProtocol,
                tlsKeyExchange: proof.tlsKeyExchange,
                isHybridPostQuantumTLS: proof.isHybridPostQuantumTLS)
        }
        let bundle = CloudReceiptBundleExporter.makeBundle(
            receipts: receipts,
            build: posture,
            teeAttestation: tee)
        do {
            try CloudReceiptBundleExporter.saveOwnerOnly(bundle, to: destination)
            exportNotice = "Saved to \(destination.lastPathComponent) (0600, owner-only). Digest \(bundle.bundleSHA256.prefix(12))…"
        } catch {
            exportError = "Couldn't export receipts: \(error.localizedDescription)"
        }
    }

    private func verifyExportedFile() async {
        verifyFileNotice = nil
        verifyFilePassed = nil
        let panel = NSOpenPanel()
        panel.title = "Verify Receipt Bundle"
        panel.allowedContentTypes = [.json]
        panel.allowsMultipleSelection = false
        panel.canChooseDirectories = false
        guard await panel.presentAsync() == .OK, let fileURL = panel.url else { return }

        do {
            let result = try CloudReceiptBundleExporter.verifyFile(at: fileURL)
            if result.isValid {
                verifyFilePassed = true
                let usageBit = result.bundle.usageSummaryLine.map { ", usage: \($0)" } ?? ""
                verifyFileNotice =
                    "Verified \(fileURL.lastPathComponent): SHA-256 intact (\(result.bundle.entries.count) receipt\(result.bundle.entries.count == 1 ? "" : "s")\(usageBit), build \(result.bundle.build.release), digest \(result.bundle.bundleSHA256.prefix(12))…)."
            } else if result.unsupportedSchemaVersion {
                verifyFilePassed = false
                verifyFileNotice = "Unsupported schema version \(result.bundle.schemaVersion) in \(fileURL.lastPathComponent)."
            } else {
                verifyFilePassed = false
                verifyFileNotice =
                    "Integrity check failed for \(fileURL.lastPathComponent): file contents do not match bundleSHA256 (\(result.bundle.bundleSHA256.prefix(12))…)."
            }
        } catch {
            verifyFilePassed = false
            verifyFileNotice = "Couldn't verify \(fileURL.lastPathComponent): \(error.localizedDescription)"
        }
    }

    private func badgePill(_ title: String, tint: Color) -> some View {
        Text(title)
            .font(.caption2.weight(.semibold))
            .foregroundStyle(tint)
            .padding(.horizontal, 7)
            .padding(.vertical, 2)
            .background(tint.opacity(0.13), in: Capsule())
    }
}

extension NSSavePanel {
    @MainActor
    func presentAsync() async -> NSApplication.ModalResponse {
        if let window = NSApp.keyWindow ?? NSApp.mainWindow {
            return await beginSheetModal(for: window)
        }
        return await begin()
    }
}

private struct TrustCard<Content: View>: View {
    let title: String
    let symbol: String
    @ViewBuilder let content: Content

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Label(title, systemImage: symbol)
                .font(.caption.weight(.semibold))
                .foregroundStyle(.secondary)
            content
        }
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Color.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(Color.primary.opacity(0.08), lineWidth: 1))
    }
}

private struct TrustRow<Content: View>: View {
    let label: String
    @ViewBuilder let content: Content

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Text(label)
                .font(.caption)
                .foregroundStyle(.secondary)
                .frame(width: 112, alignment: .leading)
            content
        }
    }
}

private struct TrustMonospaceCopyRow: View {
    let label: String
    let value: String
    let copyTitle: String

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Text(label)
                .font(.caption)
                .foregroundStyle(.secondary)
                .frame(width: 112, alignment: .leading)
            Text(value)
                .font(.system(.caption, design: .monospaced))
                .lineLimit(1)
                .truncationMode(.middle)
            Spacer(minLength: 4)
            CopyButton(copyTitle, side: 22, text: value)
        }
    }
}

private struct TrustKVRow: View {
    let label: String
    let value: String

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Text(label)
                .font(.caption)
                .foregroundStyle(.secondary)
                .frame(width: 112, alignment: .leading)
            Text(value)
                .font(.caption)
                .foregroundStyle(.primary)
                .fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 0)
        }
    }
}
