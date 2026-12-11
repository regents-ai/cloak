import AppKit
import CloakChat
import SwiftUI

/// Optional Regents Account (Privy) section inside Settings → General. Hard-gated to `.privateCloud`.
struct RegentsAccountSection: View {
    let profile: SecurityProfile
    @State private var status: RegentsAccountStatus?
    @State private var showingLinkSheet = false
    @State private var busy = false
    @State private var confirmingDisconnect = false
    @State private var notice: String?

    private func makeClient() -> RegentsAccountClient? {
        do { return try RegentsAccountClient() }
        catch { notice = "Regents account unavailable: \(error.localizedDescription)"; return nil }
    }

    var body: some View {
        Section("Regents Account (Optional)") {
            if let status, status.connected, let account = status.account {
                Row(account.primaryLabel, note: status.suspendedByProfile ? (status.profileNotice ?? "Paused under \(profile.title). Zero background requests.") : "Connected via Privy (All modes only). Never accesses Shielded Wallet, zkAPI, or local Library keys.") {
                    HStack(spacing: 6) {
                        StatusPill(status.suspendedByProfile ? "Paused" : "Linked", status.suspendedByProfile ? .attention : .ready)
                        if busy { ProgressView().controlSize(.mini) }
                        if !status.suspendedByProfile { Button("Refresh") { Task { await refreshAccount() } }.controlSize(.small).disabled(busy) }
                        Button("Disconnect") { confirmingDisconnect = true }.controlSize(.small).disabled(busy)
                    }
                }
                if !account.linkedDevices.isEmpty {
                    Row("Linked devices", note: account.linkedDevices.map { "\($0.label) (\($0.platform))" }.joined(separator: ", ")) {
                        Text("\(account.linkedDevices.count)").font(.caption.monospacedDigit()).foregroundStyle(.secondary)
                    }
                }
                ForEach(account.linkedWallets) { wallet in
                    Row("Privy \(wallet.chainType.capitalized) wallet", note: "\(wallet.address) · Read-only display (isolated from local Cloak wallets)") {
                        HStack(spacing: 6) { StatusPill("Read-only", .off); CopyButton(text: wallet.address) }
                    }
                }
            } else {
                Row("Connect Regents Account", note: profile.allowsCloudIntegrations
                    ? "Optional Privy link connecting Regents Web, iOS, and this Mac via QR code or browser. Cloak works completely without an account."
                    : "Off under \(profile.title). Cloak needs no Regents account — switch Connections to All modes if you ever want to link one.") {
                    Button("Connect via QR Code…") { showingLinkSheet = true }.controlSize(.small).disabled(!profile.allowsCloudIntegrations)
                }
            }
            if let notice { Text(notice).font(.caption).foregroundStyle(.secondary) }
        }
        .onAppear { reloadLocalStatus() }
        .onChange(of: profile) { _, next in
            if !next.allowsCloudIntegrations { showingLinkSheet = false }
            reloadLocalStatus()
        }
        .sheet(isPresented: $showingLinkSheet) {
            RegentsAccountLinkSheet(profile: profile) { showingLinkSheet = false; reloadLocalStatus() }
        }
        .confirmationDialog("Disconnect Regents Account?", isPresented: $confirmingDisconnect) {
            Button("Disconnect", role: .destructive) { Task { await disconnectAccount() } }
            Button("Cancel", role: .cancel) {}
        } message: { Text("Revokes this Mac's Regents session and clears the local link. Your local Cloak wallets, chats, and models stay untouched.") }
    }

    private func reloadLocalStatus() { status = try? RegentsAccountClient().status(in: profile) }

    private func refreshAccount() async {
        guard let client = makeClient() else { return }
        busy = true; defer { busy = false; reloadLocalStatus() }
        do { _ = try await client.refreshSummary(profile: profile); notice = "Updated \(Date.now.formatted(date: .omitted, time: .standard))." }
        catch { notice = error.localizedDescription }
    }

    private func disconnectAccount() async {
        guard let client = makeClient() else { return }
        busy = true; defer { busy = false; reloadLocalStatus() }
        do { notice = try await client.disconnect(profile: profile) ? "Disconnected and revoked on Regents." : "Local session cleared on this Mac." }
        catch { notice = error.localizedDescription }
    }
}

private struct RegentsAccountLinkSheet: View {
    let profile: SecurityProfile; let onFinish: () -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var liveProfile: SecurityProfile
    @State private var pending: PendingRegentsDeviceLink?
    @State private var qrCGImage: CGImage?
    @State private var statusText = "Generating single-use QR link…"
    @State private var errorText: String?
    @State private var pollTask: Task<Void, Never>?
    @State private var remainingSeconds = 300

    init(profile: SecurityProfile, onFinish: @escaping () -> Void) {
        self.profile = profile; self.onFinish = onFinish; _liveProfile = State(initialValue: profile)
    }

    private static var deviceLabel: String {
        let raw = ProcessInfo.processInfo.hostName.replacingOccurrences(of: ".local", with: "").trimmingCharacters(in: .whitespacesAndNewlines)
        return "\(raw.isEmpty ? "Mac" : raw) (macOS)"
    }
    private static var appVersion: String { Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "0.9.0" }

    private var expiryText: String {
        remainingSeconds <= 0
            ? "Expired · Single-use"
            : "Expires in \(Duration.seconds(remainingSeconds).formatted(.units(allowed: [.hours, .minutes, .seconds], width: .abbreviated))) · Single-use"
    }

    var body: some View {
        ActionSheetChrome(
            title: "Connect Regents Account",
            subtitle: "Scan with Regents iOS or approve in your browser using Privy.",
            width: 480, minWidth: 320, minHeight: 340, maxHeight: 560,
            onDismissRequest: { pollTask?.cancel(); dismiss() }
        ) {
            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    if let pending {
                        let qrView = Group {
                            if let qrCGImage {
                                Image(qrCGImage, scale: 1, label: Text("QR code")).interpolation(.none).resizable().frame(width: 176, height: 176)
                                    .padding(10).background(Color.white, in: RoundedRectangle(cornerRadius: 12))
                                    .overlay(RoundedRectangle(cornerRadius: 12).stroke(Color.primary.opacity(0.12), lineWidth: 1))
                            } else {
                                Label("QR code unavailable — use Open in Browser.", systemImage: "qrcode")
                                    .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                                    .frame(maxWidth: 196, alignment: .leading).padding(12)
                                    .background(Color.primary.opacity(0.05), in: RoundedRectangle(cornerRadius: 12))
                            }
                        }
                        let detailsView = VStack(alignment: .leading, spacing: 10) {
                            Text("Verification code").font(.caption).foregroundStyle(.secondary)
                            Text(pending.shortCode).font(.title2.monospaced().weight(.semibold)).lineLimit(1).minimumScaleFactor(0.75).textSelection(.enabled)
                            Text(expiryText).font(.caption.monospacedDigit()).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                            Button { if liveProfile.allowsCloudIntegrations { NSWorkspace.shared.open(pending.qrUrl) } } label: { Label("Open in Browser", systemImage: "arrow.up.right.square") }
                                .fixedSize()
                                .disabled(!liveProfile.allowsCloudIntegrations)
                            Text(statusText).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        }
                        ViewThatFits(in: .horizontal) {
                            HStack(alignment: .top, spacing: 18) {
                                qrView
                                detailsView.frame(minWidth: 200, maxWidth: .infinity, alignment: .leading)
                            }
                            VStack(alignment: .leading, spacing: 14) {
                                qrView
                                detailsView.frame(maxWidth: .infinity, alignment: .leading)
                            }
                        }
                    } else if let errorText {
                        VStack(alignment: .leading, spacing: 8) {
                            Text(errorText).font(.callout).foregroundStyle(.red).fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
                            Button("Try Again", action: startLinkFlow).controlSize(.small).fixedSize()
                        }
                    } else {
                        HStack(spacing: 8) { ProgressView().controlSize(.small); Text(statusText).font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) }
                    }
                    Divider()
                    VStack(alignment: .leading, spacing: 4) {
                        Label("Scopes: identity, paired iOS/Web device discovery, and read-only linked Privy wallet display.", systemImage: "checkmark.shield").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        Label("Never accesses Cloak Private Funds Wallet, zkAPI Sealed VM, or local Library keys. Pauses automatically outside All modes.", systemImage: "lock.shield").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    }
                }.padding(18).frame(maxWidth: .infinity, alignment: .leading)
            }
        } footer: {
            Spacer(); Button("Close") { pollTask?.cancel(); dismiss() }.keyboardShortcut(.cancelAction).fixedSize()
        }
        .modalEditingGuard(pending != nil || (errorText == nil && pollTask != nil))
        .onAppear { liveProfile = profile; startLinkFlow() }
        .onChange(of: profile) { _, next in
            liveProfile = next
            if !next.allowsCloudIntegrations {
                pollTask?.cancel(); pending = nil; errorText = "Paused under \(next.title)."; dismiss()
            }
        }
        .onDisappear { pollTask?.cancel() }
    }

    private func startLinkFlow() {
        pollTask?.cancel(); pending = nil; qrCGImage = nil; errorText = nil; statusText = "Requesting single-use Privy QR link…"
        pollTask = Task {
            defer { if !Task.isCancelled { pollTask = nil } }
            do {
                guard liveProfile.allowsCloudIntegrations else { errorText = "Paused under \(liveProfile.title)."; return }
                let client = try RegentsAccountClient()
                let started = try await client.startDeviceLink(profile: liveProfile, deviceLabel: Self.deviceLabel, platform: "macos", cloakVersion: Self.appVersion)
                guard liveProfile.allowsCloudIntegrations else { return }
                pending = started; qrCGImage = QRCode.image(for: started.qrUrl.absoluteString)
                remainingSeconds = Int(max(0, started.expiresAtUnix - Int64(Date().timeIntervalSince1970)))
                statusText = "Waiting for approval on Regents iOS or browser…"
                while !Task.isCancelled {
                    try await Task.sleep(for: .seconds(started.pollIntervalSeconds))
                    guard liveProfile.allowsCloudIntegrations else { pending = nil; errorText = "Paused under \(liveProfile.title)."; return }
                    remainingSeconds = Int(max(0, started.expiresAtUnix - Int64(Date().timeIntervalSince1970)))
                    do {
                        switch try await client.pollDeviceLink(profile: liveProfile, pending: started, currentProfile: { AppSettings.securityProfile(in: .standard) }) {
                        case .pending: statusText = "Waiting for approval on Regents iOS or browser…"; continue
                        case .approved:
                            guard liveProfile.allowsCloudIntegrations else { pending = nil; return }
                            onFinish(); return
                        case .denied: errorText = "Link request was declined."; pending = nil; return
                        case .expired, .consumed: errorText = "This QR code expired or was already used."; pending = nil; return
                        }
                    } catch is CancellationError { return }
                    catch let err as RegentsAccountError {
                        if case .network = err, remainingSeconds > 0 { statusText = "Connection hiccup — retrying…"; continue }
                        errorText = err.localizedDescription; pending = nil; return
                    } catch {
                        if remainingSeconds > 0 { statusText = "Connection hiccup — retrying…"; continue }
                        errorText = error.localizedDescription; pending = nil; return
                    }
                }
            } catch is CancellationError { return }
            catch { errorText = error.localizedDescription; pending = nil }
        }
    }
}
