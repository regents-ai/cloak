import AppKit
import CloakChat
import CoreImage
import CoreImage.CIFilterBuiltins
import SwiftUI

/// Optional Regents Account (Privy) section inside Settings → General.
/// Hard-gated to `SecurityProfile.privateCloud` ("All modes"); Cloak needs no account.
struct RegentsAccountSection: View {
    let profile: SecurityProfile

    @State private var status: RegentsAccountStatus?
    @State private var showingLinkSheet = false
    @State private var busy = false
    @State private var notice: String?

    private var client: RegentsAccountClient? {
        try? RegentsAccountClient()
    }

    var body: some View {
        Section {
            if let status, status.connected, let account = status.account {
                Row(
                    account.primaryLabel,
                    note: status.suspendedByProfile
                        ? (status.profileNotice ?? "Paused under \(profile.title). Zero background requests.")
                        : "Connected via Privy (All modes only). Never accesses Shielded Wallet, zkAPI, or local Library keys."
                ) {
                    HStack(spacing: 6) {
                        StatusPill(
                            status.suspendedByProfile ? "Paused" : "Linked",
                            status.suspendedByProfile ? .attention : .ready
                        )
                        if !status.suspendedByProfile {
                            Button("Refresh") { Task { await refreshAccount() } }
                                .controlSize(.small)
                                .disabled(busy)
                        }
                        Button("Disconnect") { Task { await disconnectAccount() } }
                            .controlSize(.small)
                            .disabled(busy)
                    }
                }

                if !account.linkedDevices.isEmpty {
                    let labels = account.linkedDevices.map { "\($0.label) (\($0.platform))" }.joined(separator: ", ")
                    Row("Linked devices", note: labels) {
                        Text("\(account.linkedDevices.count)")
                            .font(.caption.monospacedDigit())
                            .foregroundStyle(.secondary)
                    }
                }

                ForEach(account.linkedWallets) { wallet in
                    Row(
                        "Privy \(wallet.chainType.capitalized) wallet",
                        note: "\(wallet.address) · Read-only display (isolated from local Cloak wallets)"
                    ) {
                        HStack(spacing: 6) {
                            StatusPill("Read-only", .off)
                            CopyButton(text: wallet.address)
                        }
                    }
                }
            } else {
                Row(
                    "Connect Regents Account",
                    note: profile.allowsCloudIntegrations
                        ? "Optional Privy link connecting Regents Web, iOS, and this Mac via QR code or browser. Cloak works completely without an account."
                        : "Off under \(profile.title). Cloak needs no Regents account — switch Connections to All modes if you ever want to link one."
                ) {
                    Button("Connect via QR Code…") {
                        showingLinkSheet = true
                    }
                    .controlSize(.small)
                    .disabled(!profile.allowsCloudIntegrations)
                }
            }

            if let notice {
                Text(notice)
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
        } header: {
            Text("Regents Account (Optional)")
        }
        .onAppear { reloadLocalStatus() }
        .onChange(of: profile) { _, _ in reloadLocalStatus() }
        .sheet(isPresented: $showingLinkSheet) {
            RegentsAccountLinkSheet(profile: profile) {
                showingLinkSheet = false
                reloadLocalStatus()
            }
        }
    }

    private func reloadLocalStatus() {
        status = try? client?.status(in: profile)
    }

    private func refreshAccount() async {
        guard let client else { return }
        busy = true
        defer { busy = false }
        do {
            _ = try await client.refreshSummary(profile: profile)
            notice = nil
            reloadLocalStatus()
        } catch {
            notice = error.localizedDescription
            reloadLocalStatus()
        }
    }

    private func disconnectAccount() async {
        guard let client else { return }
        busy = true
        defer { busy = false }
        do {
            let remoteRevoked = try await client.disconnect(profile: profile)
            notice = remoteRevoked
                ? "Disconnected and revoked on Regents."
                : "Local session cleared on this Mac."
            reloadLocalStatus()
        } catch {
            notice = error.localizedDescription
            reloadLocalStatus()
        }
    }
}

private struct RegentsAccountLinkSheet: View {
    let profile: SecurityProfile
    let onFinish: () -> Void

    @Environment(\.dismiss) private var dismiss
    @State private var pending: PendingRegentsDeviceLink?
    @State private var qrImage: NSImage?
    @State private var statusText = "Generating single-use QR link…"
    @State private var errorText: String?
    @State private var pollTask: Task<Void, Never>?
    @State private var remainingSeconds: Int = 300

    private static var deviceLabel: String {
        let raw = ProcessInfo.processInfo.hostName
            .replacingOccurrences(of: ".local", with: "")
            .trimmingCharacters(in: .whitespacesAndNewlines)
        let host = raw.isEmpty ? "Mac" : raw
        return "\(host) (macOS)"
    }

    private static var appVersion: String {
        Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "0.7.3"
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Connect Regents Account")
                        .font(.title3.weight(.semibold))
                    Text("Scan with Regents iOS or approve in your browser using Privy.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                Spacer()
                Button("Close") {
                    pollTask?.cancel()
                    dismiss()
                }
                .keyboardShortcut(.cancelAction)
            }

            if let pending {
                HStack(alignment: .top, spacing: 18) {
                    if let qrImage {
                        Image(nsImage: qrImage)
                            .interpolation(.none)
                            .resizable()
                            .frame(width: 176, height: 176)
                            .padding(10)
                            .background(Color.white, in: RoundedRectangle(cornerRadius: 12))
                            .overlay(
                                RoundedRectangle(cornerRadius: 12)
                                    .stroke(Color.primary.opacity(0.12), lineWidth: 1)
                            )
                    }

                    VStack(alignment: .leading, spacing: 10) {
                        Text("Verification code")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                        Text(pending.shortCode)
                            .font(.title2.monospaced().weight(.semibold))
                            .textSelection(.enabled)

                        Text("Expires in \(max(0, remainingSeconds))s · Single-use")
                            .font(.caption.monospacedDigit())
                            .foregroundStyle(.secondary)

                        Button {
                            NSWorkspace.shared.open(pending.qrUrl)
                        } label: {
                            Label("Open in Browser", systemImage: "arrow.up.right.square")
                        }
                        .controlSize(.regular)

                        Text(statusText)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                }
            } else if let errorText {
                VStack(alignment: .leading, spacing: 8) {
                    Text(errorText)
                        .font(.callout)
                        .foregroundStyle(.red)
                    Button("Try Again") {
                        startLinkFlow()
                    }
                    .controlSize(.small)
                }
            } else {
                HStack(spacing: 8) {
                    ProgressView().controlSize(.small)
                    Text(statusText).font(.callout).foregroundStyle(.secondary)
                }
            }

            Divider()

            VStack(alignment: .leading, spacing: 4) {
                Label(
                    "Scopes: identity, paired iOS/Web device discovery, and read-only linked Privy wallet display.",
                    systemImage: "checkmark.shield"
                )
                .font(.caption)
                .foregroundStyle(.secondary)
                Label(
                    "Never accesses Shielded Wallet, zkAPI Sealed VM, or local Library keys. Pauses automatically outside All modes.",
                    systemImage: "lock.shield"
                )
                .font(.caption)
                .foregroundStyle(.secondary)
            }
        }
        .padding(20)
        .frame(width: 480)
        .onAppear { startLinkFlow() }
        .onDisappear { pollTask?.cancel() }
    }

    private func startLinkFlow() {
        pollTask?.cancel()
        pending = nil
        qrImage = nil
        errorText = nil
        statusText = "Requesting single-use Privy QR link…"

        pollTask = Task {
            do {
                let client = try RegentsAccountClient()
                let started = try await client.startDeviceLink(
                    profile: profile,
                    deviceLabel: Self.deviceLabel,
                    platform: "macos",
                    cloakVersion: Self.appVersion
                )
                pending = started
                qrImage = Self.makeQRImage(from: started.qrUrl.absoluteString)
                remainingSeconds = Int(max(0, started.expiresAtUnix - Int64(Date().timeIntervalSince1970)))
                statusText = "Waiting for approval on Regents iOS or browser…"

                while !Task.isCancelled {
                    try await Task.sleep(for: .seconds(started.pollIntervalSeconds))
                    remainingSeconds = Int(max(0, started.expiresAtUnix - Int64(Date().timeIntervalSince1970)))
                    let poll = try await client.pollDeviceLink(profile: profile, pending: started)
                    switch poll {
                    case .pending:
                        continue
                    case .approved:
                        onFinish()
                        return
                    case .denied:
                        errorText = "Link request was declined."
                        pending = nil
                        return
                    case .expired, .consumed:
                        errorText = "This QR code expired or was already used."
                        pending = nil
                        return
                    }
                }
            } catch is CancellationError {
                return
            } catch {
                errorText = error.localizedDescription
                pending = nil
            }
        }
    }

    private static func makeQRImage(from text: String) -> NSImage? {
        let filter = CIFilter.qrCodeGenerator()
        filter.message = Data(text.utf8)
        filter.correctionLevel = "M"
        guard let output = filter.outputImage else { return nil }
        let scaled = output.transformed(by: CGAffineTransform(scaleX: 8, y: 8))
        let context = CIContext()
        guard let cgImage = context.createCGImage(scaled, from: scaled.extent) else { return nil }
        return NSImage(cgImage: cgImage, size: NSSize(width: 176, height: 176))
    }
}
