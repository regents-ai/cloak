import AppKit
import CloakChat
import CloakControl
import CloakDoor
import CloakSupervisor
import SwiftUI
import UniformTypeIdentifiers

/// Verifiable Privacy & Trust/Proofs drawer backed by native grouped `Form`.
struct TrustProofsSheet: View {
    let supervisor: Supervisor; let near: NearMode; let door: Door; let payer: Payer; let settings: AppSettings
    let chatReceipts: () -> [SentCloudReceipt]; let onClose: () -> Void

    @State private var verification: ReleaseVerification?
    @State private var bundledFindings: [Finding] = []
    @State private var checkingIntegrity = false
    @State private var lastVerifiedAt: Date?
    @State private var notifPermission: ExpiryNotificationPermission = .notDetermined
    @State private var pendingExpiryAlerts = 0
    @State private var alertBusy = false
    @State private var inspectedReceipt: SentCloudReceipt?
    @State private var exportNotice: String?; @State private var exportError: String?
    @State private var verifyFileNotice: String?; @State private var verifyFilePassed: Bool?
    @State private var testAlertNotice: String?; @State private var testAlertPassed: Bool?
    @State private var showFormalSpecs = false; @State private var showVerifyCommands = false; @State private var showBundledPins = false
    @State private var regentsAccountStatus: RegentsAccountStatus?

    private var allReceipts: [SentCloudReceipt] {
        var seen = Set<UUID>()
        return (chatReceipts() + door.requests.compactMap(\.sentReceipt))
            .sorted { $0.sentAt > $1.sentAt }
            .filter { seen.insert($0.turnID).inserted }
    }
    private var bundledPinFindings: [Finding] { bundledFindings.filter { $0.name != "Mac" && $0.name != "model" } }
    private var activeExpiry: Date? { payer.expiry ?? settings.depositExpires }

    private var regentsAccountTrustValue: String {
        guard let status = regentsAccountStatus, status.connected else { return "Not linked · Cloak needs no Regents account" }
        let label = status.account?.primaryLabel ?? "Regents account"
        return status.suspendedByProfile ? "Linked (\(label)) · Paused outside All modes" : "Linked (\(label), All modes only) · Disconnect in Settings → General"
    }

    var body: some View {
        ActionSheetChrome(
            title: "Trust & Proofs", subtitle: "Proof of what Cloak runs and what it sends.",
            symbol: "checkmark.shield.fill", symbolTint: .green, width: 620, height: 660
        ) {
            StatusPill(settings.securityProfile.title, settings.securityProfile == .localOnly ? .ready : .working)
        } content: {
            Form {
                teeSection
                releaseSection
                formalSection
                expirySection
                receiptsSection
            }
            .formStyle(.grouped)
        } footer: {
            Text("On this Mac").font(.caption).foregroundStyle(.secondary)
            Spacer(minLength: 0)
            Button("Done", action: onClose).buttonStyle(.cloakProminent).keyboardShortcut(.defaultAction)
        }
        .textSelection(.enabled)
        .task {
            await refreshVerificationAndAlerts()
            for await _ in NotificationCenter.default.notifications(named: NSApplication.didBecomeActiveNotification) {
                await refreshNotifications(); reloadRegentsAccountStatus()
            }
        }
        .onChange(of: settings.securityProfile) { _, _ in reloadRegentsAccountStatus() }
        .sheet(item: $inspectedReceipt) { receipt in SentCloudReceiptSheet(receipt: receipt) { inspectedReceipt = nil } }
    }

    private func refreshVerificationAndAlerts() async {
        checkingIntegrity = true; defer { checkingIntegrity = false }
        async let bundleCheck = ReleaseVerification.inspectCurrentBundle()
        async let doctorResponse = supervisor.handle(Request(.doctor))
        verification = await bundleCheck; bundledFindings = (await doctorResponse).findings ?? []
        lastVerifiedAt = .now
        reloadRegentsAccountStatus(); await refreshNotifications()
    }

    private func reloadRegentsAccountStatus() { regentsAccountStatus = try? RegentsAccountClient().status(in: settings.securityProfile) }
    private func refreshNotifications() async {
        notifPermission = await ExpiryNotificationPermission.check()
        pendingExpiryAlerts = await ExpiryNotificationPermission.pendingReminderCount(for: activeExpiry)
    }

    // MARK: - 1. Secure Hardware

    private var teeSection: some View {
        Section("Secure Hardware") {
            if !settings.securityProfile.allowsNear {
                Label("\(settings.securityProfile.title) turns off NEAR AI, so Cloak makes no hardware checks.", systemImage: "lock.laptopcomputer")
                    .font(.callout).foregroundStyle(.secondary)
            } else {
                HStack(spacing: 8) {
                    if let proof = near.proof {
                        VStack(alignment: .leading, spacing: 3) {
                            StatusPill("Verified", .ready)
                            Text("\(near.selectedModel.name) · \(proof.modelServers) server\(proof.modelServers == 1 ? "" : "s"), \(proof.gpus) GPU\(proof.gpus == 1 ? "" : "s") · checked \(proof.passedAt.formatted(.relative(presentation: .named)))")
                                .font(.caption).foregroundStyle(.secondary)
                        }
                    } else if near.checking != nil { StatusPill("Checking", .working) }
                    else if near.route == nil {
                        let starting = supervisor.phase.state == .preparing
                        VStack(alignment: .leading, spacing: 3) {
                            StatusPill(starting ? "Starting Tor" : "Tor Stopped", starting ? .working : .off)
                            Text(starting ? "Bootstrapping isolated Tor circuits before hardware checks run…" : "Start Tor to run hardware checks through Tor, or turn off Tor for NEAR AI.").font(.caption).foregroundStyle(.secondary)
                        }
                    } else {
                        VStack(alignment: .leading, spacing: 3) {
                            StatusPill("Not checked", .off)
                            Text(freshnessNote).font(.caption).foregroundStyle(.secondary)
                        }
                    }
                    Spacer(minLength: 8)
                    InfoButton("Secure Hardware", note: "NEAR AI runs each model inside Intel TDX and NVIDIA GPU enclaves (TEEs). Cloak checks their signed quotes, then encrypts each request end to end (\(Near.encryptionLabel)).")
                    if near.route == nil {
                        if supervisor.phase.state == .preparing {
                            HStack(spacing: 5) { ProgressView().controlSize(.mini); Text("Starting…").font(.caption).foregroundStyle(.secondary) }
                        } else {
                            Button("Start Tor") { _ = supervisor.send(.start) }.controlSize(.small).disabled(AppSettings.standard.securityProfile == .localOnly)
                        }
                    } else {
                        Button(near.checking != nil ? "Checking…" : "Check Now") { Task { await near.check(fresh: true) } }
                            .controlSize(.small).disabled(near.checking != nil)
                            .tip("Runs a fresh Intel TDX + NVIDIA GPU hardware attestation check now.")
                    }
                }
                if let stop = near.checkStop { Text(stop.text).font(.caption).foregroundStyle(.orange) }
                if let latest = near.cryptoSessions.first {
                    LabeledContent("Connection") {
                        HStack(spacing: 4) {
                            Text("\(latest.isHybridPostQuantum ? "Post-quantum" : "Standard") encryption · \(latest.routeLabel)").font(.caption)
                            InfoButton("Connection", note: "\(latest.tlsProtocol) · \(latest.tlsKeyExchange)\(latest.tlsCipherSuite.map { " · \($0)" } ?? "")")
                        }
                    }
                }
                LabeledContent("Signatures") {
                    Text(settings.nearRequireSignature ? "Required: blocks unsigned replies." : "Optional: warns if missing; blocks if invalid.").font(.caption).foregroundStyle(.secondary)
                }
            }
        }
    }

    private var freshnessNote: String {
        switch settings.proofFreshness {
        case .everyMessage: "Checks hardware before every NEAR AI send."
        case .tenMinutes: "Checks hardware unless verified within the last 10 minutes."
        case .oneHour: "Checks hardware unless verified within the last hour."
        }
    }

    // MARK: - 2. Release Verification

    private var releaseSection: some View {
        Section {
            LabeledContent("Version") {
                HStack(spacing: 8) {
                    Text(verification.map { "\($0.releaseVersion) (\($0.buildNumber))" } ?? supervisor.status.release).font(.caption)
                    if let lastVerifiedAt, !checkingIntegrity {
                        Text("· verified \(lastVerifiedAt.formatted(date: .omitted, time: .standard))").font(.caption2.monospacedDigit()).foregroundStyle(.secondary)
                    }
                    InfoButton("Release", note: "Fingerprint is the SHA-256 of the app executable on disk. Apple Signature checks static code validity, CDHash, and Team ID. Bundled Files hashes each embedded binary against manifest.json. Release Key pins Cloak's ML-DSA-65 post-quantum signing key.")
                    Button { Task { await refreshVerificationAndAlerts() } } label: {
                        HStack(spacing: 4) {
                            if checkingIntegrity { ProgressView().controlSize(.mini) }
                            Text(checkingIntegrity ? "Checking…" : "Verify Now")
                        }
                    }
                    .controlSize(.small).disabled(checkingIntegrity)
                    .arrivalPulse(.trustProofsVerify, cornerRadius: 7)
                    .tip("Re-hashes this app binary, Apple signature, and bundled runtime manifests on disk.")
                }
            }
            if let v = verification {
                if let sha = v.binarySHA256 {
                    CopyableAddressRow("Fingerprint", value: sha, copyTitle: "Copy fingerprint")
                } else { ProofBadgeRow("Fingerprint", badge: ("Unavailable", .off)) }

                ProofBadgeRow(
                    "Apple Signature",
                    badge: (v.signaturePosture.pillTitle, v.signaturePosture.isTrustedDeveloperID ? .ready : (v.signaturePosture.isSignedAndValid ? .attention : .blocked)),
                    detail: v.cdHash, monospacedDetail: true, copyValue: v.cdHash, copyTitle: "Copy signature hash")

                bundledPinsRow

                if let fp = v.pqPublicKeyFingerprint {
                    ProofBadgeRow("Release Key", badge: ("Pinned", .ready), detail: fp, monospacedDetail: true, copyValue: fp, copyTitle: "Copy key fingerprint")
                } else {
                    ProofBadgeRow("Release Key", badge: ("Not enrolled", .off), detail: "Dev/pre-release build without an embedded ML-DSA-65 key.")
                }

                LabeledContent("Compare") {
                    HStack(spacing: 8) {
                        Button { NSWorkspace.shared.open(ReleaseVerification.githubReleasesURL) } label: { Label("GitHub Releases", systemImage: "arrow.up.right.square") }.controlSize(.small)
                        Button { NSWorkspace.shared.open(ReleaseVerification.websiteInstallURL) } label: { Label("Website", systemImage: "arrow.up.right.square") }.controlSize(.small)
                    }
                }

                if !bundledPinFindings.isEmpty {
                    DisclosureGroup("Bundled Hashes", isExpanded: $showBundledPins) {
                        ForEach(bundledPinFindings, id: \.name) { finding in
                            let isOnDemand = finding.passed && !finding.detail.contains("matches its pin")
                            HStack(spacing: 6) {
                                Image(systemName: !finding.passed ? "xmark.octagon.fill" : (isOnDemand ? "circle.dashed" : "checkmark.circle.fill"))
                                    .foregroundStyle(!finding.passed ? Color.red : (isOnDemand ? Color.secondary : Color.green)).accessibilityHidden(true)
                                Text(finding.name).font(.caption.monospaced().weight(.semibold))
                                Text(finding.detail).font(.caption).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle)
                            }
                        }
                    }.font(.caption.weight(.medium))
                }

                DisclosureGroup("Terminal Commands", isExpanded: $showVerifyCommands) {
                    ForEach(v.verificationCommands, id: \.label) { item in
                        CopyableAddressRow(item.label, value: item.command, copyTitle: "Copy command")
                    }
                }.font(.caption.weight(.medium))
            } else {
                Text("Checking this app…").font(.caption).foregroundStyle(.secondary)
            }
        } header: { Text("Release") }
    }

    private var bundledPinsRow: some View {
        let pins = bundledPinFindings, failed = pins.filter { !$0.passed }
        let verified = pins.filter { $0.passed && $0.detail.contains("matches its pin") }
        let onDemand = pins.filter { $0.passed && !$0.detail.contains("matches its pin") }
        return Group {
            if pins.isEmpty { ProofBadgeRow("Bundled Files", badge: ("Checking", .working)) }
            else if failed.isEmpty {
                let note = onDemand.isEmpty ? "Matches manifest.json." : "Matches manifest.json (\(onDemand.count) optional not installed)."
                ProofBadgeRow("Bundled Files", badge: ("\(verified.count) Verified", .ready), detail: note)
            } else {
                ProofBadgeRow("Bundled Files", badge: ("\(failed.count) \(failed.count == 1 ? "Mismatch" : "Mismatches")", .blocked), detail: failed.map(\.name).joined(separator: ", "))
            }
        }
    }

    // MARK: - 3. Formal Proofs & Live Safeguards

    private var formalSection: some View {
        Section {
            HStack(spacing: 8) {
                Text("\(FormalVerificationCatalog.stateMachines.count) TLA+ models (\(FormalVerificationCatalog.tlaConfigCount) checks) · \(FormalVerificationCatalog.z3EvaluatedCount) Z3 checks"
                     + (FormalVerificationCatalog.z3UnsupportedCount == 0 ? "" : " · \(FormalVerificationCatalog.z3UnsupportedCount) fs unsupported"))
                    .font(.caption.weight(.medium))
                InfoButton("Formal Proofs", note: "\(FormalVerificationCatalog.z3SummaryNote) \(FormalVerificationCatalog.scopeDisclaimer)")
            }
            Text("Design specs checked in formal/ before release, not run inside this app at runtime. They do not replace an independent audit.")
                .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            KeyValueRow("Active Safeguards", value: "\(settings.firewallLevel.title) firewall · Private Data Mask \(settings.doorBlockSecrets || settings.doorMaskEntities ? "on" : "off") · Smart Masking \(settings.doorNeuralPII ? "on" : "off")", labelWidth: 112)
            KeyValueRow("Regents Account", value: regentsAccountTrustValue, labelWidth: 112)
            if let guestCheck = supervisor.status.check {
                KeyValueRow("Linux VM Check", value: "\(guestCheck.passed ? "Verified" : "Failed") · \(guestCheck.at.formatted(.relative(presentation: .named)))", labelWidth: 112)
            }
            DisclosureGroup("Spec Details (Repo-Checked)", isExpanded: $showFormalSpecs) {
                ForEach(FormalVerificationCatalog.stateMachines + FormalVerificationCatalog.containmentPolicies) { spec in
                    VStack(alignment: .leading, spacing: 2) {
                        Text("\(spec.name) · \(spec.engine)").font(.caption.monospaced().weight(.semibold))
                        Text(spec.mappedCode).font(.caption2).foregroundStyle(.secondary)
                        Text(spec.invariants.joined(separator: " · ")).font(.caption.monospaced()).foregroundStyle(Color.accentColor)
                    }.padding(.vertical, 2)
                }
            }.font(.caption.weight(.medium))
        } header: { Text("Formal Proofs") }
    }

    // MARK: - 4. Expiry Alerts

    private var expirySection: some View {
        let expiry = activeExpiry, reminders = expiry.map { ExpiryGuard.reminders(for: $0, now: .now) } ?? []
        return Section("Expiry Alerts") {
            HStack(spacing: 8) {
                VStack(alignment: .leading, spacing: 3) {
                    notifPermission.pill
                    Text(expirySummary(expiry: expiry, reminders: reminders)).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                }
                Spacer(minLength: 8)
                switch notifPermission {
                case .authorized:
                    if let expiry, !reminders.isEmpty, pendingExpiryAlerts < reminders.count {
                        Button(alertBusy ? "Scheduling…" : "Schedule Now") {
                            alertBusy = true
                            Task {
                                pendingExpiryAlerts = await ExpiryNotificationPermission.schedule(for: expiry)
                                testAlertPassed = true
                                testAlertNotice = "Scheduled \(pendingExpiryAlerts) expiry reminder\(pendingExpiryAlerts == 1 ? "" : "s") (\(Date.now.formatted(date: .omitted, time: .standard)))."
                                alertBusy = false
                            }
                        }.controlSize(.small).disabled(alertBusy)
                    }
                    Button(alertBusy ? "Sending…" : "Test Alert") {
                        alertBusy = true
                        Task {
                            let res = await ExpiryNotificationPermission.sendTestAlert()
                            await refreshNotifications(); testAlertPassed = res.ok
                            let ts = Date.now.formatted(date: .omitted, time: .standard)
                            testAlertNotice = res.ok ? "Test alert sent at \(ts) (if macOS Focus / Do Not Disturb is active, check Notification Center)." : (res.error ?? "Couldn't send a test alert.")
                            alertBusy = false
                        }
                    }.controlSize(.small).disabled(alertBusy).tip("Sends a local macOS Notification Center test alert.")
                case .notDetermined:
                    Button(alertBusy ? "Requesting…" : "Enable Alerts") { Task { await requestAlerts(expiry: expiry) } }.buttonStyle(.cloakProminent).controlSize(.small).disabled(alertBusy)
                case .denied:
                    Button("System Settings…") { ExpiryNotificationPermission.openSystemNotificationSettings() }.controlSize(.small)
                case .unavailable:
                    Button(alertBusy ? "Checking…" : "Retry") { Task { await requestAlerts(expiry: expiry) } }.controlSize(.small).disabled(alertBusy)
                }
            }
            if let notice = testAlertNotice ?? (notifPermission == .unavailable ? ExpiryNotificationPermission.lastError : nil) {
                Label(notice, systemImage: testAlertPassed == true ? "checkmark.circle.fill" : "exclamationmark.triangle.fill")
                    .font(.caption).foregroundStyle(testAlertPassed == true ? .green : .orange)
            }
        }
    }

    private func requestAlerts(expiry: Date?) async {
        alertBusy = true; defer { alertBusy = false }
        notifPermission = await ExpiryNotificationPermission.requestAndSchedule(for: expiry)
        await refreshNotifications()
        let ts = Date.now.formatted(date: .omitted, time: .standard)
        if notifPermission == .authorized { testAlertPassed = true; testAlertNotice = "Expiry alerts enabled (\(ts))." }
        else { testAlertPassed = false; testAlertNotice = "\(ExpiryNotificationPermission.lastError ?? "Notifications aren't available for this app build.") (\(ts))" }
    }

    private func expirySummary(expiry: Date?, reminders: [ExpiryReminder]) -> String {
        guard let expiry else { return "No Anon Inference deposit. Cloak alerts you 10, 5 and 2 days and 24 hours before a deposit's 30-day limit." }
        let formatted = expiry.formatted(date: .abbreviated, time: .shortened)
        let withdrawNote = "Auto-withdraw \(settings.autoWithdrawBeforeExpiry ? "on, 3 days before" : "off")."
        return switch notifPermission {
        case .authorized: reminders.isEmpty ? "Deposit expires \(formatted). Within final 24 hours. \(withdrawNote)" : "Deposit expires \(formatted). \(pendingExpiryAlerts) of \(reminders.count) alert\(reminders.count == 1 ? "" : "s") scheduled. \(withdrawNote)"
        case .notDetermined: "Deposit expires \(formatted). Alerts are off — enable to schedule \(reminders.count) reminder\(reminders.count == 1 ? "" : "s"). \(withdrawNote)"
        case .denied: "Deposit expires \(formatted). Blocked in System Settings. \(withdrawNote)"
        case .unavailable: "Deposit expires \(formatted). Notifications unavailable on this build. \(withdrawNote)"
        }
    }

    // MARK: - 5. Audit Receipts

    private var receiptsSection: some View {
        let receipts = allReceipts
        return Section("Receipts") {
            HStack(spacing: 8) {
                VStack(alignment: .leading, spacing: 2) {
                    Text("\(receipts.count) cloud \(receipts.count == 1 ? "receipt" : "receipts") this session").font(.callout.weight(.medium))
                    HStack(alignment: .firstTextBaseline, spacing: 2) {
                        Text("Shows what left this Mac, where it went and its proof. Never your prompts or secrets.").font(.caption).foregroundStyle(.secondary)
                        InfoButton("Receipts", note: "A 0600 JSON file with its SHA-256 fingerprint: destinations, TEE and Ed25519 signature proofs, Firewall replacement counts and hashed outbound digests. Receipts stay in memory for this session only.")
                    }
                }
                Spacer(minLength: 8)
                Button("Verify File…") { Task { await verifyExportedFile() } }.controlSize(.small)
                Button("Export…") { Task { await exportBundle(receipts: receipts) } }.buttonStyle(.cloakProminent).controlSize(.small)
            }
            ForEach(receipts.prefix(5)) { receipt in
                HStack(spacing: 8) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text("\(receipt.providerName) · \(receipt.modelName)").font(.caption.weight(.medium))
                        Text(receiptSubtitle(receipt)).font(.caption2).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle)
                    }
                    Spacer(minLength: 6)
                    if let sig = receipt.nearSignature { StatusPill(sig.badgeLabel, sig.isVerified ? .ready : .attention) }
                    Button("Inspect") { inspectedReceipt = receipt }.controlSize(.mini)
                }
            }
            if receipts.count > 5 {
                Text("+ \(receipts.count - 5) earlier receipt\(receipts.count - 5 == 1 ? "" : "s") included in export").font(.caption2).foregroundStyle(.secondary)
            }
            if let exportNotice { Label(exportNotice, systemImage: "checkmark.circle.fill").font(.caption).foregroundStyle(.green) }
            if let exportError { Label(exportError, systemImage: "exclamationmark.triangle.fill").font(.caption).foregroundStyle(.orange) }
            if let verifyFileNotice {
                Label(verifyFileNotice, systemImage: verifyFilePassed == true ? "checkmark.seal.fill" : "exclamationmark.octagon.fill")
                    .font(.caption).foregroundStyle(verifyFilePassed == true ? .green : .red)
            }
        }
    }

    private func receiptSubtitle(_ receipt: SentCloudReceipt) -> String {
        var parts = [receipt.destination, receipt.transport, receipt.sentAt.formatted(date: .omitted, time: .shortened)]
        if receipt.replacementCount > 0 { parts.append("\(receipt.replacementCount) shielded") }
        return parts.joined(separator: " · ")
    }

    private func exportBundle(receipts: [SentCloudReceipt]) async {
        exportNotice = nil; exportError = nil
        let panel = NSSavePanel(); panel.title = "Export Receipts"; panel.allowedContentTypes = [.json]
        panel.nameFieldStringValue = "cloak-trust-receipts-\(ISO8601DateFormatter().string(from: .now).replacingOccurrences(of: ":", with: "-")).json"
        guard await panel.presentAsync() == .OK, let destination = panel.url else { return }
        let posture = CloudReceiptBundle.BuildPosture(
            release: supervisor.status.release, securityProfile: settings.securityProfile.title,
            binarySHA256: verification?.binarySHA256, appleCDHash: verification?.cdHash,
            appleTeamID: verification?.teamID, pqKeyFingerprint: verification?.pqPublicKeyFingerprint)
        let tee = near.proof.map {
            CloudReceiptBundle.AttestationSummary(modelID: near.selectedModelID, checkedAt: $0.passedAt, tlsProtocol: $0.tlsProtocol, tlsKeyExchange: $0.tlsKeyExchange, isHybridPostQuantumTLS: $0.isHybridPostQuantumTLS)
        }
        let bundle = CloudReceiptBundleExporter.makeBundle(receipts: receipts, build: posture, teeAttestation: tee)
        do {
            try CloudReceiptBundleExporter.saveOwnerOnly(bundle, to: destination)
            exportNotice = "Saved to \(destination.lastPathComponent) (0600, owner-only). Digest \(bundle.bundleSHA256.prefix(12))…"
        } catch { exportError = "Couldn't export receipts: \(error.localizedDescription)" }
    }

    private func verifyExportedFile() async {
        verifyFileNotice = nil; verifyFilePassed = nil
        let panel = NSOpenPanel(); panel.title = "Verify Receipt Bundle"; panel.allowedContentTypes = [.json]; panel.allowsMultipleSelection = false; panel.canChooseDirectories = false
        guard await panel.presentAsync() == .OK, let fileURL = panel.url else { return }
        do {
            let result = try CloudReceiptBundleExporter.verifyFile(at: fileURL)
            if result.isValid {
                verifyFilePassed = true
                let usageBit = result.bundle.usageSummaryLine.map { ", usage: \($0)" } ?? ""
                verifyFileNotice = "Hash intact for \(fileURL.lastPathComponent): unkeyed SHA-256 only (not cryptographically signed; \(result.bundle.entries.count) receipt\(result.bundle.entries.count == 1 ? "" : "s")\(usageBit), build \(result.bundle.build.release), digest \(result.bundle.bundleSHA256.prefix(12))…)."
            } else if result.unsupportedSchemaVersion {
                verifyFilePassed = false; verifyFileNotice = "Unsupported schema version \(result.bundle.schemaVersion) in \(fileURL.lastPathComponent)."
            } else {
                verifyFilePassed = false; verifyFileNotice = "Integrity check failed for \(fileURL.lastPathComponent): contents do not match bundleSHA256 (\(result.bundle.bundleSHA256.prefix(12))…)."
            }
        } catch { verifyFilePassed = false; verifyFileNotice = "Couldn't verify \(fileURL.lastPathComponent): \(error.localizedDescription)" }
    }
}

extension NSSavePanel {
    @MainActor func presentAsync() async -> NSApplication.ModalResponse {
        if let window = NSApp.keyWindow ?? NSApp.mainWindow { return await beginSheetModal(for: window) }
        return await begin()
    }
}
