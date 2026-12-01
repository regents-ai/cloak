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
            VStack(alignment: .leading, spacing: 2) {
                Text("Trust & Proofs")
                    .font(.headline)
                Text("Cryptographic attestations, build hashes, formal invariants, and redacted cloud receipts.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            Spacer(minLength: 0)
            Text(settings.securityProfile.title)
                .font(.caption.weight(.medium))
                .foregroundStyle(settings.securityProfile == .localOnly ? Color.green : Color.accentColor)
                .padding(.horizontal, 8)
                .padding(.vertical, 3)
                .background(
                    (settings.securityProfile == .localOnly ? Color.green : Color.accentColor).opacity(0.14),
                    in: Capsule()
                )
        }
        .padding(.horizontal, 18)
        .padding(.vertical, 14)
    }

    // MARK: - 1. Hardware TEE & Hybrid PQ TLS

    private var teeAttestationCard: some View {
        TrustCard(title: "Hardware TEE & TLS Attestation", symbol: "cpu") {
            VStack(alignment: .leading, spacing: 8) {
                if !settings.securityProfile.allowsNear {
                    Label(
                        "NEAR AI TEE checks are disabled under '\(settings.securityProfile.title)'. No cloud attestation calls are made.",
                        systemImage: "lock.laptopcomputer"
                    )
                    .font(.callout)
                    .foregroundStyle(.secondary)
                } else {
                    HStack(alignment: .center, spacing: 8) {
                        if let proof = near.proof {
                            Image(systemName: "checkmark.seal.fill")
                                .foregroundStyle(.green)
                            VStack(alignment: .leading, spacing: 2) {
                                Text("Intel TDX + NVIDIA GPU quote verified · \(Near.encryptionLabel)")
                                    .font(.callout.weight(.semibold))
                                Text(
                                    "\(near.selectedModel.name) · \(proof.modelServers) server\(proof.modelServers == 1 ? "" : "s"), \(proof.gpus) GPU\(proof.gpus == 1 ? "" : "s") · checked \(proof.passedAt.formatted(.relative(presentation: .named)))"
                                )
                                .font(.caption)
                                .foregroundStyle(.secondary)
                            }
                        } else if near.checking != nil {
                            ProgressView().controlSize(.small)
                            Text("Verifying Intel TDX & NVIDIA GPU enclave attestation…")
                                .font(.callout)
                                .foregroundStyle(.secondary)
                        } else {
                            Image(systemName: "shield.lefthalf.filled")
                                .foregroundStyle(.secondary)
                            VStack(alignment: .leading, spacing: 2) {
                                Text("Not checked in this session yet")
                                    .font(.callout.weight(.medium))
                                Text("Cloak verifies Intel TDX & NVIDIA GPU quotes automatically before every NEAR AI send.")
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                            }
                        }
                        Spacer(minLength: 8)
                        Button(near.checking != nil ? "Checking…" : "Verify Enclave") {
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
                        TrustKVRow(
                            label: "Negotiated TLS",
                            value: "\(latest.tlsProtocol) · \(latest.tlsKeyExchange) (\(latest.isHybridPostQuantum ? "Hybrid PQ" : "Classical ECC") · \(latest.routeLabel))")
                        if let suite = latest.tlsCipherSuite {
                            TrustKVRow(label: "Cipher Suite", value: suite)
                        }
                    }

                    TrustKVRow(
                        label: "Signature Mode",
                        value: settings.nearRequireSignature
                            ? "Fail-closed (requires verified Ed25519 provider_tee / gateway signature)"
                            : "Verify when present (forged/tampered signatures always fail closed)")
                }
            }
        }
    }

    // MARK: - 2. Reproducible Build & PQ Release Key

    private var buildVerificationCard: some View {
        TrustCard(title: "Build & Release Verification", symbol: "signature") {
            VStack(alignment: .leading, spacing: 8) {
                TrustKVRow(label: "Release", value: supervisor.status.release)
                if let v = verification {
                    if let sha = v.binarySHA256 {
                        HStack(alignment: .firstTextBaseline, spacing: 8) {
                            Text("Binary SHA-256")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                                .frame(width: 112, alignment: .leading)
                            Text(sha)
                                .font(.system(.caption, design: .monospaced))
                                .lineLimit(1)
                                .truncationMode(.middle)
                            Spacer(minLength: 4)
                            CopyButton("Copy SHA-256", side: 22, text: sha)
                        }
                    }
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        Text("Apple CDHash")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .frame(width: 112, alignment: .leading)
                        if let cdHash = v.cdHash {
                            if let team = v.teamID {
                                Text("Team \(team)")
                                    .font(.caption2.monospaced())
                                    .foregroundStyle(team == ReleaseVerification.expectedTeamID ? Color.green : Color.orange)
                                    .padding(.horizontal, 5)
                                    .padding(.vertical, 1)
                                    .background(
                                        (team == ReleaseVerification.expectedTeamID ? Color.green : Color.orange).opacity(0.14),
                                        in: Capsule()
                                    )
                            }
                            Text(cdHash)
                                .font(.system(.caption, design: .monospaced))
                                .lineLimit(1)
                                .truncationMode(.middle)
                            Spacer(minLength: 4)
                            CopyButton("Copy CDHash", side: 22, text: cdHash)
                        } else {
                            Text("Unsigned dev build")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                            Spacer(minLength: 0)
                        }
                    }
                    if let fp = v.pqPublicKeyFingerprint {
                        HStack(alignment: .firstTextBaseline, spacing: 8) {
                            Text("ML-DSA-65 Pin")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                                .frame(width: 112, alignment: .leading)
                            Text(fp)
                                .font(.system(.caption, design: .monospaced))
                                .lineLimit(1)
                                .truncationMode(.middle)
                            Spacer(minLength: 4)
                            CopyButton("Copy PQ key fingerprint", side: 22, text: fp)
                        }
                    }
                    DisclosureGroup("Verify independently in macOS Terminal", isExpanded: $showVerifyCommands) {
                        VStack(alignment: .leading, spacing: 6) {
                            ForEach(v.verificationCommands, id: \.label) { item in
                                HStack(spacing: 6) {
                                    Text(item.command)
                                        .font(.system(size: 11, design: .monospaced))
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
                    Text("Calculating local bundle hashes…")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
            }
        }
    }

    // MARK: - 3. Formal Verification & Containment Posture

    private var formalVerificationCard: some View {
        TrustCard(title: "Formal Verification & Containment Posture", symbol: "function") {
            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 10) {
                    badgePill("\(FormalVerificationCatalog.stateMachines.count) Everystate TLA+ Models", tint: .teal)
                    badgePill("6 OpenShell Z3 SMT Proofs", tint: .blue)
                    Spacer(minLength: 0)
                }
                Text(FormalVerificationCatalog.scopeDisclaimer)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)

                DisclosureGroup("Inspect verified invariants (`formal/`)", isExpanded: $showFormalSpecs) {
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
                                    .font(.system(size: 10.5, design: .monospaced))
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
        TrustCard(title: "zkAPI 30-Day Expiry Protection", symbol: "bell.badge") {
            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 8) {
                    Image(systemName: notifPermission == .authorized ? "checkmark.circle.fill" : "exclamationmark.triangle.fill")
                        .foregroundStyle(notifPermission == .authorized ? Color.green : Color.orange)
                    VStack(alignment: .leading, spacing: 2) {
                        Text("macOS Expiry Alerts: \(notifPermission.label)")
                            .font(.callout.weight(.medium))
                        if let expiry = payer.expiry ?? settings.depositExpires {
                            let reminders = ExpiryGuard.reminders(for: expiry, now: .now)
                            Text("Active deposit expires \(expiry.formatted(date: .abbreviated, time: .shortened)) · \(reminders.count) reminder\(reminders.count == 1 ? "" : "s") scheduled · auto-withdraw \(settings.autoWithdrawBeforeExpiry ? "ON (3d before)" : "OFF").")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        } else {
                            Text("No active zkAPI deposit right now. Once funded, Cloak schedules macOS alerts at 10d, 5d, 2d, and 24h before the 30-day protocol limit.")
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
                                testAlertNotice = ok ? "Test alert sent (arrives in ~1s)." : "Couldn't post test alert."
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
        TrustCard(title: "Cloud Audit Receipts (Session Memory Only)", symbol: "doc.badge.gearshape") {
            let receipts = allReceipts
            VStack(alignment: .leading, spacing: 8) {
                HStack(alignment: .center, spacing: 8) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text("\(receipts.count) recorded cloud \(receipts.count == 1 ? "receipt" : "receipts") in this session")
                            .font(.callout.weight(.medium))
                        Text("Exports a SHA-256 fingerprinted JSON bundle with destinations, TEE/Ed25519 signature proofs, PII replacement counts, and hashed outbound digests. Never exports raw PII originals, secrets, or plaintext prompts.")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    Spacer(minLength: 8)
                    Button("Export Bundle…") {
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
        panel.title = "Export Redacted Cloak Audit Bundle"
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
            exportNotice = "Saved owner-only audit bundle (SHA-256 \(bundle.bundleSHA256.prefix(12))…) to \(destination.lastPathComponent)."
        } catch {
            exportError = "Couldn't export audit bundle: \(error.localizedDescription)"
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
