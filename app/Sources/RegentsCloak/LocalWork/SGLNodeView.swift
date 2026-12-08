import AppKit
import CloakChat
import CloakControl
import CloakDarkbloom
import CloakSupervisor
import SwiftUI
import UniformTypeIdentifiers

/// Single-screen macOS peer provider for Singularity Layer (`sgl-network-node`).
struct SGLNodeView: View {
    let mode: SGLNodeMode; @Bindable var settings: AppSettings = .standard; var isVisible = true
    @State private var localGGUFs: [URL] = []
    @State private var showSandboxLogs = false
    @State private var confirmingUnlink = false
    private var profileAllowed: Bool { settings.securityProfile.allowsNetworkServing }
    private var modelFileLabel: String { mode.modelPath.isEmpty ? "No .gguf selected" : URL(filePath: mode.modelPath).lastPathComponent }
    private var failureMessage: String? { if case .failed(let msg) = mode.state { return msg }; return nil }

    var body: some View {
        Group {
            if mode.state == .unsupported {
                ContentUnavailableView("Needs Apple Silicon", systemImage: "cpu", description: Text("SGL Node runs native in-process Metal inference on Apple Silicon Macs."))
            } else {
                Form {
                    Section {
                        VStack(alignment: .leading, spacing: 8) {
                            HStack(spacing: 8) {
                                Image(systemName: "cpu.fill").font(.title3).foregroundStyle(Color.accentColor).accessibilityHidden(true)
                                VStack(alignment: .leading, spacing: 2) {
                                    Text("Singularity Layer (SGL Node)").font(.headline)
                                    Text("Apple Silicon · 80% operator payout · External Solana wallet · Stops when Cloak quits").font(.caption).foregroundStyle(.secondary)
                                }
                                Spacer(minLength: 8); statusPill
                            }
                            HStack(spacing: 6) {
                                ExternalPillLink(title: "staking.x402layer.cc", url: SGLNode.stakingURL, tip: "Stake 50,000 $SGL (~$4) on Solana") { EmptyView() }
                                ExternalPillLink(title: "grid.x402compute.cc", url: SGLNode.orchestratorURL, tip: "Open Singularity Grid") { EmptyView() }
                                ExternalPillLink(title: "GitHub", url: SGLNode.repoURL, tip: "Open Singularity-Layer/sgl-network-node") { EmptyView() }
                                Spacer(minLength: 0)
                                Button { Task { await mode.refreshAll() } } label: { if mode.refreshing { ProgressView().controlSize(.mini) } else { Image(systemName: "arrow.clockwise").accessibilityHidden(true) } }
                                    .buttonStyle(.borderless).disabled(mode.refreshing || !profileAllowed).accessibilityLabel("Refresh SGL status")
                            }
                        }.padding(.vertical, 2)
                    }
                    if !profileAllowed { Section { Label("\(settings.securityProfile.title) turns off SGL Node. Switch to \(SecurityProfile.privateCloud.title) in Settings → General to earn.", systemImage: settings.securityProfile.symbol).font(.callout).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true) } }
                    Section("Privacy & Staking Disclosure") {
                        Toggle(isOn: Bindable(mode).consentAccepted) {
                            VStack(alignment: .leading, spacing: 2) {
                                Text("I understand SGL Node's direct connection, hardware attestation, and staking rules")
                                Text("Connects directly (not over Tor) to grid.x402compute.cc and submits macOS hardware attestation (Hardware UUID, hashed serial, SIP). Cloak forces routing telemetry off (SGL_HEARTBEAT_TELEMETRY=0), sandboxes sgl away from Cloak vaults/documents, and never holds Solana keys. Requires 50,000 staked $SGL (~$4) in your external Solana wallet.").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                            }
                        }.toggleStyle(.switch).disabled(mode.isServing)
                    }
                    Section("Runtime & Solana Wallet Link") {
                        LabeledContent("Binary") {
                            HStack(spacing: 8) {
                                if let info = mode.binaryInfo {
                                    StatusPill(info.allowlisted ? "Verified · \(info.version)" : "Update needed", info.allowlisted ? .ready : .attention).tip("Developer ID YQ5K7S5VPQ · sha256 \(info.sha256.prefix(12))…")
                                    Button("Update") { mode.installOrUpdate() }.controlSize(.small).disabled(!profileAllowed || mode.isServing || mode.state == .installing)
                                } else if mode.state == .installing { HStack(spacing: 6) { ProgressView().controlSize(.small); Text("Verifying & installing…").font(.caption).foregroundStyle(.secondary) } }
                                else { Button("Install Signed Binary") { mode.installOrUpdate() }.buttonStyle(.borderedProminent).controlSize(.small).disabled(!profileAllowed) }
                            }
                        }
                        LabeledContent("Solana Wallet") {
                            if case .linking(let code, let url) = mode.state {
                                HStack(spacing: 8) { Text(code).font(.callout.monospaced().weight(.semibold)).textSelection(.enabled); Button("Open Approval") { NSWorkspace.shared.open(url) }.buttonStyle(.borderedProminent).controlSize(.small); Button("Cancel") { mode.cancelDeviceLogin() }.controlSize(.small) }
                            } else if let cfg = mode.config {
                                HStack(spacing: 8) { Label(cfg.shortWallet, systemImage: "checkmark.circle.fill").font(.callout.monospaced()).foregroundStyle(.green); Button("Attest") { mode.attest() }.controlSize(.small).disabled(!profileAllowed); Button("Unlink") { confirmingUnlink = true }.controlSize(.small).disabled(mode.isServing) }
                            } else {
                                Button("Link via Browser…") { mode.beginDeviceLogin() }.buttonStyle(.borderedProminent).controlSize(.small).disabled(!profileAllowed || !mode.consentAccepted || mode.binaryInfo == nil)
                            }
                        }
                        if let err = failureMessage { Label(err, systemImage: "exclamationmark.triangle.fill").font(.caption).foregroundStyle(.red).fixedSize(horizontal: false, vertical: true) }
                        else if let note = mode.lastNotice { Label(note, systemImage: "info.circle").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) }
                    }
                    Section {
                        LabeledContent("Grid Model") { Picker("Grid Model", selection: Bindable(mode).modelName) { ForEach(mode.gridModels) { m in Text("\(m.model)\(m.nodeCount.map { " · \($0) nodes" } ?? "")").tag(m.model) } }.labelsHidden().frame(width: 240).disabled(mode.isServing) }
                        LabeledContent("Local GGUF") {
                            HStack(spacing: 6) {
                                Text(modelFileLabel).font(.caption.monospaced()).foregroundStyle(mode.modelPath.isEmpty ? .secondary : .primary).lineLimit(1).truncationMode(.middle)
                                if !localGGUFs.isEmpty { Menu("Detected") { ForEach(localGGUFs, id: \.path) { url in Button(url.lastPathComponent) { mode.modelPath = url.path } } }.controlSize(.small).disabled(mode.isServing) }
                                Button("Choose .gguf…", action: chooseGGUF).controlSize(.small).disabled(mode.isServing)
                            }
                        }
                        LabeledContent("Compute Limit") { Picker("Compute Limit", selection: Bindable(mode).resourcePercent) { ForEach([25, 50, 75, 100], id: \.self) { Text("\($0)%").tag($0) } }.pickerStyle(.segmented).labelsHidden().frame(width: 220).disabled(mode.isServing) }
                        LabeledContent("Context Window") { Picker("Context Window", selection: Bindable(mode).contextSize) { ForEach([4096, 8192, 16384], id: \.self) { Text("\($0)").tag($0) } }.pickerStyle(.segmented).labelsHidden().frame(width: 220).disabled(mode.isServing) }
                        LabeledContent("Node Control") {
                            if mode.isServing || mode.state == .stopping { Button(mode.state == .stopping ? "Stopping…" : "Stop Serving") { mode.stop() }.buttonStyle(.borderedProminent).tint(.orange).controlSize(.small).disabled(mode.state == .stopping) }
                            else { Button("Start Earning") { mode.start() }.buttonStyle(.borderedProminent).controlSize(.small).disabled(!profileAllowed || !mode.consentAccepted || mode.config == nil || mode.binaryInfo == nil || mode.modelPath.isEmpty) }
                        }
                        if case .pause(let reason) = mode.qosDecision, mode.pausedByQoS { BannerBox(symbol: "shield.lefthalf.filled", tint: .orange, detail: reason.summary) }
                        if let st = mode.nodeStatus {
                            LabeledContent("Grid Metrics") {
                                HStack(spacing: 8) {
                                    StatusPill(st.attestationVerified == true ? "Attested" : "Unattested", st.attestationVerified == true ? .ready : .attention)
                                    if let rep = st.reputationScore { Text("Rep \(rep.formatted(.number.precision(.fractionLength(1))))").font(.caption.monospacedDigit()).foregroundStyle(.secondary) }
                                    Text("\(st.resolvedJobsCompleted) done · \(st.resolvedJobsFailed) failed").font(.caption.monospacedDigit()).foregroundStyle(.secondary)
                                }
                            }
                        }
                    } header: { Text("Serve & Earn") } footer: { Text("Shares Cloak's battery, thermal, and Quiet Hours auto-pause guardrails. Calls sgl off-grid before stopping so planned pauses avoid uptime penalties.").font(.caption).foregroundStyle(.secondary) }
                    Section {
                        DisclosureGroup("Sandbox, Telemetry & Logs", isExpanded: $showSandboxLogs) {
                            VStack(alignment: .leading, spacing: 6) {
                                HStack(spacing: 6) {
                                    StatusPill("Seatbelt Sandbox ON", .ready, symbol: "lock.shield.fill")
                                    StatusPill("Telemetry OFF (SGL_HEARTBEAT_TELEMETRY=0)", .ready, symbol: "eye.slash")
                                    StatusPill("App-Lifetime Only", .ready, symbol: "power")
                                }
                                Text("Launches sgl under /usr/bin/sandbox-exec denying access to Cloak vaults, chats, Folder RAG, Keychains, SSH keys, browsers, and ~/Documents/Desktop/Downloads (allowing only the selected .gguf read-only).").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                                if !mode.recentLogs.isEmpty { ScrollView { Text(mode.recentLogs.joined(separator: "\n")).font(.system(.caption, design: .monospaced)).frame(maxWidth: .infinity, alignment: .leading) }.frame(maxHeight: 140).padding(6).background(Color.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 6)) }
                            }.padding(.top, 4)
                        }
                    }
                }.formStyle(.grouped).scrollContentBackground(.hidden).contentMargins(.top, 8, for: .scrollContent)
            }
        }
        .textSelection(.enabled)
        .onChange(of: isVisible, initial: true) { _, visible in if visible { mode.open(); localGGUFs = SGLNode.discoverLocalGGUFs(roots: LocalWeightCacheReuse.defaultSearchRoots()) } else { mode.close() } }
        .onDisappear { mode.close() }
        .confirmationDialog("Unlink Solana Node?", isPresented: $confirmingUnlink) { Button("Unlink Node Keys", role: .destructive) { mode.unlinkNode() }; Button("Cancel", role: .cancel) {} } message: { Text("Deletes this Mac's local SGL node keypair and registration token. Your staked $SGL on Solana is unaffected.") }
    }

    @ViewBuilder private var statusPill: some View {
        switch mode.state {
        case .serving: StatusPill("Earning", .ready); case .starting, .installing, .linking: StatusPill("Working", .working); case .stopping: StatusPill("Stopping", .working)
        case .ready: StatusPill(mode.pausedByQoS ? "Paused (QoS)" : "Ready", mode.pausedByQoS ? .attention : .off)
        case .notLinked: StatusPill("Not linked", .off); case .notInstalled: StatusPill("Not installed", .off); case .unsupported: StatusPill("Unsupported", .off); case .failed: StatusPill("Attention", .blocked)
        }
    }

    private func chooseGGUF() {
        let p = NSOpenPanel(); p.title = "Choose GGUF Model for SGL Node"; p.allowedContentTypes = [UTType(filenameExtension: "gguf") ?? .data]; p.allowsMultipleSelection = false; p.canChooseDirectories = false
        if p.runModal() == .OK, let url = p.url { mode.modelPath = url.path }
    }
}
