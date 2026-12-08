import AppKit
import CloakChat
import CloakControl
#if DARKBLOOM
import CloakDarkbloom
#endif
import CloakFFI
import CloakSupervisor
import Security
import SwiftUI
import UniformTypeIdentifiers

/// Top-level `Local Work` workspace uniting Darkbloom, greyed-out Antseed, and native Taskmarket.
struct LocalWorkWorkspaceView: View {
    let settings: AppSettings, supervisor: Supervisor
    @Bindable var selection: MainWindowSelection
    let isVisible: Bool
    #if DARKBLOOM
    let darkbloom: @MainActor () -> DarkbloomMode
    #endif

    var body: some View {
        VStack(spacing: 0) {
            LocalWorkTabBar(selection: $selection.localWorkTab)
            Group {
                switch selection.localWorkTab {
                case .darkbloom, .antseed:
                    #if DARKBLOOM
                    DarkbloomView(mode: darkbloom(), settings: settings, embedded: true, isVisible: isVisible && selection.localWorkTab == .darkbloom)
                    #else
                    ContentUnavailableView("Darkbloom Unavailable", systemImage: "bolt.slash", description: Text("This build does not include the Darkbloom Earn runtime."))
                    #endif
                case .taskmarket:
                    TaskmarketView(settings: settings, supervisor: supervisor)
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
    }
}

private struct LocalWorkTabBar: View {
    @Binding var selection: LocalWorkTab
    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 8) {
                tabButton(.darkbloom, symbol: "bolt.fill")
                Button {} label: {
                    HStack(spacing: 5) {
                        Image(systemName: "leaf").imageScale(.small)
                        Text(LocalWorkTab.antseed.rawValue)
                        Text("Soon").font(.caption2.weight(.semibold))
                            .padding(.horizontal, 5).padding(.vertical, 1)
                            .background(Color.secondary.opacity(0.18), in: Capsule())
                    }
                    .font(.callout.weight(.medium)).padding(.horizontal, 12).padding(.vertical, 5)
                    .background(Color.primary.opacity(0.04), in: Capsule()).foregroundStyle(.secondary)
                }
                .buttonStyle(.plain).disabled(true).opacity(0.45).allowsHitTesting(false).focusable(false)
                .accessibilityLabel("Antseed, coming soon, unavailable")
                tabButton(.taskmarket, symbol: "briefcase.fill")
            }
            .padding(.horizontal, 16).padding(.vertical, 10).frame(maxWidth: .infinity)
            Divider()
        }
    }

    private func tabButton(_ tab: LocalWorkTab, symbol: String) -> some View {
        let active = selection == tab
        return Button { selection = tab } label: {
            Label(tab.rawValue, systemImage: symbol)
                .font(.callout.weight(active ? .semibold : .medium)).padding(.horizontal, 12).padding(.vertical, 5)
                .background(active ? Color.accentColor : Color.primary.opacity(0.08), in: Capsule())
                .foregroundStyle(active ? Color.white : Color.primary)
        }
        .buttonStyle(.plain).accessibilityAddTraits(active ? .isSelected : [])
    }
}

// MARK: - Taskmarket FFI DTOs

private struct TMSnapshot: Codable, Sendable {
    let config: TMConfig; let networkGate: TMGate; let capabilities: TMCaps
    let operations: [TMOp]; let artifacts: [TMArtifact]; let events: [TMEvent]; let lastSpendPersistenceError: String?
}
private struct TMConfig: Codable, Sendable {
    let enabled, paused, requireTor: Bool; let adapter, baseUrl, securityProfile, computePolicy: String
    let chainId: UInt64; let torSocksPort: UInt16?; let wallet: TMWallet; let grant: TMGrant; let withdrawalPins: [String: TMPin]
}
private struct TMWallet: Codable, Sendable { let walletAddress: String?; let singleAuthoritativeComputer, dedicatedTaskmarketWallet: Bool }
private struct TMGrant: Codable, Sendable { let allowedCategories: [String]; let rollingFeeAllowanceMicroUsd, feeSpentMicroUsd: UInt64; let expiresAt: String?; let maxActiveCommitments: Int }
private struct TMPin: Codable, Sendable { let chainId: UInt64; let pinnedAddress, pinnedAt: String }
private struct TMGate: Codable, Sendable { let allowed, requireTor: Bool; let securityProfile, computePolicy: String; let torSocksPort: UInt16?; let reason: String? }
private struct TMCaps: Codable, Sendable { let browse, prepare, claim, submit, fund, accept, reject, release, stake, paidBid, withdraw: String; let xmtpEnabled: Bool }
private struct TMOp: Codable, Identifiable, Sendable {
    let opId, kind, phase, idempotencyKey, approvalSummary, exactEffect: String
    let chainId, approvedMaxMicroUsd, escrowMicroUsd, feeCeilingMicroUsd: UInt64
    let taskId, workerAddress, submissionId, artifactId, approvedArtifactSha256, paymentTxHash, userMessage, lastError: String?
    let approvedByHuman: Bool; let paymentOutcome, taskActionOutcome, indexingOutcome, refundOutcome: String
    var id: String { opId }
}
private struct TMCheckResult: Codable, Identifiable, Sendable { let check, status, detail: String; var id: String { "\(check)-\(detail)" } }
private struct TMCheckReport: Codable, Sendable { let passed, hasUnsupported: Bool; let results: [TMCheckResult] }
private struct TMArtifact: Codable, Identifiable, Sendable {
    let artifactId, taskId, fileName, mimeType, role, frozenSha256, verificationLevel: String
    let sizeBytes: UInt64; let checkReport: TMCheckReport; let uploadedKey: String?; var id: String { artifactId }
}
private struct TMEvent: Codable, Identifiable, Sendable { let id, kind: String; let taskId, address, createdAt: String?; let chainId: UInt64? }
private struct TMVerifyRes: Codable, Sendable { let verified: Bool; let pinnedAddress, reason: String? }
private struct TMPollRes: Codable, Sendable { let added: [TMEvent]; let snapshot: TMSnapshot }
private struct TMBrowseTask: Identifiable, Sendable { let id, title, status, category, reward: String }
private struct TMDirReq: Encodable { let dataDir: String }

// MARK: - Native Taskmarket Workspace

struct TaskmarketView: View {
    @Bindable var settings: AppSettings
    let supervisor: Supervisor

    @State private var snap: TMSnapshot?
    @State private var busy = false
    @State private var notice: String?
    @State private var errorText: String?
    @State private var torPortText = ""
    @State private var feeCapUSD = "0.50"
    @State private var grantExpiryHours = "24"
    @State private var pinAddressText = ""
    @State private var pinVerifyNote: String?
    @State private var browseTasks: [TMBrowseTask] = []
    @State private var createTitle = ""
    @State private var createCategory = "json-extraction"
    @State private var createEscrowUSD = "1.00"
    @State private var createFeeUSD = "0.05"
    @State private var actionKind = "claimTask"
    @State private var actionTaskID = ""
    @State private var actionWorker = ""
    @State private var actionArtifactID = ""
    @State private var actionEscrowUSD = "0.00"
    @State private var actionFeeUSD = "0.05"
    @State private var stageTaskID = ""
    @State private var stageCheckKind = "nonEmptyText"
    @State private var pendingApproval: TMOp?

    private var dataDir: String { Launch.layout.support.path }
    private var chains: [(UInt64, String)] { [(84532, "Base Sepolia (84532 · Test Default)"), (8453, "Base (8453)"), (4217, "Tempo (4217)")] }

    var body: some View {
        Form {
            headerAndGateSection
            grantsAndGuardrailsSection
            browseAndActionsSection
            journalSection
            eventsSection
        }
        .formStyle(.grouped).scrollContentBackground(.hidden).contentMargins(.top, 8, for: .scrollContent).textSelection(.enabled)
        .task { await syncProfileAndLoad() }
        .onChange(of: settings.securityProfile) { _, _ in Task { await syncProfileAndLoad() } }
        .onChange(of: supervisor.torSocket) { _, _ in Task { await syncProfileAndLoad() } }
        .sheet(item: $pendingApproval) { approvalSheet($0) }
    }

    private var headerAndGateSection: some View {
        Section("Security Gate & Connection") {
            HStack(spacing: 8) {
                Text("Taskmarket").font(.headline)
                if let gate = snap?.networkGate { StatusPill(gate.allowed ? "Gate Open" : "Blocked", gate.allowed ? .ready : .blocked) }
                else { StatusPill("Loading", .working) }
                StatusPill("Compute: Local only", .ready, symbol: "lock.laptopcomputer")
                Spacer()
                if busy { ProgressView().controlSize(.small) }
                Button("Refresh") { Task { await syncProfileAndLoad() } }.buttonStyle(.bordered).controlSize(.small)
            }
            if settings.securityProfile != .privateCloud {
                Label("Blocked under \(settings.securityProfile.title) even over Tor: persistent wallet-linked Taskmarket traffic requires All modes (PrivateCloud).", systemImage: "hand.raised.fill")
                    .font(.callout).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
            } else if let reason = snap?.networkGate.reason {
                Label(reason, systemImage: "exclamationmark.triangle.fill").font(.callout).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
            }
            Text("Marketplace access never authorizes cloud inference. Worker task compute stays Local only unless you explicitly change it.").font(.caption).foregroundStyle(.secondary)
            if let err = snap?.lastSpendPersistenceError { Label("Spend persistence halted fail-closed: \(err)", systemImage: "xmark.octagon.fill").font(.callout).foregroundStyle(.red) }
            if let notice { Label(notice, systemImage: "checkmark.circle.fill").font(.caption).foregroundStyle(.green) }
            if let errorText { Label(errorText, systemImage: "exclamationmark.triangle.fill").font(.caption).foregroundStyle(.red) }

            LabeledContent("Adapter") {
                Picker("Adapter", selection: Binding(get: { snap?.config.adapter ?? "directApi" }, set: { v in Task { await patchConfig(adapter: v) } })) {
                    Text("Direct API (Baseline)").tag("directApi"); Text("Bundled CLI").tag("bundledCli")
                }.pickerStyle(.segmented).labelsHidden().frame(width: 240)
            }
            LabeledContent("Network Profile") {
                Picker("Network", selection: Binding(get: { snap?.config.chainId ?? 84532 }, set: { v in Task { await patchConfig(chainId: v) } })) {
                    ForEach(chains, id: \.0) { Text($0.1).tag($0.0) }
                }.labelsHidden().frame(width: 240)
            }
            Toggle("Require Isolated Tor Circuit (no direct fallback)", isOn: Binding(get: { snap?.config.requireTor ?? true }, set: { v in Task { await patchConfig(requireTor: v) } }))
            LabeledContent("Loopback Tor SOCKS5 Port") {
                HStack(spacing: 6) {
                    TextField("e.g. 9050", text: $torPortText).textFieldStyle(.roundedBorder).frame(width: 100)
                    Button("Apply") { Task { await patchConfig(torSocksPort: UInt16(torPortText.trimmingCharacters(in: .whitespaces))) } }.buttonStyle(.bordered).controlSize(.small)
                    StatusPill(supervisor.torSocket != nil ? "Cloak Tor Up" : "Cloak Tor Off", supervisor.torSocket != nil ? .ready : .off)
                }
            }
            LabeledContent("Dedicated Taskmarket Wallet") {
                HStack(spacing: 6) {
                    if let addr = snap?.config.wallet.walletAddress, !addr.isEmpty {
                        Text(addr).font(.caption.monospaced()).lineLimit(1).truncationMode(.middle).frame(maxWidth: 220, alignment: .trailing)
                        CopyButton(text: addr)
                    } else {
                        Text("Single-computer wallet not created").font(.caption).foregroundStyle(.secondary)
                        Button("Create Wallet") { Task { await createDedicatedWallet() } }.buttonStyle(.borderedProminent).controlSize(.small)
                    }
                }
            }
        }
    }

    private var grantsAndGuardrailsSection: some View {
        Section("Supervised Grants & Safety Guardrails") {
            Toggle("Enable Taskmarket", isOn: Binding(get: { snap?.config.enabled ?? false }, set: { v in Task { await patchConfig(enabled: v) } }))
            Toggle(isOn: Binding(get: { snap?.config.paused ?? false }, set: { v in Task { await patchConfig(paused: v) } })) {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Pause Earning")
                    Text("Stops new claims without cancelling active commitments or discarding unresolved payments.").font(.caption).foregroundStyle(.secondary)
                }
            }
            LabeledContent {
                HStack(spacing: 6) {
                    TextField("USD", text: $feeCapUSD).textFieldStyle(.roundedBorder).frame(width: 72)
                    TextField("Hours", text: $grantExpiryHours).textFieldStyle(.roundedBorder).frame(width: 60)
                    Button("Save Grant") { Task { await saveGrant() } }.buttonStyle(.bordered).controlSize(.small)
                }
            } label: {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Fee Allowance Cap & Expiry (hrs)")
                    Text("Strictly separate from escrow release authority (escrow always requires per-task human approval).").font(.caption).foregroundStyle(.secondary)
                }
            }
            Stepper("Max Active Commitments: \(snap?.config.grant.maxActiveCommitments ?? 1)", value: Binding(get: { snap?.config.grant.maxActiveCommitments ?? 1 }, set: { v in Task { await updateGrant(maxCommitments: v) } }), in: 1...5)

            let cid = snap?.config.chainId ?? 84532
            LabeledContent("Withdrawal Pin (Chain \(cid))") {
                HStack(spacing: 6) {
                    TextField("0x… destination", text: $pinAddressText).textFieldStyle(.roundedBorder).frame(width: 190)
                    Button("Pin") { Task { await pinWithdrawal(chainID: cid) } }.buttonStyle(.bordered).controlSize(.small)
                    Button("Verify") { Task { await verifyWithdrawal(chainID: cid) } }.buttonStyle(.bordered).controlSize(.small)
                }
            }
            if let pin = snap?.config.withdrawalPins[String(cid)] { Text("Pinned locally: \(pin.pinnedAddress)").font(.caption.monospaced()).foregroundStyle(.secondary) }
            if let pinVerifyNote { Text(pinVerifyNote).font(.caption).foregroundStyle(.secondary) }

            if let c = snap?.capabilities {
                VStack(alignment: .leading, spacing: 6) {
                    Text("Capability Matrix").font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                    HStack(spacing: 6) {
                        StatusPill("Browse/Prepare: \(c.browse)", .ready)
                        StatusPill("Claim/Submit/Fund/Accept: \(c.claim)", .attention)
                        StatusPill("Stake/Paid Bids: Disabled", .off)
                        StatusPill("XMTP: Excluded", .off)
                    }
                }
            }
        }
    }

    private var browseAndActionsSection: some View {
        Section("Browse & Task Actions") {
            HStack {
                Text("Public Unstaked Claim Tasks").font(.subheadline.weight(.medium))
                Spacer()
                Button("Browse Tasks") { Task { await browsePublicTasks() } }.buttonStyle(.borderedProminent).controlSize(.small)
            }
            ForEach(browseTasks) { t in
                HStack(spacing: 8) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(t.title).font(.callout.weight(.medium))
                        Text("\(t.id) · \(t.category) · \(t.status) · \(t.reward)").font(.caption).foregroundStyle(.secondary)
                    }
                    Spacer()
                    Button("Prepare Claim") {
                        actionKind = "claimTask"; actionTaskID = t.id
                        Task { await prepareOp(kind: "claimTask", taskID: t.id, worker: snap?.config.wallet.walletAddress, artifactID: nil, bodyJSON: "{}", escrowMicro: 0, feeMicro: parseMicro(actionFeeUSD)) }
                    }.buttonStyle(.bordered).controlSize(.small)
                }
            }

            DisclosureGroup("Create Task (Requester)") {
                VStack(alignment: .leading, spacing: 8) {
                    TextField("Task title / instructions", text: $createTitle).textFieldStyle(.roundedBorder)
                    HStack(spacing: 8) {
                        TextField("Category", text: $createCategory).textFieldStyle(.roundedBorder)
                        TextField("Escrow USD", text: $createEscrowUSD).textFieldStyle(.roundedBorder).frame(width: 90)
                        TextField("Fee cap USD", text: $createFeeUSD).textFieldStyle(.roundedBorder).frame(width: 90)
                        Button("Prepare Create") {
                            let body = "{\"title\":\(jsonString(createTitle)),\"category\":\(jsonString(createCategory)),\"mode\":\"claim\"}"
                            Task { await prepareOp(kind: "createTask", taskID: nil, worker: nil, artifactID: nil, bodyJSON: body, escrowMicro: parseMicro(createEscrowUSD), feeMicro: parseMicro(createFeeUSD)) }
                        }.buttonStyle(.bordered).controlSize(.small).disabled(createTitle.trimmingCharacters(in: .whitespaces).isEmpty)
                    }
                }.padding(.vertical, 4)
            }

            DisclosureGroup("Stage Local Deliverable & Narrow Checks (No Host Shell)") {
                VStack(alignment: .leading, spacing: 8) {
                    HStack(spacing: 8) {
                        TextField("Task ID", text: $stageTaskID).textFieldStyle(.roundedBorder).frame(width: 140)
                        Picker("Check", selection: $stageCheckKind) {
                            Text("Non-empty UTF-8").tag("nonEmptyText"); Text("Valid JSON").tag("jsonValid")
                            Text("Normalized CSV").tag("csvNormalized"); Text("Size <= 5 MB").tag("fileSizeBounds")
                        }.labelsHidden().frame(width: 160)
                        Button("Pick File & Check…") { pickAndStageArtifact() }.buttonStyle(.bordered).controlSize(.small).disabled(stageTaskID.trimmingCharacters(in: .whitespaces).isEmpty)
                    }
                    ForEach(snap?.artifacts ?? []) { art in
                        VStack(alignment: .leading, spacing: 3) {
                            HStack(spacing: 6) {
                                Text(art.fileName).font(.callout.weight(.medium))
                                StatusPill(art.checkReport.passed ? "Checks Passed" : (art.checkReport.hasUnsupported ? "Unsupported" : "Checks Failed"), art.checkReport.passed ? .ready : .blocked)
                                StatusPill(art.verificationLevel, .working)
                            }
                            Text("Task \(art.taskId) · \(art.sizeBytes) B · sha256 \(art.frozenSha256.prefix(16))…").font(.caption.monospaced()).foregroundStyle(.secondary)
                            ForEach(art.checkReport.results) { Text("• \($0.check): \($0.status) — \($0.detail)").font(.caption2).foregroundStyle(.secondary) }
                        }.padding(.vertical, 2)
                    }
                }.padding(.vertical, 4)
            }

            DisclosureGroup("Prepare Worker / Requester Operation") {
                VStack(alignment: .leading, spacing: 8) {
                    HStack(spacing: 8) {
                        Picker("Action", selection: $actionKind) {
                            Text("Claim Task").tag("claimTask"); Text("Submit Work").tag("submitWork"); Text("Accept Submission").tag("acceptSubmission")
                            Text("Release Task").tag("releaseTask"); Text("Reject Delivery").tag("rejectDelivery")
                        }.labelsHidden().frame(width: 160)
                        TextField("Task ID", text: $actionTaskID).textFieldStyle(.roundedBorder)
                        TextField("Worker 0x…", text: $actionWorker).textFieldStyle(.roundedBorder)
                    }
                    HStack(spacing: 8) {
                        TextField("Artifact ID (for Submit)", text: $actionArtifactID).textFieldStyle(.roundedBorder)
                        TextField("Escrow USD", text: $actionEscrowUSD).textFieldStyle(.roundedBorder).frame(width: 85)
                        TextField("Fee USD", text: $actionFeeUSD).textFieldStyle(.roundedBorder).frame(width: 85)
                        Button("Prepare") {
                            let w = actionWorker.trimmingCharacters(in: .whitespaces), body = w.isEmpty ? "{}" : "{\"workerAddress\":\(jsonString(w))}"
                            Task { await prepareOp(kind: actionKind, taskID: nonEmpty(actionTaskID), worker: nonEmpty(w), artifactID: nonEmpty(actionArtifactID), bodyJSON: body, escrowMicro: parseMicro(actionEscrowUSD), feeMicro: parseMicro(actionFeeUSD)) }
                        }.buttonStyle(.borderedProminent).controlSize(.small).disabled(actionTaskID.trimmingCharacters(in: .whitespaces).isEmpty)
                    }
                }.padding(.vertical, 4)
            }
        }
    }

    private var journalSection: some View {
        Section("Durable Operation Journal & Crash Recovery") {
            if let ops = snap?.operations, !ops.isEmpty {
                ForEach(ops) { op in
                    VStack(alignment: .leading, spacing: 6) {
                        HStack(spacing: 6) { Text(op.approvalSummary).font(.callout.weight(.medium)); Spacer(); StatusPill(op.phase, phaseTone(op.phase)) }
                        Text("\(op.exactEffect) · idempotency \(op.idempotencyKey.prefix(8))… · max \(formatMicro(op.approvedMaxMicroUsd))").font(.caption).foregroundStyle(.secondary)
                        HStack(spacing: 6) {
                            StatusPill("Payment: \(op.paymentOutcome)", trackTone(op.paymentOutcome))
                            StatusPill("Action: \(op.taskActionOutcome)", trackTone(op.taskActionOutcome))
                            StatusPill("Indexing: \(op.indexingOutcome)", trackTone(op.indexingOutcome))
                            StatusPill("Refund: \(op.refundOutcome)", trackTone(op.refundOutcome))
                        }
                        if op.phase == "reconciling" {
                            HStack(spacing: 8) {
                                Label(op.userMessage ?? "The payment may have completed. Cloak is checking this action before trying again.", systemImage: "arrow.triangle.2.circlepath").font(.caption).foregroundStyle(.orange)
                                Spacer()
                                Button("Resume / Reconcile") { Task { await retryOp(op.opId) } }.buttonStyle(.borderedProminent).controlSize(.small)
                            }
                        } else if op.phase == "prepared" {
                            Button("Review & Approve…") { pendingApproval = op }.buttonStyle(.borderedProminent).controlSize(.small)
                        } else if op.phase == "approved" {
                            Button("Execute Signed Action") { Task { await executeOp(op.opId) } }.buttonStyle(.borderedProminent).controlSize(.small)
                        }
                        if let err = op.lastError { Text(err).font(.caption2).foregroundStyle(.red) }
                    }.padding(.vertical, 3)
                }
            } else {
                Text("No persisted Taskmarket operations yet. Prepare an action above to review and approve it before any signing or spend.").font(.caption).foregroundStyle(.secondary)
            }
        }
    }

    private var eventsSection: some View {
        Section("Market Events Feed") {
            HStack {
                StatusPill("HTTP Feed Only · XMTP Excluded", .ready, symbol: "antenna.radiowaves.left.and.right")
                Spacer()
                Button("Poll Events") { Task { await pollEvents() } }.buttonStyle(.bordered).controlSize(.small)
            }
            if let events = snap?.events, !events.isEmpty {
                ForEach(events.suffix(20).reversed()) { ev in
                    HStack {
                        Text(ev.kind).font(.callout.weight(.medium))
                        if let tid = ev.taskId { Text(tid).font(.caption.monospaced()).foregroundStyle(.secondary) }
                        Spacer()
                        Text(ev.createdAt ?? ev.id.prefix(10).description).font(.caption2).foregroundStyle(.secondary)
                    }
                }
            } else { Text("No market events polled yet.").font(.caption).foregroundStyle(.secondary) }
        }
    }

    private func approvalSheet(_ op: TMOp) -> some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("Approve Taskmarket Action").font(.title3.weight(.semibold))
            Text(op.exactEffect).font(.headline)
            Divider()
            LabeledContent("Summary", value: op.approvalSummary)
            if let tid = op.taskId { LabeledContent("Task ID", value: tid) }
            if let w = op.workerAddress { LabeledContent("Worker", value: w) }
            LabeledContent("Escrow Amount", value: formatMicro(op.escrowMicroUsd))
            LabeledContent("Fee Ceiling", value: formatMicro(op.feeCeilingMicroUsd))
            if let aid = op.artifactId, let art = snap?.artifacts.first(where: { $0.artifactId == aid }) {
                LabeledContent("Frozen Artifact SHA-256", value: art.frozenSha256)
            }
            Spacer()
            HStack {
                Button("Cancel") { pendingApproval = nil }.buttonStyle(.bordered)
                Spacer()
                Button("Approve Only") { Task { await approveOp(op.opId, artifactID: op.artifactId, executeAfter: false); pendingApproval = nil } }.buttonStyle(.bordered)
                Button("Approve & Execute") { Task { await approveOp(op.opId, artifactID: op.artifactId, executeAfter: true); pendingApproval = nil } }.buttonStyle(.borderedProminent)
            }
        }
        .padding(20).frame(minWidth: 460, minHeight: 280)
    }

    // MARK: FFI Actions

    private func syncProfileAndLoad() async {
        let dir = dataDir, profile = settings.securityProfile.rawValue, port = UInt16(torPortText.trimmingCharacters(in: .whitespaces))
        await runFFI {
            struct P: Encodable { let dataDir, securityProfile: String; let torSocksPort: UInt16? }
            return try CloakFFI.invoke("taskmarket.update_config", params: P(dataDir: dir, securityProfile: profile, torSocksPort: port)) as TMSnapshot
        } onSuccess: { s in
            snap = s
            if let p = s.config.torSocksPort { torPortText = String(p) }
            feeCapUSD = String(format: "%.2f", Double(s.config.grant.rollingFeeAllowanceMicroUsd) / 1_000_000)
            if s.config.wallet.walletAddress == nil, let addr = try? await TaskmarketWalletKeychain.address() { await patchConfig(walletAddress: addr) }
        }
    }

    private func patchConfig(enabled: Bool? = nil, paused: Bool? = nil, adapter: String? = nil, chainId: UInt64? = nil, requireTor: Bool? = nil, torSocksPort: UInt16? = nil, walletAddress: String? = nil) async {
        let dir = dataDir
        await runFFI {
            struct P: Encodable { let dataDir: String; let enabled, paused, requireTor: Bool?; let adapter, walletAddress: String?; let chainId: UInt64?; let torSocksPort: UInt16? }
            return try CloakFFI.invoke("taskmarket.update_config", params: P(dataDir: dir, enabled: enabled, paused: paused, requireTor: requireTor, adapter: adapter, walletAddress: walletAddress, chainId: chainId, torSocksPort: torSocksPort)) as TMSnapshot
        } onSuccess: { snap = $0 }
    }

    private func saveGrant() async {
        let hours = Double(grantExpiryHours.trimmingCharacters(in: .whitespaces)) ?? 24
        await updateGrant(feeMicro: parseMicro(feeCapUSD), expiresAt: ISO8601DateFormatter().string(from: Date.now.addingTimeInterval(max(1, hours) * 3600)))
    }

    private func updateGrant(feeMicro: UInt64? = nil, expiresAt: String? = nil, maxCommitments: Int? = nil) async {
        let dir = dataDir
        await runFFI {
            struct P: Encodable { let dataDir: String; let rollingFeeAllowanceMicroUsd: UInt64?; let expiresAt: String?; let maxActiveCommitments: Int? }
            return try CloakFFI.invoke("taskmarket.update_grant", params: P(dataDir: dir, rollingFeeAllowanceMicroUsd: feeMicro, expiresAt: expiresAt, maxActiveCommitments: maxCommitments)) as TMSnapshot
        } onSuccess: { snap = $0; notice = "Updated Taskmarket device grant." }
    }

    private func createDedicatedWallet() async {
        do {
            var bytes = [UInt8](repeating: 0, count: 32)
            guard SecRandomCopyBytes(kSecRandomDefault, 32, &bytes) == errSecSuccess else { errorText = "Failed to generate wallet entropy."; return }
            let keyData = Data(bytes), hex = bytes.map { String(format: "%02x", $0) }.joined()
            struct Req: Encodable { let privateKeyHex: String }; struct Res: Decodable { let address: String }
            let res: Res = try CloakFFI.invoke("vault.derive_evm_address", params: Req(privateKeyHex: hex))
            try await TaskmarketWalletKeychain.store(key: keyData, address: res.address)
            await patchConfig(walletAddress: res.address); notice = "Created dedicated Taskmarket wallet \(res.address)."
        } catch { errorText = error.localizedDescription }
    }

    private func pinWithdrawal(chainID: UInt64) async {
        let dir = dataDir, addr = pinAddressText.trimmingCharacters(in: .whitespaces)
        await runFFI {
            struct P: Encodable { let dataDir, address: String; let chainId: UInt64 }
            let _: TMPin = try CloakFFI.invoke("taskmarket.pin_withdrawal", params: P(dataDir: dir, address: addr, chainId: chainID))
            return try CloakFFI.invoke("taskmarket.snapshot", params: TMDirReq(dataDir: dir)) as TMSnapshot
        } onSuccess: { snap = $0; notice = "Pinned withdrawal address for chain \(chainID)." }
    }

    private func verifyWithdrawal(chainID: UInt64) async {
        let dir = dataDir, reported = nonEmpty(pinAddressText)
        await runFFI {
            struct P: Encodable { let dataDir: String; let chainId: UInt64; let serverReported: String? }
            return try CloakFFI.invoke("taskmarket.verify_withdrawal", params: P(dataDir: dir, chainId: chainID, serverReported: reported)) as TMVerifyRes
        } onSuccess: { pinVerifyNote = $0.verified ? "Verified against local pin: \($0.pinnedAddress ?? "")" : "Pin mismatch: \($0.reason ?? "unverified")" }
    }

    private func browsePublicTasks() async {
        let raw = "{\"dataDir\":\(jsonString(dataDir)),\"filter\":{\"chainId\":\(snap?.config.chainId ?? 84532),\"status\":\"open\",\"mode\":\"claim\",\"limit\":20}}"
        await runFFI { try CloakFFI.invokeRawJSONData("taskmarket.browse_tasks", rawParamsJSON: raw) } onSuccess: { data in
            let obj = try? JSONSerialization.jsonObject(with: data)
            let arr = ((obj as? [String: Any])?["tasks"] as? [[String: Any]]) ?? (obj as? [[String: Any]]) ?? []
            browseTasks = arr.map {
                let id = ($0["id"] as? String) ?? ($0["taskId"] as? String) ?? UUID().uuidString
                return TMBrowseTask(id: id, title: ($0["title"] as? String) ?? "Task \(id)", status: ($0["status"] as? String) ?? "open", category: ($0["category"] as? String) ?? "general", reward: ($0["reward"] as? String) ?? ($0["escrow"] as? String) ?? "—")
            }
            notice = "Loaded \(browseTasks.count) public unstaked claim task(s)."
        }
    }

    private func pickAndStageArtifact() {
        let panel = NSOpenPanel(); panel.canChooseFiles = true; panel.allowsMultipleSelection = false
        guard panel.runModal() == .OK, let url = panel.url else { return }
        let checkJSON = switch stageCheckKind {
        case "jsonValid": "[{\"kind\":\"jsonValid\"}]"
        case "csvNormalized": "[{\"kind\":\"csvNormalized\",\"expectedHeaders\":[],\"minRows\":1}]"
        case "fileSizeBounds": "[{\"kind\":\"fileSizeBounds\",\"minBytes\":1,\"maxBytes\":5242880}]"
        default: "[{\"kind\":\"nonEmptyText\"}]"
        }
        let mime = UTType(filenameExtension: url.pathExtension)?.preferredMIMEType ?? "application/octet-stream"
        let dir = dataDir, tid = stageTaskID.trimmingCharacters(in: .whitespaces), src = url.path, name = url.lastPathComponent
        Task {
            await runFFI {
                struct P: Encodable { let dataDir, taskId, sourcePath, fileName, mimeType, role: String; let checks: CloakFFIRawValue }
                let _: TMArtifact = try CloakFFI.invoke("taskmarket.stage_and_check_artifact", params: P(dataDir: dir, taskId: tid, sourcePath: src, fileName: name, mimeType: mime, role: "deliverable", checks: CloakFFIRawValue(checkJSON)))
                return try CloakFFI.invoke("taskmarket.snapshot", params: TMDirReq(dataDir: dir)) as TMSnapshot
            } onSuccess: { snap = $0; notice = "Staged and checked \(name)." }
        }
    }

    private func prepareOp(kind: String, taskID: String?, worker: String?, artifactID: String?, bodyJSON: String, escrowMicro: UInt64, feeMicro: UInt64) async {
        let dir = dataDir
        await runFFI {
            struct P: Encodable { let dataDir, kind: String; let taskId, workerAddress, artifactId: String?; let body: CloakFFIRawValue; let escrowMicroUsd, feeCeilingMicroUsd: UInt64 }
            let op: TMOp = try CloakFFI.invoke("taskmarket.prepare_op", params: P(dataDir: dir, kind: kind, taskId: taskID, workerAddress: worker, artifactId: artifactID, body: CloakFFIRawValue(bodyJSON), escrowMicroUsd: escrowMicro, feeCeilingMicroUsd: feeMicro))
            return (op, try CloakFFI.invoke("taskmarket.snapshot", params: TMDirReq(dataDir: dir)) as TMSnapshot)
        } onSuccess: { snap = $1; pendingApproval = $0 }
    }

    private func approveOp(_ opID: String, artifactID: String?, executeAfter: Bool) async {
        let dir = dataDir
        await runFFI {
            struct P: Encodable { let dataDir, opId: String; let artifactId: String? }
            let _: TMOp = try CloakFFI.invoke("taskmarket.approve_op", params: P(dataDir: dir, opId: opID, artifactId: artifactID))
            return try CloakFFI.invoke("taskmarket.snapshot", params: TMDirReq(dataDir: dir)) as TMSnapshot
        } onSuccess: { snap = $0; notice = "Approved action \(opID.prefix(8))."; if executeAfter { await executeOp(opID) } }
    }

    private func executeOp(_ opID: String) async {
        let dir = dataDir
        do {
            let keyHex = try TaskmarketWalletKeychain.key().map { String(format: "%02x", $0) }.joined()
            await runFFI {
                struct P: Encodable { let dataDir, opId, privateKeyHex: String }
                let _: TMOp = try CloakFFI.invoke("taskmarket.execute_op", params: P(dataDir: dir, opId: opID, privateKeyHex: keyHex))
                return try CloakFFI.invoke("taskmarket.snapshot", params: TMDirReq(dataDir: dir)) as TMSnapshot
            } onSuccess: { snap = $0; notice = "Executed action \(opID.prefix(8))." }
        } catch { errorText = "Dedicated Taskmarket wallet key unavailable: \(error.localizedDescription)" }
    }

    private func retryOp(_ opID: String) async {
        let dir = dataDir
        await runFFI {
            struct P: Encodable { let dataDir, opId: String }
            let _: TMOp = try CloakFFI.invoke("taskmarket.retry_op", params: P(dataDir: dir, opId: opID))
            return try CloakFFI.invoke("taskmarket.snapshot", params: TMDirReq(dataDir: dir)) as TMSnapshot
        } onSuccess: { snap = $0; notice = "Reconciled action \(opID.prefix(8)) using frozen idempotency key." }
    }

    private func pollEvents() async {
        let dir = dataDir, tids = Array(Set((snap?.operations ?? []).compactMap(\.taskId)))
        await runFFI {
            struct P: Encodable { let dataDir: String; let trackedTaskIds: [String] }
            return try CloakFFI.invoke("taskmarket.poll_events", params: P(dataDir: dir, trackedTaskIds: tids)) as TMPollRes
        } onSuccess: { snap = $0.snapshot; notice = "Polled HTTP event feed: \($0.added.count) new event(s)." }
    }

    private func runFFI<T: Sendable>(_ work: @escaping @Sendable () throws -> T, onSuccess: @MainActor (T) async -> Void) async {
        busy = true; errorText = nil; defer { busy = false }
        do { await onSuccess(try await Task.detached(priority: .userInitiated) { try work() }.value) }
        catch { errorText = error.localizedDescription }
    }

    private func nonEmpty(_ s: String) -> String? { let t = s.trimmingCharacters(in: .whitespaces); return t.isEmpty ? nil : t }
    private func parseMicro(_ s: String) -> UInt64 { UInt64(((Double(s.trimmingCharacters(in: .whitespaces)) ?? 0) * 1_000_000).rounded()) }
    private func formatMicro(_ v: UInt64) -> String { ArcUSDC(microUnits: v).formattedUSD }
    private func jsonString(_ s: String) -> String { (try? String(data: JSONEncoder().encode(s), encoding: .utf8)) ?? "\"\"" }
    private func phaseTone(_ p: String) -> Tone { switch p { case "completed": .ready; case "reconciling": .attention; case "failed", "cancelled": .blocked; case "prepared", "approved": .working; default: .off } }
    private func trackTone(_ t: String) -> Tone { switch t { case "confirmed": .ready; case "pending": .working; case "uncertain": .attention; case "failed": .blocked; default: .off } }
}
