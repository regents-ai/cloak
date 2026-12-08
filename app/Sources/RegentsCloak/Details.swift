import CloakChat
import CloakControl
import CloakDoor
import CloakSupervisor
import SwiftUI

/// Cloak's runtime status pane inside Settings (`Settings → General → Status & Proofs`).
struct DetailsView: View {
    let supervisor: Supervisor; let download: ModelDownload; let near: NearMode
    let door: Door; let payer: Payer; let settings: AppSettings; let showTour: () -> Void
    @State private var memory: Memory?
    @State private var verification: ReleaseVerification?
    @State private var recentCrash: DiagnosticReport.CrashInfo?
    @State private var showingDiagnostics = false; @State private var showingTrustProofs = false
    @State private var showVerifySteps = false; @State private var technical = false

    var body: some View {
        let status = supervisor.status
        Form {
            Section {
                LabeledContent("Tor") {
                    HStack(spacing: 10) {
                        StatusPill(supervisor.phase == .paused ? "Stopped" : supervisor.phase.title, phaseTone(status.state))
                        switch supervisor.phase {
                        case .running, .preparing: Button("Stop Tor") { supervisor.send(.pause) }.controlSize(.small)
                        case .paused, .ready: Button("Start Tor") { supervisor.send(.start) }.controlSize(.small)
                        case .stopping, .needsAttention: EmptyView()
                        }
                    }
                }
                if supervisor.phase.state == .preparing { StartupProgressView(supervisor: supervisor).padding(.vertical, 2) }
                if let reason = status.reason {
                    let fix = Fix(for: reason, download: download)
                    HStack(spacing: 12) {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(reason.title(with: fix))
                            Text(reason.remedy(with: fix)).foregroundStyle(.secondary)
                        }.accessibilityElement(children: .combine)
                        Spacer(minLength: 0)
                        if case .needsAttention = supervisor.phase {
                            switch fix {
                            case .start?: Button(Fix.start.title) { supervisor.send(.start) }
                            case .repair?:
                                HStack(spacing: 6) {
                                    Button(Fix.showModel.title, action: Fix.showModel)
                                    Button(Fix.repair.title) { download.repair() }.buttonStyle(.borderedProminent)
                                }
                            case .showModel?: Button(Fix.showModel.title, action: Fix.showModel)
                            case .download?, nil: EmptyView()
                            }
                        }
                    }
                }
            } footer: { Text("Tor and the local rewriter start automatically when you send a Tor chat.") }

            if download.state != .installed { DownloadSection(download: download) }
            if let crash = recentCrash {
                Section {
                    ActionRow(title: "Crash Report", subtitle: "Saved on this Mac on \(crash.date.formatted(date: .abbreviated, time: .shortened)). Cloak never sends it; you can copy a safe version.", symbol: "exclamationmark.triangle.fill", symbolTint: .orange) {
                        StatusPill(crash.processName, .attention)
                        Button("View Report…") { showingDiagnostics = true }.controlSize(.small)
                    }
                }
            }

            Section {
                LabeledContent("Release", value: status.release)
                LabeledContent("Rewriter") {
                    HStack(spacing: 6) { Text(status.model.label); if supervisor.resting { StatusPill("Unloaded", .off) } }
                }
                LabeledContent("Memory") {
                    switch memory.map(\.total) {
                    case .some(let total?): Text(Memory.text(total))
                    case .some(nil): StatusPill("Unknown", .off)
                    case nil: StatusPill("Measuring", .working)
                    }
                }
                LabeledContent("Last check") { lastCheck(status.check) }
                LabeledContent("Trust & Proofs") {
                    Button { showingTrustProofs = true } label: { Label("Open…", systemImage: "checkmark.shield") }
                        .buttonStyle(.borderedProminent).controlSize(.small)
                }
                LabeledContent("Diagnostics") { Button("Create Report…") { showingDiagnostics = true }.controlSize(.small) }
                LabeledContent("Welcome") { Button("Open…", action: showTour).controlSize(.small) }
                LabeledContent("Credits") { Button("Open…") { AppDelegate.current.showCredits() }.controlSize(.small) }
            }

            if !supervisor.manifest.runtimePacks.isEmpty { runtimePacksSection }
            verificationSection
            negotiatedCryptoSection

            Section {
                DisclosureHeader("Technical Details", isExpanded: $technical)
                if technical {
                    Text(status.detail).font(.system(.caption, design: .monospaced)).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
                }
            }
        }
        .onReturn { download.refreshAsync() }
        .sheet(isPresented: $showingDiagnostics) { DiagnosticReportSheet(supervisor: supervisor, negotiatedCryptoSummary: near.negotiatedCryptoSummary) }
        .sheet(isPresented: $showingTrustProofs) {
            TrustProofsSheet(supervisor: supervisor, near: near, door: door, payer: payer, settings: settings, chatReceipts: { AppDelegate.current?.chatSentCloudReceipts ?? [] }, onClose: { showingTrustProofs = false })
        }
        .task {
            supervisor.runtimePacks.refreshAsync()
            verification = await ReleaseVerification.inspectCurrentBundle()
            recentCrash = await Task.detached(priority: .utility) { DiagnosticReport.latestCrash() }.value
        }
        .task {
            repeat {
                let sample = await supervisor.readMemory()
                guard !Task.isCancelled else { break }
                memory = sample
            } while (try? await Task.sleep(for: .seconds(3))) != nil
        }
    }

    private var runtimePacksSection: some View {
        Section {
            ForEach(supervisor.manifest.runtimePacks) { pack in
                let packState = supervisor.runtimePacks.state(for: pack.id)
                VStack(alignment: .leading, spacing: 6) {
                    HStack(alignment: .center, spacing: 10) {
                        VStack(alignment: .leading, spacing: 2) {
                            HStack(spacing: 6) {
                                Text(pack.title).font(.callout.weight(.medium))
                                runtimePackPill(packState)
                                if case .installed(let bytes) = packState {
                                    Text(ByteCountFormatter.string(fromByteCount: bytes, countStyle: .file)).font(.caption.monospacedDigit()).foregroundStyle(.secondary)
                                } else if case .stalePin(let bytes) = packState {
                                    Text(ByteCountFormatter.string(fromByteCount: bytes, countStyle: .file)).font(.caption.monospacedDigit()).foregroundStyle(.secondary)
                                }
                            }
                            Text(pack.summary).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        }
                        Spacer(minLength: 8); runtimePackAction(pack: pack, state: packState)
                    }
                    if case .downloading(let done, let total) = packState, total > 0 {
                        HStack(spacing: 8) {
                            ProgressView(value: Double(done), total: Double(total)).controlSize(.small).accessibilityLabel("Download")
                            Text("\(ByteCountFormatter.string(fromByteCount: done, countStyle: .file)) / \(ByteCountFormatter.string(fromByteCount: total, countStyle: .file))").font(.caption2.monospacedDigit()).foregroundStyle(.secondary)
                        }
                    } else if case .extracting = packState {
                        HStack(spacing: 6) { ProgressView().controlSize(.mini); Text("Checking and unpacking…").font(.caption).foregroundStyle(.secondary) }
                    } else if case .stalePin = packState {
                        Text("Installed files match an earlier Cloak release. Update to match this version’s verified pin.").font(.caption).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
                    } else if case .failed(let message) = packState {
                        Text(message).font(.caption).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
                    }
                }.padding(.vertical, 2)
            }
        } header: { Text("Runtimes") } footer: {
            HStack(spacing: 2) {
                Text("Downloaded only when needed, and checked against fingerprints built into Cloak.")
                InfoButton("About Runtimes", note: "Each download is checked against a SHA-256 pin in Cloak's Apple-notarized manifest.")
            }
        }
    }

    private func runtimePackPill(_ state: RuntimePackManager.PackState) -> StatusPill {
        switch state {
        case .bundled: StatusPill("Bundled", .ready); case .installed: StatusPill("Installed", .ready)
        case .stalePin: StatusPill("Update required", .attention)
        case .notInstalled: StatusPill("Not installed", .off); case .downloading: StatusPill("Downloading", .working)
        case .extracting: StatusPill("Checking", .working); case .failed: StatusPill("Failed", .attention)
        }
    }

    @ViewBuilder private func runtimePackAction(pack: Manifest.RuntimePack, state: RuntimePackManager.PackState) -> some View {
        switch state {
        case .bundled: EmptyView()
        case .installed:
            let vmRunning = pack.id == .linuxVM && supervisor.phase != .paused && supervisor.phase != .ready
            Button("Remove") { supervisor.runtimePacks.remove(pack.id) }.controlSize(.small)
                .disabled(vmRunning)
                .tip(vmRunning ? "Stop Cloak before removing the Linux sandbox runtime." : "Remove downloaded runtime pack from disk.")
        case .stalePin:
            Button("Update \(ByteCountFormatter.string(fromByteCount: Int64(pack.archiveSize), countStyle: .file))") { supervisor.runtimePacks.startDownload(pack.id) }
                .buttonStyle(.borderedProminent).controlSize(.small)
        case .notInstalled, .failed:
            Button("Download \(ByteCountFormatter.string(fromByteCount: Int64(pack.archiveSize), countStyle: .file))") { supervisor.runtimePacks.startDownload(pack.id) }.controlSize(.small)
        case .downloading, .extracting:
            Button("Cancel") { supervisor.runtimePacks.cancel(pack.id) }.controlSize(.small)
        }
    }

    private var negotiatedCryptoSection: some View {
        Section {
            LabeledContent("NEAR") {
                if let latest = near.cryptoSessions.first {
                    HStack(spacing: 2) {
                        StatusPill(latest.isHybridPostQuantum ? "Post-quantum" : "Classical", latest.isHybridPostQuantum ? .ready : .off)
                        InfoButton("About NEAR encryption") {
                            BulletNote([latest.tlsProtocol, latest.tlsKeyExchange, latest.tlsCipherSuite, latest.routeLabel].compactMap(\.self).joined(separator: " · "),
                                       bullets: near.cryptoSessions.dropFirst().prefix(4).map { "\($0.recordedAt.formatted(date: .omitted, time: .shortened)) · \($0.routeLabel) · \($0.tlsProtocol) · \($0.tlsKeyExchange)" })
                        }
                    }
                } else { StatusPill("None yet", .off) }
            }
        } header: { Text("Encryption") } footer: { Text("Read from NEAR's connection and kept in memory on this Mac. Nothing is sent.") }
    }

    private var verificationSection: some View {
        Section {
            if let v = verification {
                if let sha = v.binarySHA256 { CopyableMonoRow(label: "Fingerprint", value: sha, copyTitle: "Copy fingerprint") }
                else { LabeledContent("Fingerprint") { StatusPill("Unavailable", .off) } }
                let sigTone: Tone = v.signaturePosture.isTrustedDeveloperID ? .ready : (v.signaturePosture.isSignedAndValid ? .attention : .blocked)
                if let cdHash = v.cdHash {
                    CopyableMonoRow(label: "Apple Signature", value: cdHash, copyTitle: "Copy signature hash", maxWidth: 165, pill: (v.signaturePosture.pillTitle, sigTone))
                } else { LabeledContent("Apple Signature") { StatusPill(v.signaturePosture.pillTitle, sigTone) } }
                if let fp = v.pqPublicKeyFingerprint {
                    CopyableMonoRow(label: "Release Key", value: fp, copyTitle: "Copy release key fingerprint", maxWidth: 165, pill: ("Pinned", .ready))
                } else { LabeledContent("Release Key") { StatusPill("Not enrolled", .off) } }
                LabeledContent("Compare") {
                    HStack(spacing: 8) {
                        Button { NSWorkspace.shared.open(ReleaseVerification.githubReleasesURL) } label: { Label("GitHub Releases", systemImage: "arrow.up.right.square") }.controlSize(.small)
                        Button { NSWorkspace.shared.open(ReleaseVerification.websiteInstallURL) } label: { Label("Website", systemImage: "arrow.up.right.square") }.controlSize(.small)
                    }
                }
                DisclosureHeader("Terminal Commands", isExpanded: $showVerifySteps)
                if showVerifySteps {
                    VStack(alignment: .leading, spacing: 8) {
                        Text("An app can't vouch for itself. Run these in Terminal and match the results with GitHub Releases and the website.")
                            .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        ForEach(v.verificationCommands, id: \.label) { item in
                            VStack(alignment: .leading, spacing: 2) {
                                Text(item.label).font(.caption2.weight(.semibold)).foregroundStyle(.secondary)
                                HStack(spacing: 6) {
                                    Text(item.command).font(.system(.subheadline, design: .monospaced)).textSelection(.enabled).lineLimit(1).truncationMode(.middle)
                                    Spacer(minLength: 4); CopyButton("Copy command", side: 24, text: item.command)
                                }.padding(.horizontal, 8).padding(.vertical, 5).background(Color.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 6))
                            }
                        }
                    }.padding(.vertical, 2)
                }
            } else { LabeledContent("Fingerprint") { StatusPill("Calculating", .working) } }
        } header: { Text("Verification") } footer: { Text("Read from this copy of Cloak just now. Compare it with GitHub Releases and the website.").foregroundStyle(.secondary) }
    }

    @ViewBuilder private func lastCheck(_ check: StatusDocument.Check?) -> some View {
        if let check { HStack(spacing: 6) { Text(check.at.formatted(date: .omitted, time: .shortened)).monospacedDigit(); StatusPill(check.passed ? "Checked" : "Failed", check.passed ? .ready : .blocked) } }
        else { StatusPill("Not yet", .off) }
    }

    private func phaseTone(_ state: CloakControl.State) -> Tone {
        switch state { case .running: .ready; case .preparing, .stopping: .working; case .ready, .paused: .off; case .needsAttention: .blocked }
    }
}
