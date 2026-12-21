import AppKit
import CloakChat
import SwiftUI
import UniformTypeIdentifiers

struct VisaTab: View {
    let settings: AppSettings
    @Bindable var workspace: VisaWorkspace
    let isVisible: Bool
    let compose: ((String, VisaDraftLink?) -> Void)?
    let previews: [TMTaskListing]
    let openTaskmarket: () -> Void
    let onExternalURL: (URL) -> Void

    @State private var terms = false
    @State private var disclosure = false
    @State private var disconnect = false
    @State private var publish = false
    @State private var filter = ""
    @State private var resultsFilter = ""
    @State private var freeOnly = false
    @State private var previewFilter = ""
    @State private var activityFilter = ""
    @State private var restore = false
    @State private var importing = false
    @State private var importingTask: VisaBrief?
    @State private var removeFiles = false
    @State private var showFingerprint = false
    @State private var showSetupDetails = false
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.colorScheme) private var colorScheme

    private static let consoleURL = "https://app.visacli.sh"
    private static let guideURL = "https://app.visacli.sh/docs/client-integrations"
    private static let agentsURL = "https://app.visacli.sh/agents"
    private static let walletURL = "https://app.visacli.sh/wallet"
    private static let installCmd =
        "npm install -g --prefix \"$HOME/.local/share/cloak/visa-cli\" --ignore-scripts @visa/cli@5.0.1"
    private static let agentPrompt =
        "Use Cloak's local Visa MCP tools (cloak_visa_status, cloak_visa_list_tasks, cloak_visa_draft_save, "
        + "cloak_visa_review_draft, cloak_visa_propose_submission) to draft and stage a free 0 OUSD bounty "
        + "submission for my review. Never bypass Cloak's disclosure checks or spend funds."

    private var online: Bool {
        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
        if workspace.previewing { return false }
        #endif
        return settings.effectiveSecurityProfile == .privateCloud
            && !settings.offlineSessionEnforced
    }

    private var connected: Bool {
        online
            && settings.walletTermsAccepted
            && workspace.data?.enabled == true
            && workspace.data?.disclosure == 1
            && workspace.data?.account != nil
    }

    private var tempoPreviews: [TMRichTaskSummary] {
        var seen = Set<String>()
        return previews.map(\.summary).filter {
            $0.network == .tempo && !$0.isProtected && seen.insert($0.id).inserted
        }
    }

    var body: some View {
        VStack(spacing: 0) {
            SettingsSubTabBar(
                tabs: VisaWorkspace.Page.allCases,
                selection: $workspace.page,
                title: \.rawValue,
                showsTrafficSigil: false
            )
            Form {
                if !online {
                    Section {
                        WorkBlockedBanner(
                            offline: settings.offlineSessionEnforced,
                            disallowed: settings.effectiveSecurityProfile != .privateCloud,
                            message: "Local records only. Visa connects directly and needs All modes with Strict Offline Session off."
                        )
                    }
                }
                if let failure = workspace.failure {
                    Section {
                        AdaptiveSplitRow(spacing: 8, verticalSpacing: 6, trailingWrap: .trailing) {
                            Label {
                                Text(verbatim: failure).fixedSize(horizontal: false, vertical: true)
                            } icon: {
                                Image(systemName: "exclamationmark.triangle.fill")
                                    .foregroundStyle(.red)
                            }
                        } trailing: {
                            Button("Reload local records") { send(.state) }
                                .buttonStyle(.cloakPush)
                                .controlSize(.small)
                        }
                    }
                }
                if let notice = workspace.notice {
                    Section {
                        Label {
                            Text(verbatim: notice).fixedSize(horizontal: false, vertical: true)
                        } icon: {
                            Image(systemName: "info.circle").foregroundStyle(.secondary)
                        }
                    }
                }
                if let busy = workspace.busy {
                    Section {
                        AdaptiveSplitRow(spacing: 8, verticalSpacing: 6, trailingWrap: .trailing) {
                            ProgressView(
                                busy == .install
                                    ? "Installing verified Visa CLI 5.0.1…"
                                    : busy == .inspect
                                        ? "Checking Visa CLI…"
                                        : "Updating Visa…"
                            )
                            .controlSize(.small)
                        } trailing: {
                            if [.install, .connect, .refresh, .find, .includeAll, .submit, .check]
                                .contains(busy)
                            {
                                Button("Stop") {
                                    let pending = busy == .submit || busy == .check
                                    workspace.stop()
                                    if pending {
                                        workspace.page = .activity
                                        send(.state)
                                    }
                                }
                                .buttonStyle(.cloakPush)
                                .controlSize(.small)
                            }
                        }
                    }
                }
                if workspace.project == settings.activeProjectProfileID, workspace.data != nil {
                    pageContent
                } else if workspace.busy == nil && workspace.failure == nil {
                    Section {
                        Button("Load local records") { send(.state) }
                            .buttonStyle(.cloakPush)
                    }
                }
            }
            .formStyle(.grouped)
            .scrollContentBackground(.hidden)
            .textSelection(.enabled)
        }
        .accessibilityIdentifier("cloak.work.visa")
        .cloakAgentDetails(
            CloakAgentDetailSpec(
                elementID: "visa.surface.workspace",
                tier: .surface,
                title: "Visa CLI Work",
                summary: "Visa CLI connects directly for screened Tempo tasks, local drafts and free submission proposals.",
                fields: [
                    CloakAgentField("FFI Op", "visa.work / visa.epoch / visa.stop", monospaced: true),
                    CloakAgentField("Fee Limit", "0 OUSD (free submissions only)"),
                    CloakAgentField("Policy Epoch", "\(workspace.data?.policyEpoch ?? 0)", monospaced: true),
                ],
                mcpTools: [
                    "cloak_visa_status",
                    "cloak_visa_list_tasks",
                    "cloak_visa_draft_save",
                    "cloak_visa_review_draft",
                    "cloak_visa_propose_submission",
                ]
            ),
            settings: settings
        )
        .onChange(of: isVisible, initial: true) { _, visible in
            if visible {
                workspace.selectProject(settings.activeProjectProfileID)
                workspace.retainProjects(Set(settings.projectProfiles.map(\.id)))
                send(.inspect)
            } else {
                suspend()
            }
        }
        .onChange(of: settings.activeProjectProfileID) { _, project in
            suspend()
            workspace.selectProject(project)
            workspace.retainProjects(Set(settings.projectProfiles.map(\.id)))
            if isVisible {
                send(.inspect)
            }
        }
        .onChange(of: workspace.inspection?.state) { _, state in
            guard let state, let report = workspace.inspection else { return }
            switch state {
            case .ready:
                showSetupDetails = false
            case .notInstalled, .nodeMissing, .nodeUnverified, .dependenciesDrifted,
                 .wrongVersion, .entryMismatch, .unsupportedPlatform, .error:
                if !report.canInstall {
                    showSetupDetails = true
                }
            }
        }
        .onReceive(
            NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)
        ) { _ in
            if isVisible && workspace.busy == nil && !connected {
                send(.inspect)
            }
        }
        .confirmationDialog("Replace your edits with the saved draft?", isPresented: $restore) {
            Button("Restore saved draft", role: .destructive) { workspace.restoreSavedDraft() }
        }
        .onDisappear { suspend() }
        .sheet(item: $workspace.handoff) { item in
            VStack(alignment: .leading, spacing: 16) {
                Text(item.agent == nil ? "Verify Visa card & connect" : "Review submission in Visa")
                    .font(.headline)
                Text(
                    item.agent == nil
                        ? "Opens app.visacli.sh in your browser to verify a US personal Visa card "
                            + "and approve Cloak. Your agent won’t charge the card."
                        : "Open app.visacli.sh in your browser. Check the agent and decline any request for payment."
                )
                    .fixedSize(horizontal: false, vertical: true)
                Text("After approving, return to Cloak to continue.")
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                HStack {
                    Button("Cancel") { workspace.handoff = nil }
                        .keyboardShortcut(.cancelAction)
                    Spacer()
                    Button("Open Visa") { openHandoff(item) }
                        .buttonStyle(.cloakProminent)
                        .keyboardShortcut(.defaultAction)
                }
            }
            .padding(24)
            .frame(minWidth: 300, idealWidth: 420)
            .textSelection(.enabled)
        }
        .fileImporter(
            isPresented: $importing,
            allowedContentTypes: [.data],
            allowsMultipleSelection: true
        ) { result in
            defer { importingTask = nil }
            guard let importingTask,
                  importingTask == workspace.selected,
                  workspace.project == settings.activeProjectProfileID,
                  workspace.page == .tasks
            else { return }
            switch result {
            case .success(let urls):
                if !urls.isEmpty {
                    workspace.send(.stage, settings: settings, urls: urls)
                }
            case .failure:
                workspace.failure = "Couldn’t read the selection. Choose your files again."
            }
        }
        .confirmationDialog(
            "Remove the saved copies from this draft?",
            isPresented: $removeFiles
        ) {
            Button("Remove copies", role: .destructive) { send(.clearFiles) }
        }
        .onChange(of: online) { _, _ in
            suspend()
            if isVisible { send(.state) }
        }
        .onChange(of: settings.walletTermsAccepted) { _, accepted in
            terms = false
            if !accepted {
                suspend()
                if isVisible { send(.state) }
            }
        }
        .onChange(of: scenePhase) { previous, phase in
            if phase == .background { suspend() }
            if previous == .background && isVisible { send(.state) }
        }
        .onReceive(
            NSWorkspace.shared.notificationCenter.publisher(
                for: NSWorkspace.willSleepNotification
            )
        ) { _ in suspend() }
        .onReceive(
            NSWorkspace.shared.notificationCenter.publisher(
                for: NSWorkspace.didWakeNotification
            )
        ) { _ in
            if isVisible { send(.state) }
        }
        .onReceive(
            NotificationCenter.default.publisher(for: NSApplication.willTerminateNotification)
        ) { _ in suspend() }
        .onChange(of: workspace.selected) { _, _ in leaveReview() }
        .onChange(of: workspace.page) { _, _ in leaveReview() }
        .onChange(of: workspace.mine) { _, _ in
            filter = ""
            resultsFilter = ""
            previewFilter = ""
        }
        .sheet(isPresented: $terms) {
            WalletTermsGateView(settings: settings, onCancel: { terms = false })
                .frame(minWidth: 320, idealWidth: 600, minHeight: 440)
        }
        .confirmationDialog("Disconnect Visa on this device?", isPresented: $disconnect) {
            Button("Disconnect", role: .destructive) {
                disclosure = false
                send(.disconnect)
            }
        } message: {
            Text("Local drafts and unresolved records stay here. Disconnecting won’t revoke access in Visa or cancel a pending action.")
        }
    }

    @ViewBuilder private var pageContent: some View {
        switch workspace.page {
        case .overview: overview
        case .tasks: tasks
        case .activity: activity
        }
    }

    private func openAllowedExternal(_ raw: String, requiresEnabled: Bool) {
        guard online,
              (!requiresEnabled || workspace.data?.enabled == true),
              let url = URL(string: raw)
        else { return }
        onExternalURL(url)
    }

    private func openHandoff(_ item: VisaWorkspace.Handoff) {
        defer { workspace.handoff = nil }
        let url = item.url
        guard workspace.handoff?.id == item.id,
              item.expires > .now,
              online,
              item.project == settings.activeProjectProfileID,
              item.agent == workspace.data?.account?.agent,
              settings.walletTermsAccepted,
              workspace.data?.enabled == true,
              url.scheme == "https",
              url.host() == "app.visacli.sh",
              url.user == nil,
              url.password == nil,
              url.port == nil,
              let path = url.pathComponents.dropFirst().first,
              ["connect", "setup", "approve", "approvals", "agents"].contains(path)
                || (item.agent == nil && url.path == "/protected-agent")
        else {
            workspace.failure = "Couldn’t open the Visa request. Check its status before continuing."
            return
        }
        onExternalURL(url)
    }

    private func leaveReview() {
        filter = ""
        resultsFilter = ""
        previewFilter = ""
        activityFilter = ""
        publish = false
        importing = false
        importingTask = nil
        removeFiles = false
        restore = false
        workspace.notice = nil
        workspace.reviewClean = nil
        if let action = workspace.busy,
           [.compose, .review, .submit, .check, .connect, .refresh, .find, .includeAll]
            .contains(action)
        {
            workspace.stop()
            if action == .submit || action == .check {
                send(.state)
            }
        }
    }

    private func suspend() {
        workspace.stop()
        leaveReview()
        terms = false
        disconnect = false
        disclosure = false
    }

    private func send(_ action: VisaWorkspace.Action) {
        workspace.send(action, settings: settings)
    }

    private var canAutoInstallCLI: Bool {
        guard let report = workspace.inspection, !report.ready, report.canInstall, online else {
            return false
        }
        return [
            .notInstalled,
            .nodeMissing,
            .nodeUnverified,
            .dependenciesDrifted,
            .wrongVersion,
            .entryMismatch,
        ].contains(report.state)
    }

    private func externalLabel(_ title: String) -> some View {
        HStack(spacing: 4) {
            Text(title)
            Image(systemName: "arrow.up.right").font(.caption2)
        }
    }

    private var cliStepReady: Bool {
        workspace.inspection?.ready == true
    }

    private var cliActionTitle: String {
        guard let report = workspace.inspection else { return "Check again" }
        guard report.canInstall && online else { return "Check again" }
        switch report.state {
        case .dependenciesDrifted: return "Sync Visa CLI"
        case .wrongVersion: return "Update Visa CLI"
        case .entryMismatch: return "Reinstall Visa CLI"
        case .notInstalled, .nodeMissing, .nodeUnverified: return "Install Visa CLI"
        default: return "Check again"
        }
    }

    private var cliStepSubtitle: String {
        if workspace.busy == .install {
            return "Installing verified Visa CLI 5.0.1 with scripts disabled…"
        }
        guard let report = workspace.inspection else {
            return "Checking your local Visa CLI installation…"
        }
        switch report.state {
        case .ready:
            return "Version \(report.expectedVersion) verified on this Mac."
        case .notInstalled:
            return report.canInstall
                ? "Not installed yet. Install the verified \(report.expectedVersion) package."
                : "Not installed yet. Install Node.js and Visa CLI \(report.expectedVersion) below."
        case .dependenciesDrifted:
            return "Version \(report.expectedVersion) found — dependencies need to sync to the verified build."
        case .wrongVersion:
            let found = report.version ?? "unknown"
            return "Version \(found) found — Cloak requires \(report.expectedVersion)."
        case .entryMismatch:
            return "Server files don’t match the verified \(report.expectedVersion) release."
        case .nodeMissing:
            return report.canInstall
                ? "Cloak will download its verified Node.js runtime and Visa CLI \(report.expectedVersion) automatically."
                : "Install a verified Node.js runtime below."
        case .nodeUnverified:
            return report.canInstall
                ? "Install Cloak’s verified Node.js runtime and Visa CLI \(report.expectedVersion) automatically."
                : "Requires a verified Node.js runtime."
        case .unsupportedPlatform:
            return "Visa CLI \(report.expectedVersion) supports macOS and Linux. Local drafts still work."
        case .error:
            return report.detail
        }
    }

    private var disclosedAndEnabled: Bool {
        workspace.data?.enabled == true && workspace.data?.disclosure == 1
    }

    private var heroHeadline: String {
        guard let report = workspace.inspection else {
            return "Checking your Visa setup…"
        }
        switch report.state {
        case .notInstalled:
            return online && report.canInstall
                ? "Install Visa CLI to add & verify your card"
                : "Install Visa CLI 5.0.1"
        case .dependenciesDrifted:
            return "Sync Visa CLI dependencies"
        case .wrongVersion:
            return "Update Visa CLI to \(report.expectedVersion)"
        case .entryMismatch:
            return "Reinstall Visa CLI \(report.expectedVersion)"
        case .nodeMissing, .nodeUnverified:
            return online && report.canInstall
                ? "Install Visa CLI to add & verify your card"
                : "Install a verified Node.js runtime"
        case .unsupportedPlatform:
            return "Visa CLI supports macOS and Linux"
        case .error:
            return "Check your Visa CLI installation"
        case .ready:
            if !online {
                return "Go online to verify your Visa card"
            }
            if !settings.walletTermsAccepted {
                return "Review wallet terms to continue"
            }
            if workspace.data?.settingUp == true && workspace.data?.account == nil {
                return "Finish verifying your card in Visa"
            }
            return "Add & verify your Visa card"
        }
    }

    private var heroSubtitle: String {
        guard let report = workspace.inspection else {
            return "Reading local Visa CLI files without running them."
        }
        if !report.ready {
            return report.detail
        }
        if !online {
            return "Switch to All modes with Strict Offline Session off to connect your Visa card."
        }
        if !settings.walletTermsAccepted {
            return "Accept Cloak’s wallet terms before verifying your US personal Visa card."
        }
        return "Opens Visa in your browser to verify a US personal Visa card and approve Cloak. Your agent won’t charge the card."
    }

    @ViewBuilder private var overview: some View {
        Section {
            AdaptiveSplitRow(alignment: .top, spacing: 10, verticalSpacing: 8, trailingWrap: .trailing) {
                HStack(alignment: .center, spacing: 10) {
                    BrandLogoView(asset: .visa, size: 22)
                        .frame(width: 32, height: 32)
                        .background(
                            RoundedRectangle(cornerRadius: 8, style: .continuous)
                                .fill(Color.primary.opacity(colorScheme == .dark ? 0.06 : 0.04))
                        )
                        .overlay(
                            RoundedRectangle(cornerRadius: 8, style: .continuous)
                                .strokeBorder(Color.primary.opacity(0.1), lineWidth: 1)
                        )
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Visa")
                            .font(.title3.weight(.semibold))
                        Text(
                            connected
                                ? "Connected agent · Earnings settle in OUSD on Tempo."
                                : "Verify with a US personal Visa card to earn in OUSD on Tempo."
                        )
                        .font(.callout)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                    }
                }
            } trailing: {
                Button {
                    openAllowedExternal(Self.guideURL, requiresEnabled: false)
                } label: {
                    HStack(spacing: 3) {
                        Text("Read the docs")
                        Image(systemName: "arrow.up.right").font(.caption2)
                    }
                    .font(.callout)
                    .foregroundStyle(Color.accentColor)
                }
                .buttonStyle(.plain)
                .disabled(!online)
            }

            if !workspace.pendingProposals.isEmpty {
                AdaptiveSplitRow(spacing: 8, verticalSpacing: 6, trailingWrap: .trailing) {
                    Text(
                        workspace.pendingProposals.count == 1
                            ? "1 agent submission proposal awaiting your review"
                            : "\(workspace.pendingProposals.count.formatted()) agent submission proposals awaiting your review"
                    )
                    .font(.callout)
                    .foregroundStyle(.orange)
                } trailing: {
                    Button("Review proposals") { workspace.page = .activity }
                        .buttonStyle(.cloakPush)
                        .controlSize(.small)
                }
            }

            if connected, let account = workspace.data?.account {
                connectedHeroBody(account)
            } else {
                setupHeroBody
            }
        }

        if !connected {
            setupChecklistSection
        }

        if let account = workspace.data?.account {
            Section(connected ? "Account & wallet" : "Saved account") {
                if !connected {
                    detail("Last known balance", amount(account.balance))
                    detail("Last known agent allowance", amount(account.allowance))
                }
                accountDetails(account)
                Text("This wallet can be shared by several Visa agents.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
        }

        Section {
            DisclosureHeader("Setup & technical details", isExpanded: $showSetupDetails, secondaryTitle: true)
            if showSetupDetails {
                setupTechnicalDetails
            }
        }
        .cloakAgentDetails(
            CloakAgentDetailSpec(
                elementID: "visa.connection.setup",
                tier: .group,
                title: "Visa CLI Verification & Connection",
                summary: "Checks @visa/cli@5.0.1 and the verified Node.js runtime before starting Visa CLI.",
                fields: [
                    CloakAgentField("Pinned Package", "@visa/cli@5.0.1", monospaced: true),
                    CloakAgentField("Auth Origin", "https://auth.visacli.sh", monospaced: true),
                ],
                mcpTools: ["cloak_visa_status"]
            ),
            settings: settings
        )

        if let saved = workspace.data, saved.enabled || saved.account != nil || saved.settingUp {
            Section("Access") {
                if saved.enabled {
                    Button {
                        openAllowedExternal(Self.agentsURL, requiresEnabled: true)
                    } label: {
                        HStack(spacing: 4) {
                            Text("Manage card & agents in Visa")
                            Image(systemName: "arrow.up.right").font(.caption2)
                        }
                    }
                    .buttonStyle(.cloakPush)
                    .disabled(!online)
                    Button("Disable in Cloak") {
                        disclosure = false
                        send(.disable)
                    }
                    .buttonStyle(.cloakPush)
                    .disabled(workspace.busy == .disable || workspace.busy == .disconnect)
                }
                Button("Disconnect…", role: .destructive) { disconnect = true }
                Text("Disable stops local calls. Pause or revoke the agent in Visa to change its permissions.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
        }
    }

    @ViewBuilder private func connectedHeroBody(_ account: VisaSnapshot.Account) -> some View {
        if let report = workspace.inspection, !report.ready {
            AdaptiveSplitRow(spacing: 8, verticalSpacing: 6, trailingWrap: .trailing) {
                Text(verbatim: report.detail)
                    .font(.callout)
                    .foregroundStyle(.orange)
                    .fixedSize(horizontal: false, vertical: true)
            } trailing: {
                Button(canAutoInstallCLI ? cliActionTitle : "Check again") {
                    send(canAutoInstallCLI ? .install : .inspect)
                }
                .buttonStyle(.cloakPush)
                .controlSize(.small)
                .disabled(workspace.busy != nil)
            }
        }
        AdaptiveSplitRow(alignment: .center, spacing: 12, verticalSpacing: 8, trailingWrap: .trailing) {
            HStack(alignment: .firstTextBaseline, spacing: 24) {
                VStack(alignment: .leading, spacing: 2) {
                    Text("OUSD balance")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                    Text(verbatim: amount(account.balance))
                        .font(.title3.weight(.semibold).monospacedDigit())
                }
                VStack(alignment: .leading, spacing: 2) {
                    Text("Agent allowance")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                    Text(verbatim: amount(account.allowance))
                        .font(.title3.weight(.medium).monospacedDigit())
                }
            }
        } trailing: {
            Button("Refresh") { send(.refresh) }
                .buttonStyle(.cloakPush)
                .controlSize(.small)
                .disabled(workspace.busy != nil)
        }

        TMFlowLayout(spacing: 8) {
            Button("Find work") {
                workspace.selected = nil
                workspace.mine = false
                workspace.page = .tasks
            }
            .buttonStyle(.cloakProminent)

            Button {
                openAllowedExternal(Self.walletURL, requiresEnabled: true)
            } label: {
                externalLabel("Add or withdraw OUSD")
            }
            .buttonStyle(.cloakPush)

            Button {
                openAllowedExternal(Self.agentsURL, requiresEnabled: true)
            } label: {
                externalLabel("Manage card & agents")
            }
            .buttonStyle(.cloakPush)

            let draftCount = workspace.localTasks.count
            Button(draftCount > 0 ? "My drafts (\(draftCount))" : "My drafts") {
                workspace.selected = nil
                workspace.mine = true
                workspace.page = .tasks
            }
            .buttonStyle(.cloakPush)
        }
        visaDesktopBridge
    }

    @ViewBuilder private var visaDesktopBridge: some View {
        let baseBalance: String? = {
            guard let payments = workspace.draftPayments, payments.rail == .base else { return nil }
            if let balance = payments.balance {
                return "Boundless Base · \(BoundlessRail.base.money(balance))"
            }
            return payments.refreshing ? "Checking Boundless Base…" : "Boundless Base · refresh in Cloud"
        }()
        DesktopWorkflowStrip(title: "Desktop Wallet & Local Agents", summary: baseBalance) {
            Button("Boundless Wallet", systemImage: "wallet.bifold") {
                AppDelegate.current?.showPrivateCloudSettings(
                    .boundless,
                    returnTo: .init(
                        sphere: .localWork,
                        localWorkTabRaw: LocalWorkTab.visa.rawValue,
                        label: LocalWorkTab.visa.rawValue
                    )
                )
            }
            Button("Connected Apps", systemImage: "app.connected.to.app.below.fill") {
                AppDelegate.current?.showAgents()
            }
            CopyPromptButton(title: "Copy Visa MCP Prompt", copiedTitle: "Copied MCP Prompt") {
                Self.agentPrompt
            }
            Button("Taskmarket", systemImage: "briefcase", action: openTaskmarket)
        }
    }

    @ViewBuilder private var setupHeroBody: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(verbatim: heroHeadline)
                .font(.headline)
                .fixedSize(horizontal: false, vertical: true)
            Text(verbatim: heroSubtitle)
                .font(.callout)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
        }

        if cliStepReady && online && settings.walletTermsAccepted && !disclosedAndEnabled {
            Toggle(
                "Connect directly to Visa without Tor (submissions and OUSD transfers are public).",
                isOn: $disclosure
            )
            .font(.callout)
        }

        TMFlowLayout(spacing: 8) {
            setupPrimaryButton

            if online {
                Button {
                    openAllowedExternal(Self.consoleURL, requiresEnabled: false)
                } label: {
                    externalLabel("Open Visa Console")
                }
                .buttonStyle(.cloakPush)
            }

            let draftCount = workspace.localTasks.count
            Button(draftCount > 0 ? "Open drafts (\(draftCount))" : "Browse drafts") {
                workspace.selected = nil
                workspace.mine = draftCount > 0
                workspace.page = .tasks
            }
            .buttonStyle(.cloakPush)
        }
        visaDesktopBridge
    }

    @ViewBuilder private var setupPrimaryButton: some View {
        if let report = workspace.inspection, !report.ready {
            Button(canAutoInstallCLI ? cliActionTitle : "Check again") {
                send(canAutoInstallCLI ? .install : .inspect)
            }
            .buttonStyle(.cloakProminent)
            .disabled(workspace.busy != nil)
        } else if !cliStepReady {
            Button("Check installation") { send(.inspect) }
                .buttonStyle(.cloakProminent)
                .disabled(workspace.busy != nil)
        } else if !online {
            Button("Check again") { send(.inspect) }
                .buttonStyle(.cloakPush)
                .disabled(workspace.busy != nil)
        } else if !settings.walletTermsAccepted {
            Button("Review wallet terms…") { terms = true }
                .buttonStyle(.cloakProminent)
        } else if !disclosedAndEnabled {
            Button("Verify Visa card & connect") {
                workspace.send(.enable, settings: settings, continueToConnect: true)
            }
            .buttonStyle(.cloakProminent)
            .disabled(!disclosure || workspace.busy != nil)
        } else {
            Button(workspace.data?.settingUp == true ? "Continue setup" : "Add & verify Visa card") {
                send(.connect)
            }
            .buttonStyle(.cloakProminent)
            .disabled(workspace.busy != nil)
        }
    }

    @ViewBuilder private var setupChecklistSection: some View {
        Section("Get started") {
            stepRow(
                done: cliStepReady,
                warning: workspace.inspection != nil && !cliStepReady,
                active: !cliStepReady,
                title: "1. Install Visa CLI",
                subtitle: cliStepSubtitle
            ) {
                if let report = workspace.inspection, !report.ready {
                    Button(canAutoInstallCLI ? cliActionTitle : "Check") {
                        send(canAutoInstallCLI ? .install : .inspect)
                    }
                    .buttonStyle(.cloakPush)
                    .controlSize(.small)
                    .disabled(workspace.busy != nil)
                } else if !cliStepReady {
                    Button("Check") { send(.inspect) }
                        .buttonStyle(.cloakPush)
                        .controlSize(.small)
                        .disabled(workspace.busy != nil)
                }
            }

            let cardDone = workspace.data?.account != nil
            stepRow(
                done: cardDone,
                warning: false,
                active: cliStepReady && !cardDone,
                title: "2. Add & verify your Visa card",
                subtitle: "US personal Visa card verified in Visa’s browser flow — never entered in Cloak."
            ) {
                if !cardDone && online {
                    if cliStepReady && settings.walletTermsAccepted && disclosedAndEnabled {
                        Button(workspace.data?.settingUp == true ? "Continue" : "Verify…") {
                            send(.connect)
                        }
                        .buttonStyle(.cloakPush)
                        .controlSize(.small)
                        .disabled(workspace.busy != nil)
                    } else if cliStepReady && !settings.walletTermsAccepted {
                        Button("Terms…") { terms = true }
                            .buttonStyle(.cloakPush)
                            .controlSize(.small)
                    } else {
                        Button {
                            openAllowedExternal(Self.consoleURL, requiresEnabled: false)
                        } label: {
                            externalLabel("Console")
                        }
                        .buttonStyle(.cloakPush)
                        .controlSize(.small)
                    }
                }
            }

            stepRow(
                done: connected && workspace.data?.account?.wallet.isEmpty == false,
                warning: false,
                active: false,
                title: "3. Earn & manage OUSD",
                subtitle: "Earnings settle to your Visa OUSD wallet on Tempo. Free submissions need no deposit."
            ) {
                EmptyView()
            }
        }
    }

    @ViewBuilder private func stepRow<Trailing: View>(
        done: Bool,
        warning: Bool,
        active: Bool,
        title: String,
        subtitle: String,
        @ViewBuilder trailing: () -> Trailing
    ) -> some View {
        let trailingView = trailing()
        AdaptiveSplitRow(alignment: .center, spacing: 10, verticalSpacing: 6, trailingWrap: .trailing) {
            HStack(alignment: .top, spacing: 10) {
                Image(
                    systemName: done
                        ? "checkmark.circle.fill"
                        : warning
                            ? "exclamationmark.circle.fill"
                            : active
                                ? "circle.inset.filled"
                                : "circle"
                )
                .foregroundStyle(
                    done
                        ? Color.green
                        : warning
                            ? Color.orange
                            : active
                                ? Color.accentColor
                                : Color.secondary
                )
                .padding(.top, 2)
                VStack(alignment: .leading, spacing: 2) {
                    Text(verbatim: title)
                        .font(.body.weight(.medium))
                    Text(verbatim: subtitle)
                        .font(.callout)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
        } trailing: {
            trailingView
        }
    }

    @ViewBuilder private var setupTechnicalDetails: some View {
        if let report = workspace.inspection {
            detail("Visa CLI", report.version ?? "Not installed")
            detail(
                "Node.js",
                report.nodeVerified
                    ? "Verified"
                    : report.canInstall ? "Auto-installed (26.15.1 LTS)" : "Not verified"
            )
            detail("Server files", report.entryVerified ? "Verified" : "Not verified")
            detail(
                "Dependencies",
                report.dependenciesVerified
                    ? "Verified"
                    : report.entryVerified ? "Needs sync" : "Not verified"
            )
            if let digest = report.fingerprint {
                DisclosureHeader("Installation fingerprint", isExpanded: $showFingerprint, secondaryTitle: true)
                if showFingerprint {
                    Text(verbatim: digest)
                        .font(.caption.monospaced())
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            TMFlowLayout(spacing: 8) {
                Button("Check installation") { send(.inspect) }
                    .buttonStyle(.cloakPush)
                    .disabled(workspace.busy != nil)
                if report.canInstall && online {
                    Button(report.ready ? "Reinstall verified 5.0.1" : cliActionTitle) {
                        send(.install)
                    }
                    .buttonStyle(.cloakPush)
                    .disabled(workspace.busy != nil)
                }
            }
        } else {
            Button("Check installation") { send(.inspect) }
                .buttonStyle(.cloakPush)
                .disabled(workspace.busy != nil)
        }
        installTerminalWell
        Text("Visa connects directly without Tor. Purchases stay off in Cloak; enter card details and bank codes only in Visa.")
            .font(.caption)
            .foregroundStyle(.secondary)
            .fixedSize(horizontal: false, vertical: true)
    }

    private var installTerminalWell: some View {
        let wellBg = colorScheme == .dark
            ? Color(red: 0.04, green: 0.043, blue: 0.063)
            : Color(red: 0.118, green: 0.106, blue: 0.196)
        let chromeBg = colorScheme == .dark
            ? Color(red: 0.078, green: 0.082, blue: 0.125)
            : Color(red: 0.149, green: 0.133, blue: 0.239)
        return VStack(alignment: .leading, spacing: 10) {
            Text("Or install manually in Terminal using Node.js 26.15.1 LTS (scripts disabled), then check above.")
                .font(.callout)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            VStack(alignment: .leading, spacing: 0) {
                HStack(spacing: 8) {
                    Text("MACOS TERMINAL")
                        .font(.caption2.weight(.semibold))
                        .foregroundStyle(Color.white.opacity(0.6))
                    Spacer()
                    CopyActionButton("Copy", copiedTitle: "Copied", text: Self.installCmd)
                        .controlSize(.small)
                }
                .padding(.horizontal, 12)
                .padding(.vertical, 7)
                .background(chromeBg)
                VStack(alignment: .leading, spacing: 4) {
                    Text("# 1. Install pinned @visa/cli@5.0.1 with scripts disabled")
                        .font(.caption.monospaced())
                        .foregroundStyle(Color.white.opacity(0.55))
                    HStack(alignment: .top, spacing: 6) {
                        Text("$")
                            .font(.caption.monospaced().weight(.semibold))
                            .foregroundStyle(Color(red: 0.36, green: 0.88, blue: 0.68))
                        Text(verbatim: Self.installCmd)
                            .font(.caption.monospaced())
                            .foregroundStyle(Color.white.opacity(0.95))
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                .padding(12)
            }
            .background(wellBg)
            .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: 10, style: .continuous)
                    .strokeBorder(Color.white.opacity(0.1), lineWidth: 1)
            )

            AdaptiveSplitRow(spacing: 8, verticalSpacing: 6, trailingWrap: .trailing) {
                Text("Using a coding agent?")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            } trailing: {
                CopyActionButton("Copy agent prompt", copiedTitle: "Copied prompt", text: Self.agentPrompt)
                    .buttonStyle(.cloakPush)
                    .controlSize(.small)
            }
        }
        .padding(.vertical, 4)
    }

    @ViewBuilder private var tasks: some View {
        if let task = workspace.selected {
            draft(task)
        } else {
            Section {
                Picker("Tasks", selection: $workspace.mine) {
                    Text("Earn").tag(false)
                    Text("My work").tag(true)
                }
                .pickerStyle(.segmented)
            }
            if workspace.mine {
                Section("Local drafts") {
                    let drafts = workspace.localTasks
                    if drafts.isEmpty {
                        Text("Choose a task in Earn or open a Tempo preview from Taskmarket to start a draft.")
                        Button("Open Taskmarket", action: openTaskmarket)
                            .buttonStyle(.cloakPush)
                    }
                    if drafts.count > 5 {
                        inlineFilterField("Filter drafts by title or ID", text: $filter, total: drafts.count)
                    }
                    let matches = drafts.filter { matchesQuery(filter, $0.title, $0.id) }
                    if matches.isEmpty && !drafts.isEmpty {
                        Text("No matching drafts.")
                            .foregroundStyle(.secondary)
                    }
                    LazyVStack(alignment: .leading, spacing: 12) {
                        ForEach(matches) { task in
                            taskButton(task)
                        }
                    }
                }
            } else {
                Section("Find work") {
                    if connected {
                        AdaptiveSplitRow(spacing: 8, verticalSpacing: 6, leadingMinWidth: 160, trailingWrap: .trailing) {
                            TextField("Search screened tasks", text: $workspace.query)
                                .textFieldStyle(.roundedBorder)
                                .onSubmit {
                                    if workspace.busy == nil { send(.find) }
                                }
                        } trailing: {
                            Button("Find work") { send(.find) }
                                .buttonStyle(.cloakProminent)
                                .disabled(workspace.busy != nil)
                        }
                    } else {
                        Text("Visa screening requires a connected agent. Open a Tempo listing in Taskmarket for a local preview.")
                            .fixedSize(horizontal: false, vertical: true)
                        Button("Browse Taskmarket", action: openTaskmarket)
                            .buttonStyle(.cloakPush)
                    }
                }
                .cloakAgentDetails(
                    CloakAgentDetailSpec(
                        elementID: "visa.tasks.earn",
                        tier: .group,
                        title: "Screened Tempo Bounties",
                        summary: "Only open, Visa-screened Tempo tasks with no deposit or submission fee are eligible.",
                        mcpTools: ["cloak_visa_list_tasks", "cloak_visa_draft_save", "cloak_visa_review_draft"]
                    ),
                    settings: settings
                )
                if !connected && !tempoPreviews.isEmpty {
                    Section("Taskmarket previews · Tempo") {
                        Text("Previously loaded listings. Visa screening and deadlines are unverified.")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                        if tempoPreviews.count > 5 {
                            inlineFilterField(
                                "Filter Tempo previews",
                                text: $previewFilter,
                                total: tempoPreviews.count
                            )
                        }
                        let matchedPreviews = tempoPreviews.filter {
                            matchesQuery(previewFilter, $0.displayTitle, $0.id)
                        }
                        if matchedPreviews.isEmpty {
                            Text("No matching Tempo previews.")
                                .foregroundStyle(.secondary)
                        }
                        LazyVStack(alignment: .leading, spacing: 10) {
                            ForEach(matchedPreviews) { brief in
                                Button {
                                    workspace.selected = VisaBrief(brief)
                                } label: {
                                    VStack(alignment: .leading, spacing: 3) {
                                        Text(verbatim: brief.displayTitle)
                                            .fixedSize(horizontal: false, vertical: true)
                                        Text(verbatim: amount(brief.rewardMicroUsd))
                                            .font(.callout.monospacedDigit())
                                            .foregroundStyle(.secondary)
                                    }
                                    .frame(maxWidth: .infinity, alignment: .leading)
                                }
                                .buttonStyle(.plain)
                                .accessibilityHint("Open a local preview and draft")
                            }
                        }
                    }
                }
                if let saved = workspace.data?.workspace, let time = saved.searched {
                    Section(
                        saved.unrestricted
                            ? "Last Visa search · All tasks"
                            : "Last Visa search · Verified workers"
                    ) {
                        stamp(time)
                        Text(verbatim: saved.query.isEmpty ? "All search terms" : saved.query)
                        if saved.query != workspace.query.trimmingCharacters(in: .whitespacesAndNewlines) {
                            Text("These results are for your previous search.")
                                .foregroundStyle(.secondary)
                        }
                        if saved.partial {
                            Text("Only part of this search was available. Search again for current results.")
                                .foregroundStyle(.orange)
                        } else if saved.results.isEmpty {
                            Text("No matching tasks in this search.")
                                .foregroundStyle(.secondary)
                        }
                        if saved.alternative
                            && connected
                            && saved.query == workspace.query.trimmingCharacters(in: .whitespacesAndNewlines)
                        {
                            Button("Include unrestricted tasks") { send(.includeAll) }
                                .buttonStyle(.cloakPush)
                                .disabled(workspace.busy != nil)
                        }
                        if saved.results.count > 5 {
                            inlineFilterField(
                                "Filter search results",
                                text: $resultsFilter,
                                total: saved.results.count
                            )
                        }
                        if !saved.results.isEmpty {
                            Toggle("Free to submit only", isOn: $freeOnly)
                                .help("Show eligible tasks with no deposit or submission fee. Cloud drafting costs extra.")
                        }
                        let deadlines = saved.results.compactMap(\.task.due).map { Date(timeIntervalSince1970: Double($0)) }
                        TimelineView(.explicit(([Date.now] + deadlines).sorted())) { clock in
                            searchResults(saved.results, now: clock.date)
                        }
                    }
                }
            }
        }
    }

    private func searchResults(_ results: [VisaSnapshot.Listing], now: Date) -> some View {
        func available(_ item: VisaSnapshot.Listing) -> Bool {
            item.eligible && (item.task.due ?? 0) > Int64(now.timeIntervalSince1970)
        }
        let matches = results.filter { item in
            (!freeOnly || available(item)) && (results.count <= 5 || matchesQuery(resultsFilter, item.task.title, item.task.id))
        }
        return LazyVStack(alignment: .leading, spacing: 12) {
            if matches.isEmpty && !results.isEmpty {
                Text(freeOnly ? "No free tasks match. Change the filter or refresh Tasks." : "No matching search results.")
                    .foregroundStyle(.secondary)
            }
            ForEach(matches, id: \.task.id) { item in
                VStack(alignment: .leading, spacing: 4) {
                    taskButton(item.task)
                    Text(verbatim: amount(item.task.reward) + (available(item) ? " · Free to submit" : " · View only"))
                        .font(.callout.monospacedDigit()).foregroundStyle(.secondary)
                }
            }
        }
    }

    private func inlineFilterField(
        _ prompt: String,
        text: Binding<String>,
        total: Int
    ) -> some View {
        AdaptiveSplitRow(spacing: 8, verticalSpacing: 6, leadingMinWidth: 160, trailingWrap: .trailing) {
            TextField(prompt, text: text)
                .textFieldStyle(.roundedBorder)
        } trailing: {
            HStack(spacing: 6) {
                Text("\(total.formatted()) total")
                    .font(.caption.monospacedDigit())
                    .foregroundStyle(.secondary)
                if !text.wrappedValue.isEmpty {
                    Button("Clear") { text.wrappedValue = "" }
                        .buttonStyle(.cloakPush)
                        .controlSize(.small)
                }
            }
        }
    }

    private func matchesQuery(_ query: String, _ title: String, _ id: String) -> Bool {
        query.isEmpty
            || title.localizedStandardContains(query)
            || id.localizedStandardContains(query)
    }

    private func taskButton(_ task: VisaBrief) -> some View {
        Button {
            workspace.selected = task
        } label: {
            VStack(alignment: .leading, spacing: 2) {
                Text(verbatim: task.title.isEmpty ? task.id : task.title)
                Text(verbatim: task.id)
                    .font(.caption.monospaced())
                    .foregroundStyle(.secondary)
            }
            .multilineTextAlignment(.leading)
            .fixedSize(horizontal: false, vertical: true)
        }
        .buttonStyle(.link)
    }

    @ViewBuilder private func draft(_ task: VisaBrief) -> some View {
        let listing = workspace.data?.workspace.results.first { $0.task == task }
        let prior = submission(for: task)
        Section {
            Button("All tasks") {
                workspace.selected = nil
                workspace.notice = nil
                workspace.reviewClean = nil
            }
            .buttonStyle(.cloakPush)
            .controlSize(.small)
            Text(verbatim: task.title)
                .font(.headline)
                .fixedSize(horizontal: false, vertical: true)
            Text(verbatim: task.id)
                .font(.caption.monospaced())
                .foregroundStyle(.secondary)
            Text("Visa · OUSD on Tempo")
                .font(.callout)
                .foregroundStyle(.secondary)
            if let proposalID = workspace.activeProposalID {
                Text("Reviewing agent-staged proposal \(proposalID.prefix(8))…")
                    .font(.caption)
                    .foregroundStyle(.orange)
            }
            if task.flagged {
                Label(
                    "Taskmarket flagged this brief. Review it manually and keep it out of Chat.",
                    systemImage: "exclamationmark.triangle"
                )
                .foregroundStyle(.orange)
            }
            Text(verbatim: task.description)
                .fixedSize(horizontal: false, vertical: true)
            if listing == nil,
               let current = workspace.data?.workspace.results.first(where: { $0.task.id == task.id })
            {
                Button("Open the Visa listing") { workspace.selected = current.task }
                    .buttonStyle(.cloakPush)
            }
            if let saved = workspace.data?.workspace.drafts[task.id], saved.task != task {
                Text("This listing differs from the saved brief. Saving a draft will also save this version of the brief.")
                    .foregroundStyle(.orange)
                TMFlowLayout(spacing: 8) {
                    Button("View saved brief") { workspace.selected = saved.task }
                        .buttonStyle(.cloakPush)
                    if listing != nil && prior == nil {
                        Button("Save draft with this brief") { send(.save) }
                            .buttonStyle(.cloakProminent)
                            .disabled(workspace.busy != nil)
                    }
                }
            }
            detail("Listed reward", amount(task.reward))
            detail("Deposit", amount(listing?.deposit))
            detail("Submission fee limit", amount(listing?.feeCap))
            detail("Visibility", listing?.visibility ?? "Unverified")
            if let listing {
                detail("Worker verification", listing.verifiedWorker ? "Required" : "Unverified")
            }
            if let due = task.due {
                LabeledContent("Due") { stamp(due) }
            } else {
                LabeledContent("Due", value: "Unverified")
            }
            if let seconds = task.reviewSeconds {
                let formatted = seconds < 31_536_000
                    ? Duration.seconds(Double(seconds)).formatted()
                    : "\(seconds.formatted()) seconds"
                detail("Review window", formatted)
            }
            if listing != nil {
                Text("Visa checks the task again before submission. Only free, no-deposit bounties are supported.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            } else if task.source != nil {
                Text("Saved Visa brief. Find this task again to check the current terms.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            } else {
                Text("Taskmarket preview. Visa hasn’t screened this copy. No task has been claimed through Visa.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
        }
        if prior == nil, !task.flagged, workspace.reviewClean == nil {
            VisaDraftPlanner(
                workspace: workspace, settings: settings, task: task,
                listing: listing, isVisible: isVisible, compose: compose
            )
            .id(task)
        }
        if let prior {
            Section {
                Text(prior.outcome.label)
                Button("View activity") { workspace.page = .activity }
                    .buttonStyle(.cloakPush)
            }
        }
        let committed = prior != nil
        if let saved = workspace.data?.workspace.drafts[task.id], !saved.files.isEmpty {
            Section("Saved files") {
                LazyVStack(alignment: .leading, spacing: 10) {
                    ForEach(saved.files, id: \.name) { file in
                        VStack(alignment: .leading, spacing: 4) {
                            Text(verbatim: file.name).font(.headline)
                            Text(verbatim: file.mime).font(.callout).foregroundStyle(.secondary)
                            Text(ByteCountFormatter.string(fromByteCount: file.size, countStyle: .binary))
                                .font(.caption.monospacedDigit())
                                .foregroundStyle(.secondary)
                            if file.flagged {
                                Text("Review this file manually for sensitive information.")
                                    .foregroundStyle(.orange)
                            }
                            if file.scrubbed {
                                Text("Metadata removed from the saved copy.")
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                            }
                            Text(verbatim: file.digest)
                                .font(.caption.monospaced())
                                .fixedSize(horizontal: false, vertical: true)
                                .accessibilityLabel("SHA-256 digest. \(file.digest)")
                        }
                    }
                }
                if workspace.reviewClean != nil {
                    submissionReview(task)
                    Button("Back to files") { workspace.reviewClean = nil }
                        .buttonStyle(.cloakPush)
                } else {
                    Button("Review saved files") { send(.review) }
                        .buttonStyle(.cloakProminent)
                        .disabled(workspace.busy != nil)
                }
                Button("Remove copies…", role: .destructive) { removeFiles = true }
                    .disabled(committed || workspace.busy != nil)
                stamp(saved.updated)
            }
        } else {
            textDraft(task, committed: committed)
        }
    }

    @ViewBuilder private func textDraft(_ task: VisaBrief, committed: Bool) -> some View {
        Section("Local draft") {
            if workspace.reviewClean != nil {
                Text(verbatim: workspace.text)
                    .fixedSize(horizontal: false, vertical: true)
                submissionReview(task)
                Button("Edit draft") {
                    workspace.notice = nil
                    workspace.reviewClean = nil
                }
                .buttonStyle(.cloakPush)
            } else {
                TextEditor(text: $workspace.text)
                    .frame(minHeight: 144)
                    .accessibilityLabel("Draft submission")
                    .disabled(
                        committed
                            || workspace.data == nil
                            || workspace.busy == .stage
                            || workspace.busy == .submit
                    )
                if workspace.text.isEmpty && !committed {
                    Button("Choose and save files…") {
                        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
                        if workspace.previewing { return }
                        #endif
                        importingTask = task
                        importing = true
                    }
                    .buttonStyle(.cloakPush)
                    .disabled(workspace.busy != nil || workspace.data == nil)
                    Text("Save text or up to 8 MB of files. Include notes as a file. Only checked text files can be submitted.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                if workspace.unsaved && workspace.data?.workspace.drafts[task.id] != nil {
                    Button("Restore saved draft…") { restore = true }
                        .buttonStyle(.cloakPush)
                }
                if let saved = workspace.data?.workspace.drafts[task.id] {
                    stamp(saved.updated)
                }
                if workspace.unsaved {
                    Text("Unsaved changes")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                TMFlowLayout(spacing: 8) {
                    Button("Save draft") { send(.save) }
                        .buttonStyle(.cloakProminent)
                        .disabled(committed || !workspace.unsaved || workspace.busy != nil)
                    Button("Review draft") { send(.review) }
                        .buttonStyle(.cloakPush)
                        .disabled(workspace.text.isEmpty || workspace.busy != nil)
                }
            }
            Text("Saving keeps this text locally. Reviewing checks the text locally. Neither action sends your work.")
                .font(.caption)
                .foregroundStyle(.secondary)
        }
    }

    private func submission(for task: VisaBrief) -> VisaSnapshot.Submission? {
        workspace.data?.submissions.last { $0.task == task.id && $0.outcome != .declined }
    }

    @ViewBuilder private func submissionReview(_ task: VisaBrief) -> some View {
        let prior = submission(for: task)
        let listing = workspace.data?.workspace.results.first { $0.task == task }
        if workspace.reviewClean != true {
            Text("Resolve the review findings before sharing.")
                .foregroundStyle(.orange)
        } else if let prior, !prior.belongsToAccount {
            Text("This task has an unresolved submission under another Visa account. Check Activity before continuing.")
                .foregroundStyle(.orange)
        } else if connected
            && listing?.eligible == true
            && (prior == nil || prior?.outcome == .waiting)
        {
            if let account = workspace.data?.account {
                detail("Submitting as", account.name)
                Text(verbatim: account.agent)
                    .font(.caption.monospaced())
                    .fixedSize(horizontal: false, vertical: true)
                Text(verbatim: account.wallet.isEmpty ? "Wallet unverified" : account.wallet)
                    .font(.caption.monospaced())
            }
            if workspace.unsaved || workspace.data?.workspace.drafts[task.id]?.task != task {
                Text("Save this version of the draft before submitting.")
                    .foregroundStyle(.orange)
            } else if let account = workspace.data?.account,
                      !account.wallet.isEmpty,
                      ["production", "https://agenticdirectory.visa.com"].contains(account.directory),
                      let due = task.due
            {
                let deadline = Date(timeIntervalSince1970: Double(due))
                TimelineView(.explicit([Date.now, deadline].sorted())) { clock in
                    if clock.date >= deadline {
                        Text("This deadline has passed. Search again for current tasks.")
                            .foregroundStyle(.orange)
                    } else {
                        submitButton(prior?.id)
                    }
                }
            } else {
                Text("Check Overview and refresh the listing so Visa can confirm the directory, Tempo wallet and deadline.")
                    .foregroundStyle(.orange)
            }
        } else if prior == nil {
            Text("For free submission, select a screened bounty with no stake and a verified deadline in Earn.")
                .foregroundStyle(.secondary)
        }
    }

    @ViewBuilder private func submitButton(_ operation: UUID?) -> some View {
        Text("Visa and Taskmarket will receive the draft above. It may become public. The fee limit is 0 OUSD.")
            .font(.callout)
        Button(operation == nil ? "Submit for free…" : "Continue submission…") { publish = true }
            .buttonStyle(.cloakProminent)
            .disabled(workspace.busy != nil || workspace.failure != nil)
            .confirmationDialog(
                "Publish this draft with a zero fee limit?",
                isPresented: $publish
            ) {
                Button("Approve submission") {
                    workspace.send(.submit, settings: settings, operation: operation)
                }
            }
    }

    @ViewBuilder private func accountDetails(_ account: VisaSnapshot.Account) -> some View {
        Text(connected ? "Last checked" : "Saved account · Not connected")
            .font(.subheadline)
        stamp(account.refreshed)
        detail("Agent", account.name)
        Text(verbatim: account.agent)
            .font(.caption.monospaced())
            .fixedSize(horizontal: false, vertical: true)
        detail("Directory", account.directory)
        Text("OUSD on Tempo")
            .font(.caption)
            .foregroundStyle(.secondary)
        Text(verbatim: account.wallet.isEmpty ? "Wallet unverified" : account.wallet)
            .font(.caption.monospaced())
    }

    @ViewBuilder private var activity: some View {
        if let data = workspace.data {
            let pending = workspace.pendingProposals
            if pending.isEmpty && data.submissions.isEmpty && data.activity.isEmpty {
                Section {
                    Text("Saved drafts, agent proposals, and Visa activity for this project will appear here.")
                        .foregroundStyle(.secondary)
                }
            }
            if !pending.isEmpty {
                Section("Agent Proposals") {
                    LazyVStack(alignment: .leading, spacing: 14) {
                        ForEach(pending) { prop in
                            VStack(alignment: .leading, spacing: 6) {
                                Text(verbatim: prop.taskTitle)
                                    .font(.headline)
                                    .fixedSize(horizontal: false, vertical: true)
                                Text(verbatim: prop.exactEffect)
                                    .font(.callout)
                                    .fixedSize(horizontal: false, vertical: true)
                                Text(verbatim: "Proposed by \(prop.proposedBy) · rev \(prop.draftRevision) · 0 OUSD max")
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                                if !prop.rationale.isEmpty {
                                    Text(verbatim: prop.rationale)
                                        .font(.caption)
                                        .foregroundStyle(.secondary)
                                        .fixedSize(horizontal: false, vertical: true)
                                }
                                TMFlowLayout(spacing: 8) {
                                    Button("Review in Draft") {
                                        workspace.openProposal(prop)
                                    }
                                    .buttonStyle(.cloakProminent)
                                    .controlSize(.small)
                                    Button("Dismiss", role: .destructive) {
                                        workspace.send(
                                            .dismissProposal,
                                            settings: settings,
                                            proposalID: prop.id
                                        )
                                    }
                                    .buttonStyle(.cloakPush)
                                    .controlSize(.small)
                                    .disabled(workspace.busy != nil)
                                }
                            }
                            .padding(.vertical, 2)
                        }
                    }
                }
                .cloakAgentDetails(
                    CloakAgentDetailSpec(
                        elementID: "visa.proposals.inbox",
                        tier: .group,
                        title: "Agent Proposals (ApprovalBindingV3)",
                        summary: "Each free submission proposal is tied to the exact draft, terms and current approval policy.",
                        mcpTools: ["cloak_visa_propose_submission"]
                    ),
                    settings: settings
                )
            }
            if !data.submissions.isEmpty {
                Section("Submissions") {
                    if data.submissions.count > 5 {
                        inlineFilterField(
                            "Filter submissions by title or task ID",
                            text: $filter,
                            total: data.submissions.count
                        )
                    }
                    let matches = data.submissions.filter {
                        matchesQuery(filter, $0.title, $0.task)
                    }
                    if matches.isEmpty {
                        Text("No matching submissions.")
                            .foregroundStyle(.secondary)
                    }
                    LazyVStack(alignment: .leading, spacing: 14) {
                        ForEach(matches) { record in
                            VStack(alignment: .leading, spacing: 6) {
                                Text(verbatim: record.title)
                                    .font(.headline)
                                    .fixedSize(horizontal: false, vertical: true)
                                Text(verbatim: record.task)
                                    .font(.caption.monospaced())
                                    .foregroundStyle(.secondary)
                                Text(record.outcome.label)
                                    .font(.callout)
                                stamp(record.updated)
                                if record.outcome == .submitted {
                                    VisaPayoutView(workspace: workspace, settings: settings, record: record)
                                }
                                if !record.belongsToAccount {
                                    Text("Recorded under another Visa account.")
                                        .font(.caption)
                                        .foregroundStyle(.orange)
                                }
                                TMFlowLayout(spacing: 8) {
                                    if connected
                                        && record.belongsToAccount
                                        && (record.outcome == .unknown || record.outcome == .waiting)
                                    {
                                        Button("Check status") {
                                            workspace.send(
                                                .check,
                                                settings: settings,
                                                operation: record.id
                                            )
                                        }
                                        .buttonStyle(.cloakPush)
                                        .controlSize(.small)
                                        .disabled(workspace.busy != nil)
                                    }
                                    if record.outcome != .declined,
                                       let draft = data.workspace.drafts[record.task]
                                    {
                                        Button("Review draft") {
                                            workspace.selected = draft.task
                                            workspace.page = .tasks
                                        }
                                        .buttonStyle(.cloakPush)
                                        .controlSize(.small)
                                    }
                                }
                            }
                        }
                    }
                }
            }
            if !data.activity.isEmpty {
                Section("Local activity") {
                    if data.activity.count > 5 {
                        inlineFilterField(
                            "Filter local activity",
                            text: $activityFilter,
                            total: data.activity.count
                        )
                    }
                    let events = data.activity.enumerated().filter {
                        activityFilter.isEmpty
                            || $0.element.title.localizedStandardContains(activityFilter)
                    }
                    if events.isEmpty {
                        Text("No matching activity.")
                            .foregroundStyle(.secondary)
                    }
                    LazyVStack(alignment: .leading, spacing: 8) {
                        ForEach(events, id: \.offset) { _, event in
                            VStack(alignment: .leading, spacing: 3) {
                                Text(verbatim: event.title)
                                stamp(event.time)
                            }
                        }
                    }
                }
            }
        }
    }

    private func detail(_ label: LocalizedStringKey, _ value: String) -> some View {
        AdaptiveSplitRow(spacing: 8, verticalSpacing: 2, trailingWrap: .leading) {
            Text(label).foregroundStyle(.secondary)
        } trailing: {
            Text(verbatim: value)
                .monospacedDigit()
                .fixedSize(horizontal: false, vertical: true)
        }
    }

    private func stamp(_ seconds: Int64) -> some View {
        Text(
            Date(timeIntervalSince1970: Double(seconds)),
            format: .dateTime.month().day().year().hour().minute()
        )
        .font(.caption)
        .foregroundStyle(.secondary)
    }

    private func amount(_ value: UInt64?) -> String {
        guard let value else { return "Unverified" }
        let fraction = String(format: "%06llu", value % 1_000_000)
        let sep = Locale.current.decimalSeparator ?? "."
        return "\((value / 1_000_000).formatted())\(sep)\(fraction) OUSD"
    }
}
