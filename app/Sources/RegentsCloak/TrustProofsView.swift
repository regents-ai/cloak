import AppKit
import CloakChat
import CloakControl
import CloakDoor
import CloakSupervisor
import SwiftUI
import UniformTypeIdentifiers

/// Verifiable Privacy & Trust/Proofs drawer:
/// 1. Live Hardware TEE & Hybrid Post-Quantum TLS Attestation (NEAR AI Intel TDX + NVIDIA GPU)
/// 2. Reproducible Build & Release Verification (SHA-256, Apple CDHash, Team ID, ML-DSA-65 PQ key)
/// 3. Formal Verification & Containment Posture (5 Everystate TLA+ state machines + 6 Z3 SMT proofs)
/// 4. Proactive zkAPI 30-Day Expiry Guard & macOS Alert Permission Status
/// 5. Signed / Tamper-Evident Redacted Cloud Audit Receipt Bundle Exporter (0600 JSON, zero raw PII)
struct TrustProofsSheet: View {
    let supervisor: Supervisor
    let near: NearMode
    let door: Door
    let payer: Payer
    let settings: AppSettings
    let chatReceipts: () -> [SentCloudReceipt]
    let onClose: () -> Void

    @State private var verification: ReleaseVerification?
    @State private var notifPermission: ExpiryNotificationPermission = .notDetermined
    @State private var exportNotice: String?
    @State private var exportError: String?
    @State private var testAlertNotice: String?
    @State private var showFormalSpecs = false
    @State private var showVerifyCommands = false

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
        .frame(width: 620, height: 640)
        .textSelection(.enabled)
        .task {
            verification = await ReleaseVerification.inspectCurrentBundle()
            notifPermission = await ExpiryNotificationPermission.check()
        }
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

    // MARK: - 1. Hardware TEE & Hybrid PQ TLS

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
                        } else {
                            VStack(alignment: .leading, spacing: 4) {
                                StatusPill("Not checked", .off)
                                Text("Cloak checks the hardware before every NEAR AI send.")
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                            }
                        }
                        Spacer(minLength: 8)
                        InfoButton(
                            "Secure Hardware",
                            note: "NEAR AI runs each model inside Intel TDX and NVIDIA GPU enclaves (TEEs). Cloak checks their signed quotes, then encrypts each request end to end (\(Near.encryptionLabel))."
                        )
                        Button(near.checking != nil ? "Checking…" : "Check Now") {
                            Task { await near.check() }
                        }
                        .controlSize(.small)
                        .disabled(near.checking != nil || near.route == nil)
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
                            ? "Cloak blocks replies without a valid signature."
                            : "Chat warns if a signature is unavailable. Cloak blocks invalid signatures.")
                }
            }
        }
    }

    // MARK: - 2. Reproducible Build & PQ Release Key

    private var buildVerificationCard: some View {
        TrustCard(title: "Release", symbol: "signature") {
            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 0) {
                    TrustKVRow(label: "Version", value: supervisor.status.release)
                    InfoButton(
                        "Release",
                        note: "Fingerprint is the SHA-256 of the app's binary. Apple Signature is its code directory hash (CDHash) and Apple Team ID. Release Key pins Cloak's ML-DSA-65 post-quantum signing key."
                    )
                }
                if let v = verification {
                    if let sha = v.binarySHA256 {
                        HStack(alignment: .firstTextBaseline, spacing: 8) {
                            Text("Fingerprint")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                                .frame(width: 112, alignment: .leading)
                            Text(sha)
                                .font(.system(.caption, design: .monospaced))
                                .lineLimit(1)
                                .truncationMode(.middle)
                            Spacer(minLength: 4)
                            CopyButton("Copy fingerprint", side: 22, text: sha)
                        }
                    }
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        Text("Apple Signature")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .frame(width: 112, alignment: .leading)
                        if let cdHash = v.cdHash {
                            if let team = v.teamID {
                                StatusPill("Team \(team)", team == ReleaseVerification.expectedTeamID ? .ready : .attention)
                            }
                            Text(cdHash)
                                .font(.system(.caption, design: .monospaced))
                                .lineLimit(1)
                                .truncationMode(.middle)
                            Spacer(minLength: 4)
                            CopyButton("Copy signature hash", side: 22, text: cdHash)
                        } else {
                            StatusPill("Unsigned", .attention)
                            Spacer(minLength: 0)
                        }
                    }
                    if let fp = v.pqPublicKeyFingerprint {
                        HStack(alignment: .firstTextBaseline, spacing: 8) {
                            Text("Release Key")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                                .frame(width: 112, alignment: .leading)
                            Text(fp)
                                .font(.system(.caption, design: .monospaced))
                                .lineLimit(1)
                                .truncationMode(.middle)
                            Spacer(minLength: 4)
                            CopyButton("Copy key fingerprint", side: 22, text: fp)
                        }
                    }
                    DisclosureGroup("Terminal Commands", isExpanded: $showVerifyCommands) {
                        VStack(alignment: .leading, spacing: 6) {
                            ForEach(v.verificationCommands, id: \.label) { item in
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

    // MARK: - 3. Formal Verification & Containment Posture

    private var formalVerificationCard: some View {
        TrustCard(title: "Formal Proofs", symbol: "function") {
            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 10) {
                    badgePill("\(FormalVerificationCatalog.stateMachines.count) state models", tint: .teal)
                    badgePill("6 sandbox proofs", tint: .blue)
                    InfoButton(
                        "Formal Proofs",
                        note: "State models are Everystate TLA+ specs. Sandbox proofs are OpenShell Z3 SMT proofs of the containment rules. \(FormalVerificationCatalog.scopeDisclaimer)"
                    )
                    Spacer(minLength: 0)
                }
                Text("They check Cloak's stated rules within set limits. They don't prove the whole app bug-free or replace a security audit.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)

                DisclosureGroup("Details", isExpanded: $showFormalSpecs) {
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
        TrustCard(title: "Expiry Alerts", symbol: "bell.badge") {
            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 8) {
                    VStack(alignment: .leading, spacing: 4) {
                        notifPermission.pill
                        if let expiry = payer.expiry ?? settings.depositExpires {
                            let reminders = ExpiryGuard.reminders(for: expiry, now: .now)
                            Text("Deposit expires \(expiry.formatted(date: .abbreviated, time: .shortened)). \(reminders.count) reminder\(reminders.count == 1 ? "" : "s") set. Auto-withdraw \(settings.autoWithdrawBeforeExpiry ? "on, 3 days before" : "off").")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        } else {
                            Text("No Anon Inference deposit. Cloak alerts you 10, 5 and 2 days and 24 hours before a deposit's 30-day limit.")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                    }
                    Spacer(minLength: 8)
                    switch notifPermission {
                    case .authorized:
                        Button("Test Alert") {
                            Task {
                                let ok = await ExpiryNotificationPermission.sendTestAlert()
                                testAlertNotice = ok ? "Test alert sent." : "Couldn't send a test alert."
                            }
                        }
                        .controlSize(.small)
                    case .notDetermined:
                        Button("Enable Alerts") {
                            Task {
                                notifPermission = await ExpiryNotificationPermission.requestAndSchedule(for: payer.expiry ?? settings.depositExpires)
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
                        EmptyView()
                    }
                }
                if let testAlertNotice {
                    Text(testAlertNotice)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
            }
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
                            Text("The export shows what left this Mac, where it went and its proof. Never your prompts, secrets or private details.")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                                .fixedSize(horizontal: false, vertical: true)
                            InfoButton(
                                "Receipts",
                                note: "A JSON file with its SHA-256 fingerprint: destinations, TEE and Ed25519 signature proofs, Firewall replacement counts and hashed outbound digests. Receipts stay in memory for this session only. It never holds raw originals, secrets or plaintext prompts."
                            )
                        }
                    }
                    Spacer(minLength: 8)
                    Button("Export…") {
                        exportBundle(receipts: receipts)
                    }
                    .buttonStyle(.borderedProminent)
                    .controlSize(.small)
                }

                if let exportNotice {
                    Label(exportNotice, systemImage: "checkmark.circle.fill")
                        .font(.caption)
                        .foregroundStyle(.green)
                }
                if let exportError {
                    Label(exportError, systemImage: "exclamationmark.triangle.fill")
                        .font(.caption)
                        .foregroundStyle(.orange)
                }
            }
        }
    }

    private func exportBundle(receipts: [SentCloudReceipt]) {
        exportNotice = nil
        exportError = nil
        let panel = NSSavePanel()
        panel.title = "Export Receipts"
        panel.allowedContentTypes = [.json]
        let stamp = ISO8601DateFormatter().string(from: .now).replacingOccurrences(of: ":", with: "-")
        panel.nameFieldStringValue = "cloak-trust-receipts-\(stamp).json"
        guard panel.runModal() == .OK, let destination = panel.url else { return }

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
            exportNotice = "Saved receipts to \(destination.lastPathComponent), readable only by you. Fingerprint \(bundle.bundleSHA256.prefix(12))…"
        } catch {
            exportError = "Couldn't export receipts: \(error.localizedDescription)"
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
