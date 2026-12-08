import AppKit
import CloakChat
import CloakControl
#if DARKBLOOM
import CloakDarkbloom
#endif
import CloakFFI
import CloakSupervisor
import LocalAuthentication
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
                tabButton(.darkbloom, symbol: "bolt.fill", axID: "cloak.localWork.tab.darkbloom")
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
                tabButton(.taskmarket, symbol: "briefcase.fill", axID: "cloak.localWork.tab.taskmarket")
            }
            .padding(.horizontal, 16).padding(.vertical, 10).frame(maxWidth: .infinity)
            Divider()
        }
    }

    private func tabButton(_ tab: LocalWorkTab, symbol: String, axID: String) -> some View {
        let active = selection == tab
        return Button { selection = tab } label: {
            Label(tab.rawValue, systemImage: symbol)
                .font(.callout.weight(active ? .semibold : .medium)).padding(.horizontal, 12).padding(.vertical, 5)
                .background(active ? Color.accentColor : Color.primary.opacity(0.08), in: Capsule())
                .foregroundStyle(active ? Color.white : Color.primary)
        }
        .buttonStyle(.plain).accessibilityIdentifier(axID).accessibilityAddTraits(active ? .isSelected : [])
    }
}

// MARK: - Taskmarket FFI DTOs

private struct TMSnapshot: Codable, Sendable {
    let config: TMConfig; let networkGate: TMGate; let capabilities: TMCaps; let walletStatus: TMWalletStatus?
    let operations: [TMOp]; let artifacts: [TMArtifact]; let events: [TMEvent]; let lastSpendPersistenceError: String?
    let modelLeaderboard: [TMModelTrack]; let playbookCount: Int
}
private struct TMWalletStatus: Codable, Sendable {
    let configured, keyStoredInVault, dedicatedTaskmarketWallet: Bool
    let walletAddress: String?; let secretBacking: String
}
private struct TMConfig: Codable, Sendable {
    let enabled, paused, requireTor, requireBiometricOnFinancialOps: Bool
    let adapter, baseUrl, securityProfile, computePolicy: String
    let chainId: UInt64; let torSocksPort: UInt16?; let wallet: TMWallet; let grant: TMGrant; let withdrawalPins: [String: TMPin]
    let bundledCliPath, bundledCliWalletDir: String?
}
private struct TMSubmissionSummary: Codable, Identifiable, Sendable {
    let submissionId, workerAddress, status, submittedAt: String?; let artifactCount: Int?
    var id: String { submissionId ?? "\(workerAddress ?? "sub")-\(submittedAt ?? "")" }
}
private struct TMSubmissionsRes: Codable, Sendable { let taskId: String; let count: Int; let submissions: [TMSubmissionSummary] }
private struct TMManifestArtifact: Codable, Identifiable, Sendable {
    let key, fileName, mimeType, role, sha256: String?; let sizeBytes: UInt64?; let hasSha256: Bool
    var id: String { key ?? fileName ?? sha256 ?? "art" }
}
private struct TMSubmissionManifest: Codable, Sendable {
    let taskId, submissionId: String; let artifacts: [TMManifestArtifact]; let allArtifactsHaveSha256: Bool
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
    let approvedByHuman, biometricVerified: Bool; let paymentOutcome, taskActionOutcome, indexingOutcome, refundOutcome: String
    var id: String { opId }
}
private struct TMCheckResult: Codable, Identifiable, Sendable { let check, status, detail: String; var id: String { "\(check)-\(detail)" } }
private struct TMCheckReport: Codable, Sendable { let passed, hasUnsupported: Bool; let results: [TMCheckResult] }
private struct TMLeakScan: Codable, Sendable { let passed: Bool; let secretCount, piiCount: Int; let findings: [String] }
private struct TMArtifact: Codable, Identifiable, Sendable {
    let artifactId, taskId, fileName, mimeType, role, frozenSha256, verificationLevel: String
    let sizeBytes: UInt64; let checkReport: TMCheckReport; let leakScan: TMLeakScan; let uploadedKey: String?; var id: String { artifactId }
}
private struct TMEvent: Codable, Identifiable, Sendable { let id, kind: String; let taskId, address, createdAt: String?; let chainId: UInt64? }
private struct TMVerifyRes: Codable, Sendable { let verified: Bool; let pinnedAddress, reason: String? }
private struct TMPollRes: Codable, Sendable { let added: [TMEvent]; let snapshot: TMSnapshot }
private struct TMDirReq: Encodable { let dataDir: String }
private struct TMBriefSafety: Codable, Sendable { let flagged: Bool; let riskLevel: String; let reasons: [String] }
private struct TMEligibility: Codable, Sendable { let eligible: Bool; let reasons: [String] }
private struct TMSettlement: Codable, Sendable {
    let requester, requesterDisplayName, requesterActorType, rejectOutcome, escrowTxHash: String?
    let reviewWindowSecs, decisionWindowSecs, maxRevisions, rejectFeeBps, releaseGraceBps: UInt64?
    let releaseAllowed: Bool?; let webUrl: String
}
private struct TMRichTaskSummary: Codable, Identifiable, Sendable {
    let id: String; let referenceCode, category, mode, status, phase, claimedBy: String?
    let title, descriptionPreview: String; let chainId: UInt64?; let tags: [String]
    let rewardMicroUsd, netRewardMicroUsd, platformFeeBps, evaluatorFeeBps: UInt64
    let estimatedWorkerUsdBonus, estimatedWorkerDreamsBonus: UInt64; let hasSponsoredRewards: Bool
    let submissionCount, pitchCount, auctionBidCount, awardCount: UInt64
    let currentAuctionPrice: UInt64?; let submissionWindowOpen: Bool; let expiryRemainingSecs: Int64?
    let eligibility: TMEligibility; let settlement: TMSettlement; let briefSafety: TMBriefSafety
}
private struct TMTaskCheckSpec: Codable, Identifiable, Sendable {
    let kind: String; let keys, expectedHeaders: [String]?; let minRows, maxRows: Int?; let minBytes, maxBytes: UInt64?; let command: String?
    var id: String { "\(kind)-\(command ?? keys?.joined() ?? expectedHeaders?.joined() ?? "")-\(minRows ?? 0)-\(maxBytes ?? 0)" }
    var summaryLine: String {
        switch kind {
        case "jsonRequiredKeys": "JSON required keys: \((keys ?? []).joined(separator: ", "))"
        case "csvNormalized": "Normalized CSV (\((expectedHeaders ?? []).joined(separator: ", ")))"
        case "rowCountRange": "Rows: \(minRows ?? 0)...\(maxRows ?? 0)"
        case "fileSizeBounds": "File size: \(minBytes ?? 0)...\(maxBytes ?? 0) B"
        case "commandCheck": "Command (blocked — no host shell): \(command ?? "")"
        default: kind
        }
    }
}
private struct TMRichTaskDetail: Decodable, Identifiable, Sendable {
    let summary: TMRichTaskSummary; let description: String; let feedback, metricDescription, metricTarget: String?
    let checks: [TMTaskCheckSpec]; let pendingActions: [String]
    var id: String { summary.id }
    private enum CodingKeys: String, CodingKey { case description, feedback, checks, metricDescription, metricTarget, pendingActions }
    init(from decoder: Decoder) throws {
        summary = try TMRichTaskSummary(from: decoder)
        let c = try decoder.container(keyedBy: CodingKeys.self)
        description = try c.decodeIfPresent(String.self, forKey: .description) ?? ""
        feedback = try c.decodeIfPresent(String.self, forKey: .feedback)
        checks = try c.decodeIfPresent([TMTaskCheckSpec].self, forKey: .checks) ?? []
        metricDescription = try c.decodeIfPresent(String.self, forKey: .metricDescription)
        metricTarget = try c.decodeIfPresent(String.self, forKey: .metricTarget)
        pendingActions = try c.decodeIfPresent([String].self, forKey: .pendingActions) ?? []
    }
}
private struct TMWalletBalance: Codable, Sendable {
    let chainId: UInt64; let walletAddress, nativeSymbol, nativeWei, stableSymbol: String
    let stableMicroUsd: UInt64; let rpcError: String?
}
private struct TMIsolatedWorkspace: Codable, Sendable { let taskId, workspacePath, briefPath, checksPath, promptSeed: String }
private struct TMModelRec: Codable, Sendable {
    let category, modelId, rationale: String; let adapterId, missingCapability: String?
    let estimatedComputeCostUsd: Double; let estimatedLatencySecs: UInt64; let fitsHardware, installed: Bool
}
private struct TMPlaybookEntry: Codable, Identifiable, Sendable {
    let id, taskId, category, modelId, winningNotes, recordedAt: String; let tags: [String]; let adapterId: String?
    let accepted: Bool; let rating: Int; let netRewardMicroUsd, bonusMicroUsd, cloudSpendMicroUsd, feesMicroUsd, computeSecs: UInt64
    let trueNetProfitMicroUsd: Int64
}
private struct TMModelTrack: Codable, Identifiable, Sendable {
    let modelId, category: String; let adapterId: String?; let attempts, accepted: UInt64
    let acceptRatePct, avgRating, netUsdPerHour: Double; let totalNetProfitMicroUsd: Int64
    var id: String { "\(modelId)|\(adapterId ?? "")|\(category)" }
}
private struct TMMatchPlaybookRes: Codable, Sendable { let matches: [TMPlaybookEntry]; let leaderboard: [TMModelTrack] }
private struct TMExportLoraRes: Codable, Sendable { let outputPath: String; let exportedCount: Int }
private struct TMRecordOutcomeRes: Codable, Sendable { let entry: TMPlaybookEntry; let leaderboard: [TMModelTrack]; let playbookCount: Int }
private struct TMInspectState: Identifiable, Sendable {
    let detail: TMRichTaskDetail; let rawJSON: String; let recommendation: TMModelRec?; let playbookMatches: [TMPlaybookEntry]
    var id: String { detail.id }
}

// MARK: - Native Taskmarket Workspace

struct TaskmarketView: View {
    @Bindable var settings: AppSettings
    let supervisor: Supervisor

    @State private var snap: TMSnapshot?
    @State private var walletBalance: TMWalletBalance?
    @State private var busy = false
    @State private var notice: String?
    @State private var errorText: String?
    @State private var torPortText = ""
    @State private var feeCapUSD = "0.50"
    @State private var grantExpiryHours = "24"
    @State private var pinAddressText = ""
    @State private var pinVerifyNote: String?
    @State private var browseModeFilter = "claim"
    @State private var browseTasks: [TMRichTaskSummary] = []
    @State private var browseRawById: [String: String] = [:]
    @State private var recommendations: [String: TMModelRec] = [:]
    @State private var inspectedTask: TMInspectState?
    @State private var showImportWallet = false
    @State private var importKeyHex = ""
    @State private var cliPathText = ""
    @State private var cliWalletDirText = ""
    @State private var showPostTask = false
    @State private var postDescription = ""
    @State private var postRewardUSD = "1.00"
    @State private var postFeeUSD = "0.05"
    @State private var postDurationHours = "24"
    @State private var postTags = "data-cleaning, json-extraction"
    @State private var postChainID: UInt64 = 84532
    @State private var postMode = "claim"
    @State private var postTermsPreset = "standard"
    @State private var showReviewSubmissions = false
    @State private var reviewTaskID = ""
    @State private var reviewSubmissions: [TMSubmissionSummary] = []
    @State private var selectedSubmission: TMSubmissionSummary?
    @State private var reviewedManifest: TMSubmissionManifest?
    @State private var reviewEscrowUSD = "1.00"
    @State private var reviewFeeUSD = "0.05"
    @State private var reviewFeedback = ""
    @State private var actionKind = "claimTask"
    @State private var actionTaskID = ""
    @State private var actionWorker = ""
    @State private var actionArtifactID = ""
    @State private var actionEscrowUSD = "0.00"
    @State private var actionFeeUSD = "0.05"
    @State private var stageTaskID = ""
    @State private var stageCheckKind = "nonEmptyText"
    @State private var pendingApproval: TMOp?
    @State private var outcomeTaskID = ""
    @State private var outcomeCategory = "json-extraction"
    @State private var outcomeTags = ""
    @State private var outcomeModelID = "inkling-mini-ora-2.6bpw"
    @State private var outcomeAdapterID = ""
    @State private var outcomeAccepted = true
    @State private var outcomeRating = "90"
    @State private var outcomeNetUSD = "1.00"
    @State private var outcomeBonusUSD = "0.00"
    @State private var outcomeCloudUSD = "0.00"
    @State private var outcomeFeesUSD = "0.02"
    @State private var outcomeSecs = "60"
    @State private var outcomeNotes = ""

    private var dataDir: String { Launch.layout.support.path }
    private var chains: [(UInt64, String)] { [(84532, "Base Sepolia (84532 · Test Default)"), (8453, "Base (8453)"), (4217, "Tempo (4217)")] }
    private var hostRamGiB: UInt64 { max(1, UInt64(ProcessInfo.processInfo.physicalMemory / (1024 * 1024 * 1024))) }
    private var installedModelIDs: [String] { (AppDelegate.current?.downloads ?? []).filter { $0.state == .installed }.map(\.model.name) }
    private var interruptedOps: [TMOp] { (snap?.operations ?? []).filter { ["reconciling", "dispatched", "paymentSigned"].contains($0.phase) } }
    private var vaultWalletSealed: Bool { snap?.walletStatus?.keyStoredInVault == true }
    private var walletAddr: String? { snap?.walletStatus?.walletAddress ?? snap?.config.wallet.walletAddress }

    var body: some View {
        Form {
            if !interruptedOps.isEmpty { recoveryBannerSection }
            headerAndGateSection
            grantsAndGuardrailsSection
            browseAndActionsSection
            playbookSection
            journalSection
            eventsSection
        }
        .formStyle(.grouped).scrollContentBackground(.hidden).contentMargins(.top, 8, for: .scrollContent).textSelection(.enabled)
        .task {
            if let cur = settings.answerModel, !cur.isEmpty { outcomeModelID = cur }
            await syncProfileAndLoad()
        }
        .onChange(of: settings.securityProfile) { _, _ in Task { await syncProfileAndLoad() } }
        .onChange(of: supervisor.torSocket) { _, _ in Task { await syncProfileAndLoad() } }
        .sheet(item: $pendingApproval) { approvalSheet($0) }
        .sheet(item: $inspectedTask) { taskInspectorSheet($0) }
        .sheet(isPresented: $showPostTask) { postTaskSheet }
        .sheet(isPresented: $showReviewSubmissions) { reviewSubmissionsSheet }
    }

    private var recoveryBannerSection: some View {
        Section {
            VStack(alignment: .leading, spacing: 8) {
                Label("Interrupted Operation Auto-Recovery (\(interruptedOps.count))", systemImage: "exclamationmark.triangle.fill")
                    .font(.callout.weight(.semibold)).foregroundStyle(.orange)
                ForEach(interruptedOps) { op in
                    VStack(alignment: .leading, spacing: 6) {
                        HStack(spacing: 6) {
                            Text(op.approvalSummary).font(.callout.weight(.medium))
                            StatusPill(op.phase, .attention)
                            Spacer()
                            Text("Key \(op.idempotencyKey.prefix(12))…").font(.caption2.monospaced()).foregroundStyle(.secondary)
                        }
                        Text(op.userMessage ?? "The payment may have completed. Cloak is checking this action before trying again.")
                            .font(.caption).foregroundStyle(.secondary)
                        HStack(spacing: 6) {
                            StatusPill("Payment: \(op.paymentOutcome)", trackTone(op.paymentOutcome))
                            StatusPill("Task Action: \(op.taskActionOutcome)", trackTone(op.taskActionOutcome))
                            StatusPill("Indexing: \(op.indexingOutcome)", trackTone(op.indexingOutcome))
                            StatusPill("Refund: \(op.refundOutcome)", trackTone(op.refundOutcome))
                            Spacer()
                            Button("Resume Safely (Same Idempotency Key)") { Task { await retryOp(op.opId) } }
                                .buttonStyle(.borderedProminent).tint(.orange).controlSize(.small)
                        }
                    }
                    .padding(8).background(Color.orange.opacity(0.08), in: RoundedRectangle(cornerRadius: 8))
                }
            }
            .padding(6).background(Color.orange.opacity(0.1), in: RoundedRectangle(cornerRadius: 10))
            .overlay(RoundedRectangle(cornerRadius: 10).stroke(Color.orange.opacity(0.55), lineWidth: 1))
            .accessibilityElement(children: .contain).accessibilityIdentifier("cloak.taskmarket.recoveryBanner")
        }
    }

    private var headerAndGateSection: some View {
        Section("Security Gate, Wallet & Connection") {
            HStack(spacing: 8) {
                Text("Taskmarket").font(.headline)
                if let gate = snap?.networkGate { StatusPill(gate.allowed ? "Gate Open" : "Blocked", gate.allowed ? .ready : .blocked) }
                else { StatusPill("Loading", .working) }
                StatusPill("Compute: Local only", .ready, symbol: "lock.laptopcomputer")
                if let cid = snap?.config.chainId { StatusPill(chainBadge(cid), .working) }
                Spacer()
                if busy { ProgressView().controlSize(.small) }
                Button("Refresh") { Task { await syncProfileAndLoad() } }
                    .buttonStyle(.bordered).controlSize(.small).accessibilityIdentifier("cloak.taskmarket.refresh")
            }

            if snap?.config.requireTor == true {
                HStack(spacing: 10) {
                    Label("Tor routing is currently ON for Taskmarket (higher latency & shared-exit rate limits).", systemImage: "tortoise.fill")
                        .font(.callout).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
                    Spacer()
                    Button("Disable Tor for Taskmarket (Faster)") { Task { await patchConfig(requireTor: false) } }
                        .buttonStyle(.borderedProminent).controlSize(.small)
                        .accessibilityIdentifier("cloak.taskmarket.disableTor")
                }
                .padding(8).background(Color.orange.opacity(0.1), in: RoundedRectangle(cornerRadius: 8))
            }

            // Dedicated Vault-Sealed Taskmarket Wallet Card & Live Balance Strip
            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 8) {
                    Label("Dedicated Taskmarket Wallet", systemImage: "wallet.bifold.fill").font(.subheadline.weight(.semibold))
                    if vaultWalletSealed {
                        StatusPill("Vault-Sealed (\(snap?.walletStatus?.secretBacking ?? "Vault"))", .ready, symbol: "lock.shield.fill")
                    } else {
                        StatusPill("No Vault Key", .attention, symbol: "lock.open")
                    }
                    Spacer()
                    if !vaultWalletSealed {
                        Button("Create Dedicated Wallet") { Task { await createDedicatedWallet() } }
                            .buttonStyle(.borderedProminent).controlSize(.small)
                            .accessibilityIdentifier("cloak.taskmarket.createWallet")
                    }
                }
                if vaultWalletSealed, let addr = walletAddr {
                    HStack(spacing: 6) {
                        Text(addr).font(.caption.monospaced()).lineLimit(1).truncationMode(.middle)
                        CopyButton(text: addr)
                        Spacer()
                        if let bal = walletBalance {
                            StatusPill("\(formatWei(bal.nativeWei)) \(bal.nativeSymbol)", .ready, symbol: "fuelpump")
                            StatusPill("\(formatMicro(bal.stableMicroUsd)) \(bal.stableSymbol)", bal.stableMicroUsd > 0 ? .ready : .attention, symbol: "dollarsign.circle")
                        } else { Text("Balance not fetched").font(.caption).foregroundStyle(.secondary) }
                        Button("Refresh") { Task { await refreshWalletBalance() } }
                            .buttonStyle(.bordered).controlSize(.small).accessibilityIdentifier("cloak.taskmarket.refreshBalance")
                        Button("Fund Wallet") { AppDelegate.current?.showShieldedWallet() }
                            .buttonStyle(.borderedProminent).controlSize(.small).accessibilityIdentifier("cloak.taskmarket.fundWallet")
                    }
                    if let err = walletBalance?.rpcError { Text(err).font(.caption2).foregroundStyle(.orange).lineLimit(1) }
                } else {
                    Text("Create a dedicated wallet sealed in Cloak's vault. Zero raw private keys are entered or exposed when executing paid actions.")
                        .font(.caption).foregroundStyle(.secondary)
                    DisclosureGroup("Import Key into Vault…", isExpanded: $showImportWallet) {
                        HStack(spacing: 8) {
                            SecureField("0x… 64-hex private key (cleared immediately)", text: $importKeyHex).textFieldStyle(.roundedBorder)
                            Button("Import & Seal") { Task { await importDedicatedWallet() } }
                                .buttonStyle(.borderedProminent).controlSize(.small)
                                .disabled(importKeyHex.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                        }.padding(.top, 4)
                    }.font(.caption)
                }
            }
            .padding(10).background(Color.primary.opacity(0.03), in: RoundedRectangle(cornerRadius: 8))
            .overlay(RoundedRectangle(cornerRadius: 8).stroke(vaultWalletSealed ? Color.green.opacity(0.3) : Color.orange.opacity(0.4), lineWidth: 1))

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
                    Text("Direct API (Recommended)").tag("directApi"); Text("Bundled CLI").tag("bundledCli")
                }.pickerStyle(.segmented).labelsHidden().frame(width: 280).accessibilityIdentifier("cloak.taskmarket.adapterPicker")
            }
            if snap?.config.adapter == "bundledCli" {
                VStack(alignment: .leading, spacing: 6) {
                    HStack(spacing: 8) {
                        TextField("Bundled CLI path", text: $cliPathText, prompt: Text("CLI path (e.g. /usr/local/bin/taskmarket)")).labelsHidden().textFieldStyle(.roundedBorder)
                        TextField("CLI wallet dir", text: $cliWalletDirText, prompt: Text("Wallet dir (outside workspaces/)")).labelsHidden().textFieldStyle(.roundedBorder)
                        Button("Save CLI Paths") { Task { await patchConfig(bundledCliPath: nonEmpty(cliPathText), bundledCliWalletDir: nonEmpty(cliWalletDirText)) } }
                            .buttonStyle(.bordered).controlSize(.small).fixedSize()
                    }
                    Label("Isolation rule: bundledCliWalletDir must stay strictly outside workspaces/ so isolated worker sandboxes never see wallet files.", systemImage: "lock.shield")
                        .font(.caption2).foregroundStyle(cliWalletDirText.lowercased().contains("workspaces") ? .red : .secondary)
                }
            }
            LabeledContent("Network Profile") {
                Picker("Network", selection: Binding(get: { snap?.config.chainId ?? 84532 }, set: { v in Task { await patchConfig(chainId: v); await refreshWalletBalance() } })) {
                    ForEach(chains, id: \.0) { Text($0.1).tag($0.0) }
                }.labelsHidden().frame(width: 268)
            }
            Toggle(isOn: Binding(
                get: { snap?.config.requireTor ?? false },
                set: { v in
                    var port = UInt16(torPortText.trimmingCharacters(in: .whitespaces))
                    if v && port == nil { torPortText = "9050"; port = 9050 }
                    Task { await patchConfig(requireTor: v, torSocksPort: v ? port : nil) }
                }
            )) {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Require Isolated Tor Circuit (no direct fallback)")
                    Text("Off by default for lower latency and avoiding shared-exit rate limits. All modes (PrivateCloud) is still required.").font(.caption).foregroundStyle(.secondary)
                }
            }
            .accessibilityIdentifier("cloak.taskmarket.toggleTor")

            LabeledContent("Loopback Tor SOCKS5 Port") {
                HStack(spacing: 6) {
                    TextField("Tor Port", text: $torPortText, prompt: Text("e.g. 9050")).labelsHidden().textFieldStyle(.roundedBorder).frame(width: 100)
                        .accessibilityIdentifier("cloak.taskmarket.torPortInput")
                    Button("Apply") { Task { await patchConfig(torSocksPort: UInt16(torPortText.trimmingCharacters(in: .whitespaces))) } }
                        .buttonStyle(.bordered).controlSize(.small).accessibilityIdentifier("cloak.taskmarket.torPortApply")
                    StatusPill(supervisor.torSocket != nil ? "Cloak Tor Up" : "Cloak Tor Off", supervisor.torSocket != nil ? .ready : .off)
                }
            }
        }
    }

    private var grantsAndGuardrailsSection: some View {
        Section("Supervised Grants & Safety Guardrails") {
            Toggle("Enable Taskmarket", isOn: Binding(get: { snap?.config.enabled ?? false }, set: { v in Task { await patchConfig(enabled: v) } }))
                .accessibilityIdentifier("cloak.taskmarket.toggleEnabled")
            Toggle(isOn: Binding(get: { snap?.config.paused ?? false }, set: { v in Task { await patchConfig(paused: v) } })) {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Pause Earning")
                    Text("Stops new claims without cancelling active commitments or discarding unresolved payments.").font(.caption).foregroundStyle(.secondary)
                }
            }
            .accessibilityIdentifier("cloak.taskmarket.togglePaused")
            Toggle(isOn: Binding(get: { snap?.config.requireBiometricOnFinancialOps ?? true }, set: { v in Task { await patchConfig(requireBiometricOnFinancialOps: v) } })) {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Require Touch ID / Device Auth on Financial Actions")
                    Text("Gates create, submit, accept, and withdrawal approvals with macOS biometric or password authentication.").font(.caption).foregroundStyle(.secondary)
                }
            }
            .accessibilityIdentifier("cloak.taskmarket.toggleBiometric")

            LabeledContent {
                HStack(spacing: 6) {
                    TextField("USD", text: $feeCapUSD, prompt: Text("0.50")).labelsHidden().textFieldStyle(.roundedBorder).frame(width: 68)
                    Text("USD").font(.caption).foregroundStyle(.secondary).fixedSize()
                    TextField("Hours", text: $grantExpiryHours, prompt: Text("24")).labelsHidden().textFieldStyle(.roundedBorder).frame(width: 52)
                    Text("hrs").font(.caption).foregroundStyle(.secondary).fixedSize()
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
                    TextField("Withdrawal Pin", text: $pinAddressText, prompt: Text("0x… destination")).labelsHidden().textFieldStyle(.roundedBorder).frame(width: 190)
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
            HStack(spacing: 8) {
                Text("Public Tasks").font(.subheadline.weight(.medium))
                Picker("Mode", selection: $browseModeFilter) {
                    Text("Claim").tag("claim"); Text("All Modes").tag("")
                }.pickerStyle(.segmented).labelsHidden().frame(width: 150)
                Spacer()
                Button("Post a Task…") {
                    postChainID = snap?.config.chainId ?? 84532; showPostTask = true
                }.buttonStyle(.borderedProminent).controlSize(.small).accessibilityIdentifier("cloak.taskmarket.postTaskButton")
                Button("Review Submissions…") {
                    openReviewSubmissions(taskID: reviewTaskID, rewardMicro: nil)
                }.buttonStyle(.bordered).controlSize(.small).accessibilityIdentifier("cloak.taskmarket.reviewSubmissionsButton")
                Button("Browse Tasks") { Task { await browsePublicTasks() } }
                    .buttonStyle(.bordered).controlSize(.small)
                    .accessibilityIdentifier("cloak.taskmarket.browseButton")
            }

            ForEach(browseTasks) { t in richTaskCard(t) }

            DisclosureGroup("Stage Local Deliverable & Leak / Narrow Checks (No Host Shell)") {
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
                                leakBadge(art.leakScan)
                                StatusPill(art.verificationLevel, .working)
                            }
                            Text("Task \(art.taskId) · \(art.sizeBytes) B · sha256 \(art.frozenSha256.prefix(16))…").font(.caption.monospaced()).foregroundStyle(.secondary)
                            ForEach(art.checkReport.results) { Text("• \($0.check): \($0.status) — \($0.detail)").font(.caption2).foregroundStyle(.secondary) }
                            if !art.leakScan.findings.isEmpty {
                                Text("Leak Scan (\(art.leakScan.secretCount) secret, \(art.leakScan.piiCount) PII): \(art.leakScan.findings.joined(separator: "; "))")
                                    .font(.caption2).foregroundStyle(art.leakScan.secretCount > 0 ? .red : .orange)
                            }
                        }.padding(.vertical, 2)
                    }
                }.padding(.vertical, 4)
            }

            DisclosureGroup("Prepare Worker / Requester Operation") {
                VStack(alignment: .leading, spacing: 8) {
                    HStack(spacing: 8) {
                        Picker("Action", selection: $actionKind) {
                            Text("Claim Task").tag("claimTask"); Text("Submit Work").tag("submitWork"); Text("Accept Submission").tag("acceptSubmission")
                            Text("Request Revision").tag("requestRevision"); Text("Release Task").tag("releaseTask"); Text("Reject Delivery").tag("rejectDelivery")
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

    private func richTaskCard(_ t: TMRichTaskSummary) -> some View {
        let rec = recommendations[t.id]
        return VStack(alignment: .leading, spacing: 6) {
            HStack(alignment: .top, spacing: 6) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(t.title).font(.callout.weight(.semibold))
                    Text("\(t.referenceCode ?? t.id) · \(t.category ?? "general") · \(t.status ?? "open")")
                        .font(.caption).foregroundStyle(.secondary)
                }
                Spacer()
                StatusPill(t.eligibility.eligible ? "Eligible" : "Ineligible", t.eligibility.eligible ? .ready : .blocked)
                if t.briefSafety.flagged { StatusPill("Prompt Risk: \(t.briefSafety.riskLevel)", .blocked, symbol: "exclamationmark.shield.fill") }
            }

            HStack(spacing: 6) {
                StatusPill("Net \(formatMicro(t.netRewardMicroUsd))", .ready, symbol: "dollarsign.circle")
                if t.estimatedWorkerUsdBonus > 0 { StatusPill("+\(formatMicro(t.estimatedWorkerUsdBonus)) Bonus", .working) }
                if t.estimatedWorkerDreamsBonus > 0 { StatusPill("+\(t.estimatedWorkerDreamsBonus) DREAMS", .working) }
                if t.hasSponsoredRewards { StatusPill("Sponsored", .working, symbol: "sparkles") }
                if let m = t.mode { StatusPill(m, .off) }
                if let exp = t.expiryRemainingSecs { StatusPill(formatExpiry(exp), exp > 0 ? .off : .blocked, symbol: "clock") }
            }

            HStack(spacing: 8) {
                Text("Competition: \(t.submissionCount) sub · \(t.pitchCount) pitch · \(t.auctionBidCount) bid").font(.caption).foregroundStyle(.secondary)
                let terms = settlementSummaryText(t.settlement)
                if !terms.isEmpty { Text("· \(terms)").font(.caption).foregroundStyle(.secondary).lineLimit(1) }
            }

            if !t.eligibility.eligible && !t.eligibility.reasons.isEmpty {
                Text("Blocked: \(t.eligibility.reasons.joined(separator: "; "))").font(.caption2).foregroundStyle(.orange)
            }

            if let rec {
                HStack(spacing: 6) {
                    StatusPill("Local: \(rec.modelId)\(rec.adapterId.map { " + \($0)" } ?? "")", rec.installed ? .ready : .attention, symbol: "cpu")
                    Text("\(rec.installed ? "Installed" : "Not installed") · \(rec.fitsHardware ? "Fits \(hostRamGiB) GiB" : "Low RAM") · $0 local").font(.caption2).foregroundStyle(.secondary)
                }
            }

            HStack(spacing: 6) {
                Button("Inspect Brief") { Task { await inspectTask(t.id) } }
                    .buttonStyle(.bordered).controlSize(.small).accessibilityIdentifier("cloak.taskmarket.task.\(t.id).inspect")
                Button("Work in Isolated Chat") { Task { await workInIsolatedChat(taskID: t.id, rawJSON: browseRawById[t.id]) } }
                    .buttonStyle(.borderedProminent).controlSize(.small).accessibilityIdentifier("cloak.taskmarket.task.\(t.id).workChat")
                Button("Prepare Claim") {
                    actionKind = "claimTask"; actionTaskID = t.id
                    Task { await prepareOp(kind: "claimTask", taskID: t.id, worker: walletAddr, artifactID: nil, bodyJSON: "{}", escrowMicro: 0, feeMicro: parseMicro(actionFeeUSD)) }
                }
                .buttonStyle(.bordered).controlSize(.small).disabled(!t.eligibility.eligible)
                .accessibilityIdentifier("cloak.taskmarket.task.\(t.id).claim")
                Button("Review Submissions") { openReviewSubmissions(taskID: t.id, rewardMicro: t.rewardMicroUsd) }
                    .buttonStyle(.bordered).controlSize(.small)
                if let url = URL(string: t.settlement.webUrl) {
                    Button("Open on taskmarket.dev") { NSWorkspace.shared.open(url) }.buttonStyle(.bordered).controlSize(.small)
                }
                Button("Copy Task JSON") { copyToPasteboard(browseRawById[t.id] ?? encodePrettyJSON(t), label: "Copied JSON for task \(t.id).") }
                    .buttonStyle(.bordered).controlSize(.small)
            }
        }
        .padding(.vertical, 4).accessibilityElement(children: .contain).accessibilityIdentifier("cloak.taskmarket.task.\(t.id).card")
    }

    private var playbookSection: some View {
        Section("Playbook & Local Model P&L") {
            HStack(spacing: 8) {
                StatusPill("\(snap?.playbookCount ?? 0) Playbook Entries", .working, symbol: "book.closed")
                Spacer()
                Button("Export LoRA JSONL…") { exportLoraJSONL() }
                    .buttonStyle(.bordered).controlSize(.small).accessibilityIdentifier("cloak.taskmarket.playbook.exportLora")
            }
            if let rows = snap?.modelLeaderboard, !rows.isEmpty {
                ForEach(rows) { r in
                    let avgNet = r.totalNetProfitMicroUsd / max(Int64(r.attempts), 1)
                    HStack(spacing: 8) {
                        VStack(alignment: .leading, spacing: 2) {
                            HStack(spacing: 4) {
                                Text(r.modelId).font(.callout.weight(.medium))
                                if let adp = r.adapterId, !adp.isEmpty { StatusPill(adp, .working) }
                                Text("· \(r.category)").font(.caption).foregroundStyle(.secondary)
                            }
                            Text("Accept \(String(format: "%.0f%%", r.acceptRatePct)) (\(r.accepted)/\(r.attempts)) · Avg rating \(String(format: "%.0f", r.avgRating)) · Avg net \(formatSignedMicro(avgNet))")
                                .font(.caption).foregroundStyle(.secondary)
                        }
                        Spacer()
                        VStack(alignment: .trailing, spacing: 2) {
                            Text(formatSignedMicro(r.totalNetProfitMicroUsd)).font(.callout.weight(.semibold).monospacedDigit())
                                .foregroundStyle(r.totalNetProfitMicroUsd >= 0 ? .green : .red)
                            Text(String(format: "$%.2f/hr", r.netUsdPerHour)).font(.caption2.monospacedDigit()).foregroundStyle(.secondary)
                        }
                    }.padding(.vertical, 2)
                }
            } else {
                Text("No task outcomes recorded yet. Record completed tasks below to track per-model true P&L and export LoRA SFT/DPO datasets.")
                    .font(.caption).foregroundStyle(.secondary)
            }

            DisclosureGroup("Record Task Outcome") {
                VStack(alignment: .leading, spacing: 8) {
                    HStack(spacing: 8) {
                        TextField("Task ID", text: $outcomeTaskID).textFieldStyle(.roundedBorder)
                        TextField("Category", text: $outcomeCategory).textFieldStyle(.roundedBorder)
                        TextField("Tags (comma)", text: $outcomeTags).textFieldStyle(.roundedBorder)
                    }
                    HStack(spacing: 8) {
                        TextField("Model ID", text: $outcomeModelID).textFieldStyle(.roundedBorder)
                        TextField("LoRA Adapter (optional)", text: $outcomeAdapterID).textFieldStyle(.roundedBorder)
                        Toggle("Accepted", isOn: $outcomeAccepted).toggleStyle(.checkbox)
                        TextField("Rating", text: $outcomeRating).textFieldStyle(.roundedBorder).frame(width: 55)
                    }
                    HStack(spacing: 8) {
                        TextField("Net USD", text: $outcomeNetUSD).textFieldStyle(.roundedBorder).frame(width: 72)
                        TextField("Bonus", text: $outcomeBonusUSD).textFieldStyle(.roundedBorder).frame(width: 68)
                        TextField("Cloud $", text: $outcomeCloudUSD).textFieldStyle(.roundedBorder).frame(width: 68)
                        TextField("Fees $", text: $outcomeFeesUSD).textFieldStyle(.roundedBorder).frame(width: 68)
                        TextField("Secs", text: $outcomeSecs).textFieldStyle(.roundedBorder).frame(width: 60)
                    }
                    HStack(spacing: 8) {
                        TextField("Winning / post-mortem notes (secrets scrubbed automatically)", text: $outcomeNotes).textFieldStyle(.roundedBorder)
                        Button("Record Outcome") { Task { await recordOutcome() } }
                            .buttonStyle(.borderedProminent).controlSize(.small)
                            .disabled(outcomeTaskID.trimmingCharacters(in: .whitespaces).isEmpty || outcomeModelID.trimmingCharacters(in: .whitespaces).isEmpty)
                            .accessibilityIdentifier("cloak.taskmarket.playbook.recordButton")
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
                        HStack(spacing: 6) {
                            Text(op.approvalSummary).font(.callout.weight(.medium))
                            if op.biometricVerified { StatusPill("Biometric Verified", .ready, symbol: "touchid") }
                            Spacer()
                            StatusPill(op.phase, phaseTone(op.phase))
                        }
                        Text("\(op.exactEffect) · idempotency \(op.idempotencyKey.prefix(8))… · max \(formatMicro(op.approvedMaxMicroUsd))").font(.caption).foregroundStyle(.secondary)
                        HStack(spacing: 6) {
                            StatusPill("Payment: \(op.paymentOutcome)", trackTone(op.paymentOutcome))
                            StatusPill("Action: \(op.taskActionOutcome)", trackTone(op.taskActionOutcome))
                            StatusPill("Indexing: \(op.indexingOutcome)", trackTone(op.indexingOutcome))
                            StatusPill("Refund: \(op.refundOutcome)", trackTone(op.refundOutcome))
                        }
                        if ["reconciling", "dispatched", "paymentSigned"].contains(op.phase) {
                            HStack(spacing: 8) {
                                Label(op.userMessage ?? "The payment may have completed. Cloak is checking this action before trying again.", systemImage: "arrow.triangle.2.circlepath").font(.caption).foregroundStyle(.orange)
                                Spacer()
                                Button("Resume Safely (Same Idempotency Key)") { Task { await retryOp(op.opId) } }.buttonStyle(.borderedProminent).tint(.orange).controlSize(.small)
                            }
                        } else if op.phase == "prepared" {
                            HStack(spacing: 8) {
                                Button("Review & Approve…") { pendingApproval = op }.buttonStyle(.borderedProminent).controlSize(.small)
                                if let tid = op.taskId { Button("Review Submissions") { openReviewSubmissions(taskID: tid, rewardMicro: op.escrowMicroUsd > 0 ? op.escrowMicroUsd : nil) }.buttonStyle(.bordered).controlSize(.small) }
                            }
                        } else if op.phase == "approved" {
                            HStack(spacing: 8) {
                                Button("Execute Vault-Signed Action") { Task { await executeOp(op.opId) } }.buttonStyle(.borderedProminent).controlSize(.small).disabled(!vaultWalletSealed)
                                if !vaultWalletSealed { Text("Create a vault wallet at top first.").font(.caption2).foregroundStyle(.orange) }
                                if let tid = op.taskId { Button("Review Submissions") { openReviewSubmissions(taskID: tid, rewardMicro: op.escrowMicroUsd > 0 ? op.escrowMicroUsd : nil) }.buttonStyle(.bordered).controlSize(.small) }
                            }
                        } else if let tid = op.taskId {
                            Button("Review Submissions") { openReviewSubmissions(taskID: tid, rewardMicro: op.escrowMicroUsd > 0 ? op.escrowMicroUsd : nil) }.buttonStyle(.bordered).controlSize(.small)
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
                Button("Poll Events") { Task { await pollEvents() } }
                    .buttonStyle(.bordered).controlSize(.small).accessibilityIdentifier("cloak.taskmarket.pollEvents")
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

    private func taskInspectorSheet(_ state: TMInspectState) -> some View {
        let d = state.detail, s = d.summary
        return VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 8) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(s.title).font(.title3.weight(.semibold))
                    Text("\(s.referenceCode ?? s.id) · Net \(formatMicro(s.netRewardMicroUsd)) · \(s.mode ?? "claim") · \(s.status ?? "open")")
                        .font(.caption).foregroundStyle(.secondary)
                }
                Spacer()
                StatusPill(s.eligibility.eligible ? "Eligible" : "Ineligible", s.eligibility.eligible ? .ready : .blocked)
                Button("Close") { inspectedTask = nil }.buttonStyle(.bordered).controlSize(.small)
            }

            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    if s.briefSafety.flagged {
                        VStack(alignment: .leading, spacing: 4) {
                            Label("Prompt-Injection Risk (\(s.briefSafety.riskLevel.uppercased()))", systemImage: "exclamationmark.shield.fill")
                                .font(.callout.weight(.semibold)).foregroundStyle(.red)
                            Text(s.briefSafety.reasons.joined(separator: " • ")).font(.caption).foregroundStyle(.red)
                        }
                        .padding(10).frame(maxWidth: .infinity, alignment: .leading)
                        .background(Color.red.opacity(0.12), in: RoundedRectangle(cornerRadius: 8))
                    }

                    VStack(alignment: .leading, spacing: 6) {
                        HStack {
                            Label("UNTRUSTED EXTERNAL TASK BRIEF", systemImage: "shield.lefthalf.filled")
                                .font(.caption.weight(.bold)).foregroundStyle(.orange)
                            Spacer()
                            Text("Data only — never grants wallet, approval, or shell authority").font(.caption2).foregroundStyle(.secondary)
                        }
                        Text(d.description.isEmpty ? "(No description provided)" : d.description)
                            .font(.callout).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
                        if let fb = d.feedback, !fb.isEmpty {
                            Divider()
                            Text("Feedback: \(fb)").font(.caption).foregroundStyle(.secondary)
                        }
                    }
                    .padding(10).background(Color.primary.opacity(0.03), in: RoundedRectangle(cornerRadius: 8))
                    .overlay(RoundedRectangle(cornerRadius: 8).stroke(s.briefSafety.flagged ? Color.red.opacity(0.6) : Color.orange.opacity(0.5), lineWidth: 1.5))

                    if let m = d.metricDescription {
                        LabeledContent("Metric", value: d.metricTarget.map { "\(m) (Target: \($0))" } ?? m).font(.caption)
                    }

                    GroupBox("Settlement & Escrow") {
                        VStack(alignment: .leading, spacing: 4) {
                            Text(settlementSummaryText(s.settlement).isEmpty ? "Standard Taskmarket settlement terms" : settlementSummaryText(s.settlement)).font(.caption)
                            if let tx = s.settlement.escrowTxHash {
                                HStack(spacing: 6) {
                                    Text("Escrow Tx: \(tx)").font(.caption.monospaced()).lineLimit(1).truncationMode(.middle)
                                    CopyButton(text: tx)
                                }
                            }
                            if !s.eligibility.reasons.isEmpty {
                                Text("Eligibility Notes: \(s.eligibility.reasons.joined(separator: "; "))").font(.caption).foregroundStyle(.orange)
                            }
                        }.frame(maxWidth: .infinity, alignment: .leading).padding(4)
                    }

                    if !d.checks.isEmpty {
                        GroupBox("Structured Deliverable Checks") {
                            VStack(alignment: .leading, spacing: 3) {
                                ForEach(d.checks) { chk in
                                    Text("• \(chk.summaryLine)").font(.caption)
                                        .foregroundStyle(chk.kind == "commandCheck" ? .orange : .primary)
                                }
                            }.frame(maxWidth: .infinity, alignment: .leading).padding(4)
                        }
                    }

                    if !d.pendingActions.isEmpty {
                        HStack(spacing: 6) {
                            Text("Safe Pending Actions:").font(.caption.weight(.semibold))
                            ForEach(d.pendingActions, id: \.self) { act in
                                StatusPill(act, act == "unknown" ? .off : .working)
                            }
                        }
                    }

                    if let rec = state.recommendation {
                        GroupBox("Recommended Local Model / LoRA") {
                            VStack(alignment: .leading, spacing: 4) {
                                HStack(spacing: 6) {
                                    Text(rec.modelId).font(.callout.weight(.semibold))
                                    if let adp = rec.adapterId { StatusPill("LoRA: \(adp)", .working) }
                                    StatusPill(rec.installed ? "Installed" : "Not Installed", rec.installed ? .ready : .attention)
                                    StatusPill(rec.fitsHardware ? "Fits Hardware" : "Low RAM", rec.fitsHardware ? .ready : .blocked)
                                }
                                Text("\(rec.rationale) · Est. \(rec.estimatedLatencySecs)s · $\(String(format: "%.2f", rec.estimatedComputeCostUsd)) compute")
                                    .font(.caption).foregroundStyle(.secondary)
                                if let miss = rec.missingCapability { Text(miss).font(.caption).foregroundStyle(.orange) }
                            }.frame(maxWidth: .infinity, alignment: .leading).padding(4)
                        }
                    }

                    if !state.playbookMatches.isEmpty {
                        GroupBox("Matching Local Playbook Examples") {
                            VStack(alignment: .leading, spacing: 6) {
                                ForEach(state.playbookMatches) { p in
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text("\(p.modelId) · \(p.category) · Rating \(p.rating) · Net \(formatSignedMicro(p.trueNetProfitMicroUsd))")
                                            .font(.caption.weight(.semibold))
                                        Text(p.winningNotes).font(.caption2).foregroundStyle(.secondary)
                                    }
                                }
                            }.frame(maxWidth: .infinity, alignment: .leading).padding(4)
                        }
                    }
                }
            }

            Divider()
            HStack(spacing: 8) {
                Button("Work in Isolated Cloak Chat") {
                    Task { await workInIsolatedChat(taskID: s.id, rawJSON: state.rawJSON); inspectedTask = nil }
                }
                .buttonStyle(.borderedProminent).accessibilityIdentifier("cloak.taskmarket.inspector.workChat")
                Button("Prepare Claim") {
                    actionKind = "claimTask"; actionTaskID = s.id; inspectedTask = nil
                    Task { await prepareOp(kind: "claimTask", taskID: s.id, worker: walletAddr, artifactID: nil, bodyJSON: "{}", escrowMicro: 0, feeMicro: parseMicro(actionFeeUSD)) }
                }
                .buttonStyle(.bordered).disabled(!s.eligibility.eligible).accessibilityIdentifier("cloak.taskmarket.inspector.claim")
                Button("Review Submissions") {
                    inspectedTask = nil
                    Task { try? await Task.sleep(for: .milliseconds(60)); openReviewSubmissions(taskID: s.id, rewardMicro: s.rewardMicroUsd) }
                }.buttonStyle(.bordered)
                Spacer()
                Button("Copy Task JSON") { copyToPasteboard(state.rawJSON, label: "Copied full task JSON.") }
                    .buttonStyle(.bordered).accessibilityIdentifier("cloak.taskmarket.inspector.copyJson")
                if let url = URL(string: s.settlement.webUrl) {
                    Button("Open on taskmarket.dev") { NSWorkspace.shared.open(url) }.buttonStyle(.bordered)
                }
            }
        }
        .padding(20).frame(minWidth: 640, minHeight: 540)
    }

    private var postTaskSheet: some View {
        let rewardMicro = parseMicro(postRewardUSD), feeMicro = parseMicro(postFeeUSD)
        let durSecs = UInt64(max(1.0, (Double(postDurationHours.trimmingCharacters(in: .whitespaces)) ?? 24) * 3600).rounded())
        let tags = postTags.split(separator: ",").map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }
        return VStack(alignment: .leading, spacing: 12) {
            HStack {
                Text("Post a Taskmarket Task").font(.title3.weight(.semibold))
                Spacer()
                Button("Close") { showPostTask = false }.buttonStyle(.bordered).controlSize(.small)
            }
            Text("Description (live POST /tasks schema)").font(.caption.weight(.semibold)).foregroundStyle(.secondary)
            TextEditor(text: $postDescription).font(.callout).frame(minHeight: 96)
                .overlay(RoundedRectangle(cornerRadius: 6).stroke(Color.secondary.opacity(0.25)))
            HStack(spacing: 10) {
                LabeledContent("Reward (USDC)") { TextField("1.00", text: $postRewardUSD).textFieldStyle(.roundedBorder).frame(width: 90) }
                LabeledContent("Fee Ceiling (USDC)") { TextField("0.05", text: $postFeeUSD).textFieldStyle(.roundedBorder).frame(width: 80) }
                LabeledContent("Duration (hrs)") { TextField("24", text: $postDurationHours).textFieldStyle(.roundedBorder).frame(width: 70) }
            }
            LabeledContent("Tags (comma-separated)") { TextField("data-cleaning, json-extraction", text: $postTags).textFieldStyle(.roundedBorder) }
            HStack(spacing: 12) {
                LabeledContent("Chain") {
                    Picker("Chain", selection: $postChainID) { ForEach(chains, id: \.0) { Text($0.1).tag($0.0) } }.labelsHidden().frame(width: 268)
                }
                LabeledContent("Mode") {
                    Picker("Mode", selection: $postMode) { Text("claim").tag("claim"); Text("bounty").tag("bounty") }.labelsHidden().frame(width: 96)
                }
                LabeledContent("Terms Preset") {
                    Picker("Terms", selection: $postTermsPreset) { Text("standard").tag("standard"); Text("strict").tag("strict") }.labelsHidden().frame(width: 105)
                }
            }
            Text("Payload preview: reward \(rewardMicro) micro-USD · duration \(durSecs)s · \(tags.count) tag(s). Approval opens the native Touch ID + x402 v2 EIP-3009 payment sheet.")
                .font(.caption).foregroundStyle(.secondary)
            if !vaultWalletSealed {
                Label("Create a dedicated vault wallet before executing payment.", systemImage: "exclamationmark.triangle.fill").font(.caption).foregroundStyle(.orange)
            }
            Spacer()
            HStack {
                Button("Cancel") { showPostTask = false }.buttonStyle(.bordered)
                Spacer()
                Button("Prepare & Review Approval…") {
                    struct Body: Encodable { let description, reward, mode, termsPreset: String; let duration, chainId: UInt64; let tags: [String] }
                    let desc = postDescription.trimmingCharacters(in: .whitespacesAndNewlines)
                    let payload = Body(description: desc, reward: String(rewardMicro), mode: postMode, termsPreset: postTermsPreset, duration: durSecs, chainId: postChainID, tags: tags.isEmpty ? ["general"] : tags)
                    let bodyJSON = (try? String(data: JSONEncoder().encode(payload), encoding: .utf8)) ?? "{}"
                    showPostTask = false
                    Task {
                        if snap?.config.chainId != postChainID { await patchConfig(chainId: postChainID) }
                        try? await Task.sleep(for: .milliseconds(60))
                        await prepareOp(kind: "createTask", taskID: nil, worker: nil, submissionID: nil, artifactID: nil, bodyJSON: bodyJSON, escrowMicro: rewardMicro, feeMicro: feeMicro)
                    }
                }
                .buttonStyle(.borderedProminent)
                .disabled(postDescription.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || rewardMicro == 0)
            }
        }
        .padding(20).frame(minWidth: 620, minHeight: 400)
        .accessibilityElement(children: .contain).accessibilityIdentifier("cloak.taskmarket.postTask")
    }

    private var reviewSubmissionsSheet: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 8) {
                Text("Review Submissions & Settle").font(.title3.weight(.semibold))
                Spacer()
                Button("Close") { showReviewSubmissions = false }.buttonStyle(.bordered).controlSize(.small)
            }
            HStack(spacing: 8) {
                TextField("Task ID", text: $reviewTaskID).textFieldStyle(.roundedBorder)
                Button("Load Submissions") { Task { await loadSubmissions() } }
                    .buttonStyle(.borderedProminent).controlSize(.small).disabled(reviewTaskID.trimmingCharacters(in: .whitespaces).isEmpty)
            }
            if reviewSubmissions.isEmpty {
                Text("No submissions loaded yet. Enter a Task ID and click Load Submissions to inspect worker artifacts and settle.")
                    .font(.caption).foregroundStyle(.secondary)
            } else {
                ScrollView {
                    VStack(alignment: .leading, spacing: 8) {
                        ForEach(reviewSubmissions) { sub in
                            let sel = selectedSubmission?.id == sub.id
                            HStack(spacing: 8) {
                                VStack(alignment: .leading, spacing: 2) {
                                    Text("Submission \(sub.submissionId ?? "(unknown)") · \(sub.status ?? "submitted")").font(.callout.weight(.semibold))
                                    Text("Worker: \(sub.workerAddress ?? "(unknown)") · \(sub.artifactCount ?? 0) artifact(s)").font(.caption.monospaced()).foregroundStyle(.secondary)
                                }
                                Spacer()
                                Button(sel ? "Reload Manifest" : "Inspect Manifest") {
                                    selectedSubmission = sub
                                    if let sid = sub.submissionId { Task { await loadSubmissionManifest(taskID: reviewTaskID, submissionID: sid) } }
                                }.buttonStyle(.bordered).controlSize(.small)
                            }
                            .padding(8).background(sel ? Color.accentColor.opacity(0.1) : Color.primary.opacity(0.03), in: RoundedRectangle(cornerRadius: 8))
                        }
                        if let sub = selectedSubmission {
                            GroupBox("Submission Manifest & Settlement (\(sub.submissionId ?? ""))") {
                                VStack(alignment: .leading, spacing: 8) {
                                    if let w = sub.workerAddress {
                                        HStack(spacing: 6) {
                                            Text("Worker: \(w)").font(.caption.monospaced()); CopyButton(text: w)
                                        }
                                    }
                                    if let man = reviewedManifest, man.submissionId == sub.submissionId {
                                        StatusPill(man.allArtifactsHaveSha256 ? "All Artifacts SHA-256 Verified" : "Unverified / Missing SHA-256", man.allArtifactsHaveSha256 ? .ready : .attention, symbol: "checkmark.shield")
                                        ForEach(man.artifacts) { art in
                                            HStack(spacing: 6) {
                                                Text(art.fileName ?? art.key ?? "artifact").font(.caption.weight(.medium))
                                                Text("\(art.sizeBytes ?? 0) B").font(.caption2).foregroundStyle(.secondary)
                                                Text(art.sha256.map { "sha256 \($0.prefix(16))…" } ?? "no sha256").font(.caption2.monospaced()).foregroundStyle(.secondary)
                                                Spacer()
                                                StatusPill(art.hasSha256 ? "SHA-256 OK" : "Missing", art.hasSha256 ? .ready : .blocked)
                                            }
                                        }
                                    } else {
                                        Text("Click Inspect Manifest above to verify artifact names, sizes, and SHA-256 digests.").font(.caption).foregroundStyle(.secondary)
                                    }
                                    Divider()
                                    HStack(spacing: 8) {
                                        TextField("Escrow USD", text: $reviewEscrowUSD).textFieldStyle(.roundedBorder).frame(width: 90)
                                        TextField("Fee USD", text: $reviewFeeUSD).textFieldStyle(.roundedBorder).frame(width: 80)
                                        TextField("Revision / rejection feedback (optional)", text: $reviewFeedback).textFieldStyle(.roundedBorder)
                                    }
                                    HStack(spacing: 8) {
                                        let w = sub.workerAddress ?? "", sid = sub.submissionId ?? ""
                                        Button("Accept & Pay Worker") {
                                            let body = "{\"worker\":\(jsonString(w)),\"submissionId\":\(jsonString(sid))}"
                                            showReviewSubmissions = false
                                            Task {
                                                try? await Task.sleep(for: .milliseconds(60))
                                                await prepareOp(kind: "acceptSubmission", taskID: nonEmpty(reviewTaskID), worker: nonEmpty(w), submissionID: nonEmpty(sid), artifactID: nil, bodyJSON: body, escrowMicro: parseMicro(reviewEscrowUSD), feeMicro: parseMicro(reviewFeeUSD))
                                            }
                                        }.buttonStyle(.borderedProminent).disabled(w.isEmpty || sid.isEmpty)
                                        Button("Request Revision") {
                                            let body = "{\"worker\":\(jsonString(w)),\"submissionId\":\(jsonString(sid)),\"feedback\":\(jsonString(reviewFeedback))}"
                                            showReviewSubmissions = false
                                            Task {
                                                try? await Task.sleep(for: .milliseconds(60))
                                                await prepareOp(kind: "requestRevision", taskID: nonEmpty(reviewTaskID), worker: nonEmpty(w), submissionID: nonEmpty(sid), artifactID: nil, bodyJSON: body, escrowMicro: 0, feeMicro: parseMicro(reviewFeeUSD))
                                            }
                                        }.buttonStyle(.bordered).disabled(sid.isEmpty)
                                        Button("Reject Delivery") {
                                            let body = "{\"worker\":\(jsonString(w)),\"submissionId\":\(jsonString(sid)),\"reason\":\(jsonString(reviewFeedback))}"
                                            showReviewSubmissions = false
                                            Task {
                                                try? await Task.sleep(for: .milliseconds(60))
                                                await prepareOp(kind: "rejectDelivery", taskID: nonEmpty(reviewTaskID), worker: nonEmpty(w), submissionID: nonEmpty(sid), artifactID: nil, bodyJSON: body, escrowMicro: 0, feeMicro: parseMicro(reviewFeeUSD))
                                            }
                                        }.buttonStyle(.bordered).tint(.red).disabled(sid.isEmpty)
                                    }
                                }.frame(maxWidth: .infinity, alignment: .leading).padding(4)
                            }
                        }
                    }
                }
            }
            Spacer()
        }
        .padding(20).frame(minWidth: 660, minHeight: 460)
        .accessibilityElement(children: .contain).accessibilityIdentifier("cloak.taskmarket.reviewSubmissions")
    }

    private func approvalSheet(_ op: TMOp) -> some View {
        let linkedArt = op.artifactId.flatMap { aid in snap?.artifacts.first(where: { $0.artifactId == aid }) }
        let blockedByLeak = (linkedArt?.leakScan.secretCount ?? 0) > 0
        let blockedByChecks = linkedArt.map { !$0.checkReport.passed } ?? false
        let needsBio = (snap?.config.requireBiometricOnFinancialOps ?? true) && isFinancialOp(op.kind)
        return VStack(alignment: .leading, spacing: 14) {
            Text("Approve Taskmarket Action").font(.title3.weight(.semibold))
            Text(op.exactEffect).font(.headline)
            Divider()
            LabeledContent("Summary", value: op.approvalSummary)
            if let tid = op.taskId { LabeledContent("Task ID", value: tid) }
            if let w = op.workerAddress { LabeledContent("Worker", value: w) }
            if let sid = op.submissionId { LabeledContent("Reviewed Submission ID", value: sid) }
            LabeledContent("Escrow Amount", value: formatMicro(op.escrowMicroUsd))
            LabeledContent("Fee Ceiling", value: formatMicro(op.feeCeilingMicroUsd))
            if !vaultWalletSealed {
                Label("No vault-sealed Taskmarket wallet yet. Click \"Create Dedicated Wallet\" at the top of Taskmarket before executing.", systemImage: "exclamationmark.triangle.fill")
                    .font(.caption).foregroundStyle(.orange)
            }
            if needsBio {
                Label("Touch ID or macOS password authentication will be requested before approving this financial action.", systemImage: "touchid")
                    .font(.caption).foregroundStyle(.blue)
            }
            if let art = linkedArt {
                LabeledContent("Frozen Artifact SHA-256", value: art.frozenSha256)
                HStack(spacing: 6) {
                    StatusPill(art.checkReport.passed ? "Checks Passed" : "Checks Failed", art.checkReport.passed ? .ready : .blocked)
                    leakBadge(art.leakScan)
                }
                if blockedByLeak {
                    Label("Approval blocked by PrivacyShield: \(art.leakScan.secretCount) secret(s) detected (\(art.leakScan.findings.joined(separator: ", "))).", systemImage: "xmark.octagon.fill")
                        .font(.caption).foregroundStyle(.red)
                } else if blockedByChecks {
                    Label("Approval blocked: staged artifact failed narrow structured checks.", systemImage: "xmark.octagon.fill")
                        .font(.caption).foregroundStyle(.red)
                }
            }
            Spacer()
            HStack {
                Button("Cancel") { pendingApproval = nil }.buttonStyle(.bordered)
                Spacer()
                Button("Approve Only") { Task { if await approveOp(op, executeAfter: false) { pendingApproval = nil } } }
                    .buttonStyle(.bordered).disabled(blockedByLeak || blockedByChecks)
                    .accessibilityIdentifier("cloak.taskmarket.approval.approveOnly")
                Button("Approve & Execute") { Task { if await approveOp(op, executeAfter: true) { pendingApproval = nil } } }
                    .buttonStyle(.borderedProminent).disabled(blockedByLeak || blockedByChecks || !vaultWalletSealed)
                    .accessibilityIdentifier("cloak.taskmarket.approval.approveExecute")
            }
        }
        .padding(20).frame(minWidth: 520, minHeight: 340)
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
            cliPathText = s.config.bundledCliPath ?? ""
            cliWalletDirText = s.config.bundledCliWalletDir ?? ""
            feeCapUSD = String(format: "%.2f", Double(s.config.grant.rollingFeeAllowanceMicroUsd) / 1_000_000)
            if s.networkGate.allowed, (s.walletStatus?.walletAddress ?? s.config.wallet.walletAddress) != nil { await refreshWalletBalance() }
        }
    }

    private func patchConfig(enabled: Bool? = nil, paused: Bool? = nil, adapter: String? = nil, chainId: UInt64? = nil, requireTor: Bool? = nil, torSocksPort: UInt16? = nil, requireBiometricOnFinancialOps: Bool? = nil, walletAddress: String? = nil, bundledCliPath: String? = nil, bundledCliWalletDir: String? = nil) async {
        let dir = dataDir
        await runFFI {
            struct P: Encodable { let dataDir: String; let enabled, paused, requireTor, requireBiometricOnFinancialOps: Bool?; let adapter, walletAddress, bundledCliPath, bundledCliWalletDir: String?; let chainId: UInt64?; let torSocksPort: UInt16? }
            return try CloakFFI.invoke("taskmarket.update_config", params: P(dataDir: dir, enabled: enabled, paused: paused, requireTor: requireTor, requireBiometricOnFinancialOps: requireBiometricOnFinancialOps, adapter: adapter, walletAddress: walletAddress, bundledCliPath: bundledCliPath, bundledCliWalletDir: bundledCliWalletDir, chainId: chainId, torSocksPort: torSocksPort)) as TMSnapshot
        } onSuccess: { snap = $0; notice = "Saved Taskmarket configuration." }
    }

    private func refreshWalletBalance() async {
        guard let addr = walletAddr, !addr.isEmpty else { return }
        let dir = dataDir, cid = snap?.config.chainId ?? 84532
        await runFFI {
            struct P: Encodable { let dataDir: String; let chainId: UInt64; let walletAddress: String }
            return try CloakFFI.invoke("taskmarket.wallet_balance", params: P(dataDir: dir, chainId: cid, walletAddress: addr)) as TMWalletBalance
        } onSuccess: { walletBalance = $0 }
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
        let dir = dataDir
        await runFFI {
            let st: TMWalletStatus = try CloakFFI.invoke("taskmarket.create_wallet", params: TMDirReq(dataDir: dir))
            return (st, try CloakFFI.invoke("taskmarket.snapshot", params: TMDirReq(dataDir: dir)) as TMSnapshot)
        } onSuccess: { st, s in
            snap = s; notice = "Created vault-sealed wallet \(st.walletAddress ?? "") (\(st.secretBacking))."
            if s.networkGate.allowed { await refreshWalletBalance() }
        }
    }

    private func importDedicatedWallet() async {
        let key = importKeyHex.trimmingCharacters(in: .whitespacesAndNewlines), dir = dataDir
        importKeyHex = ""
        guard !key.isEmpty else { return }
        await runFFI {
            struct P: Encodable { let dataDir, privateKeyHex: String }
            let st: TMWalletStatus = try CloakFFI.invoke("taskmarket.import_wallet", params: P(dataDir: dir, privateKeyHex: key))
            return (st, try CloakFFI.invoke("taskmarket.snapshot", params: TMDirReq(dataDir: dir)) as TMSnapshot)
        } onSuccess: { st, s in
            snap = s; showImportWallet = false; notice = "Sealed imported wallet \(st.walletAddress ?? "") in vault (\(st.secretBacking))."
            if s.networkGate.allowed { await refreshWalletBalance() }
        }
    }

    private func openReviewSubmissions(taskID: String, rewardMicro: UInt64?) {
        reviewTaskID = taskID; reviewSubmissions = []; selectedSubmission = nil; reviewedManifest = nil; reviewFeedback = ""
        if let r = rewardMicro, r > 0 { reviewEscrowUSD = String(format: "%.2f", Double(r) / 1_000_000) }
        showReviewSubmissions = true
        if !taskID.trimmingCharacters(in: .whitespaces).isEmpty { Task { await loadSubmissions() } }
    }

    private func loadSubmissions() async {
        let dir = dataDir, tid = reviewTaskID.trimmingCharacters(in: .whitespaces)
        guard !tid.isEmpty else { return }
        await runFFI {
            struct P: Encodable { let dataDir, taskId: String }
            return try CloakFFI.invoke("taskmarket.list_submissions", params: P(dataDir: dir, taskId: tid)) as TMSubmissionsRes
        } onSuccess: { res in
            reviewSubmissions = res.submissions; selectedSubmission = res.submissions.first; reviewedManifest = nil
            if let sid = res.submissions.first?.submissionId { await loadSubmissionManifest(taskID: tid, submissionID: sid) }
        }
    }

    private func loadSubmissionManifest(taskID: String, submissionID: String) async {
        let dir = dataDir, tid = taskID.trimmingCharacters(in: .whitespaces)
        await runFFI {
            struct P: Encodable { let dataDir, taskId, submissionId: String }
            return try CloakFFI.invoke("taskmarket.get_submission_manifest", params: P(dataDir: dir, taskId: tid, submissionId: submissionID)) as TMSubmissionManifest
        } onSuccess: { reviewedManifest = $0 }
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
        let dir = dataDir, cid = snap?.config.chainId ?? 84532, mode = browseModeFilter, ram = hostRamGiB, installed = installedModelIDs
        let modePart = mode.isEmpty ? "" : ",\"mode\":\(jsonString(mode))"
        let raw = "{\"dataDir\":\(jsonString(dir)),\"filter\":{\"chainId\":\(cid),\"status\":\"open\"\(modePart),\"limit\":20}}"
        await runFFI { () -> ([TMRichTaskSummary], [String: String], [String: TMModelRec]) in
            let data = try CloakFFI.invokeRawJSONData("taskmarket.browse_tasks", rawParamsJSON: raw)
            struct BrowseOut: Decodable { let tasks: [TMRichTaskSummary] }
            let decoded = try JSONDecoder().decode(BrowseOut.self, from: data)
            var rawMap: [String: String] = [:]
            if let root = try? JSONSerialization.jsonObject(with: data) as? [String: Any] {
                let rawRoot = root["raw"]
                let rawList = (rawRoot as? [[String: Any]]) ?? ((rawRoot as? [String: Any])?["tasks"] as? [[String: Any]]) ?? ((rawRoot as? [String: Any])?["data"] as? [[String: Any]]) ?? ((rawRoot as? [String: Any])?["items"] as? [[String: Any]]) ?? []
                for item in rawList {
                    if let id = (item["id"] as? String) ?? (item["taskId"] as? String) ?? (item["task_id"] as? String),
                       let jd = try? JSONSerialization.data(withJSONObject: item, options: [.prettyPrinted, .sortedKeys]),
                       let js = String(data: jd, encoding: .utf8) { rawMap[id] = js }
                }
            }
            struct RecP: Encodable { let dataDir: String; let rawTask: CloakFFIRawValue; let hostRamGib: UInt64; let installedModels: [String] }
            var recs: [String: TMModelRec] = [:]
            for t in decoded.tasks {
                let rj = rawMap[t.id] ?? ((try? String(data: JSONEncoder().encode(t), encoding: .utf8)) ?? "{}")
                if let r: TMModelRec = try? CloakFFI.invoke("taskmarket.recommend_model", params: RecP(dataDir: dir, rawTask: CloakFFIRawValue(rj), hostRamGib: ram, installedModels: installed)) {
                    recs[t.id] = r
                }
            }
            return (decoded.tasks, rawMap, recs)
        } onSuccess: { tasks, rawMap, recs in
            browseTasks = tasks; browseRawById = rawMap; recommendations = recs
            notice = "Loaded \(tasks.count) public task(s)."
        }
    }

    private func inspectTask(_ taskID: String) async {
        let dir = dataDir, ram = hostRamGiB, installed = installedModelIDs
        let req = "{\"dataDir\":\(jsonString(dir)),\"taskId\":\(jsonString(taskID))}"
        await runFFI { () -> TMInspectState in
            let data = try CloakFFI.invokeRawJSONData("taskmarket.get_task", rawParamsJSON: req)
            let detail = try JSONDecoder().decode(TMRichTaskDetail.self, from: data)
            let pretty = (try? JSONSerialization.jsonObject(with: data)).flatMap { try? JSONSerialization.data(withJSONObject: $0, options: [.prettyPrinted, .sortedKeys]) }.flatMap { String(data: $0, encoding: .utf8) } ?? String(decoding: data, as: UTF8.self)
            struct RecP: Encodable { let dataDir: String; let rawTask: CloakFFIRawValue; let hostRamGib: UInt64; let installedModels: [String] }
            let rec: TMModelRec? = try? CloakFFI.invoke("taskmarket.recommend_model", params: RecP(dataDir: dir, rawTask: CloakFFIRawValue(pretty), hostRamGib: ram, installedModels: installed))
            struct MatchP: Encodable { let dataDir, category: String; let tags: [String]; let limit: Int }
            let matched: TMMatchPlaybookRes? = try? CloakFFI.invoke("taskmarket.match_playbook", params: MatchP(dataDir: dir, category: detail.summary.category ?? "general", tags: detail.summary.tags, limit: 3))
            return TMInspectState(detail: detail, rawJSON: pretty, recommendation: rec, playbookMatches: matched?.matches ?? [])
        } onSuccess: { inspectedTask = $0 }
    }

    private func workInIsolatedChat(taskID: String, rawJSON: String?) async {
        let dir = dataDir
        await runFFI {
            if let rawJSON {
                struct P: Encodable { let dataDir: String; let rawTask: CloakFFIRawValue }
                return try CloakFFI.invoke("taskmarket.create_isolated_workspace", params: P(dataDir: dir, rawTask: CloakFFIRawValue(rawJSON))) as TMIsolatedWorkspace
            } else {
                struct P: Encodable { let dataDir, taskId: String }
                return try CloakFFI.invoke("taskmarket.create_isolated_workspace", params: P(dataDir: dir, taskId: taskID)) as TMIsolatedWorkspace
            }
        } onSuccess: { ws in
            notice = "Prepared isolated workspace at \(ws.workspacePath)."
            AppDelegate.current?.openLocalChatWithDraft(ws.promptSeed)
        }
    }

    private func recordOutcome() async {
        let dir = dataDir
        let tags = outcomeTags.split(separator: ",").map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }
        let tid = outcomeTaskID.trimmingCharacters(in: .whitespaces), cat = outcomeCategory.trimmingCharacters(in: .whitespaces)
        let mid = outcomeModelID.trimmingCharacters(in: .whitespaces), adp = nonEmpty(outcomeAdapterID)
        let acc = outcomeAccepted, rating = min(100, max(0, Int(outcomeRating) ?? 0))
        let net = parseMicro(outcomeNetUSD), bonus = parseMicro(outcomeBonusUSD), cloud = parseMicro(outcomeCloudUSD), fees = parseMicro(outcomeFeesUSD)
        let secs = UInt64(outcomeSecs.trimmingCharacters(in: .whitespaces)) ?? 0, notes = outcomeNotes
        await runFFI {
            struct P: Encodable {
                let dataDir, taskId, category, modelId, winningNotes: String; let tags: [String]; let adapterId: String?
                let accepted: Bool; let rating: Int; let netRewardMicroUsd, bonusMicroUsd, cloudSpendMicroUsd, feesMicroUsd, computeSecs: UInt64
            }
            let _: TMRecordOutcomeRes = try CloakFFI.invoke("taskmarket.record_outcome", params: P(dataDir: dir, taskId: tid, category: cat, modelId: mid, winningNotes: notes, tags: tags, adapterId: adp, accepted: acc, rating: rating, netRewardMicroUsd: net, bonusMicroUsd: bonus, cloudSpendMicroUsd: cloud, feesMicroUsd: fees, computeSecs: secs))
            return try CloakFFI.invoke("taskmarket.snapshot", params: TMDirReq(dataDir: dir)) as TMSnapshot
        } onSuccess: {
            snap = $0; outcomeTaskID = ""; outcomeNotes = ""
            notice = "Recorded outcome in local Taskmarket playbook."
        }
    }

    private func exportLoraJSONL() {
        let panel = NSSavePanel(); panel.nameFieldStringValue = "taskmarket-lora-training.jsonl"; panel.allowedContentTypes = [.plainText]
        guard panel.runModal() == .OK, let url = panel.url else { return }
        let dir = dataDir, outPath = url.path
        Task {
            await runFFI {
                struct P: Encodable { let dataDir, outputPath: String }
                return try CloakFFI.invoke("taskmarket.export_lora_jsonl", params: P(dataDir: dir, outputPath: outPath)) as TMExportLoraRes
            } onSuccess: { notice = "Exported \($0.exportedCount) LoRA training row(s) to \($0.outputPath)." }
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
            } onSuccess: { snap = $0; notice = "Staged, checked, and leak-scanned \(name)." }
        }
    }

    private func prepareOp(kind: String, taskID: String?, worker: String?, submissionID: String? = nil, artifactID: String?, bodyJSON: String, escrowMicro: UInt64, feeMicro: UInt64) async {
        let dir = dataDir
        await runFFI {
            struct P: Encodable { let dataDir, kind: String; let taskId, workerAddress, submissionId, artifactId: String?; let body: CloakFFIRawValue; let escrowMicroUsd, feeCeilingMicroUsd: UInt64 }
            let op: TMOp = try CloakFFI.invoke("taskmarket.prepare_op", params: P(dataDir: dir, kind: kind, taskId: taskID, workerAddress: worker, submissionId: submissionID, artifactId: artifactID, body: CloakFFIRawValue(bodyJSON), escrowMicroUsd: escrowMicro, feeCeilingMicroUsd: feeMicro))
            return (op, try CloakFFI.invoke("taskmarket.snapshot", params: TMDirReq(dataDir: dir)) as TMSnapshot)
        } onSuccess: { snap = $1; pendingApproval = $0 }
    }

    private func approveOp(_ op: TMOp, executeAfter: Bool) async -> Bool {
        var biometricVerified = false
        if (snap?.config.requireBiometricOnFinancialOps ?? true) && isFinancialOp(op.kind) {
            do {
                let ok = try await LAContext().evaluatePolicy(.deviceOwnerAuthentication, localizedReason: "Approve Taskmarket financial action: \(op.exactEffect)")
                guard ok else { errorText = "Biometric authentication did not succeed — action was NOT approved."; return false }
                biometricVerified = true
            } catch {
                errorText = "Biometric / password authentication cancelled or failed (\(error.localizedDescription)) — action was NOT approved."
                return false
            }
        }
        let dir = dataDir, opID = op.opId, artID = op.artifactId, bio = biometricVerified
        var succeeded = false
        await runFFI {
            struct P: Encodable { let dataDir, opId: String; let artifactId: String?; let biometricVerified: Bool }
            let _: TMOp = try CloakFFI.invoke("taskmarket.approve_op", params: P(dataDir: dir, opId: opID, artifactId: artID, biometricVerified: bio))
            return try CloakFFI.invoke("taskmarket.snapshot", params: TMDirReq(dataDir: dir)) as TMSnapshot
        } onSuccess: {
            snap = $0; notice = "Approved action \(opID.prefix(8))."; succeeded = true
            if executeAfter { await executeOp(opID) }
        }
        return succeeded
    }

    private func executeOp(_ opID: String) async {
        guard vaultWalletSealed else {
            errorText = "No vault-sealed Taskmarket wallet yet. Click \"Create Dedicated Wallet\" at the top of Taskmarket first."
            return
        }
        let dir = dataDir
        await runFFI {
            struct P: Encodable { let dataDir, opId: String }
            let _: TMOp = try CloakFFI.invoke("taskmarket.execute_op", params: P(dataDir: dir, opId: opID))
            return try CloakFFI.invoke("taskmarket.snapshot", params: TMDirReq(dataDir: dir)) as TMSnapshot
        } onSuccess: { snap = $0; notice = "Executed action \(opID.prefix(8)) using vault-sealed wallet." }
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

    private func leakBadge(_ scan: TMLeakScan) -> some View {
        if scan.secretCount > 0 { return StatusPill("Blocked: \(scan.secretCount) secret(s)", .blocked, symbol: "exclamationmark.shield.fill") }
        if scan.piiCount > 0 { return StatusPill("PII Warning (\(scan.piiCount))", .attention, symbol: "eye.trianglebadge.exclamationmark") }
        return StatusPill("Leak Scan Clean", .ready, symbol: "checkmark.shield.fill")
    }

    private func isFinancialOp(_ kind: String) -> Bool {
        ["createTask", "create_task", "submitWork", "submit_work", "acceptSubmission", "accept_submission", "setWithdrawalAddress", "set_withdrawal_address", "withdraw"].contains(kind)
    }
    private func chainBadge(_ cid: UInt64) -> String { switch cid { case 8453: "Base (8453)"; case 4217: "Tempo (4217)"; default: "Base Sepolia (\(cid))" } }
    private func formatWei(_ wei: String) -> String { String(format: "%.4f", (Double(wei) ?? 0) / 1e18) }
    private func formatExpiry(_ secs: Int64) -> String {
        guard secs > 0 else { return "Expired" }
        let h = secs / 3600, m = (secs % 3600) / 60
        return h >= 24 ? "\(h / 24)d \(h % 24)h left" : (h > 0 ? "\(h)h \(m)m left" : "\(max(1, m))m left")
    }
    private func settlementSummaryText(_ s: TMSettlement) -> String {
        var parts: [String] = []
        if let n = s.requesterDisplayName ?? s.requester { parts.append("Req: \(n.prefix(14))") }
        if let rw = s.reviewWindowSecs { parts.append("Review: \(max(1, rw / 3600))h") }
        if let mr = s.maxRevisions { parts.append("Rev: \(mr)") }
        if let rel = s.releaseAllowed { parts.append(rel ? "Release OK" : "No release") }
        return parts.joined(separator: " · ")
    }
    private func copyToPasteboard(_ text: String, label: String) {
        NSPasteboard.general.clearContents(); NSPasteboard.general.setString(text, forType: .string); notice = label
    }
    private func encodePrettyJSON<T: Encodable>(_ value: T) -> String {
        let enc = JSONEncoder(); enc.outputFormatting = [.prettyPrinted, .sortedKeys]
        return (try? String(data: enc.encode(value), encoding: .utf8)) ?? "{}"
    }
    private func nonEmpty(_ s: String) -> String? { let t = s.trimmingCharacters(in: .whitespaces); return t.isEmpty ? nil : t }
    private func parseMicro(_ s: String) -> UInt64 { UInt64(((Double(s.trimmingCharacters(in: .whitespaces)) ?? 0) * 1_000_000).rounded()) }
    private func formatMicro(_ v: UInt64) -> String { ArcUSDC(microUnits: v).formattedUSD }
    private func formatSignedMicro(_ v: Int64) -> String { (v < 0 ? "-" : "") + ArcUSDC(microUnits: UInt64(v.magnitude)).formattedUSD }
    private func jsonString(_ s: String) -> String { (try? String(data: JSONEncoder().encode(s), encoding: .utf8)) ?? "\"\"" }
    private func phaseTone(_ p: String) -> Tone { switch p { case "completed": .ready; case "reconciling": .attention; case "failed", "cancelled": .blocked; case "prepared", "approved": .working; default: .off } }
    private func trackTone(_ t: String) -> Tone { switch t { case "confirmed": .ready; case "pending": .working; case "uncertain": .attention; case "failed": .blocked; default: .off } }
}
