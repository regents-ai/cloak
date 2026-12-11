import CloakChat
import CloakDoor
import SwiftUI

/// Personal Permission Center & Local Context API management view inside Library.
struct PermissionsView: View {
    let door: Door; @Bindable var settings: AppSettings; let openConnectedApps: @MainActor () -> Void
    @State private var showingGrantSheet = false; @State private var copiedMCPConfig = false; @State private var confirmingRevokeAll = false

    private var permissions: PermissionCenter { door.permissionCenter }
    private var activeGrants: [PermissionGrant] { permissions.activeGrants }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 18) {
                headerRow
                contextAPISection
                activeGrantsSection
                hardBlockedSection
                auditSection
            }.padding(18).frame(maxWidth: .infinity, alignment: .leading)
        }
        .task { await door.load() }
        .sheet(isPresented: $showingGrantSheet) { GrantPermissionSheet(door: door, approvedFolders: settings.localContextOptions.approvedFolders) }
        .confirmationDialog("Revoke all \(activeGrants.count) active grants?", isPresented: $confirmingRevokeAll) {
            Button("Revoke All", role: .destructive) { permissions.revokeAll() }
            Button("Cancel", role: .cancel) {}
        } message: { Text("Connected agents will immediately lose Context API access until you approve a new prompt or grant.") }
    }

    private var headerRow: some View {
        HStack(alignment: .center, spacing: 10) {
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 8) {
                    Text("Permissions").font(.title.weight(.semibold))
                    if door.state == .open { StatusPill("Context API open", .ready, symbol: "checkmark.shield") }
                    else { StatusPill("Gateway closed", .off) }
                }
                Text("Control which connected agents can read your Library files, Portable AI Profile, Memory, and Projects.").font(.caption).foregroundStyle(.secondary)
            }
            Spacer()
            Button("Grant Access…") { showingGrantSheet = true }.disabled(door.apps.isEmpty)
                .tip(door.apps.isEmpty ? "Connect an app in Connected Apps first." : "Create a scoped permission grant for a connected agent.")
            if !activeGrants.isEmpty { Button("Revoke All", role: .destructive) { confirmingRevokeAll = true } }
        }
    }

    private var contextAPISection: some View {
        SectionGroup("Context API") {
            StatusPill("127.0.0.1 only", .ready, symbol: "lock.fill")
            Button("Preview Dialog") { PermissionPromptHUDController.shared.preview() }.controlSize(.small)
            Button("Connected Apps…", action: openConnectedApps).controlSize(.small)
        } content: {
            Text("Authorized agents query your local knowledge over REST or Streamable HTTP MCP using their Connected App Bearer key. Every request is enforced at Cloak’s execution boundary.")
                .font(.caption).foregroundStyle(.secondary)
            VStack(alignment: .leading, spacing: 8) {
                HStack { Text("REST Base URL").font(.caption.weight(.semibold)).frame(width: 110, alignment: .leading); Copyable(text: door.contextBaseURL) }
                HStack { Text("MCP Endpoint").font(.caption.weight(.semibold)).frame(width: 110, alignment: .leading); Copyable(text: door.contextMCPURL) }
                Divider()
                HStack(spacing: 10) {
                    Toggle("Ask before ungranted agent access", isOn: $settings.contextAPIPromptOnAccess).toggleStyle(.switch).controlSize(.small)
                    Spacer()
                    Button {
                        Clipboard.copy(mcpConfigSnippet); copiedMCPConfig = true
                        Task { try? await Task.sleep(for: .seconds(1.5)); copiedMCPConfig = false }
                    } label: { Label(copiedMCPConfig ? "Copied MCP Config" : "Copy MCP Config", systemImage: copiedMCPConfig ? "checkmark" : "doc.on.doc") }.controlSize(.small)
                }
                Text("Turn off prompts to fail closed automatically unless an app already holds a grant below.").font(.caption2).foregroundStyle(.secondary)
            }.padding(12).background(Color(nsColor: .controlBackgroundColor), in: RoundedRectangle(cornerRadius: 10)).overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(.separator))
        }
    }

    private var mcpConfigSnippet: String {
        "{\n  \"mcpServers\": {\n    \"cloak-context\": {\n      \"type\": \"http\",\n      \"url\": \"\(door.contextMCPURL)\",\n      \"headers\": {\n        \"Authorization\": \"Bearer <YOUR_CLOAK_APP_KEY>\"\n      }\n    }\n  }\n}"
    }

    private var activeGrantsSection: some View {
        SectionGroup("Active Grants (\(activeGrants.count))") {
            if activeGrants.isEmpty {
                VStack(alignment: .leading, spacing: 6) {
                    Text("No active agent grants.").font(.callout.weight(.medium))
                    Text(door.apps.isEmpty ? "Connect Claude Code, Antigravity, ChatGPT, Hermes, or another agent in Connected Apps first." : "Connected agents cannot read your Library, AI Profile, Memory, or Projects until you approve a prompt or add a grant.")
                        .font(.caption).foregroundStyle(.secondary)
                }.padding(12).frame(maxWidth: .infinity, alignment: .leading)
                    .background(Color(nsColor: .controlBackgroundColor), in: RoundedRectangle(cornerRadius: 10)).overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(.separator))
            } else {
                LazyVStack(spacing: 8) { ForEach(activeGrants) { grantRow($0) } }
            }
        }
    }

    private func grantRow(_ grant: PermissionGrant) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 8) {
                Text(grant.appName).font(.callout.weight(.semibold))
                TimelineView(.everyMinute) { StatusPill(grant.expirySummary(at: $0.date), grant.expiresAt == nil ? .attention : .ready) }
                if door.isPaused || settings.doorPaused { StatusPill("Incognito paused", .attention) }
                else if door.apps.first(where: { $0.id == grant.appID })?.policy.isPaused == true { StatusPill("App paused", .attention) }
                Spacer()
                Button("Revoke", role: .destructive) { permissions.revoke(grantID: grant.id) }.controlSize(.small)
            }
            if let purpose = grant.purpose { Text("Purpose: \(purpose)").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) }
            LazyVGrid(columns: [GridItem(.adaptive(minimum: 185), alignment: .leading)], alignment: .leading, spacing: 6) {
                ForEach(AgentPermissionScope.grantableContextScopes.filter { grant.scopes.contains($0) }) { StatusPill($0.title, .off, symbol: $0.symbol) }
            }
            if grant.scopes.contains(.readAIProfile) {
                let cats = AIProfileCategory.allCases.filter { grant.allowedProfileCategories.contains($0) }.map(\.title).joined(separator: " · ")
                Text("Profile categories: \(cats.isEmpty ? "None" : cats)").font(.caption2).foregroundStyle(.secondary)
            }
            if grant.scopes.contains(.writeDrafts) {
                let outputLabel = grant.allowedOutputFolder.map { CloakByteFormat.folderLabel(for: $0, among: settings.localContextOptions.approvedFolders) } ?? "Private Inbox"
                Text("Draft output: \(outputLabel) (new files only)").font(.caption2).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true).help(grant.allowedOutputFolder ?? "Private Inbox")
            }
            if let cap = grant.inferenceBudgetMicroUSD, let rem = grant.remainingInferenceBudgetMicroUSD {
                StatusPill(rem > 0 ? "Budget: \(ArcUSDC(microUnits: rem).formattedUSD) of \(ArcUSDC(microUnits: cap).formattedUSD) left" : "Inference budget reached", rem > 0 ? .ready : .blocked, symbol: "creditcard")
            }
        }.padding(10).background(Color(nsColor: .controlBackgroundColor), in: RoundedRectangle(cornerRadius: 8)).overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(.separator))
    }

    private var hardBlockedSection: some View {
        SectionGroup("Blocked Boundaries") {
            VStack(spacing: 6) {
                ForEach(AgentPermissionScope.hardBlockedScopes) { scope in
                    HStack(spacing: 8) {
                        Image(systemName: scope.symbol).foregroundStyle(.secondary).frame(width: 18).accessibilityHidden(true)
                        Text(scope.title).font(.callout); Spacer(); StatusPill("Not permitted", .blocked)
                    }
                }
            }.padding(10).background(Color(nsColor: .controlBackgroundColor), in: RoundedRectangle(cornerRadius: 8)).overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(.separator))
        }
    }

    private var auditSection: some View {
        SectionGroup("Access Log") {
            if !permissions.auditLog.isEmpty { Button("Clear Log") { permissions.clearAuditLog() }.controlSize(.small) }
        } content: {
            if permissions.auditLog.isEmpty {
                Text("Context API allow, deny, and revoke events appear here without storing private file or prompt contents.")
                    .font(.caption).foregroundStyle(.secondary).padding(10).frame(maxWidth: .infinity, alignment: .leading)
                    .background(Color(nsColor: .controlBackgroundColor), in: RoundedRectangle(cornerRadius: 8)).overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(.separator))
            } else {
                LazyVStack(spacing: 6) {
                    ForEach(permissions.auditLog.prefix(25)) { event in
                        HStack(alignment: .top, spacing: 8) {
                            StatusPill(event.verdict.label, event.verdict.isAllowed ? .ready : (event.verdict == .revoked ? .attention : .blocked))
                            VStack(alignment: .leading, spacing: 2) {
                                Text("\(event.appName) · \(event.scope.title)").font(.caption.weight(.semibold))
                                Text("\(event.endpoint) — \(event.detail)").font(.caption2).foregroundStyle(.secondary)
                            }
                            Spacer()
                            Text(event.timestamp.formatted(date: .omitted, time: .shortened)).font(.caption2.monospacedDigit()).foregroundStyle(.tertiary)
                        }.padding(8).background(Color(nsColor: .controlBackgroundColor), in: RoundedRectangle(cornerRadius: 8)).overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(.separator))
                    }
                }
            }
        }
    }
}

private struct GrantPermissionSheet: View {
    let door: Door; let approvedFolders: [String]
    @Environment(\.dismiss) private var dismiss
    @State private var selectedAppID: UUID?
    @State private var selectedScopes: Set<AgentPermissionScope> = [.readLibraryFiles, .readAIProfile]
    @State private var selectedCategories: Set<AIProfileCategory> = Set(AIProfileCategory.allCases)
    @State private var selectedOutputFolder = ""
    @State private var selectedInferenceBudgetMicroUSD: UInt64?
    @State private var duration: PermissionDuration = .oneHour
    @State private var purpose = ""

    private var selectedApp: AgentApp? { door.apps.first { $0.id == selectedAppID } ?? door.apps.first }
    private var hasEdits: Bool {
        !purpose.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            || selectedScopes != [.readLibraryFiles, .readAIProfile]
            || selectedCategories != Set(AIProfileCategory.allCases)
            || !selectedOutputFolder.isEmpty
            || selectedInferenceBudgetMicroUSD != nil
            || duration != .oneHour
            || (selectedAppID != nil && selectedAppID != door.apps.first?.id)
    }

    var body: some View {
        ActionSheetChrome(title: "Grant Agent Access", width: 480, minHeight: 360, height: 480) {
            Form {
                Section("Agent") {
                    if door.apps.isEmpty {
                        Text("Connect an app in Connected Apps first.").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    } else {
                        Picker("Connected app", selection: Binding<UUID?>(get: { selectedApp?.id }, set: { selectedAppID = $0 })) {
                            ForEach(door.apps) { Text($0.name).tag(UUID?.some($0.id)) }
                        }
                    }
                    TextField("Purpose (optional)", text: Binding(
                        get: { purpose },
                        set: { purpose = $0.count > PermissionGrant.maxPurposeLength ? String($0.prefix(PermissionGrant.maxPurposeLength)) : $0 }
                    ), prompt: Text("e.g. Weekly contract review"))
                    if !purpose.isEmpty {
                        Text("\(purpose.count.formatted()) / \(PermissionGrant.maxPurposeLength)")
                            .font(.caption2.monospacedDigit())
                            .foregroundStyle(purpose.count >= PermissionGrant.maxPurposeLength ? .orange : .secondary)
                            .frame(maxWidth: .infinity, alignment: .trailing)
                    }
                    Picker("Duration", selection: $duration) {
                        Text("Allow for 1 hour").tag(PermissionDuration.oneHour)
                        Text("Allow until revoked").tag(PermissionDuration.untilRevoked)
                    }
                }
                Section("Permissions") {
                    ForEach(AgentPermissionScope.grantableContextScopes) { scope in
                        Toggle(isOn: Binding(get: { selectedScopes.contains(scope) }, set: { if $0 { selectedScopes.insert(scope) } else { selectedScopes.remove(scope) } })) {
                            Text(scope.title).fixedSize(horizontal: false, vertical: true)
                        }
                    }
                }
                if selectedScopes.contains(.readAIProfile) {
                    Section("AI Profile Categories") {
                        ForEach(AIProfileCategory.allCases) { cat in
                            Toggle(isOn: Binding(get: { selectedCategories.contains(cat) }, set: { if $0 { selectedCategories.insert(cat) } else { selectedCategories.remove(cat) } })) {
                                Text(cat.title).fixedSize(horizontal: false, vertical: true)
                            }
                        }
                    }
                }
                if selectedScopes.contains(.writeDrafts) {
                    Section("Draft Output") {
                        Picker("Write destination", selection: $selectedOutputFolder) {
                            Text("Private Inbox (safe default)").tag("")
                            ForEach(approvedFolders, id: \.self) { path in
                                Text("Folder: \(CloakByteFormat.folderLabel(for: path, among: approvedFolders))").help(path).tag(path)
                            }
                        }
                        Text("Agents can create new Markdown drafts only and can never overwrite existing files or write credentials.")
                            .font(.caption2).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    }
                }
                Section("Inference Spend Cap") {
                    Picker("Temporary budget", selection: $selectedInferenceBudgetMicroUSD) {
                        Text("Use Connected Apps limits").tag(UInt64?.none)
                        ForEach([(250_000 as UInt64, "$0.25"), (500_000, "$0.50"), (1_000_000, "$1.00"), (2_000_000, "$2.00"), (5_000_000, "$5.00")], id: \.0) {
                            Text("Up to \($0.1)").monospacedDigit().tag(UInt64?.some($0.0))
                        }
                    }
                    Text("Tightens cloud inference spending for this app while this grant is active.")
                        .font(.caption2).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                }
            }.formStyle(.grouped)
        } footer: {
            Spacer()
            Button("Cancel") { dismiss() }.keyboardShortcut(.cancelAction).fixedSize()
            let grantDisabledReason: String? = selectedApp == nil ? "Connect an app first." : (selectedScopes.isEmpty ? "Select at least one permission above." : ((selectedScopes.contains(.readAIProfile) && selectedCategories.isEmpty) ? "Select at least one AI Profile category to share." : nil))
            Button("Grant Access") {
                guard let app = selectedApp else { return }
                door.permissionCenter.grant(
                    appID: app.id, appName: app.name, scopes: selectedScopes, allowedProfileCategories: selectedCategories,
                    allowedOutputFolder: selectedOutputFolder.isEmpty ? nil : selectedOutputFolder,
                    inferenceBudgetMicroUSD: selectedInferenceBudgetMicroUSD, purpose: purpose, duration: duration)
                dismiss()
            }.buttonStyle(.cloakProminent).disabled(grantDisabledReason != nil).tip(grantDisabledReason ?? "Grant these scoped permissions.").fixedSize()
        }
        .modalEditingGuard(hasEdits)
        .onAppear { selectedAppID = door.apps.first?.id }
    }
}
