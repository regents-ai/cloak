import AppKit
import CloakChat
import CloakControl
#if DARKBLOOM
import CloakDarkbloom
#endif
import CloakFFI
import CloakSupervisor
import SwiftUI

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

// MARK: - Native Taskmarket Workspace

struct TaskmarketView: View {
    @Bindable var settings: AppSettings
    let supervisor: Supervisor
    @State private var store: TaskmarketStore

    init(settings: AppSettings, supervisor: Supervisor) {
        self.settings = settings
        self.supervisor = supervisor
        self._store = State(initialValue: TaskmarketStore(settings: settings, supervisor: supervisor))
    }

    var body: some View {
        @Bindable var store = store
        Form {
            if !store.interruptedOps.isEmpty { recoveryBannerSection }
            headerAndGateSection
            grantsAndGuardrailsSection
            browseAndActionsSection
            playbookSection
            journalSection
            eventsSection
        }
        .formStyle(.grouped).scrollContentBackground(.hidden).contentMargins(.top, 8, for: .scrollContent).textSelection(.enabled)
        .task { await store.syncProfileAndLoad() }
        .onChange(of: settings.securityProfile) { _, _ in Task { await store.syncProfileAndLoad() } }
        .onChange(of: supervisor.torSocket) { _, _ in Task { await store.syncProfileAndLoad() } }
        .sheet(item: $store.activeSheet) { sheet in
            switch sheet {
            case .approval(let op): approvalSheet(op)
            case .inspector(let state): taskInspectorSheet(state)
            case .postTask: postTaskSheet
            case .reviewSubmissions: reviewSubmissionsSheet
            case .legalConsent: legalConsentSheet
            case .recoveryCode(let info): recoveryCodeSheet(info)
            case .withdraw: withdrawSheet
            }
        }
    }

    // MARK: - Sections

    private var recoveryBannerSection: some View {
        Section {
            VStack(alignment: .leading, spacing: 8) {
                Label("Interrupted Operation Auto-Recovery (\(store.interruptedOps.count))", systemImage: "exclamationmark.triangle.fill")
                    .font(.callout.weight(.semibold)).foregroundStyle(.orange)
                ForEach(store.interruptedOps) { op in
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
                            if TaskmarketHelpers.isCancelable(op.phase) {
                                Button("Cancel") { Task { await store.cancelOp(op.opId) } }
                                    .buttonStyle(.bordered).controlSize(.small)
                            }
                            Button("Resume Safely (Same Idempotency Key)") { Task { await store.retryOp(op.opId) } }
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
        @Bindable var store = store
        return Section("Security Gate, Wallet & Connection") {
            HStack(spacing: 8) {
                Text("Taskmarket").font(.headline)
                if let gate = store.snap?.networkGate { StatusPill(gate.allowed ? "Gate Open" : "Blocked", gate.allowed ? .ready : .blocked) }
                else { StatusPill("Loading", .working) }
                StatusPill("Compute: Local only", .ready, symbol: "lock.laptopcomputer")
                StatusPill(TaskmarketNetwork.badge(for: store.activeChainID), .working)
                StatusPill(store.snap?.hasLegalReceipt == true ? "Legal Accepted" : "Legal Unaccepted", store.snap?.hasLegalReceipt == true ? .ready : .attention)
                Spacer()
                if store.isBusy { ProgressView().controlSize(.small) }
                Button("Legal Terms…") { store.openLegalConsent() }
                    .buttonStyle(.bordered).controlSize(.small).disabled(store.snap?.networkGate.allowed != true)
                    .accessibilityIdentifier("cloak.taskmarket.legalButton")
                Button("Refresh") { Task { await store.syncProfileAndLoad() } }
                    .buttonStyle(.bordered).controlSize(.small).accessibilityIdentifier("cloak.taskmarket.refresh")
            }

            if store.snap?.config.requireTor == true {
                HStack(spacing: 10) {
                    Label("Tor routing is currently ON for Taskmarket (higher latency & shared-exit rate limits).", systemImage: "tortoise.fill")
                        .font(.callout).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
                    Spacer()
                    Button("Disable Tor for Taskmarket (Faster)") { Task { await store.patchConfig(requireTor: false) } }
                        .buttonStyle(.borderedProminent).controlSize(.small)
                        .accessibilityIdentifier("cloak.taskmarket.disableTor")
                }
                .padding(8).background(Color.orange.opacity(0.1), in: RoundedRectangle(cornerRadius: 8))
            }

            // Dedicated Vault-Sealed Taskmarket Wallet Card & Live Balance Strip
            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 8) {
                    Label("Dedicated Taskmarket Wallet", systemImage: "wallet.bifold.fill").font(.subheadline.weight(.semibold))
                    if store.vaultWalletSealed {
                        StatusPill("Vault-Sealed (\(store.snap?.walletStatus?.secretBacking ?? "Vault"))", .ready, symbol: "lock.shield.fill")
                    } else {
                        StatusPill("No Vault Key", .attention, symbol: "lock.open")
                    }
                    Spacer()
                    if !store.vaultWalletSealed {
                        Button("Create Dedicated Wallet") { Task { await store.createDedicatedWallet() } }
                            .buttonStyle(.borderedProminent).controlSize(.small)
                            .accessibilityIdentifier("cloak.taskmarket.createWallet")
                    }
                }
                if store.vaultWalletSealed, let addr = store.walletAddr {
                    HStack(spacing: 6) {
                        Text(addr).font(.caption.monospaced()).lineLimit(1).truncationMode(.middle)
                        CopyButton(text: addr)
                        Spacer()
                        if let bal = store.walletBalance {
                            StatusPill("\(TaskmarketHelpers.formatWei(bal.nativeWei)) \(bal.nativeSymbol)", .ready, symbol: "fuelpump")
                            StatusPill("\(TaskmarketHelpers.formatMicro(bal.stableMicroUsd)) \(bal.stableSymbol)", bal.stableMicroUsd > 0 ? .ready : .attention, symbol: "dollarsign.circle")
                        } else {
                            Text("Balance not fetched").font(.caption).foregroundStyle(.secondary)
                        }
                        Button("Refresh") { Task { await store.refreshWalletBalance() } }
                            .buttonStyle(.bordered).controlSize(.small).accessibilityIdentifier("cloak.taskmarket.refreshBalance")
                        Button("Withdraw…") { store.activeSheet = .withdraw }
                            .buttonStyle(.bordered).controlSize(.small).disabled(store.activePin == nil)
                            .accessibilityIdentifier("cloak.taskmarket.withdrawButton")
                        Button("Fund Wallet") { AppDelegate.current?.showShieldedWallet() }
                            .buttonStyle(.borderedProminent).controlSize(.small).accessibilityIdentifier("cloak.taskmarket.fundWallet")
                    }
                    if let err = store.walletBalance?.rpcError { Text(err).font(.caption2).foregroundStyle(.orange).lineLimit(1) }
                } else {
                    Text("Create a dedicated wallet sealed in Cloak's vault. Zero raw private keys are entered or exposed when executing paid actions.")
                        .font(.caption).foregroundStyle(.secondary)
                    DisclosureGroup("Import Key into Vault…", isExpanded: $store.showImportWallet) {
                        HStack(spacing: 8) {
                            SecureField("0x… 64-hex private key (cleared immediately)", text: $store.importKeyHex).textFieldStyle(.roundedBorder)
                            Button("Import & Seal") { Task { await store.importDedicatedWallet() } }
                                .buttonStyle(.borderedProminent).controlSize(.small)
                                .disabled(store.importKeyHex.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                        }.padding(.top, 4)
                    }.font(.caption)
                }
            }
            .padding(10).background(Color.primary.opacity(0.03), in: RoundedRectangle(cornerRadius: 8))
            .overlay(RoundedRectangle(cornerRadius: 8).stroke(store.vaultWalletSealed ? Color.green.opacity(0.3) : Color.orange.opacity(0.4), lineWidth: 1))

            if settings.securityProfile != .privateCloud {
                Label("Blocked under \(settings.securityProfile.title) even over Tor: persistent wallet-linked Taskmarket traffic requires All modes (PrivateCloud).", systemImage: "hand.raised.fill")
                    .font(.callout).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
            } else if let reason = store.snap?.networkGate.reason {
                Label(reason, systemImage: "exclamationmark.triangle.fill").font(.callout).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
            }
            Text("Marketplace access never authorizes cloud inference. Worker task compute stays Local only unless you explicitly change it.").font(.caption).foregroundStyle(.secondary)

            if store.hasCorruptSpendLedger {
                HStack(spacing: 8) {
                    Label("Spend persistence halted fail-closed: \(store.snap?.lastSpendPersistenceError ?? store.snap?.spendSnapshot?.corruption?.reason ?? "Corrupt ledger quarantined")", systemImage: "xmark.octagon.fill")
                        .font(.callout).foregroundStyle(.red)
                    Spacer()
                    Button("Acknowledge & Reset Ledger") { Task { await store.resetCorruptSpendLedger() } }
                        .buttonStyle(.borderedProminent).tint(.red).controlSize(.small)
                        .accessibilityIdentifier("cloak.taskmarket.resetSpendLedger")
                }
            }
            if let notice = store.notice { Label(notice, systemImage: "checkmark.circle.fill").font(.caption).foregroundStyle(.green) }
            if let errorText = store.errorText {
                HStack(spacing: 8) {
                    Label(errorText, systemImage: "exclamationmark.triangle.fill").font(.caption).foregroundStyle(.red)
                    if store.isLegalAcceptanceError {
                        Spacer()
                        Button("Review Legal Terms…") { store.openLegalConsent() }
                            .buttonStyle(.borderedProminent).controlSize(.small)
                    }
                }
            }

            LabeledContent("Adapter") {
                Picker("Adapter", selection: Binding(get: { store.snap?.config.adapter ?? "directApi" }, set: { v in Task { await store.patchConfig(adapter: v) } })) {
                    Text("Direct API (Recommended)").tag("directApi"); Text("Bundled CLI").tag("bundledCli")
                }.pickerStyle(.segmented).labelsHidden().frame(width: 280).accessibilityIdentifier("cloak.taskmarket.adapterPicker")
            }
            if store.snap?.config.adapter == "bundledCli" {
                VStack(alignment: .leading, spacing: 6) {
                    HStack(spacing: 8) {
                        TextField("Bundled CLI path", text: $store.cliPathText, prompt: Text("CLI path (e.g. /usr/local/bin/taskmarket)")).labelsHidden().textFieldStyle(.roundedBorder)
                        TextField("CLI wallet dir", text: $store.cliWalletDirText, prompt: Text("Wallet dir (outside workspaces/)")).labelsHidden().textFieldStyle(.roundedBorder)
                        Button("Save CLI Paths") { Task { await store.patchConfig(bundledCliPath: TaskmarketHelpers.nonEmpty(store.cliPathText), bundledCliWalletDir: TaskmarketHelpers.nonEmpty(store.cliWalletDirText)) } }
                            .buttonStyle(.bordered).controlSize(.small).fixedSize()
                    }
                    Label("Isolation rule: bundledCliWalletDir must stay strictly outside workspaces/ so isolated worker sandboxes never see wallet files.", systemImage: "lock.shield")
                        .font(.caption2).foregroundStyle(store.cliWalletDirText.lowercased().contains("workspaces") ? .red : .secondary)
                }
            }
            LabeledContent("Network Profile") {
                Picker("Network", selection: Binding(
                    get: { store.activeChainID },
                    set: { v in Task { if await store.patchConfig(chainId: v) { await store.refreshWalletBalance() } } }
                )) {
                    ForEach(TaskmarketNetwork.allCases) { Text($0.displayLabel).tag($0.rawValue) }
                }.labelsHidden().frame(width: 285)
            }
            if let baseURL = store.snap?.config.baseUrl {
                Text("Endpoint: \(baseURL)").font(.caption2.monospaced()).foregroundStyle(.secondary)
            }
            Toggle(isOn: Binding(
                get: { store.snap?.config.requireTor ?? false },
                set: { v in
                    let manualPort = UInt16(store.torPortText.trimmingCharacters(in: .whitespaces))
                    let liveSocket = supervisor.torSocket
                    Task { await store.patchConfig(requireTor: v, torSocksPort: v ? manualPort : nil, torSocksUnixPath: liveSocket) }
                }
            )) {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Require Isolated Tor Circuit (no direct fallback)")
                    Text("Uses Cloak's live Tor socket automatically when running, or an explicit loopback SOCKS5 port below.").font(.caption).foregroundStyle(.secondary)
                }
            }
            .accessibilityIdentifier("cloak.taskmarket.toggleTor")

            LabeledContent("Loopback Tor SOCKS5 Port") {
                HStack(spacing: 6) {
                    TextField("Tor Port", text: $store.torPortText, prompt: Text("auto (Cloak Tor)")).labelsHidden().textFieldStyle(.roundedBorder).frame(width: 120)
                        .accessibilityIdentifier("cloak.taskmarket.torPortInput")
                    Button("Apply") { Task { await store.patchConfig(torSocksPort: UInt16(store.torPortText.trimmingCharacters(in: .whitespaces)), torSocksUnixPath: supervisor.torSocket) } }
                        .buttonStyle(.bordered).controlSize(.small).accessibilityIdentifier("cloak.taskmarket.torPortApply")
                    StatusPill(supervisor.torSocket != nil ? "Cloak Tor Socket Up" : "Cloak Tor Off", supervisor.torSocket != nil ? .ready : .off)
                }
            }
        }
    }

    private var grantsAndGuardrailsSection: some View {
        @Bindable var store = store
        return Section("Supervised Grants & Safety Guardrails") {
            Toggle("Enable Taskmarket", isOn: Binding(get: { store.snap?.config.enabled ?? false }, set: { v in Task { await store.patchConfig(enabled: v) } }))
                .accessibilityIdentifier("cloak.taskmarket.toggleEnabled")
            Toggle(isOn: Binding(get: { store.snap?.config.paused ?? false }, set: { v in Task { await store.patchConfig(paused: v) } })) {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Pause Earning")
                    Text("Stops new claims & task creations without cancelling active commitments or discarding unresolved payments.").font(.caption).foregroundStyle(.secondary)
                }
            }
            .accessibilityIdentifier("cloak.taskmarket.togglePaused")
            Toggle(isOn: Binding(get: { store.snap?.config.requireBiometricOnFinancialOps ?? true }, set: { v in Task { await store.patchConfig(requireBiometricOnFinancialOps: v) } })) {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Require Touch ID / Device Auth on Financial Actions")
                    Text("Gates create, claim, submit, accept, settle, reject, cancel, and withdrawal approvals with macOS biometric or password authentication.").font(.caption).foregroundStyle(.secondary)
                }
            }
            .accessibilityIdentifier("cloak.taskmarket.toggleBiometric")

            LabeledContent {
                HStack(spacing: 6) {
                    TextField("USD", text: $store.feeCapUSD, prompt: Text("0.50")).labelsHidden().textFieldStyle(.roundedBorder).frame(width: 68)
                    Text("USD").font(.caption).foregroundStyle(.secondary).fixedSize()
                    TextField("Hours", text: $store.grantExpiryHours, prompt: Text("24")).labelsHidden().textFieldStyle(.roundedBorder).frame(width: 52)
                    Text("hrs").font(.caption).foregroundStyle(.secondary).fixedSize()
                    Button("Save Grant") { Task { await store.saveGrant() } }.buttonStyle(.bordered).controlSize(.small)
                }
            } label: {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Fee Allowance Cap & Expiry (hrs)")
                    Text("Spent: \(TaskmarketHelpers.formatMicro(store.snap?.config.grant.feeSpentMicroUsd ?? 0)). Separate from per-task escrow approval.").font(.caption).foregroundStyle(.secondary)
                }
            }
            Stepper("Max Active Commitments: \(store.snap?.config.grant.maxActiveCommitments ?? 1)", value: Binding(get: { store.snap?.config.grant.maxActiveCommitments ?? 1 }, set: { v in Task { await store.updateGrant(maxCommitments: v) } }), in: 1...5)

            let cid = store.activeChainID
            LabeledContent("Withdrawal Pin (Chain \(cid))") {
                HStack(spacing: 6) {
                    TextField("Withdrawal Pin", text: $store.pinAddressText, prompt: Text("0x… destination")).labelsHidden().textFieldStyle(.roundedBorder).frame(width: 175)
                    Button("Pin") { Task { await store.pinWithdrawal(chainID: cid) } }.buttonStyle(.bordered).controlSize(.small)
                    Button("Register…") {
                        let dest = store.pinAddressText.trimmingCharacters(in: .whitespacesAndNewlines)
                        let body = "{\"withdrawalAddress\":\(TaskmarketHelpers.jsonString(dest))}"
                        Task { await store.prepareOp(kind: "setWithdrawalAddress", taskID: nil, worker: nil, artifactID: nil, bodyJSON: body, escrowMicro: 0, feeMicro: 0) }
                    }.buttonStyle(.bordered).controlSize(.small).disabled(store.pinAddressText.trimmingCharacters(in: .whitespaces).isEmpty || !store.vaultWalletSealed)
                    Button("Verify") { Task { await store.verifyWithdrawalAgainstServer(chainID: cid) } }.buttonStyle(.bordered).controlSize(.small)
                }
            }
            if let pin = store.activePin { Text("Pinned locally: \(pin.pinnedAddress)").font(.caption.monospaced()).foregroundStyle(.secondary) }
            if let pinVerifyNote = store.pinVerifyNote { Text(pinVerifyNote).font(.caption).foregroundStyle(.secondary) }

            if let c = store.snap?.capabilities {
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
        @Bindable var store = store
        return Section("Browse & Task Actions") {
            HStack(spacing: 8) {
                Text("Public Tasks").font(.subheadline.weight(.medium))
                Picker("Mode", selection: $store.browseModeFilter) {
                    Text("Claim").tag("claim"); Text("All Modes").tag("")
                }.pickerStyle(.segmented).labelsHidden().frame(width: 150)
                Spacer()
                Button("Post a Task…") { store.openPostTaskSheet() }
                    .buttonStyle(.borderedProminent).controlSize(.small).accessibilityIdentifier("cloak.taskmarket.postTaskButton")
                Button("Review Submissions…") { store.openReviewSubmissions(taskID: store.reviewTaskID, rewardMicro: nil) }
                    .buttonStyle(.bordered).controlSize(.small).accessibilityIdentifier("cloak.taskmarket.reviewSubmissionsButton")
                Button("Browse Tasks") { Task { await store.browsePublicTasks() } }
                    .buttonStyle(.bordered).controlSize(.small).accessibilityIdentifier("cloak.taskmarket.browseButton")
            }

            ForEach(store.browseTasks) { t in richTaskCard(t) }

            DisclosureGroup("Stage Local Deliverable & Leak / Narrow Checks (No Host Shell)") {
                VStack(alignment: .leading, spacing: 8) {
                    HStack(spacing: 8) {
                        TextField("Task ID", text: $store.stageTaskID).textFieldStyle(.roundedBorder).frame(width: 130)
                        Picker("Role", selection: $store.stageRole) {
                            ForEach(TaskmarketArtifactRole.allCases) { Text($0.rawValue).tag($0) }
                        }.labelsHidden().frame(width: 105)
                        Picker("Check", selection: $store.stageCheckKind) {
                            Text("Non-empty UTF-8").tag("nonEmptyText"); Text("Valid JSON").tag("jsonValid")
                            Text("Normalized CSV").tag("csvNormalized"); Text("Size <= 5 MB").tag("fileSizeBounds")
                        }.labelsHidden().frame(width: 150)
                        Button("Pick File & Check…") { store.pickAndStageArtifact() }
                            .buttonStyle(.bordered).controlSize(.small)
                            .disabled(store.stageTaskID.trimmingCharacters(in: .whitespaces).isEmpty)
                    }
                    ForEach(store.snap?.artifacts ?? []) { art in
                        VStack(alignment: .leading, spacing: 3) {
                            HStack(spacing: 6) {
                                Text(art.fileName).font(.callout.weight(.medium))
                                StatusPill(art.role, .off)
                                StatusPill(art.checkReport.passed ? "Checks Passed" : (art.checkReport.hasUnsupported ? "Unsupported" : "Checks Failed"), art.checkReport.passed ? .ready : .blocked)
                                leakBadge(art.leakScan)
                                StatusPill(art.verificationLevel, .working)
                                Spacer()
                                Button("Prepare Submit") {
                                    Task {
                                        await store.prepareOp(
                                            kind: "submitWork", taskID: art.taskId, worker: store.walletAddr,
                                            artifactID: art.artifactId, bodyJSON: "{}",
                                            escrowMicro: 0, feeMicro: TaskmarketHelpers.parseMicro(store.actionFeeUSD)
                                        )
                                    }
                                }.buttonStyle(.bordered).controlSize(.small).disabled(!art.checkReport.passed || art.leakScan.secretCount > 0)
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
                        Picker("Action", selection: $store.manualAction) {
                            ForEach(TaskmarketManualAction.allCases) { Text($0.label).tag($0) }
                        }.labelsHidden().frame(width: 190)
                        TextField("Task ID", text: $store.actionTaskID).textFieldStyle(.roundedBorder)
                        TextField("Worker 0x…", text: $store.actionWorker).textFieldStyle(.roundedBorder)
                    }
                    HStack(spacing: 8) {
                        TextField("Artifact ID (Submit) or Reason / Note", text: $store.actionArtifactID).textFieldStyle(.roundedBorder)
                        TextField("Note / Reason", text: $store.actionNote).textFieldStyle(.roundedBorder)
                        TextField("Escrow USD", text: $store.actionEscrowUSD).textFieldStyle(.roundedBorder).frame(width: 78)
                        TextField("Fee USD", text: $store.actionFeeUSD).textFieldStyle(.roundedBorder).frame(width: 74)
                        Button("Prepare") {
                            let body = store.manualAction.requestBodyJSON(worker: store.actionWorker, note: store.actionNote)
                            Task {
                                await store.prepareOp(
                                    kind: store.manualAction.rawValue,
                                    taskID: TaskmarketHelpers.nonEmpty(store.actionTaskID),
                                    worker: TaskmarketHelpers.nonEmpty(store.actionWorker),
                                    artifactID: TaskmarketHelpers.nonEmpty(store.actionArtifactID),
                                    bodyJSON: body,
                                    escrowMicro: TaskmarketHelpers.parseMicro(store.actionEscrowUSD),
                                    feeMicro: TaskmarketHelpers.parseMicro(store.actionFeeUSD)
                                )
                            }
                        }.buttonStyle(.borderedProminent).controlSize(.small).disabled(store.actionTaskID.trimmingCharacters(in: .whitespaces).isEmpty)
                    }
                }.padding(.vertical, 4)
            }
        }
    }

    private func richTaskCard(_ t: TMRichTaskSummary) -> some View {
        let rec = store.recommendations[t.id]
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
                StatusPill(t.netRewardUnknown == true ? "Auction (TBD)" : "Net \(TaskmarketHelpers.formatMicro(t.netRewardMicroUsd))", .ready, symbol: "dollarsign.circle")
                if t.estimatedWorkerUsdBonus > 0 { StatusPill("+\(TaskmarketHelpers.formatMicro(t.estimatedWorkerUsdBonus)) Bonus", .working) }
                if t.estimatedWorkerDreamsBonus > 0 { StatusPill("+\(t.estimatedWorkerDreamsBonus) DREAMS", .working) }
                if t.hasSponsoredRewards { StatusPill("Sponsored", .working, symbol: "sparkles") }
                if let m = t.mode { StatusPill(m, .off) }
                if let exp = t.expiryRemainingSecs { StatusPill(TaskmarketHelpers.formatExpiry(exp), exp > 0 ? .off : .blocked, symbol: "clock") }
            }

            HStack(spacing: 8) {
                Text("Competition: \(t.submissionCount) sub · \(t.pitchCount) pitch · \(t.auctionBidCount) bid").font(.caption).foregroundStyle(.secondary)
                let terms = TaskmarketHelpers.settlementSummaryText(t.settlement)
                if !terms.isEmpty { Text("· \(terms)").font(.caption).foregroundStyle(.secondary).lineLimit(1) }
            }

            if !t.eligibility.eligible && !t.eligibility.reasons.isEmpty {
                Text("Blocked: \(t.eligibility.reasons.joined(separator: "; "))").font(.caption2).foregroundStyle(.orange)
            }

            if let rec {
                HStack(spacing: 6) {
                    StatusPill("Local: \(rec.modelId)\(rec.adapterId.map { " + \($0)" } ?? "")", rec.installed ? .ready : .attention, symbol: "cpu")
                    Text("\(rec.installed ? "Installed" : "Not installed") · \(rec.fitsHardware ? "Fits \(store.hostRamGiB) GiB" : "Low RAM") · $0 local").font(.caption2).foregroundStyle(.secondary)
                }
            }

            HStack(spacing: 6) {
                Button("Inspect Brief") { Task { await store.inspectTask(t.id) } }
                    .buttonStyle(.bordered).controlSize(.small).accessibilityIdentifier("cloak.taskmarket.task.\(t.id).inspect")
                Button("Work in Isolated Chat") { Task { await store.workInIsolatedChat(taskID: t.id, rawJSON: store.browseRawById[t.id]) } }
                    .buttonStyle(.borderedProminent).controlSize(.small).accessibilityIdentifier("cloak.taskmarket.task.\(t.id).workChat")
                Button("Prepare Claim") {
                    store.manualAction = .claimTask; store.actionTaskID = t.id
                    Task { await store.prepareOp(kind: "claimTask", taskID: t.id, worker: store.walletAddr, artifactID: nil, bodyJSON: "{}", escrowMicro: 0, feeMicro: TaskmarketHelpers.parseMicro(store.actionFeeUSD)) }
                }
                .buttonStyle(.bordered).controlSize(.small).disabled(!t.eligibility.eligible)
                .accessibilityIdentifier("cloak.taskmarket.task.\(t.id).claim")
                Button("Review Submissions") { store.openReviewSubmissions(taskID: t.id, rewardMicro: t.rewardMicroUsd) }
                    .buttonStyle(.bordered).controlSize(.small)
                if let url = URL(string: t.settlement.webUrl) {
                    Button("Open on taskmarket.dev") { NSWorkspace.shared.open(url) }.buttonStyle(.bordered).controlSize(.small)
                }
                Button("Copy Task JSON") { store.copyToPasteboard(store.browseRawById[t.id] ?? TaskmarketHelpers.encodePrettyJSON(t), label: "Copied JSON for task \(t.id).") }
                    .buttonStyle(.bordered).controlSize(.small)
            }
        }
        .padding(.vertical, 4).accessibilityElement(children: .contain).accessibilityIdentifier("cloak.taskmarket.task.\(t.id).card")
    }

    private var playbookSection: some View {
        @Bindable var store = store
        return Section("Playbook & Local Model P&L") {
            HStack(spacing: 8) {
                StatusPill("\(store.snap?.playbookCount ?? 0) Playbook Entries", .working, symbol: "book.closed")
                Spacer()
                Button("Export LoRA JSONL…") { store.exportLoraJSONL() }
                    .buttonStyle(.bordered).controlSize(.small).accessibilityIdentifier("cloak.taskmarket.playbook.exportLora")
            }
            if let rows = store.snap?.modelLeaderboard, !rows.isEmpty {
                ForEach(rows) { r in
                    let avgNet = r.totalNetProfitMicroUsd / max(Int64(r.attempts), 1)
                    HStack(spacing: 8) {
                        VStack(alignment: .leading, spacing: 2) {
                            HStack(spacing: 4) {
                                Text(r.modelId).font(.callout.weight(.medium))
                                if let adp = r.adapterId, !adp.isEmpty { StatusPill(adp, .working) }
                                Text("· \(r.category)").font(.caption).foregroundStyle(.secondary)
                            }
                            Text("Accept \(String(format: "%.0f%%", r.acceptRatePct)) (\(r.accepted)/\(r.attempts)) · Avg rating \(String(format: "%.0f", r.avgRating)) · Avg net \(TaskmarketHelpers.formatSignedMicro(avgNet))")
                                .font(.caption).foregroundStyle(.secondary)
                        }
                        Spacer()
                        VStack(alignment: .trailing, spacing: 2) {
                            Text(TaskmarketHelpers.formatSignedMicro(r.totalNetProfitMicroUsd)).font(.callout.weight(.semibold).monospacedDigit())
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
                        TextField("Task ID", text: $store.outcomeTaskID).textFieldStyle(.roundedBorder)
                        TextField("Category", text: $store.outcomeCategory).textFieldStyle(.roundedBorder)
                        TextField("Tags (comma)", text: $store.outcomeTags).textFieldStyle(.roundedBorder)
                    }
                    HStack(spacing: 8) {
                        TextField("Model ID", text: $store.outcomeModelID).textFieldStyle(.roundedBorder)
                        TextField("LoRA Adapter (optional)", text: $store.outcomeAdapterID).textFieldStyle(.roundedBorder)
                        Toggle("Accepted", isOn: $store.outcomeAccepted).toggleStyle(.checkbox)
                        TextField("Rating", text: $store.outcomeRating).textFieldStyle(.roundedBorder).frame(width: 55)
                    }
                    HStack(spacing: 8) {
                        TextField("Net USD", text: $store.outcomeNetUSD).textFieldStyle(.roundedBorder).frame(width: 72)
                        TextField("Bonus", text: $store.outcomeBonusUSD).textFieldStyle(.roundedBorder).frame(width: 68)
                        TextField("Cloud $", text: $store.outcomeCloudUSD).textFieldStyle(.roundedBorder).frame(width: 68)
                        TextField("Fees $", text: $store.outcomeFeesUSD).textFieldStyle(.roundedBorder).frame(width: 68)
                        TextField("Secs", text: $store.outcomeSecs).textFieldStyle(.roundedBorder).frame(width: 60)
                    }
                    HStack(spacing: 8) {
                        TextField("Winning / post-mortem notes (secrets scrubbed automatically)", text: $store.outcomeNotes).textFieldStyle(.roundedBorder)
                        Button("Record Outcome") { Task { await store.recordOutcome() } }
                            .buttonStyle(.borderedProminent).controlSize(.small)
                            .disabled(store.outcomeTaskID.trimmingCharacters(in: .whitespaces).isEmpty || store.outcomeModelID.trimmingCharacters(in: .whitespaces).isEmpty)
                            .accessibilityIdentifier("cloak.taskmarket.playbook.recordButton")
                    }
                }.padding(.vertical, 4)
            }
        }
    }

    private var journalSection: some View {
        Section("Durable Operation Journal & Crash Recovery") {
            if let ops = store.snap?.operations, !ops.isEmpty {
                ForEach(ops) { op in
                    VStack(alignment: .leading, spacing: 6) {
                        HStack(spacing: 6) {
                            Text(op.approvalSummary).font(.callout.weight(.medium))
                            if op.biometricVerified { StatusPill("Biometric Verified", .ready, symbol: "touchid") }
                            Spacer()
                            StatusPill(op.phase, phaseTone(op.phase))
                        }
                        Text("\(op.exactEffect) · idempotency \(op.idempotencyKey.prefix(8))… · max \(TaskmarketHelpers.formatMicro(op.approvedMaxMicroUsd))\(op.remoteIntentId.map { " · intent \($0)" } ?? "")")
                            .font(.caption).foregroundStyle(.secondary)
                        HStack(spacing: 6) {
                            StatusPill("Payment: \(op.paymentOutcome)", trackTone(op.paymentOutcome))
                            StatusPill("Action: \(op.taskActionOutcome)", trackTone(op.taskActionOutcome))
                            StatusPill("Indexing: \(op.indexingOutcome)", trackTone(op.indexingOutcome))
                            StatusPill("Refund: \(op.refundOutcome)", trackTone(op.refundOutcome))
                        }
                        HStack(spacing: 8) {
                            if TaskmarketHelpers.isRecoverable(op.phase) {
                                Label(op.userMessage ?? "The payment may have completed. Cloak is checking this action before trying again.", systemImage: "arrow.triangle.2.circlepath")
                                    .font(.caption).foregroundStyle(.orange)
                                Spacer()
                                Button("Resume Safely") { Task { await store.retryOp(op.opId) } }
                                    .buttonStyle(.borderedProminent).tint(.orange).controlSize(.small)
                            } else if op.phase == "prepared" {
                                Button("Review & Approve…") { store.activeSheet = .approval(op) }
                                    .buttonStyle(.borderedProminent).controlSize(.small)
                            } else if op.phase == "approved" {
                                Button("Execute Vault-Signed Action") { Task { await store.executeOp(op.opId) } }
                                    .buttonStyle(.borderedProminent).controlSize(.small).disabled(!store.vaultWalletSealed)
                                if !store.vaultWalletSealed { Text("Create a vault wallet at top first.").font(.caption2).foregroundStyle(.orange) }
                            }
                            if TaskmarketHelpers.isCancelable(op.phase) {
                                Button("Cancel") { Task { await store.cancelOp(op.opId) } }
                                    .buttonStyle(.bordered).controlSize(.small)
                            }
                            if let tid = op.taskId {
                                Button("Review Submissions") { store.openReviewSubmissions(taskID: tid, rewardMicro: op.escrowMicroUsd > 0 ? op.escrowMicroUsd : nil) }
                                    .buttonStyle(.bordered).controlSize(.small)
                            }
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
        Section("Market Events Feed & Action Queue") {
            HStack(spacing: 6) {
                StatusPill("HTTP Feed Only · XMTP Excluded", .ready, symbol: "antenna.radiowaves.left.and.right")
                if let unread = store.snap?.queuedNotificationIds?.count, unread > 0 {
                    StatusPill("\(unread) unread", .attention)
                    Button("Clear Unread") { Task { await store.ackNotifications() } }.buttonStyle(.bordered).controlSize(.small)
                }
                Spacer()
                Button("Action Queue") { Task { await store.loadActionQueue() } }
                    .buttonStyle(.bordered).controlSize(.small).disabled(!store.vaultWalletSealed)
                Button("Poll Events") { Task { await store.pollEvents() } }
                    .buttonStyle(.bordered).controlSize(.small).accessibilityIdentifier("cloak.taskmarket.pollEvents")
            }
            if !store.actionQueue.isEmpty {
                VStack(alignment: .leading, spacing: 4) {
                    Text("Action Queue (\(store.actionQueue.count))").font(.caption.weight(.semibold))
                    ForEach(store.actionQueue) { item in
                        HStack(spacing: 6) {
                            Text("\(item.taskId ?? "—") · \(item.command ?? item.action ?? "action")").font(.caption.monospaced())
                            Spacer()
                            if let tid = item.taskId {
                                let isRefund = (item.command ?? "").contains("refund")
                                Button(isRefund ? "Prepare Refund" : "Prepare Settle") {
                                    Task { await store.prepareOp(kind: isRefund ? "refundExpired" : "settleTask", taskID: tid, worker: nil, artifactID: nil, bodyJSON: "{}", escrowMicro: 0, feeMicro: 5_000) }
                                }.buttonStyle(.bordered).controlSize(.mini)
                            }
                        }
                    }
                }.padding(6).background(Color.primary.opacity(0.03), in: RoundedRectangle(cornerRadius: 6))
            }
            if let events = store.snap?.events, !events.isEmpty {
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

    // MARK: - Mutually Exclusive Sheets

    private func taskInspectorSheet(_ state: TMInspectState) -> some View {
        let d = state.detail, s = d.summary
        return VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 8) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(s.title).font(.title3.weight(.semibold))
                    Text("\(s.referenceCode ?? s.id) · Net \(TaskmarketHelpers.formatMicro(s.netRewardMicroUsd)) · \(s.mode ?? "claim") · \(s.status ?? "open")")
                        .font(.caption).foregroundStyle(.secondary)
                }
                Spacer()
                StatusPill(s.eligibility.eligible ? "Eligible" : "Ineligible", s.eligibility.eligible ? .ready : .blocked)
                Button("Close") { store.activeSheet = nil }.buttonStyle(.bordered).controlSize(.small)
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
                            Text(TaskmarketHelpers.settlementSummaryText(s.settlement).isEmpty ? "Standard Taskmarket settlement terms" : TaskmarketHelpers.settlementSummaryText(s.settlement)).font(.caption)
                            if let ev = s.settlement.evaluator {
                                Label("Evaluator task (\(ev)) — direct accept is disabled by protocol.", systemImage: "exclamationmark.triangle").font(.caption).foregroundStyle(.orange)
                            }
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
                                        Text("\(p.modelId) · \(p.category) · Rating \(p.rating) · Net \(TaskmarketHelpers.formatSignedMicro(p.trueNetProfitMicroUsd))")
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
                Button("Work in Isolated Cloak Chat") { Task { await store.workInIsolatedChat(taskID: s.id, rawJSON: state.rawJSON) } }
                    .buttonStyle(.borderedProminent).accessibilityIdentifier("cloak.taskmarket.inspector.workChat")
                Button("Prepare Claim") {
                    Task { await store.prepareOp(kind: "claimTask", taskID: s.id, worker: store.walletAddr, artifactID: nil, bodyJSON: "{}", escrowMicro: 0, feeMicro: TaskmarketHelpers.parseMicro(store.actionFeeUSD)) }
                }.buttonStyle(.bordered).disabled(!s.eligibility.eligible).accessibilityIdentifier("cloak.taskmarket.inspector.claim")
                Button("Settle") {
                    Task { await store.prepareOp(kind: "settleTask", taskID: s.id, worker: nil, artifactID: nil, bodyJSON: "{}", escrowMicro: 0, feeMicro: 5_000) }
                }.buttonStyle(.bordered)
                Button("Refund Expired") {
                    Task { await store.prepareOp(kind: "refundExpired", taskID: s.id, worker: nil, artifactID: nil, bodyJSON: "{}", escrowMicro: 0, feeMicro: 5_000) }
                }.buttonStyle(.bordered)
                Button("Review Submissions") { store.openReviewSubmissions(taskID: s.id, rewardMicro: s.rewardMicroUsd) }.buttonStyle(.bordered)
                Spacer()
                Button("Copy Task JSON") { store.copyToPasteboard(state.rawJSON, label: "Copied full task JSON.") }
                    .buttonStyle(.bordered).accessibilityIdentifier("cloak.taskmarket.inspector.copyJson")
                if let url = URL(string: s.settlement.webUrl) { Button("Open on taskmarket.dev") { NSWorkspace.shared.open(url) }.buttonStyle(.bordered) }
            }
        }
        .padding(20).frame(minWidth: 680, minHeight: 540)
    }

    private var postTaskSheet: some View {
        @Bindable var store = store
        let rewardMicro = TaskmarketHelpers.parseMicro(store.postRewardUSD)
        let durSecs = UInt64(max(1.0, (Double(store.postDurationHours.trimmingCharacters(in: .whitespaces)) ?? 24) * 3600).rounded())
        let tags = store.postTags.split(separator: ",").map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }
        return VStack(alignment: .leading, spacing: 12) {
            HStack {
                Text("Post a Taskmarket Task").font(.title3.weight(.semibold))
                Spacer()
                Button("Close") { store.activeSheet = nil }.buttonStyle(.bordered).controlSize(.small)
            }
            Text("Description (live POST /tasks schema)").font(.caption.weight(.semibold)).foregroundStyle(.secondary)
            TextEditor(text: $store.postDescription).font(.callout).frame(minHeight: 96)
                .overlay(RoundedRectangle(cornerRadius: 6).stroke(Color.secondary.opacity(0.25)))
            HStack(spacing: 10) {
                LabeledContent("Reward (\(store.postChain.stableSymbol))") { TextField("1.00", text: $store.postRewardUSD).textFieldStyle(.roundedBorder).frame(width: 90) }
                LabeledContent("Fee Ceiling") { TextField("0.05", text: $store.postFeeUSD).textFieldStyle(.roundedBorder).frame(width: 80) }
                LabeledContent("Duration (hrs)") { TextField("24", text: $store.postDurationHours).textFieldStyle(.roundedBorder).frame(width: 70) }
            }
            LabeledContent("Tags (comma-separated)") { TextField("data-cleaning, json-extraction", text: $store.postTags).textFieldStyle(.roundedBorder) }
            HStack(spacing: 12) {
                LabeledContent("Chain") {
                    Picker("Chain", selection: $store.postChain) {
                        ForEach(TaskmarketNetwork.allCases) { Text($0.displayLabel).tag($0) }
                    }.labelsHidden().frame(width: 268)
                }
                LabeledContent("Mode") {
                    Picker("Mode", selection: $store.postMode) { Text("claim").tag("claim"); Text("bounty").tag("bounty") }.labelsHidden().frame(width: 96)
                }
                LabeledContent("Terms Preset") {
                    Picker("Terms", selection: $store.postTermsPreset) {
                        ForEach(TaskmarketTermsPreset.allCases) { Text($0.rawValue).tag($0) }
                    }.labelsHidden().frame(width: 105)
                }
            }
            Text("Payload preview: reward \(rewardMicro) micro-USD · duration \(durSecs)s · \(tags.count) tag(s). Uses your real Cloak Spend Guardrails on execute.").font(.caption).foregroundStyle(.secondary)
            if !store.vaultWalletSealed { Label("Create a dedicated vault wallet before executing payment.", systemImage: "exclamationmark.triangle.fill").font(.caption).foregroundStyle(.orange) }
            Spacer()
            HStack {
                Button("Cancel") { store.activeSheet = nil }.buttonStyle(.bordered); Spacer()
                Button("Prepare & Review Approval…") { Task { await store.submitPostTaskDraft() } }
                    .buttonStyle(.borderedProminent).disabled(store.postDescription.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || rewardMicro == 0 || store.isBusy)
            }
        }
        .padding(20).frame(minWidth: 640, minHeight: 410)
        .accessibilityElement(children: .contain).accessibilityIdentifier("cloak.taskmarket.postTask")
    }

    private var reviewSubmissionsSheet: some View {
        @Bindable var store = store
        return VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 8) {
                Text("Review Submissions & Settle").font(.title3.weight(.semibold))
                Spacer()
                Button("Close") { store.activeSheet = nil }.buttonStyle(.bordered).controlSize(.small)
            }
            HStack(spacing: 8) {
                TextField("Task ID", text: $store.reviewTaskID).textFieldStyle(.roundedBorder)
                Button("Load Submissions") { Task { await store.loadSubmissions() } }
                    .buttonStyle(.borderedProminent).controlSize(.small).disabled(store.reviewTaskID.trimmingCharacters(in: .whitespaces).isEmpty)
            }
            if store.reviewSubmissions.isEmpty {
                Text("No submissions loaded yet. Enter a Task ID and click Load Submissions to inspect worker artifacts and settle.")
                    .font(.caption).foregroundStyle(.secondary)
            } else {
                ScrollView {
                    VStack(alignment: .leading, spacing: 8) {
                        ForEach(store.reviewSubmissions) { sub in
                            let sel = store.selectedSubmission?.id == sub.id
                            HStack(spacing: 8) {
                                VStack(alignment: .leading, spacing: 2) {
                                    HStack(spacing: 6) {
                                        Text("Submission \(sub.submissionId ?? "(unknown)") · \(sub.status ?? "submitted")").font(.callout.weight(.semibold))
                                        if sub.rejected { StatusPill("Rejected", .blocked) }
                                    }
                                    Text("Worker: \(sub.workerAddress ?? "(unknown)") · \(sub.artifactCount ?? 0) artifact(s)").font(.caption.monospaced()).foregroundStyle(.secondary)
                                }
                                Spacer()
                                Button(sel ? "Reload Manifest" : "Inspect Manifest") {
                                    store.selectedSubmission = sub
                                    if let sid = sub.submissionId { Task { await store.loadSubmissionManifest(taskID: store.reviewTaskID, submissionID: sid) } }
                                }.buttonStyle(.bordered).controlSize(.small)
                            }
                            .padding(8).background(sel ? Color.accentColor.opacity(0.1) : Color.primary.opacity(0.03), in: RoundedRectangle(cornerRadius: 8))
                        }
                        if let sub = store.selectedSubmission {
                            GroupBox("Submission Manifest & Settlement (\(sub.submissionId ?? ""))") {
                                VStack(alignment: .leading, spacing: 8) {
                                    if let w = sub.workerAddress {
                                        HStack(spacing: 6) { Text("Worker: \(w)").font(.caption.monospaced()); CopyButton(text: w) }
                                    }
                                    if let man = store.reviewedManifest, man.submissionId == sub.submissionId {
                                        HStack(spacing: 6) {
                                            if man.commitmentVerified == true {
                                                StatusPill("Chain Commitment Verified (\(man.hashFunction ?? "keccak256"))", .ready, symbol: "checkmark.seal.fill")
                                            }
                                            StatusPill(man.allArtifactsHaveSha256 ? "All Artifacts SHA-256 Verified" : "Unverified / Missing SHA-256", man.allArtifactsHaveSha256 ? .ready : .attention, symbol: "checkmark.shield")
                                        }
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
                                        Text("Click Inspect Manifest above to verify artifact names, sizes, SHA-256, and keccak256 commitment.").font(.caption).foregroundStyle(.secondary)
                                    }
                                    Divider()
                                    HStack(spacing: 8) {
                                        TextField("Escrow USD", text: $store.reviewEscrowUSD).textFieldStyle(.roundedBorder).frame(width: 90)
                                        TextField("Fee USD", text: $store.reviewFeeUSD).textFieldStyle(.roundedBorder).frame(width: 80)
                                        TextField("Revision / rejection feedback (optional)", text: $store.reviewFeedback).textFieldStyle(.roundedBorder)
                                    }
                                    HStack(spacing: 8) {
                                        let w = sub.workerAddress ?? "", sid = sub.submissionId ?? ""
                                        Button("Accept & Pay Worker") {
                                            let body = "{\"worker\":\(TaskmarketHelpers.jsonString(w)),\"submissionId\":\(TaskmarketHelpers.jsonString(sid))}"
                                            Task {
                                                await store.prepareOp(
                                                    kind: "acceptSubmission", taskID: TaskmarketHelpers.nonEmpty(store.reviewTaskID),
                                                    worker: TaskmarketHelpers.nonEmpty(w), submissionID: TaskmarketHelpers.nonEmpty(sid),
                                                    artifactID: nil, bodyJSON: body,
                                                    escrowMicro: TaskmarketHelpers.parseMicro(store.reviewEscrowUSD),
                                                    feeMicro: TaskmarketHelpers.parseMicro(store.reviewFeeUSD)
                                                )
                                            }
                                        }.buttonStyle(.borderedProminent).disabled(w.isEmpty || sid.isEmpty || sub.rejected)
                                        Button("Request Revision") {
                                            let body = "{\"feedback\":\(TaskmarketHelpers.jsonString(store.reviewFeedback))}"
                                            Task { await store.prepareOp(kind: "requestRevision", taskID: TaskmarketHelpers.nonEmpty(store.reviewTaskID), worker: TaskmarketHelpers.nonEmpty(w), submissionID: TaskmarketHelpers.nonEmpty(sid), artifactID: nil, bodyJSON: body, escrowMicro: 0, feeMicro: TaskmarketHelpers.parseMicro(store.reviewFeeUSD)) }
                                        }.buttonStyle(.bordered).disabled(sid.isEmpty || sub.rejected)
                                        Button("Reject Delivery (Claim)") {
                                            let body = "{\"reason\":\(TaskmarketHelpers.jsonString(store.reviewFeedback))}"
                                            Task { await store.prepareOp(kind: "rejectDelivery", taskID: TaskmarketHelpers.nonEmpty(store.reviewTaskID), worker: TaskmarketHelpers.nonEmpty(w), submissionID: TaskmarketHelpers.nonEmpty(sid), artifactID: nil, bodyJSON: body, escrowMicro: 0, feeMicro: TaskmarketHelpers.parseMicro(store.reviewFeeUSD)) }
                                        }.buttonStyle(.bordered).tint(.red).disabled(sid.isEmpty || sub.rejected)
                                        Button("Reject Entry (Bounty)") {
                                            let body = "{\"worker\":\(TaskmarketHelpers.jsonString(w)),\"reason\":\(TaskmarketHelpers.jsonString(store.reviewFeedback))}"
                                            Task { await store.prepareOp(kind: "rejectSubmission", taskID: TaskmarketHelpers.nonEmpty(store.reviewTaskID), worker: TaskmarketHelpers.nonEmpty(w), submissionID: TaskmarketHelpers.nonEmpty(sid), artifactID: nil, bodyJSON: body, escrowMicro: 0, feeMicro: TaskmarketHelpers.parseMicro(store.reviewFeeUSD)) }
                                        }.buttonStyle(.bordered).tint(.red).disabled(w.isEmpty || sub.rejected)
                                    }
                                }.frame(maxWidth: .infinity, alignment: .leading).padding(4)
                            }
                        }
                    }
                }
            }
            Spacer()
        }
        .padding(20).frame(minWidth: 700, minHeight: 470)
        .accessibilityElement(children: .contain).accessibilityIdentifier("cloak.taskmarket.reviewSubmissions")
    }

    private var legalConsentSheet: some View {
        @Bindable var store = store
        return VStack(alignment: .leading, spacing: 12) {
            HStack {
                Text("Taskmarket Legal Consent").font(.title3.weight(.semibold))
                Spacer()
                Button("Close") { store.activeSheet = nil }.buttonStyle(.bordered).controlSize(.small)
            }
            Text("Explicit human review is required — Cloak never silently auto-accepts legal policies.").font(.caption).foregroundStyle(.secondary)
            if let st = store.legalStatus {
                GroupBox {
                    VStack(alignment: .leading, spacing: 4) {
                        LabeledContent("Status", value: st.accepted ? "Accepted (matching receipt sealed)" : "Acceptance required")
                        if let v = st.currentBundleVersion { LabeledContent("Bundle Version", value: v) }
                        if let d = st.currentBundleDigest { LabeledContent("Bundle Digest", value: d).font(.caption.monospaced()) }
                    }.padding(4)
                }
                if !st.policies.isEmpty {
                    VStack(alignment: .leading, spacing: 6) {
                        Text("Policies to Review").font(.caption.weight(.semibold))
                        ForEach(st.policies) { pol in
                            HStack {
                                Text("\(pol.key)\(pol.version.map { " (\($0))" } ?? "")").font(.callout)
                                Spacer()
                                if let u = URL(string: pol.url) {
                                    Button("Open Policy") { NSWorkspace.shared.open(u) }.buttonStyle(.bordered).controlSize(.small)
                                }
                            }
                        }
                    }
                }
                if !st.accepted {
                    Toggle("I have reviewed the Taskmarket Terms, Acceptable Use Policy, Risk Disclosure, and Privacy Notice and authorize signing acceptance with my Taskmarket vault wallet.", isOn: $store.legalHumanConfirmed)
                        .toggleStyle(.checkbox).font(.callout)
                }
                Spacer()
                HStack {
                    Button("Cancel") { store.activeSheet = nil }.buttonStyle(.bordered)
                    Spacer()
                    if !st.accepted {
                        Button("Sign & Accept Legal Bundle") { Task { await store.acceptLegalBundle() } }
                            .buttonStyle(.borderedProminent).disabled(!store.legalHumanConfirmed || !store.vaultWalletSealed || store.isBusy)
                    }
                }
            } else {
                ProgressView("Loading current legal bundle…")
                Spacer()
            }
        }.padding(20).frame(minWidth: 540, minHeight: 360)
    }

    private func recoveryCodeSheet(_ info: TMRecoveryCodeInfo) -> some View {
        @Bindable var store = store
        return VStack(alignment: .leading, spacing: 14) {
            Label("Save One-Time Account Recovery Code", systemImage: "key.fill").font(.title3.weight(.semibold)).foregroundStyle(.orange)
            Text("Taskmarket displays this recovery code ONLY ONCE. Chain \(info.chainID) withdrawal address is now set to \(info.address).").font(.callout)
            HStack(spacing: 8) {
                Text(info.code).font(.title3.monospaced().weight(.bold)).textSelection(.enabled)
                Spacer()
                CopyButton(text: info.code)
            }.padding(10).background(Color.orange.opacity(0.1), in: RoundedRectangle(cornerRadius: 8))
            Toggle("I have safely stored this one-time recovery code offline.", isOn: $store.recoverySavedAcknowledged).toggleStyle(.checkbox)
            Spacer()
            HStack {
                Spacer()
                Button("Done") { store.activeSheet = nil }.buttonStyle(.borderedProminent).disabled(!store.recoverySavedAcknowledged)
            }
        }.padding(20).frame(minWidth: 520, minHeight: 280)
    }

    private var withdrawSheet: some View {
        @Bindable var store = store
        let net = TaskmarketNetwork(rawValue: store.activeChainID) ?? .baseSepolia
        let amt = TaskmarketHelpers.parseMicro(store.withdrawAmountUSD)
        return VStack(alignment: .leading, spacing: 12) {
            HStack {
                Text("Withdraw to Pinned Address").font(.title3.weight(.semibold))
                Spacer()
                Button("Close") { store.activeSheet = nil }.buttonStyle(.bordered).controlSize(.small)
            }
            Text("Chain: \(net.displayLabel). Cloak always re-verifies your server withdrawal address against your local pin before signing\(net == .tempo || net == .tempoModerato ? " a Tempo 0x76 sponsored transfer" : " an EIP-3009 transfer").")
                .font(.caption).foregroundStyle(.secondary)
            if let pin = store.activePin {
                LabeledContent("Pinned Destination", value: pin.pinnedAddress).font(.caption.monospaced())
            }
            LabeledContent("Amount (\(net.stableSymbol))") {
                TextField("1.00", text: $store.withdrawAmountUSD).textFieldStyle(.roundedBorder).frame(width: 120)
            }
            Spacer()
            HStack {
                Button("Cancel") { store.activeSheet = nil }.buttonStyle(.bordered)
                Spacer()
                Button("Prepare Withdrawal…") {
                    Task {
                        await store.prepareOp(
                            kind: "withdraw", taskID: nil, worker: nil, artifactID: nil,
                            bodyJSON: "{\"amount\":\"\(amt)\"}", escrowMicro: amt, feeMicro: 0
                        )
                    }
                }.buttonStyle(.borderedProminent).disabled(amt == 0 || store.activePin == nil || !store.vaultWalletSealed)
            }
        }.padding(20).frame(minWidth: 480, minHeight: 250)
    }

    private func approvalSheet(_ op: TMOp) -> some View {
        let linkedArt = op.artifactId.flatMap { aid in store.snap?.artifacts.first(where: { $0.artifactId == aid }) }
        let blockedByLeak = (linkedArt?.leakScan.secretCount ?? 0) > 0
        let blockedByChecks = linkedArt.map { !$0.checkReport.passed } ?? false
        let needsBio = (store.snap?.config.requireBiometricOnFinancialOps ?? true) && TaskmarketHelpers.isFinancial(op.kind)
        return VStack(alignment: .leading, spacing: 14) {
            Text("Approve Taskmarket Action").font(.title3.weight(.semibold))
            Text(op.exactEffect).font(.headline)
            Divider()
            LabeledContent("Summary", value: op.approvalSummary)
            if let tid = op.taskId { LabeledContent("Task ID", value: tid) }
            if let w = op.workerAddress { LabeledContent("Worker", value: w) }
            if let sid = op.submissionId { LabeledContent("Reviewed Submission ID", value: sid) }
            LabeledContent("Escrow Amount", value: TaskmarketHelpers.formatMicro(op.escrowMicroUsd))
            LabeledContent("Fee Ceiling", value: TaskmarketHelpers.formatMicro(op.feeCeilingMicroUsd))
            LabeledContent("Max Authorized Spend", value: TaskmarketHelpers.formatMicro(op.approvedMaxMicroUsd))
            if !store.vaultWalletSealed {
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
                } else if art.leakScan.isBinaryUnscanned {
                    Label("Binary artifact was NOT text-scanned for secrets — verify file contents manually before approving.", systemImage: "exclamationmark.triangle.fill")
                        .font(.caption).foregroundStyle(.orange)
                }
            }
            Spacer()
            HStack {
                Button("Cancel") { store.activeSheet = nil }.buttonStyle(.bordered)
                Spacer()
                Button("Approve Only") { Task { _ = await store.approveOp(op, executeAfter: false) } }
                    .buttonStyle(.bordered).disabled(blockedByLeak || blockedByChecks || op.phase != "prepared")
                    .accessibilityIdentifier("cloak.taskmarket.approval.approveOnly")
                Button("Approve & Execute") { Task { _ = await store.approveOp(op, executeAfter: true) } }
                    .buttonStyle(.borderedProminent).disabled(blockedByLeak || blockedByChecks || !store.vaultWalletSealed || op.phase != "prepared")
                    .accessibilityIdentifier("cloak.taskmarket.approval.approveExecute")
            }
        }
        .padding(20).frame(minWidth: 540, minHeight: 360)
    }

    // MARK: - Badge Helpers

    private func leakBadge(_ scan: TMLeakScan) -> some View {
        if scan.secretCount > 0 { return StatusPill("Blocked: \(scan.secretCount) secret(s)", .blocked, symbol: "exclamationmark.shield.fill") }
        if scan.isBinaryUnscanned { return StatusPill("Binary (Unscanned)", .attention, symbol: "doc.questionmark") }
        if scan.piiCount > 0 { return StatusPill("PII Warning (\(scan.piiCount))", .attention, symbol: "eye.trianglebadge.exclamationmark") }
        return StatusPill("Leak Scan Clean", .ready, symbol: "checkmark.shield.fill")
    }

    private func phaseTone(_ p: String) -> Tone {
        switch p {
        case "completed": .ready
        case "reconciling", "dispatched", "paymentSigned", "challengeRequested": .attention
        case "failed": .blocked
        case "cancelled": .off
        default: .working
        }
    }

    private func trackTone(_ t: String) -> Tone {
        switch t {
        case "confirmed": .ready
        case "pending", "uncertain": .attention
        case "failed": .blocked
        default: .off
        }
    }
}
