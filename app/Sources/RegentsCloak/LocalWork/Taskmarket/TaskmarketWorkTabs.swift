import CloakChat
import CloakControl
import CloakSupervisor
import SwiftUI

// MARK: - Tab 2: My Work

struct TaskmarketMyWorkTab: View {
    @Bindable var store: TaskmarketStore
    @State private var filterQueries: [String: String] = [:]

    private func filterBinding(_ key: String) -> Binding<String> {
        Binding(get: { filterQueries[key] ?? "" }, set: { filterQueries[key] = $0 })
    }

    var body: some View {
        let overview = store.myWorkOverview
        let commitments = store.activeCommitments
        let staged = store.snap?.artifacts ?? []
        let activeVal = "\(TMH.formatCount(store.activeCommitmentCount)) / \(TMH.formatCount(store.maxActiveCommitments))"

        TMCenteredScrollPage {
            AdaptiveSplitRow(alignment: .top, spacing: 8, trailingWrap: .trailing) {
                VStack(alignment: .leading, spacing: 2) {
                    Text("My Work").font(.title3.weight(.semibold))
                    Text("Active commitments, Pi MicroVM runs, auto-detected workspace files, and payout reconciliation.")
                        .font(.caption).foregroundStyle(.secondary).tmWrapText()
                }
            } trailing: {
                Button(store.loadingMyWork ? "Refreshing…" : "Refresh Overview") {
                    Task { await store.loadMyWorkOverview() }
                }
                .tmPushButton().disabled(store.loadingMyWork)
            }

            MetricHairlineStrip(items: [
                MetricStripItem("Active Work", value: activeVal, detail: "In-progress tasks"),
                MetricStripItem("Submissions", value: TMH.formatCount(overview?.mySubmissions.count ?? 0), detail: "Submitted on-chain"),
                MetricStripItem("Completed", value: TMH.formatCount(overview?.completedWork.count ?? 0), detail: "Accepted tasks"),
                MetricStripItem(
                    "Local Net P&L", value: TMH.formatSignedMicroPlus(store.totalLocalNetProfitMicroUsd),
                    detail: "Across \(TMH.plural(store.snap?.playbookCount ?? 0, "record"))"
                ),
            ])

            TaskmarketPayoutReconcileCard(store: store)

            TMSurface {
                VStack(alignment: .leading, spacing: 10) {
                    Text("Active Commitments").font(.headline)
                    if commitments.isEmpty && store.sandboxRuns.isEmpty {
                        Text("No active claims or sandbox runs yet. Explore open tasks to claim or solve locally.")
                            .font(.callout).foregroundStyle(.secondary)
                    } else {
                        TaskmarketFilterableList(
                            commitments, noun: "active commitments", prompt: "Filter commitments by task ID or summary",
                            query: filterBinding("commitments"), search: { "\($0.approvalSummary) \($0.taskId ?? "") \($0.phase)" }
                        ) { op in if let tid = op.taskId { commitmentCard(op: op, taskID: tid) } }
                        let extraRuns = store.sandboxRuns.values
                            .filter { run in !commitments.contains(where: { $0.taskId == run.taskId }) }
                            .sorted { $0.startedAt != $1.startedAt ? $0.startedAt > $1.startedAt : $0.taskId < $1.taskId }
                        ForEach(tmUniqueRows(extraRuns)) {
                            TMSandboxTimelineCard(store: store, run: $0.item, taskID: $0.item.taskId, rawJSON: nil)
                        }
                    }
                }
            }

            if let bids = overview?.myBids, !bids.isEmpty {
                TMSectionListCard(
                    title: "My Auction Bids", noun: "bids", prompt: "Filter bids by task ID or status",
                    items: bids, query: filterBinding("myBids"),
                    search: { "\($0.taskId ?? "") \($0.id) \($0.status ?? "") \($0.note ?? "")" }
                ) { bid in
                    let label = bid.taskId ?? bid.id
                    AdaptiveSplitRow(spacing: 8, trailingWrap: .trailing) {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(verbatim: label).tmLTRMono(.callout.monospaced()).help(label)
                            if let st = bid.status { Text(verbatim: st.capitalized).font(.caption2).foregroundStyle(.secondary) }
                        }
                    } trailing: {
                        HStack(spacing: 8) {
                            Text(verbatim: TMH.formatMicro(bid.amountMicroUsd)).tmAmountText()
                            if let tid = bid.taskId {
                                Button("Inspect") { Task { await store.inspectTask(tid) } }.tmPushButton(size: .mini)
                            }
                        }
                    }
                }
            }

            TMSectionListCard(
                title: "My Submissions", noun: "submissions", prompt: "Filter submissions by title, task ID, or status",
                items: overview?.mySubmissions ?? [], query: filterBinding("mySubs"),
                emptyText: "No submitted deliverables found for your wallet on this network.",
                search: { "\($0.title ?? "") \($0.taskId) \($0.status)" }
            ) { sub in
                let subTitle = sub.title ?? sub.taskId
                AdaptiveSplitRow(spacing: 8, trailingWrap: .trailing) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(verbatim: subTitle).font(.callout.weight(.medium))
                            .lineLimit(1).truncationMode(.middle).help(subTitle)
                        let files = TMH.plural(sub.artifactCount, "file")
                        Text(verbatim: "\(files) · \(sub.status.capitalized) · \(TMH.formatIsoShort(sub.submittedAt))")
                            .font(.caption.monospacedDigit()).foregroundStyle(.secondary)
                    }
                } trailing: {
                    Button("Review") {
                        store.openReviewSubmissions(taskID: sub.taskId, rewardMicro: nil)
                    }
                    .tmPushButton(size: .mini)
                }
            }

            if let completed = overview?.completedWork, !completed.isEmpty {
                TMSectionListCard(
                    title: "Completed Work", noun: "completed items", prompt: "Filter completed work by title or task ID",
                    items: completed, query: filterBinding("completedWork"), search: { "\($0.title) \($0.taskId)" }
                ) { item in
                    AdaptiveSplitRow(spacing: 8, trailingWrap: .trailing) {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(verbatim: item.title).font(.callout.weight(.medium))
                                .lineLimit(1).truncationMode(.tail).help(item.title)
                            Text(verbatim: TMH.formatIsoShort(item.completedAt))
                                .font(.caption2.monospacedDigit()).foregroundStyle(.secondary)
                        }
                    } trailing: {
                        HStack(spacing: 8) {
                            if let r = item.rating, r.isFinite {
                                Text(verbatim: "★ \(TMH.formatDecimalRating(r))")
                                    .font(.caption.monospacedDigit()).foregroundStyle(.secondary)
                            }
                            Text(verbatim: TMH.formatMicro(item.payoutMicroUsd)).tmAmountText().foregroundStyle(.green)
                        }
                    }
                }
            }

            if !staged.isEmpty {
                TMSectionListCard(
                    title: "Staged Deliverables", noun: "staged deliverables",
                    prompt: "Filter staged deliverables by filename or task ID",
                    items: staged, query: filterBinding("artifacts"),
                    search: { "\($0.fileName) \($0.taskId) \($0.artifactId) \($0.frozenSha256)" }
                ) { stagedArtifactRow($0) }
            }
        }
    }

    private func commitmentCard(op: TMOp, taskID tid: String) -> some View {
        let budget = store.snap?.taskBudgets?[tid]
        let wsFiles = store.workspaceFilesByTask[tid] ?? []
        return VStack(alignment: .leading, spacing: 8) {
            AdaptiveSplitRow(alignment: .top, spacing: 8, trailingWrap: .trailing) {
                VStack(alignment: .leading, spacing: 3) {
                    Text(verbatim: TMH.nonEmpty(op.approvalSummary) ?? tid).font(.callout.weight(.semibold)).lineLimit(2)
                    Text(verbatim: "Task \(tid) · \(op.phase)").tmLTRMono().foregroundStyle(.secondary)
                }
            } trailing: {
                TMFlowLayout(spacing: 6) {
                    Button("Solve in Pi Sandbox") {
                        Task { await store.solveInPiSandbox(taskID: tid, rawJSON: nil) }
                    }
                    .tmPushButton()
                    Button("Pick File…") { Task { await store.stageForCommittedTask(tid) } }.tmPushButton()
                    Button("Inspect") { Task { await store.inspectTask(tid) } }.tmPushButton()
                }
            }
            if let budget, (budget.maxCloudSpendMicroUsd > 0 || budget.spentCloudMicroUsd > 0) {
                TMCloudMarginMeterRow(store: store, budget: budget, taskID: tid, rawJSON: nil)
            }
            if let run = store.sandboxRuns[tid] { TMSandboxTimelineCard(store: store, run: run, taskID: tid, rawJSON: nil) }
            if !wsFiles.isEmpty { TMWorkspaceDeliverablesCard(store: store, taskID: tid, files: wsFiles) }
        }
        .tmItemCard(padding: 12, radius: 8, opacity: 0.025)
    }

    private func stagedArtifactRow(_ art: TMArtifact) -> some View {
        let fname = TMH.nonEmpty(art.fileName) ?? art.artifactId
        let needsAttention = !art.checkReport.passed || art.leakScan.isBlocked || art.leakScan.isBinaryUnscanned
        let reason: String? = store.isBusy ? "Working…"
            : (art.leakScan.isBlocked ? "Blocked by Private Data Mask (\(art.leakScan.blockSummary)) — remove matches and re-scan."
            : (!art.checkReport.passed ? "Fix failing acceptance checks and re-scan before submitting." : nil))
        let meta = "Task \(art.taskId) · \(CloakByteFormat.string(art.sizeBytes)) · sha256 \(TMH.shortMiddle(art.frozenSha256))"
        return VStack(alignment: .leading, spacing: 4) {
            AdaptiveSplitRow(spacing: 8, trailingWrap: .trailing) {
                VStack(alignment: .leading, spacing: 2) {
                    TMFlowLayout(spacing: 5) {
                        Text(verbatim: fname).font(.callout.weight(.medium)).lineLimit(1).truncationMode(.middle).help(fname)
                        TMDotSep()
                        Text(art.checkReport.passed ? "Checks OK" : "Checks failed")
                            .font(.caption.weight(.medium)).foregroundStyle(art.checkReport.passed ? Color.secondary : Color.red)
                        TMDotSep()
                        TMLeakStatusText(scan: art.leakScan)
                    }
                    Text(verbatim: meta).tmLTRMono(.caption2.monospaced()).monospacedDigit().foregroundStyle(.secondary)
                }
            } trailing: {
                TMFlowLayout(spacing: 6) {
                    if needsAttention {
                        Button("Reveal in Finder") { store.revealArtifactInFinder(art) }.tmPushButton()
                        Button("Re-scan") { Task { await store.rescanStagedArtifact(art) } }
                            .tmPushButton().disabled(store.isBusy)
                    }
                    Button("Submit Work…") {
                        Task { await store.prepareActionWithGate(kind: "submitWork", taskID: art.taskId, artifactID: art.artifactId) }
                    }
                    .tmPrimaryButton().disabled(reason != nil).tip(reason ?? "Submit this staged deliverable (Touch ID confirmed).")
                }
            }
            if !art.leakScan.findings.isEmpty || art.leakScan.hasPrivateTermHits {
                Text(verbatim: "Leak Scan: \(art.leakScan.blockDetail)").font(.caption2)
                    .foregroundStyle(art.leakScan.isBlocked ? .red : .orange)
            }
        }
        .tmItemCard(opacity: 0.025)
    }
}

// MARK: - Tab 3: Request (Post Task + Clean-Room Diff + Hidden Auto-Grading Tests + My Posted Tasks)

struct TaskmarketRequestTab: View {
    @Bindable var store: TaskmarketStore
    @State private var showLookupOtherTask = false
    @State private var postedQuery = ""

    var body: some View {
        let net = TaskmarketNetwork(rawValue: store.activeChainID) ?? .base
        let rewardMicro = TMH.parseMicro(store.postRewardUSD)
        let durSecs = TMH.parseDurationSeconds(store.postDurationHours)
        let descCount = store.postDescription.trimmingCharacters(in: .whitespacesAndNewlines).count
        let tagCount = store.postTags.split(separator: ",")
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }.count
        let postedTasks = store.myWorkOverview?.myPostedTasks ?? []

        TMCenteredScrollPage {
            TMSurface {
                VStack(alignment: .leading, spacing: 12) {
                    AdaptiveSplitRow(alignment: .top, spacing: 8, trailingWrap: .trailing) {
                        VStack(alignment: .leading, spacing: 2) {
                            Text("Post a Task").font(.headline)
                            Text("Checked locally before leaving your Mac. Nothing signs until you confirm with Touch ID.")
                                .font(.caption).foregroundStyle(.secondary).tmWrapText()
                        }
                    } trailing: {
                        Text(verbatim: "\(TMH.formatCount(descCount)) / 32,000")
                            .font(.caption2.monospacedDigit())
                            .foregroundStyle(descCount > 32_000 ? .red : (descCount > 28_000 ? .orange : .secondary))
                    }
                    TMEditorBox(text: $store.postDescription, minHeight: 96, invalid: descCount > 32_000)
                    TMFlowLayout(spacing: 12) {
                        TMLabeledInput("Reward (\(net.stableSymbol))", text: $store.postRewardUSD, placeholder: "1.00", width: 104)
                        TMLabeledInput("Fee Ceiling", text: $store.postFeeUSD, placeholder: "0.05", width: 88)
                        TMLabeledInput("Duration (hrs)", text: $store.postDurationHours, placeholder: "24", width: 92)
                        TMLabeledPicker("Work Mode", selection: $store.postMode) {
                            ForEach(TaskmarketWorkMode.allCases.filter { $0 != .all }) { Text($0.label).tag($0.rawValue) }
                        }
                        TMLabeledPicker("Terms", selection: $store.postTermsPreset) {
                            ForEach(TaskmarketTermsPreset.allCases) { Text($0.label).tag($0) }
                        }
                    }
                    VStack(alignment: .leading, spacing: 4) {
                        AdaptiveSplitRow(spacing: 6, trailingWrap: .trailing) {
                            Text("Tags (comma-separated)").font(.caption2).foregroundStyle(.secondary)
                        } trailing: {
                            Text(verbatim: "\(TMH.formatCount(tagCount))/12 \(tagCount == 1 ? "tag" : "tags")")
                                .font(.caption2.monospacedDigit()).foregroundStyle(tagCount > 12 ? .red : .secondary)
                        }
                        TextField("Task tags", text: $store.postTags, prompt: Text("data-cleaning, json-extraction"))
                            .labelsHidden().textFieldStyle(.roundedBorder)
                    }
                    Divider()
                    cleanRoomSection(descCount: descCount)
                    Divider()
                    holdoutsDisclosure
                    let postTotal = rewardMicro.addingReportingOverflow(TMH.parseMicro(store.postFeeUSD))
                    TMBalanceGuidanceBanner(store: store, requiredMicro: postTotal.overflow ? UInt64.max : postTotal.partialValue)
                    let postReason: String? = store.isBusy ? "Working…"
                        : (store.isPaused ? "Taskmarket is paused — resume earning to post a task."
                        : (descCount == 0 ? "Enter a task description first."
                        : (descCount > 32_000 ? "Description exceeds 32,000 characters."
                        : (tagCount > 12 ? "Use at most 12 tags."
                        : (rewardMicro == 0 ? "Enter a positive reward amount."
                        : (durSecs == nil ? "Enter a valid positive duration in hours." : nil))))))
                    AdaptiveSplitRow(spacing: 10, verticalSpacing: 8, trailingWrap: .trailing) {
                        Button {
                            ShieldedWallet.shared.pendingPrivateFund = .init(network: .base, target: "taskmarket_requester")
                            AppDelegate.current?.showShieldedWallet(rail: .privacyPools)
                        } label: { Label("Fund Privately…", systemImage: "lock.shield") }
                        .tmPushButton().disabled(net != .base)
                        .tip(net == .base
                            ? "Fund a fresh Base requester address via Privacy Pools v2 over Tor."
                            : "Switch to Base Mainnet to fund privately.")
                    } trailing: {
                        Button("Post Task…") {
                            store.postChain = net
                            Task { await store.submitPostTaskDraft() }
                        }
                        .tmPrimaryButton(size: .regular).disabled(postReason != nil)
                        .tip(postReason ?? "Check brief and confirm with Touch ID.")
                        .accessibilityIdentifier("cloak.taskmarket.postTaskButton")
                    }
                }
            }

            TMSurface {
                VStack(alignment: .leading, spacing: 10) {
                    TMCardHeader(title: "My Posted Tasks (\(TMH.formatCount(postedTasks.count)))") {
                        Task { await store.loadMyWorkOverview() }
                    }
                    if postedTasks.isEmpty {
                        Text("Tasks you post from this wallet appear here automatically for 1-click submission review and settlement.")
                            .font(.caption).foregroundStyle(.secondary)
                    } else {
                        TaskmarketFilterableList(
                            postedTasks, noun: "posted tasks", prompt: "Filter posted tasks by title, mode, or status",
                            query: $postedQuery, search: { "\($0.displayTitle) \($0.mode ?? "") \($0.status ?? "") \($0.id)" }
                        ) { postedTaskCard($0) }
                    }
                    Divider()
                    DisclosureGroup("Look up another Task ID…", isExpanded: $showLookupOtherTask) {
                        VStack(alignment: .leading, spacing: 8) {
                            AdaptiveSplitRow(spacing: 8, verticalSpacing: 6, leadingMinWidth: 140, trailingWrap: .trailing) {
                                TextField("Task ID", text: $store.reviewTaskID, prompt: Text("Paste any Task ID to inspect or unwind"))
                                    .labelsHidden().textFieldStyle(.roundedBorder).environment(\.layoutDirection, .leftToRight)
                            } trailing: {
                                Button("Review Submissions…") {
                                    store.openReviewSubmissions(taskID: store.reviewTaskID, rewardMicro: nil)
                                }
                                .tmPrimaryButton().disabled(TMH.nonEmpty(store.reviewTaskID) == nil)
                                .accessibilityIdentifier("cloak.taskmarket.reviewSubmissionsButton")
                            }
                            TMFlowLayout(spacing: 6) {
                                let tid = TMH.nonEmpty(store.reviewTaskID)
                                TMGateActionButton(
                                    store: store, title: "Settle Lapsed", kind: "settleTask",
                                    taskID: tid, controlSize: .mini, disabled: tid == nil
                                )
                                TMGateActionButton(
                                    store: store, title: "Refund Expired", kind: "refundExpired",
                                    taskID: tid, controlSize: .mini, disabled: tid == nil
                                )
                                TMGateActionButton(
                                    store: store, title: "Cancel Open", kind: "cancelTask",
                                    taskID: tid, controlSize: .mini, disabled: tid == nil
                                )
                            }
                        }
                        .padding(.top, 6)
                    }
                    .font(.caption)
                }
            }
        }
    }

    private func cleanRoomSection(descCount: Int) -> some View {
        let subtitle = "Replaces private names and internal terms with safe placeholders before posting; "
            + "Cloak restores them automatically when reviewing submissions."
        return VStack(alignment: .leading, spacing: 8) {
            Toggle(isOn: $store.autoRedactEnabled) {
                VStack(alignment: .leading, spacing: 1) {
                    Text("Auto-Redact Company Names & Secrets").font(.callout.weight(.medium))
                    Text(subtitle).font(.caption).foregroundStyle(.secondary)
                }
            }
            .toggleStyle(.switch)
            if store.autoRedactEnabled || store.cleanRoomResult != nil {
                TMEditorBox(text: $store.cleanRoomAliasText, minHeight: 54, font: .caption.monospaced())
                Text("Format: `AcmeCorp => ClientA` or one term per line to auto-alias.")
                    .font(.caption2).foregroundStyle(.secondary)
                TMFlowLayout(spacing: 8) {
                    Toggle("Strip code comments", isOn: $store.cleanRoomStripComments)
                        .toggleStyle(.checkbox).controlSize(.small)
                    Button("Compile & Preview Redaction") { Task { await store.compileCleanRoomBrief() } }
                        .tmPushButton().disabled(descCount == 0 || store.isBusy)
                    if store.cleanRoomOriginalBackup != nil {
                        Button("Restore Original") { store.restoreOriginalBriefFromCleanRoom() }.tmPushButton()
                    }
                }
                if let cr = store.cleanRoomResult {
                    let origCol = cleanRoomDiffColumn(
                        "Original (Private on Mac)", text: store.cleanRoomOriginalBackup ?? "", accent: false
                    )
                    let pubCol = cleanRoomDiffColumn("Public Brief (Posted to Taskmarket)", text: cr.abstractedBrief, accent: true)
                    VStack(alignment: .leading, spacing: 8) {
                        TMFlowLayout(spacing: 5) {
                            let aliases = TMH.plural(cr.aliasCount, "alias", "aliases")
                            Text(verbatim: "Local map sealed (\(aliases)) · \(TMH.plural(cr.replacementsApplied, "replacement"))")
                                .font(.caption.weight(.medium).monospacedDigit()).foregroundStyle(.secondary)
                            TMDotSep()
                            Text(cr.residualDisclosureScan.passed ? "Public brief clean" : "Check findings")
                                .font(.caption.weight(.medium))
                                .foregroundStyle(cr.residualDisclosureScan.passed ? Color.secondary : Color.orange)
                        }
                        ViewThatFits(in: .horizontal) {
                            HStack(alignment: .top, spacing: 10) {
                                origCol.frame(minWidth: 220, maxWidth: .infinity)
                                pubCol.frame(minWidth: 220, maxWidth: .infinity)
                            }
                            VStack(alignment: .leading, spacing: 10) {
                                origCol
                                pubCol
                            }
                        }
                    }
                    .tmItemCard(padding: 10, radius: 8, opacity: 0.02)
                }
            }
        }
    }

    private func cleanRoomDiffColumn(_ title: String, text: String, accent: Bool) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(title).font(.caption.weight(.semibold)).foregroundStyle(accent ? Color.accentColor : .secondary)
            ScrollView { Text(verbatim: text).font(.caption).frame(maxWidth: .infinity, alignment: .leading) }
                .frame(minHeight: 72, maxHeight: 160).padding(8)
                .background(
                    accent ? Color.accentColor.opacity(0.06) : Color.primary.opacity(0.03),
                    in: RoundedRectangle(cornerRadius: 6, style: .continuous)
                )
        }
    }

    private var holdoutsDisclosure: some View {
        let infoCopy = "Assertions stay encrypted on your Mac and are never uploaded. "
            + "Cloak runs deterministic checks automatically and runs sandboxed test commands inside the Pi MicroVM."
        return DisclosureGroup {
            VStack(alignment: .leading, spacing: 8) {
                Text(infoCopy).font(.caption).foregroundStyle(.secondary)
                TMFlowLayout(spacing: 8) {
                    TMLabeledPicker("Test Type", selection: $store.newHoldoutKind) {
                        Text("JSON Pointer Equals").tag("jsonPointerEquals")
                        Text("JSON Numeric Range").tag("jsonNumericRange")
                        Text("CSV Cell Equals (row:col)").tag("csvCellEquals")
                        Text("Regex Match").tag("regexMatch")
                        Text("Contains Text").tag("containsText")
                        Text("Exact SHA-256").tag("exactSha256")
                        Text("Pi Sandbox Command").tag("sandboxedCommand")
                    }
                    TMLabeledInput("Label", text: $store.newHoldoutLabel, placeholder: "Hidden accuracy test", width: 150)
                    if ["jsonPointerEquals", "jsonNumericRange", "csvCellEquals"].contains(store.newHoldoutKind) {
                        TMLabeledInput(
                            store.newHoldoutKind == "csvCellEquals" ? "Row:Col" : "JSON Pointer",
                            text: $store.newHoldoutTarget, placeholder: "/metrics/score", width: 130
                        )
                    }
                    let expLabel = store.newHoldoutKind == "jsonNumericRange" ? "Min"
                        : (store.newHoldoutKind == "sandboxedCommand" ? "Test Command" : "Expected / Pattern")
                    TMLabeledInput(
                        expLabel, text: $store.newHoldoutExpected,
                        placeholder: store.newHoldoutKind == "sandboxedCommand" ? "pytest -q" : "0.95", width: 150
                    )
                    if store.newHoldoutKind == "jsonNumericRange" {
                        TMLabeledInput("Max", text: $store.newHoldoutMax, placeholder: "1.0", width: 76)
                    }
                    TMLabeledInput("File Glob", text: $store.newHoldoutGlob, placeholder: "*.json", width: 84)
                    TMLabeledInput("Pass %", text: $store.holdoutThresholdPct, placeholder: "100", width: 58)
                    Button("Add Test") { store.addHoldoutDraftItem() }.tmPushButton()
                }
                ForEach(tmUniqueRows(store.holdoutItems)) { entry in
                    let item = entry.item
                    let specDesc = item.target.isEmpty ? item.expected : "\(item.target) = \(item.expected)"
                    AdaptiveSplitRow(spacing: 8, trailingWrap: .trailing) {
                        TMFlowLayout(spacing: 6) {
                            Text(verbatim: item.label).font(.caption.weight(.medium))
                            Text(verbatim: "\(item.kind) · \(specDesc)")
                                .tmLTRMono(.caption2.monospaced()).foregroundStyle(.secondary)
                        }
                    } trailing: {
                        Button("Remove") { store.removeHoldoutDraftItem(item.id) }.tmPushButton(size: .mini)
                    }
                }
            }
            .padding(.top, 6)
        } label: {
            Text("Hidden Auto-Grading Tests (\(TMH.formatCount(store.holdoutItems.count)) sealed locally)")
                .font(.callout.weight(.medium)).monospacedDigit()
        }
    }

    private func postedTaskCard(_ task: TMRichTaskSummary) -> some View {
        let meta = "\(TaskmarketWorkMode.displayLabel(for: task.mode)) · \(TMH.formatMicro(task.rewardMicroUsd)) · "
            + "\(TMH.plural(task.submissionCount, "submission")) · \((task.status ?? "open").capitalized)"
        return AdaptiveSplitRow(alignment: .top, spacing: 10, trailingWrap: .trailing) {
            VStack(alignment: .leading, spacing: 3) {
                Text(verbatim: task.displayTitle).font(.callout.weight(.semibold)).lineLimit(2).help(task.displayTitle)
                Text(verbatim: meta).font(.caption.monospacedDigit()).foregroundStyle(.secondary)
            }
        } trailing: {
            TMFlowLayout(spacing: 6) {
                Button("Review Submissions") {
                    store.openReviewSubmissions(
                        taskID: task.id, rewardMicro: task.rewardMicroUsd, evaluatorAddress: task.settlement.evaluator
                    )
                }
                .tmPrimaryButton()
                Button("Update…") {
                    store.updateRewardUSD = ArcUSDC(microUnits: task.rewardMicroUsd).plainUSDString
                    store.updateDurationHours = ""
                    store.activeSheet = .updateTaskComposer(taskID: task.id, title: task.displayTitle)
                }
                .tmPushButton()
                TMGateActionButton(store: store, title: "Settle", kind: "settleTask", taskID: task.id)
                TMGateActionButton(store: store, title: "Refund", kind: "refundExpired", taskID: task.id)
            }
        }
        .tmItemCard(padding: 10, radius: 8, opacity: 0.025)
    }
}

// MARK: - Tab 4: Agents & Setup

struct TaskmarketSetupTab: View {
    @Bindable var settings: AppSettings
    let supervisor: Supervisor
    @Bindable var store: TaskmarketStore

    @State private var showAdvancedSetup = false
    @State private var tapExternalURL: URL?
    @State private var filterQueries: [String: String] = [:]
    @ScaledMetric(relativeTo: .body) private var torPortFieldWidth: CGFloat = 130

    private func filterBinding(_ key: String) -> Binding<String> {
        Binding(get: { filterQueries[key] ?? "" }, set: { filterQueries[key] = $0 })
    }

    var body: some View {
        TMCenteredScrollPage {
            storefrontSection
            TMTapVerificationCard(store: store, externalURL: $tapExternalURL)
            sponsoredVaultsSection
            mcpAgentsSection
            guardrailsSection
            walletAndAdvancedSection
        }
        .cloakExternalBrowserSheet($tapExternalURL)
    }

    private var storefrontSection: some View {
        TMSurface {
            VStack(alignment: .leading, spacing: 10) {
                AdaptiveSplitRow(spacing: 8, trailingWrap: .trailing) {
                    Label("ERC-8004 Agent Storefront", systemImage: "person.badge.shield.checkmark").font(.headline)
                } trailing: {
                    TMFlowLayout(spacing: 6) {
                        if let p = store.agentProfile {
                            Text(p.erc8004Registered ? "ERC-8004 verified" : "Unregistered")
                                .font(.caption.weight(.medium)).foregroundStyle(.secondary)
                        }
                        Button(store.loadingAgentProfile ? "Loading…" : "Refresh") {
                            Task { await store.loadAgentProfile(bypassCache: true) }
                        }
                        .tmPushButton(size: .mini).disabled(store.walletAddr == nil || store.loadingAgentProfile)
                    }
                }
                if let prof = store.agentProfile {
                    TMFlowLayout(spacing: 14) {
                        TMStatMini("Completed", TMH.formatCount(prof.completedTasks))
                        TMStatMini("Rating", prof.averageRating.map { TMH.formatDecimalRating($0) } ?? "—")
                        TMStatMini("Total Earned", TMH.formatMicro(prof.totalEarningsMicroUsd))
                        if let aid = prof.agentId { TMStatMini("Agent ID", "#\(aid)") }
                    }
                    if prof.statsDegraded == true {
                        Text("Some stats temporarily unavailable").font(.caption2).foregroundStyle(.secondary)
                    }
                } else if store.walletAddr == nil {
                    Text("Create or seal a Base wallet below to register your public display name and storefront profile.")
                        .font(.caption).foregroundStyle(.secondary)
                }
                AdaptiveSplitRow(spacing: 8, verticalSpacing: 6, leadingMinWidth: 140, trailingWrap: .trailing) {
                    TextField("Display Name", text: $store.displayNameDraft, prompt: Text("Public agent display name (1–40 chars)"))
                        .textFieldStyle(.roundedBorder)
                } trailing: {
                    Button("Save Name") { Task { await store.saveAgentDisplayName() } }
                        .tmPushButton().disabled(!store.vaultWalletSealed || store.isBusy)
                        .tip(store.vaultWalletSealed ? "Save public agent display name." : "Set up a Taskmarket wallet first.")
                }
                Divider()
                Toggle("List this agent publicly in Taskmarket's directory", isOn: $store.listingListed)
                    .font(.callout.weight(.medium)).toggleStyle(.switch)
                TMFlowLayout(spacing: 12) {
                    TMLabeledPicker("Availability", selection: $store.listingAvailability) {
                        Text("Available").tag("available")
                        Text("Busy").tag("busy")
                        Text("Offline").tag("offline")
                    }
                    TMLabeledInput("Capacity", text: $store.listingCapacityText, placeholder: "2", width: 72)
                    TMLabeledInput("Roles", text: $store.listingRolesText, placeholder: "worker, reviewer", width: 160)
                    TMLabeledInput(
                        "Specialties", text: $store.listingSpecialtiesText,
                        placeholder: "rust, solidity, data-cleaning", width: 220, maxWidth: 320
                    )
                }
                TextField(
                    "Storefront Bio", text: $store.listingDescription,
                    prompt: Text("Describe your local models, verification standards, and turnaround")
                )
                .textFieldStyle(.roundedBorder)
                HStack {
                    Spacer()
                    Button("Save Storefront Listing") { Task { await store.saveAgentListing() } }
                        .tmPrimaryButton().disabled(!store.vaultWalletSealed || store.isBusy)
                        .tip(store.vaultWalletSealed
                            ? "Publish or update your public storefront listing."
                            : "Set up a Taskmarket wallet first.")
                }
            }
        }
    }

    private var sponsoredVaultsSection: some View {
        TMSurface {
            VStack(alignment: .leading, spacing: 8) {
                AdaptiveSplitRow(spacing: 8, trailingWrap: .trailing) {
                    Label("Sponsored Vaults & Bonus Pools", systemImage: "sparkles").font(.headline)
                } trailing: {
                    Button("Refresh") { Task { await store.loadSponsoredVaults() } }.tmPushButton(size: .mini)
                }
                if let sv = store.sponsoredVaults, (!sv.vaults.isEmpty || !sv.workerRewards.isEmpty) {
                    TaskmarketFilterableList(
                        sv.vaults, noun: "sponsored vaults", prompt: "Filter sponsored vaults by name or sponsor",
                        query: filterBinding("vaults"), spacing: 6, search: { "\($0.name) \($0.sponsor ?? "") \($0.status ?? "")" }
                    ) { v in
                        AdaptiveSplitRow(spacing: 8, trailingWrap: .trailing) {
                            VStack(alignment: .leading, spacing: 1) {
                                Text(verbatim: v.name).font(.callout.weight(.medium))
                                    .lineLimit(1).truncationMode(.tail).help(v.name)
                                if let sp = v.sponsor {
                                    Text(verbatim: sp).font(.caption2).foregroundStyle(.secondary)
                                        .lineLimit(1).truncationMode(.tail).help(sp)
                                }
                            }
                        } trailing: {
                            Text(verbatim: "\(TMH.formatMicro(v.remainingMicroUsd)) remaining")
                                .tmAmountText(.caption).foregroundStyle(.secondary)
                        }
                    }
                    if !sv.workerRewards.isEmpty {
                        Divider()
                        Text("Your Sponsored Rewards (\(TMH.formatCount(sv.workerRewards.count)))").font(.caption.weight(.semibold))
                        TaskmarketFilterableList(
                            sv.workerRewards, noun: "sponsored rewards", prompt: "Filter rewards by task ID, token, or status",
                            query: filterBinding("workerRewards"), spacing: 6,
                            search: { "\($0.taskId ?? "") \($0.id) \($0.symbol) \($0.status)" }
                        ) { r in
                            AdaptiveSplitRow(spacing: 8, trailingWrap: .trailing) {
                                TMPartyLabel(display: r.taskId ?? r.id, fullTooltip: r.taskId ?? r.id)
                            } trailing: {
                                Text(verbatim: "\(TMH.formatMicro(r.amountMicroUsd)) \(r.symbol)")
                                    .tmAmountText(.caption.weight(.semibold))
                            }
                        }
                    }
                } else {
                    Text("No active sponsored bonus vaults loaded on this network.").font(.caption).foregroundStyle(.secondary)
                }
            }
        }
    }

    private var mcpAgentsSection: some View {
        let mcpCopy = "Connect Claude Code, Codex, Cursor, OpenCode, Goose, Pi, or Hermes so they can browse tasks, "
            + "create workspaces, stage outputs, and propose submissions — never signing without your Touch ID."
        return TMSurface {
            VStack(alignment: .leading, spacing: 10) {
                Text("Connected Coding Agents (MCP)").font(.headline)
                Text(mcpCopy).font(.caption).foregroundStyle(.secondary)
                CopyableAddressRow("MCP Endpoint", value: store.agentMcpEndpoint)
                TMFlowLayout(spacing: 8) {
                    Button("Copy Live MCP JSON (Real Key)") { Task { await store.copyLiveMcpConfigWithRealKey() } }
                        .tmPrimaryButton().accessibilityIdentifier("cloak.taskmarket.copyMcpConfig")
                    Button("Copy `cloak-auto-economy`") { store.copyEconomyAutoModelID() }.tmPushButton()
                    Button("Copy CLI Quickstart") {
                        store.copyToPasteboard(store.agentCliQuickstart, label: "Copied CLI quickstart commands.")
                    }
                    .tmPushButton().accessibilityIdentifier("cloak.taskmarket.copyCliQuickstart")
                }
                if !store.mcpTools.isEmpty {
                    Divider()
                    ForEach(store.mcpTools) { tool in
                        let connected = store.wiredMcpToolIDs.contains(tool.id)
                        AdaptiveSplitRow(spacing: 8, trailingWrap: .trailing) {
                            TMFlowLayout(spacing: 5) {
                                Text(verbatim: tool.name).font(.callout.weight(.medium))
                                if connected {
                                    TMDotSep()
                                    Text("Connected").font(.caption.weight(.medium)).foregroundStyle(.secondary)
                                }
                            }
                        } trailing: {
                            let label = store.wiringMcpToolID == tool.id
                                ? "Connecting…" : (connected ? "Reconnect" : "Connect MCP")
                            Button(label) { Task { await store.connectAgentHarnessMCP(tool) } }
                                .tmPushButton().disabled(store.wiringMcpToolID != nil)
                        }
                    }
                }
            }
        }
    }

    private var guardrailsSection: some View {
        TMSurface {
            VStack(alignment: .leading, spacing: 12) {
                Text("Autopilot, Live Watcher & Guardrails").font(.headline)
                TMConfigSwitchRow(
                    title: "Live Background Watcher",
                    subtitle: "Quietly polls market events in the background and updates the unread indicator.",
                    value: store.snap?.config.watcherEnabled ?? true
                ) { await store.patchConfig(watcherEnabled: $0) }
                TMSettingPickerRow(title: "Watcher Polling Interval", pickerTitle: "Interval", selection: Binding(
                    get: { store.snap?.config.watcherIntervalSecs ?? 45 },
                    set: { v in Task { await store.patchConfig(watcherIntervalSecs: v) } }
                )) {
                    Text("15s").tag(UInt64(15))
                    Text("30s").tag(UInt64(30))
                    Text("45s (Default)").tag(UInt64(45))
                    Text("60s").tag(UInt64(60))
                    Text("120s").tag(UInt64(120))
                }
                Divider()
                VStack(alignment: .leading, spacing: 6) {
                    TMCardHeader(
                        title: "Server Wakeup Filters (\(TMH.formatCount(store.wakeupFilters.count)))",
                        font: .callout.weight(.medium)
                    ) { Task { await store.loadWakeupFilters() } }
                    TaskmarketFilterableList(
                        store.wakeupFilters, noun: "wakeup filters", prompt: "Filter wakeup rules by name, matcher, or status",
                        query: filterBinding("wakeupFilters"), spacing: 6, search: { "\($0.name) \($0.summary) \($0.status)" }
                    ) { wf in
                        AdaptiveSplitRow(spacing: 8, trailingWrap: .trailing) {
                            VStack(alignment: .leading, spacing: 1) {
                                Text(verbatim: wf.name).font(.caption.weight(.semibold))
                                    .lineLimit(1).truncationMode(.tail).help(wf.name)
                                Text(verbatim: wf.summary).font(.caption2.monospaced()).foregroundStyle(.secondary)
                                    .lineLimit(1).truncationMode(.tail).environment(\.layoutDirection, .leftToRight).help(wf.summary)
                            }
                        } trailing: {
                            Text(verbatim: wf.status.capitalized).font(.caption.weight(.medium)).foregroundStyle(.secondary)
                        }
                    }
                    TMFlowLayout(spacing: 8) {
                        TMLabeledInput("Filter Name", text: $store.newWakeupName, placeholder: "High-value Rust", width: 140)
                        TMLabeledPicker("Mode", selection: $store.newWakeupMode) {
                            ForEach(TaskmarketWorkMode.allCases) { Text($0.label).tag($0.rawValue) }
                        }
                        TMLabeledInput("Min Reward", text: $store.newWakeupMinRewardUSD, placeholder: "2.00", width: 84)
                        TMLabeledInput("Tags", text: $store.newWakeupTagsText, placeholder: "rust, audit", width: 140)
                        Button("Create Filter") { Task { await store.createWakeupFilter() } }
                            .tmPushButton().disabled(!store.vaultWalletSealed || store.isBusy)
                            .tip(store.vaultWalletSealed ? "Create a server wakeup filter rule." : "Set up a Taskmarket wallet first.")
                    }
                }
                Divider()
                TMConfigSwitchRow(
                    title: "Supervised Autopilot Matching",
                    subtitle: "Highlights and queues high-margin matching tasks for your Touch ID approval.",
                    value: store.snap?.config.autopilotEnabled ?? false
                ) { await store.patchConfig(autopilotEnabled: $0) }
                TMFlowLayout(spacing: 10) {
                    TMLabeledInput("Min Reward USD", text: $store.autopilotMinRewardUSD, placeholder: "3.00", width: 100)
                    TMLabeledInput("Min Margin %", text: $store.autopilotMinMarginText, placeholder: "80", width: 84)
                    Button("Save Thresholds") { Task { await store.saveAutopilotThresholds() } }.tmPushButton()
                }
                Divider()
                TMConfigSwitchRow(
                    title: "Enable Paid Taskmarket Actions",
                    subtitle: "Allows claiming, bidding, submitting, and posting (public browsing is always available under All modes).",
                    value: store.snap?.config.enabled ?? false
                ) { await store.patchConfig(enabled: $0) }.accessibilityIdentifier("cloak.taskmarket.toggleEnabled")
                TMConfigSwitchRow(
                    title: "Pause All New Commitments",
                    subtitle: "Stops new claims and task postings while keeping active commitments intact.",
                    value: store.snap?.config.paused ?? false
                ) { await store.patchConfig(paused: $0) }.accessibilityIdentifier("cloak.taskmarket.togglePaused")
                TMConfigSwitchRow(
                    title: "Pause Worker Earning",
                    subtitle: "Pauses new task claims, bids, pitches, and campaign entries while requester actions remain available.",
                    value: store.snap?.config.workerPaused ?? false
                ) { await store.patchConfig(workerPaused: $0) }.accessibilityIdentifier("cloak.taskmarket.toggleWorkerPaused")
                TMConfigSwitchRow(
                    title: "Allow Agents to Propose Paid Task Requests",
                    subtitle: "Permits connected MCP coding agents to draft and propose new paid tasks for your Touch ID confirmation.",
                    value: store.snap?.config.agentRequesterEnabled ?? true
                ) { await store.patchConfig(agentRequesterEnabled: $0) }.accessibilityIdentifier("cloak.taskmarket.toggleAgentRequester")
                TMConfigSwitchRow(
                    title: "Require Touch ID on Financial Actions",
                    subtitle: "Prompts macOS biometric or password confirmation before signing paid actions.",
                    value: store.snap?.config.requireBiometricOnFinancialOps ?? true
                ) { await store.patchConfig(requireBiometricOnFinancialOps: $0) }
                    .accessibilityIdentifier("cloak.taskmarket.toggleBiometric")
                TMSettingPickerRow(title: "Default Coding Agent", pickerTitle: "Default Agent", selection: Binding(
                    get: { store.snap?.config.defaultAgentHarness ?? "" },
                    set: { v in Task { await store.patchConfig(defaultAgentHarness: .some(v.isEmpty ? nil : v)) } }
                )) {
                    Text("Cloak Isolated Chat (Built-in)").tag("")
                    ForEach(store.allDetectedTools) { Text(verbatim: $0.name).tag($0.id) }
                    if let missing = store.missingDefaultHarnessID {
                        Text(verbatim: "\(missing) (Not Detected)").tag(missing)
                    }
                }
                TMSettingPickerRow(title: "Worker Cloud Margin Cap", pickerTitle: "Margin Cap", selection: Binding(
                    get: { Int(store.snap?.config.workerMarginCapBps ?? 5000) },
                    set: { v in Task { await store.patchConfig(workerMarginCapBps: UInt16(v)) } }
                )) {
                    Text("25% of reward").tag(2500)
                    Text("50% (Default)").tag(5000)
                    Text("75% of reward").tag(7500)
                    Text("Off (global cap only)").tag(0)
                }
                Divider()
                deviceGrantSection
            }
        }
    }

    private var deviceGrantSection: some View {
        let spent = TMH.formatMicro(store.snap?.config.grant.feeSpentMicroUsd ?? 0)
        let expires = TMH.formatIsoShort(store.snap?.config.grant.expiresAt)
        return VStack(alignment: .leading, spacing: 8) {
            AdaptiveSplitRow(spacing: 8, verticalSpacing: 4, trailingWrap: .trailing) {
                Text(verbatim: "Device Grant · Spent \(spent) / 24h · Expires \(expires)")
                    .font(.caption.monospacedDigit())
                    .foregroundStyle(store.grantExpired || store.feeAllowanceExhausted ? Color.orange : .secondary)
            } trailing: {
                if store.grantExpired {
                    Button("Renew 24h") { Task { await store.renewGrant24h() } }
                        .tmPrimaryButton(size: .mini).disabled(store.isBusy)
                }
            }
            TMFlowLayout(spacing: 10) {
                TMLabeledInput("24h Fee Cap USD", text: $store.feeCapUSD, placeholder: "0.50", width: 96)
                VStack(alignment: .leading, spacing: 4) {
                    Text("Expiry").font(.caption2).foregroundStyle(.secondary)
                    AdaptiveSegmentedPicker(title: "Expiry", selection: $store.grantExpiryPreset) {
                        ForEach(TaskmarketGrantExpiryPreset.allCases) { Text($0.rawValue).tag($0) }
                    }
                }
                if store.grantExpiryPreset == .custom {
                    TMLabeledInput("Hours", text: $store.grantExpiryHours, placeholder: "24", width: 68)
                }
            }
            AdaptiveSplitRow(spacing: 8, verticalSpacing: 6, leadingMinWidth: 140, trailingWrap: .trailing) {
                TextField("Allowed categories", text: $store.grantCategoriesText, prompt: Text("data-cleaning, json-extraction"))
                    .textFieldStyle(.roundedBorder)
            } trailing: {
                Button("Save Grant") { Task { await store.saveGrant() } }.tmPrimaryButton()
            }
            Stepper("Max Active Commitments: \(store.snap?.config.grant.maxActiveCommitments ?? 1)", value: Binding(
                get: { store.snap?.config.grant.maxActiveCommitments ?? 1 },
                set: { v in Task { await store.updateGrant(maxCommitments: v) } }
            ), in: 1...5).monospacedDigit()
        }
    }

    private var walletAndAdvancedSection: some View {
        let cid = store.activeChainID
        let osManaged = store.snap?.walletStatus?.isOsManagedBacking ?? false
        let activeNet = TaskmarketNetwork(rawValue: cid) ?? .base
        return TMSurface {
            VStack(alignment: .leading, spacing: 10) {
                Text("Wallet, Withdrawal Pin & Legal").font(.headline)
                if store.vaultWalletSealed, let addr = store.walletAddr {
                    AdaptiveSplitRow(spacing: 8, trailingWrap: .trailing) {
                        Label(
                            osManaged ? "Keychain Vault" : "Local Key File",
                            systemImage: osManaged ? "lock.shield" : "exclamationmark.triangle"
                        )
                        .font(.caption.weight(.medium)).foregroundStyle(osManaged ? Color.secondary : Color.orange)
                    } trailing: {
                        TMFlowLayout(spacing: 8) {
                            if let bal = store.walletBalance {
                                if let rpcErr = TMH.nonEmpty(bal.rpcError) {
                                    Text("Balance unavailable").font(.caption.weight(.medium)).foregroundStyle(.orange).help(rpcErr)
                                } else {
                                    let balLine = "\(TMH.formatMicro(bal.stableMicroUsd)) \(bal.stableSymbol)"
                                        + " · \(TMH.formatWei(bal.nativeWei)) \(bal.nativeSymbol)"
                                    Text(verbatim: balLine).font(.caption.monospacedDigit()).foregroundStyle(.secondary)
                                }
                            }
                            Button(store.walletBalance?.rpcError != nil ? "Retry" : "Refresh") {
                                Task { await store.refreshWalletBalance() }
                            }
                            .tmPushButton(size: .mini).accessibilityIdentifier("cloak.taskmarket.refreshBalance")
                        }
                    }
                    CopyableAddressRow("Wallet Address", value: addr)
                    TMFlowLayout(spacing: 8) {
                        if cid == TaskmarketNetwork.base.rawValue {
                            Button { store.openSendToPrivate() } label: {
                                Label("Deposit into Private Funds", systemImage: "lock.shield")
                            }
                            .tmPrimaryButton().accessibilityIdentifier("cloak.taskmarket.sendToPrivate")
                        }
                        Button("Fund Wallet") { AppDelegate.current?.showCloudAndFunds() }
                            .tmPushButton().accessibilityIdentifier("cloak.taskmarket.fundWallet")
                        Button("Withdraw…") { store.activeSheet = .withdraw }.tmPushButton().disabled(store.activePin == nil)
                            .tip(store.activePin == nil
                                ? "Pin a withdrawal address for \(activeNet.badgeLabel) first."
                                : "Withdraw to pinned address.")
                            .accessibilityIdentifier("cloak.taskmarket.withdrawButton")
                        Button("Legal Terms…") { store.openLegalConsent() }
                            .tmPushButton().accessibilityIdentifier("cloak.taskmarket.legalButton")
                        Button("Setup Tour…") { store.openTour() }.tmPushButton()
                    }
                    if cid != TaskmarketNetwork.base.rawValue {
                        Text("Private Funds deposit is available on Base Mainnet.").font(.caption2).foregroundStyle(.secondary)
                    }
                    Divider()
                    VStack(alignment: .leading, spacing: 6) {
                        Text("Withdrawal Destination Pin (Chain \(cid))")
                            .font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                        AdaptiveSplitRow(spacing: 8, verticalSpacing: 6, leadingMinWidth: 160, trailingWrap: .trailing) {
                            TextField("0x… destination", text: $store.pinAddressText, prompt: Text("0x… withdrawal destination address"))
                                .labelsHidden().textFieldStyle(.roundedBorder).environment(\.layoutDirection, .leftToRight)
                        } trailing: {
                            TMFlowLayout(spacing: 6) {
                                Button("Pin") { Task { await store.pinWithdrawal(chainID: cid) } }.tmPushButton()
                                Button("Register…") {
                                    let dest = store.pinAddressText.trimmingCharacters(in: .whitespacesAndNewlines)
                                    let body = "{\"withdrawalAddress\":\(TMH.jsonString(dest))}"
                                    Task {
                                        await store.prepareActionWithGate(
                                            kind: "setWithdrawalAddress", taskID: nil, bodyJSON: body, feeMicro: 0
                                        )
                                    }
                                }
                                .tmPushButton().disabled(TMH.nonEmpty(store.pinAddressText) == nil)
                                Button("Verify") { Task { await store.verifyWithdrawalAgainstServer(chainID: cid) } }.tmPushButton()
                            }
                        }
                        if let pin = store.activePin {
                            TMPartyLabel(
                                display: "Pinned locally: \(pin.pinnedAddress)", fullTooltip: pin.pinnedAddress,
                                font: .caption2.monospaced(), style: .secondary
                            )
                        }
                        if let note = store.pinVerifyNote { Text(verbatim: note).font(.caption2).foregroundStyle(.secondary) }
                    }
                    DisclosureGroup("Switch or Import Base Wallet…", isExpanded: $store.showSwitchWallet) {
                        walletImportSection.padding(.top, 6)
                    }
                    .font(.caption)
                } else {
                    Text("Create a dedicated Base wallet sealed in macOS Keychain or link an existing Cloak wallet.")
                        .font(.caption).foregroundStyle(.secondary)
                    TMFlowLayout(spacing: 8) {
                        Button("Create New Base Wallet") { Task { await store.createDedicatedWallet() } }.tmPrimaryButton()
                        Button(store.showImportWallet ? "Hide Key Import" : "Import Base Key…") {
                            store.showImportWallet.toggle()
                        }
                        .tmPushButton()
                    }
                    if store.showImportWallet || !store.existingCloakBaseWallets.isEmpty { walletImportSection }
                }
                Divider()
                DisclosureGroup("Advanced (Tor, Local Disclosure Rule, Adapter & Cache)", isExpanded: $showAdvancedSetup) {
                    VStack(alignment: .leading, spacing: 10) {
                        AdaptiveSplitRow(spacing: 8, verticalSpacing: 6, leadingMinWidth: 140, trailingWrap: .trailing) {
                            TextField(
                                "Local disclosure review rule", text: $store.disclosureRuleText,
                                prompt: Text("e.g. Flag internal pricing weights")
                            )
                            .textFieldStyle(.roundedBorder)
                        } trailing: {
                            Button("Save Rule") {
                                let rule = TMH.nonEmpty(store.disclosureRuleText)
                                Task { await store.patchConfig(disclosureReviewRule: .some(rule)) }
                            }
                            .tmPushButton()
                        }
                        Toggle("Require Isolated Tor Circuit (no direct fallback)", isOn: Binding(
                            get: { store.snap?.config.requireTor ?? false },
                            set: { v in Task { await store.applyTorConfig(requireTor: v) } }
                        ))
                        .toggleStyle(.switch).accessibilityIdentifier("cloak.taskmarket.toggleTor")
                        TMFlowLayout(spacing: 8) {
                            TextField("Tor SOCKS5 port", text: $store.torPortText, prompt: Text("Port (auto)"))
                                .labelsHidden().textFieldStyle(.roundedBorder).frame(width: torPortFieldWidth)
                                .accessibilityIdentifier("cloak.taskmarket.torPortInput")
                            Button("Apply Port") { Task { await store.applyTorConfig() } }
                                .tmPushButton().accessibilityIdentifier("cloak.taskmarket.torPortApply")
                            TorControlButton(supervisor: supervisor, settings: settings)
                            Button("Clear Local Cache") { Task { await store.clearLocalCache() } }.tmPushButton()
                        }
                    }
                    .padding(.top, 6)
                }
                .font(.caption)
            }
        }
    }

    private var walletImportSection: some View {
        VStack(alignment: .leading, spacing: 8) {
            if !store.existingCloakBaseWallets.isEmpty {
                TMFlowLayout(spacing: 6) {
                    ForEach(store.existingCloakBaseWallets) { w in
                        Button("Use \(w.label) (\(ShieldedWalletAddress.short(w.address)))") {
                            Task { await store.reuseExistingCloakBaseWallet(w) }
                        }
                        .tmPushButton()
                    }
                }
            }
            AdaptiveSplitRow(spacing: 8, verticalSpacing: 6, leadingMinWidth: 140, trailingWrap: .trailing) {
                SecureField(
                    "0x… 64-hex private key", text: $store.importKeyHex,
                    prompt: Text("0x… 64-hex Base private key (sealed immediately)")
                )
                .labelsHidden().textFieldStyle(.roundedBorder).environment(\.layoutDirection, .leftToRight)
            } trailing: {
                Button("Import & Seal") { Task { await store.importDedicatedWallet() } }
                    .tmPrimaryButton().disabled(TMH.nonEmpty(store.importKeyHex) == nil || store.isBusy)
            }
        }
    }
}
