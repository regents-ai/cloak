import CloakChat
import CloakControl
import CloakDoor
import CloakSupervisor
import SwiftUI

/// Cloak's runtime status pane inside Settings (`Settings → Status`):
/// current phase, fix actions if attention is needed, rewording model download,
/// release/model/memory/check readouts, Trust & Proofs drawer, and technical details on demand.
struct DetailsView: View {
    let supervisor: Supervisor
    let download: ModelDownload
    let near: NearMode
    let door: Door
    let payer: Payer
    let settings: AppSettings
    let showTour: () -> Void
    @State private var memory: Memory?
    @State private var verification: ReleaseVerification?
    @State private var recentCrash: DiagnosticReport.CrashInfo?
    @State private var showingDiagnostics = false
    @State private var showingTrustProofs = false
    @State private var showVerifySteps = false
    @State private var technical = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    /// The disclosure chevrons' column, which grows with their titles.
    @ScaledMetric(relativeTo: .caption) private var chevronWidth: CGFloat = 12

    var body: some View {
        let status = supervisor.status
        Form {
            Section {
                LabeledContent("Tor") {
                    HStack(spacing: 10) {
                        StatusPill(supervisor.phase == .paused ? "Stopped" : supervisor.phase.title, phaseTone(status.state))
                        switch supervisor.phase {
                        case .running, .preparing:
                            Button("Stop Tor") { supervisor.send(.pause) }
                                .controlSize(.small)
                        case .paused, .ready:
                            Button("Start Tor") { supervisor.send(.start) }
                                .controlSize(.small)
                        case .stopping, .needsAttention:
                            EmptyView()
                        }
                    }
                }
                if supervisor.phase.state == .preparing {
                    StartupProgressView(supervisor: supervisor)
                        .padding(.vertical, 2)
                }
                if let reason = status.reason {
                    let fix = Fix(for: reason, download: download)
                    HStack(spacing: 12) {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(reason.title(with: fix))
                            Text(reason.remedy(with: fix))
                                .foregroundStyle(.secondary)
                        }
                        .accessibilityElement(children: .combine)
                        Spacer(minLength: 0)
                        if case .needsAttention = supervisor.phase {
                            switch fix {
                            case .start?: Button(Fix.start.title) { supervisor.send(.start) }
                            case .repair?:
                                HStack(spacing: 6) {
                                    Button(Fix.showModel.title, action: Fix.showModel)
                                    Button(Fix.repair.title) { download.repair() }
                                        .buttonStyle(.borderedProminent)
                                }
                            case .showModel?: Button(Fix.showModel.title, action: Fix.showModel)
                            case .download?, nil: EmptyView()
                            }
                        }
                    }
                }
            } footer: {
                Text("Tor and the local rewriter start automatically when you send a Tor chat.")
            }
            if download.state != .installed {
                DownloadSection(download: download)
            }
            if let crash = recentCrash {
                Section {
                    HStack(alignment: .center, spacing: 10) {
                        Image(systemName: "exclamationmark.triangle.fill")
                            .foregroundStyle(.orange)
                            .accessibilityHidden(true)
                        VStack(alignment: .leading, spacing: 2) {
                            HStack(spacing: 6) {
                                Text("Crash Report")
                                    .font(.callout.weight(.medium))
                                StatusPill(crash.processName, .attention)
                            }
                            Text("Saved on this Mac on \(crash.date.formatted(date: .abbreviated, time: .shortened)). Cloak never sends it; you can copy a safe version.")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                        Spacer(minLength: 8)
                        Button("View Report…") { showingDiagnostics = true }
                            .controlSize(.small)
                    }
                    .padding(.vertical, 2)
                }
            }
            Section {
                LabeledContent("Release", value: status.release)
                LabeledContent("Rewriter") {
                    HStack(spacing: 6) {
                        Text(status.model.label)
                        if supervisor.resting {
                            StatusPill("Unloaded", .off)
                        }
                    }
                }
                LabeledContent("Memory") {
                    switch memory.map(\.total) {
                    case .some(let total?): Text(Memory.text(total))
                    case .some(nil): StatusPill("Unknown", .off)
                    case nil: StatusPill("Measuring", .working)
                    }
                }
                LabeledContent("Last check") {
                    lastCheck(status.check)
                }
                LabeledContent("Trust & Proofs") {
                    Button {
                        showingTrustProofs = true
                    } label: {
                        Label("Open…", systemImage: "checkmark.shield")
                    }
                    .buttonStyle(.borderedProminent)
                    .controlSize(.small)
                }
                LabeledContent("Diagnostics") {
                    Button("Create Report…") { showingDiagnostics = true }
                        .controlSize(.small)
                }
                LabeledContent("Welcome") {
                    Button("Open…", action: showTour)
                        .controlSize(.small)
                }
                LabeledContent("Credits") {
                    Button("Open…") { AppDelegate.current.showCredits() }
                        .controlSize(.small)
                }
            }
            if !supervisor.manifest.runtimePacks.isEmpty {
                runtimePacksSection
            }
            verificationSection
            negotiatedCryptoSection
            Section {
                Button {
                    withAnimation(reduceMotion ? nil : Motion.settle) { technical.toggle() }
                } label: {
                    HStack(spacing: 6) {
                        Image(systemName: "chevron.right")
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(.secondary)
                            .rotationEffect(.degrees(technical ? 90 : 0))
                            .frame(width: chevronWidth)
                            .accessibilityHidden(true)
                        Text("Technical Details")
                            .foregroundStyle(.primary)
                        Spacer(minLength: 0)
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .contentShape(.rect)
                }
                .buttonStyle(.plain)
                .hover(RoundedRectangle(cornerRadius: 6), outset: 4)
                .accessibilityValue(technical ? "Expanded" : "Collapsed")
                if technical {
                    Text(status.detail)
                        .font(.system(.caption, design: .monospaced))
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
            }
        }
        .onReturn { download.refreshAsync() }
        .sheet(isPresented: $showingDiagnostics) {
            DiagnosticReportSheet(
                supervisor: supervisor,
                negotiatedCryptoSummary: near.negotiatedCryptoSummary
            )
        }
        .sheet(isPresented: $showingTrustProofs) {
            TrustProofsSheet(
                supervisor: supervisor,
                near: near,
                door: door,
                payer: payer,
                settings: settings,
                chatReceipts: { AppDelegate.current?.chatSentCloudReceipts ?? [] },
                onClose: { showingTrustProofs = false }
            )
        }
        .task {
            supervisor.runtimePacks.refreshAsync()
            verification = await ReleaseVerification.inspectCurrentBundle()
            recentCrash = await Task.detached(priority: .utility) {
                DiagnosticReport.latestCrash()
            }.value
        }
        .task {
            repeat {
                let sample = await supervisor.readMemory()
                guard !Task.isCancelled else { break }
                memory = sample
            } while (try? await Task.sleep(for: .seconds(3))) != nil
        }
    }

    @ViewBuilder
    private var runtimePacksSection: some View {
        Section {
            ForEach(supervisor.manifest.runtimePacks) { pack in
                let packState = supervisor.runtimePacks.state(for: pack.id)
                VStack(alignment: .leading, spacing: 6) {
                    HStack(alignment: .center, spacing: 10) {
                        VStack(alignment: .leading, spacing: 2) {
                            HStack(spacing: 6) {
                                Text(pack.title)
                                    .font(.callout.weight(.medium))
                                runtimePackPill(packState)
                                if case .installed(let bytes) = packState {
                                    Text(ByteCountFormatter.string(fromByteCount: bytes, countStyle: .file))
                                        .font(.caption.monospacedDigit())
                                        .foregroundStyle(.secondary)
                                }
                            }
                            Text(pack.summary)
                                .font(.caption)
                                .foregroundStyle(.secondary)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                        Spacer(minLength: 8)
                        runtimePackAction(pack: pack, state: packState)
                    }
                    if case .downloading(let done, let total) = packState, total > 0 {
                        HStack(spacing: 8) {
                            ProgressView(value: Double(done), total: Double(total))
                                .controlSize(.small)
                                .accessibilityLabel("Download")
                            Text("\(ByteCountFormatter.string(fromByteCount: done, countStyle: .file)) / \(ByteCountFormatter.string(fromByteCount: total, countStyle: .file))")
                                .font(.caption2.monospacedDigit())
                                .foregroundStyle(.secondary)
                        }
                    } else if case .extracting = packState {
                        HStack(spacing: 6) {
                            ProgressView()
                                .controlSize(.mini)
                            Text("Checking and unpacking…")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                    } else if case .failed(let message) = packState {
                        Text(message)
                            .font(.caption)
                            .foregroundStyle(.orange)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                .padding(.vertical, 2)
            }
        } header: {
            Text("Runtimes")
        } footer: {
            HStack(spacing: 2) {
                Text("Downloaded only when needed, and checked against fingerprints built into Cloak.")
                InfoButton("About Runtimes", note: "Each download is checked against a SHA-256 pin in Cloak's Apple-notarized manifest.")
            }
        }
    }

    private func runtimePackPill(_ state: RuntimePackManager.PackState) -> StatusPill {
        switch state {
        case .bundled: StatusPill("Bundled", .ready)
        case .installed: StatusPill("Installed", .ready)
        case .notInstalled: StatusPill("Not installed", .off)
        case .downloading: StatusPill("Downloading", .working)
        case .extracting: StatusPill("Checking", .working)
        case .failed: StatusPill("Failed", .attention)
        }
    }

    @ViewBuilder
    private func runtimePackAction(pack: Manifest.RuntimePack, state: RuntimePackManager.PackState) -> some View {
        switch state {
        case .bundled:
            EmptyView()
        case .installed:
            let inUse = pack.id == .linuxVM && supervisor.phase != .paused && supervisor.phase != .ready
            Button("Remove") {
                supervisor.runtimePacks.remove(pack.id)
            }
            .controlSize(.small)
            .disabled(inUse)
        case .notInstalled, .failed:
            Button("Download \(ByteCountFormatter.string(fromByteCount: Int64(pack.archiveSize), countStyle: .file))") {
                supervisor.runtimePacks.startDownload(pack.id)
            }
            .controlSize(.small)
        case .downloading, .extracting:
            Button("Cancel") {
                supervisor.runtimePacks.cancel(pack.id)
            }
            .controlSize(.small)
        }
    }

    @ViewBuilder
    private var negotiatedCryptoSection: some View {
        Section {
            LabeledContent("NEAR") {
                if let latest = near.cryptoSessions.first {
                    HStack(spacing: 2) {
                        StatusPill(
                            latest.isHybridPostQuantum ? "Post-quantum" : "Classical",
                            latest.isHybridPostQuantum ? .ready : .off)
                        InfoButton("About NEAR encryption") {
                            BulletNote(
                                [latest.tlsProtocol, latest.tlsKeyExchange, latest.tlsCipherSuite, latest.routeLabel]
                                    .compactMap(\.self).joined(separator: " · "),
                                bullets: near.cryptoSessions.dropFirst().prefix(4).map { entry in
                                    "\(entry.recordedAt.formatted(date: .omitted, time: .shortened)) · \(entry.routeLabel) · \(entry.tlsProtocol) · \(entry.tlsKeyExchange)"
                                })
                        }
                    }
                } else {
                    StatusPill("None yet", .off)
                }
            }
        } header: {
            Text("Encryption")
        } footer: {
            Text("Read from NEAR's connection and kept in memory on this Mac. Nothing is sent.")
        }
    }

    @ViewBuilder
    private var verificationSection: some View {
        Section {
            if let v = verification {
                LabeledContent("Fingerprint") {
                    if let sha = v.binarySHA256 {
                        HStack(spacing: 4) {
                            Text(sha)
                                .font(.caption.monospaced())
                                .textSelection(.enabled)
                                .lineLimit(1)
                                .truncationMode(.middle)
                                .frame(maxWidth: 230, alignment: .trailing)
                            CopyButton("Copy fingerprint", side: 26, text: sha)
                                .overhanging()
                        }
                    } else {
                        StatusPill("Unavailable", .off)
                    }
                }
                LabeledContent("Apple Signature") {
                    HStack(spacing: 6) {
                        StatusPill(
                            v.signaturePosture.pillTitle,
                            v.signaturePosture.isTrustedDeveloperID
                                ? .ready
                                : (v.signaturePosture.isSignedAndValid ? .attention : .blocked))
                        if let cdHash = v.cdHash {
                            Text(cdHash)
                                .font(.caption.monospaced())
                                .textSelection(.enabled)
                                .lineLimit(1)
                                .truncationMode(.middle)
                                .frame(maxWidth: 165, alignment: .trailing)
                            CopyButton("Copy signature hash", side: 26, text: cdHash)
                                .overhanging()
                        }
                    }
                }
                LabeledContent("Release Key") {
                    if let fp = v.pqPublicKeyFingerprint {
                        HStack(spacing: 4) {
                            StatusPill("Pinned", .ready)
                            Text(fp)
                                .font(.caption.monospaced())
                                .textSelection(.enabled)
                                .lineLimit(1)
                                .truncationMode(.middle)
                                .frame(maxWidth: 165, alignment: .trailing)
                            CopyButton("Copy release key fingerprint", side: 26, text: fp)
                                .overhanging()
                        }
                    } else {
                        StatusPill("Not enrolled", .off)
                    }
                }
                LabeledContent("Compare") {
                    HStack(spacing: 8) {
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
                    }
                }
                Button {
                    withAnimation(reduceMotion ? nil : Motion.settle) { showVerifySteps.toggle() }
                } label: {
                    HStack(spacing: 6) {
                        Image(systemName: "chevron.right")
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(.secondary)
                            .rotationEffect(.degrees(showVerifySteps ? 90 : 0))
                            .frame(width: chevronWidth)
                            .accessibilityHidden(true)
                        Text("Terminal Commands")
                            .foregroundStyle(.primary)
                        Spacer(minLength: 0)
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .contentShape(.rect)
                }
                .buttonStyle(.plain)
                .hover(RoundedRectangle(cornerRadius: 6), outset: 4)
                .accessibilityValue(showVerifySteps ? "Expanded" : "Collapsed")

                if showVerifySteps {
                    VStack(alignment: .leading, spacing: 8) {
                        Text("An app can't vouch for itself. Run these in Terminal and match the results with GitHub Releases and the website.")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                        ForEach(v.verificationCommands, id: \.label) { item in
                            VStack(alignment: .leading, spacing: 2) {
                                Text(item.label)
                                    .font(.caption2.weight(.semibold))
                                    .foregroundStyle(.secondary)
                                HStack(spacing: 6) {
                                    Text(item.command)
                                        .font(.system(.subheadline, design: .monospaced))
                                        .textSelection(.enabled)
                                        .lineLimit(1)
                                        .truncationMode(.middle)
                                    Spacer(minLength: 4)
                                    CopyButton("Copy command", side: 24, text: item.command)
                                }
                                .padding(.horizontal, 8)
                                .padding(.vertical, 5)
                                .background(Color.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 6))
                            }
                        }
                    }
                    .padding(.vertical, 2)
                }
            } else {
                LabeledContent("Fingerprint") {
                    StatusPill("Calculating", .working)
                }
            }
        } header: {
            Text("Verification")
        } footer: {
            Text("Read from this copy of Cloak just now. Compare it with GitHub Releases and the website.")
                .foregroundStyle(.secondary)
        }
    }

    /// The last check's outcome, with its time beside it.
    @ViewBuilder
    private func lastCheck(_ check: StatusDocument.Check?) -> some View {
        if let check {
            HStack(spacing: 6) {
                Text(check.at.formatted(date: .omitted, time: .shortened))
                    .monospacedDigit()
                check.passed ? StatusPill("Checked", .ready) : StatusPill("Failed", .blocked)
            }
        } else {
            StatusPill("Not yet", .off)
        }
    }

    private func phaseTone(_ state: CloakControl.State) -> Tone {
        switch state {
        case .running: .ready
        case .preparing, .stopping: .working
        case .ready, .paused: .off
        case .needsAttention: .blocked
        }
    }
}
