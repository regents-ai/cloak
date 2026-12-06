import CloakChat
import CloakDoor
import SwiftUI

/// Personal Permission Center & Local Context API management view inside Local AI & Data.
/// Shows active per-agent capability grants, hard-denied boundaries, copyable REST/MCP endpoints,
/// manual grant creation, interactive prompt preview, and the structurally redacted access audit log.
struct PermissionsView: View {
    let door: Door
    @Bindable var settings: AppSettings
    let openConnectedApps: @MainActor () -> Void

    @State private var showingGrantSheet = false
    @State private var copiedMCPConfig = false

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
            }
            .padding(18)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .task {
            await door.load()
        }
        .sheet(isPresented: $showingGrantSheet) {
            GrantPermissionSheet(
                door: door,
                approvedFolders: settings.localContextOptions.approvedFolders
            )
        }
    }

    // MARK: - Header

    private var headerRow: some View {
        HStack(alignment: .center, spacing: 10) {
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 8) {
                    Text("Permissions")
                        .font(.title.weight(.semibold))
                    if door.state == .open {
                        StatusPill("Context API open", .ready, symbol: "checkmark.shield")
                    } else {
                        StatusPill("Gateway closed", .off)
                    }
                }
                Text("Control which connected agents can read your Library files, Portable AI Profile, Memory, and Projects.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            Spacer()
            Button("Grant Access…") { showingGrantSheet = true }
                .disabled(door.apps.isEmpty)
            if !activeGrants.isEmpty {
                Button("Revoke All", role: .destructive) {
                    permissions.revokeAll()
                }
            }
        }
    }

    // MARK: - Local Context API

    private var contextAPISection: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                Text("Context API")
                    .font(.headline)
                StatusPill("127.0.0.1 only", .ready, symbol: "lock.fill")
                Spacer()
                Button("Preview Dialog") {
                    PermissionPromptHUDController.shared.preview()
                }
                .controlSize(.small)
                Button("Connected Apps…", action: openConnectedApps)
                    .controlSize(.small)
            }

            Text("Authorized agents query your local knowledge over REST or Streamable HTTP MCP using their Connected App Bearer key. Every request is enforced at Cloak’s execution boundary.")
                .font(.caption)
                .foregroundStyle(.secondary)

            VStack(alignment: .leading, spacing: 8) {
                HStack {
                    Text("REST Base URL")
                        .font(.caption.weight(.semibold))
                        .frame(width: 110, alignment: .leading)
                    Copyable(text: door.contextBaseURL)
                }
                HStack {
                    Text("MCP Endpoint")
                        .font(.caption.weight(.semibold))
                        .frame(width: 110, alignment: .leading)
                    Copyable(text: door.contextMCPURL)
                }
                Divider()
                HStack(spacing: 10) {
                    Toggle("Ask before ungranted agent access", isOn: $settings.contextAPIPromptOnAccess)
                        .toggleStyle(.switch)
                        .controlSize(.small)
                    Spacer()
                    Button {
                        Clipboard.copy(mcpConfigSnippet)
                        copiedMCPConfig = true
                        Task {
                            try? await Task.sleep(for: .seconds(1.5))
                            copiedMCPConfig = false
                        }
                    } label: {
                        Label(
                            copiedMCPConfig ? "Copied MCP Config" : "Copy MCP Config",
                            systemImage: copiedMCPConfig ? "checkmark" : "doc.on.doc"
                        )
                    }
                    .controlSize(.small)
                }
                Text("Turn off prompts to fail closed automatically unless an app already holds a grant below.")
                    .font(.caption2)
                    .foregroundStyle(.secondary)
            }
            .padding(12)
            .background(Color(nsColor: .controlBackgroundColor), in: RoundedRectangle(cornerRadius: 10))
            .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(.separator))
        }
    }

    private var mcpConfigSnippet: String {
        """
        {
          "mcpServers": {
            "cloak-context": {
              "type": "http",
              "url": "\(door.contextMCPURL)",
              "headers": {
                "Authorization": "Bearer <YOUR_CLOAK_APP_KEY>"
              }
            }
          }
        }
        """
    }

    // MARK: - Active Grants

    private var activeGrantsSection: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                Text("Active Grants")
                    .font(.headline)
                Text("(\(activeGrants.count))")
                    .font(.subheadline.monospacedDigit())
                    .foregroundStyle(.secondary)
                Spacer()
            }

            if activeGrants.isEmpty {
                VStack(alignment: .leading, spacing: 6) {
                    Text("No active agent grants.")
                        .font(.callout.weight(.medium))
                    Text(door.apps.isEmpty
                        ? "Connect Claude Code, Codex, Hermes, or another agent in Connected Apps first."
                        : "Connected agents cannot read your Library, AI Profile, Memory, or Projects until you approve a prompt or add a grant.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                .padding(12)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(Color(nsColor: .controlBackgroundColor), in: RoundedRectangle(cornerRadius: 10))
                .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(.separator))
            } else {
                VStack(spacing: 8) {
                    ForEach(activeGrants) { grant in
                        grantRow(grant)
                    }
                }
            }
        }
    }

    private func grantRow(_ grant: PermissionGrant) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 8) {
                Text(grant.appName)
                    .font(.callout.weight(.semibold))
                TimelineView(.everyMinute) { ctx in
                    StatusPill(grant.expirySummary(at: ctx.date), grant.expiresAt == nil ? .attention : .ready)
                }
                Spacer()
                Button("Revoke", role: .destructive) {
                    permissions.revoke(grantID: grant.id)
                }
                .controlSize(.small)
            }

            if let purpose = grant.purpose {
                Text("Purpose: \(purpose)")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }

            LazyVGrid(
                columns: [GridItem(.adaptive(minimum: 185), alignment: .leading)],
                alignment: .leading,
                spacing: 6
            ) {
                ForEach(AgentPermissionScope.grantableContextScopes.filter { grant.scopes.contains($0) }) { scope in
                    StatusPill(scope.title, .off, symbol: scope.symbol)
                }
            }

            if grant.scopes.contains(.readAIProfile) {
                let cats = AIProfileCategory.allCases
                    .filter { grant.allowedProfileCategories.contains($0) }
                    .map(\.title)
                    .joined(separator: " · ")
                Text("Profile categories: \(cats.isEmpty ? "None" : cats)")
                    .font(.caption2)
                    .foregroundStyle(.secondary)
            }

            if grant.scopes.contains(.writeDrafts) {
                let target = grant.allowedOutputFolder.map { URL(filePath: $0).lastPathComponent } ?? "Private Inbox"
                Text("Draft output: \(target) (new files only)")
                    .font(.caption2)
                    .foregroundStyle(.secondary)
            }

            if let cap = grant.inferenceBudgetMicroUSD, let remaining = grant.remainingInferenceBudgetMicroUSD {
                HStack(spacing: 6) {
                    StatusPill(
                        remaining > 0
                            ? "Budget: \(ArcUSDC(microUnits: remaining).formattedUSD) of \(ArcUSDC(microUnits: cap).formattedUSD) left"
                            : "Inference budget reached",
                        remaining > 0 ? .ready : .blocked,
                        symbol: "creditcard"
                    )
                }
            }
        }
        .padding(10)
        .background(Color(nsColor: .controlBackgroundColor), in: RoundedRectangle(cornerRadius: 8))
        .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(.separator))
    }

    // MARK: - Hard-Blocked Boundaries

    private var hardBlockedSection: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("Blocked Boundaries")
                .font(.headline)
            VStack(spacing: 6) {
                ForEach(AgentPermissionScope.hardBlockedScopes) { scope in
                    HStack(spacing: 8) {
                        Image(systemName: scope.symbol)
                            .foregroundStyle(.secondary)
                            .frame(width: 18)
                            .accessibilityHidden(true)
                        Text(scope.title)
                            .font(.callout)
                        Spacer()
                        StatusPill("Not permitted", .blocked)
                    }
                }
            }
            .padding(10)
            .background(Color(nsColor: .controlBackgroundColor), in: RoundedRectangle(cornerRadius: 8))
            .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(.separator))
        }
    }

    // MARK: - Redacted Access Audit Log

    private var auditSection: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text("Access Log")
                    .font(.headline)
                Spacer()
                if !permissions.auditLog.isEmpty {
                    Button("Clear Log") { permissions.clearAuditLog() }
                        .controlSize(.small)
                }
            }

            if permissions.auditLog.isEmpty {
                Text("Context API allow, deny, and revoke events appear here without storing private file or prompt contents.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .padding(10)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(Color(nsColor: .controlBackgroundColor), in: RoundedRectangle(cornerRadius: 8))
                    .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(.separator))
            } else {
                VStack(spacing: 6) {
                    ForEach(permissions.auditLog.prefix(25)) { event in
                        HStack(alignment: .top, spacing: 8) {
                            StatusPill(
                                event.verdict.label,
                                event.verdict.isAllowed ? .ready : (event.verdict == .revoked ? .attention : .blocked)
                            )
                            VStack(alignment: .leading, spacing: 2) {
                                Text("\(event.appName) · \(event.scope.title)")
                                    .font(.caption.weight(.semibold))
                                Text("\(event.endpoint) — \(event.detail)")
                                    .font(.caption2)
                                    .foregroundStyle(.secondary)
                            }
                            Spacer()
                            Text(event.timestamp.formatted(date: .omitted, time: .shortened))
                                .font(.caption2.monospacedDigit())
                                .foregroundStyle(.tertiary)
                        }
                        .padding(8)
                        .background(Color(nsColor: .controlBackgroundColor), in: RoundedRectangle(cornerRadius: 8))
                        .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(.separator))
                    }
                }
            }
        }
    }
}

private struct GrantPermissionSheet: View {
    let door: Door
    let approvedFolders: [String]
    @Environment(\.dismiss) private var dismiss

    @State private var selectedAppID: UUID?
    @State private var selectedScopes: Set<AgentPermissionScope> = [.readLibraryFiles, .readAIProfile]
    @State private var selectedCategories: Set<AIProfileCategory> = Set(AIProfileCategory.allCases)
    @State private var selectedOutputFolder: String = ""
    @State private var selectedInferenceBudgetMicroUSD: UInt64? = nil
    @State private var duration: PermissionDuration = .oneHour
    @State private var purpose = ""

    private var selectedApp: AgentApp? {
        door.apps.first { $0.id == selectedAppID } ?? door.apps.first
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack {
                Text("Grant Agent Access")
                    .font(.headline)
                Spacer()
                Button("Close") { dismiss() }
                    .keyboardShortcut(.cancelAction)
            }
            .padding(.horizontal, 18)
            .padding(.vertical, 14)

            Divider()

            Form {
                Section("Agent") {
                    Picker("Connected app", selection: Binding(
                        get: { selectedApp?.id ?? UUID() },
                        set: { selectedAppID = $0 }
                    )) {
                        ForEach(door.apps) { app in
                            Text(app.name).tag(app.id)
                        }
                    }
                    TextField("Purpose (optional)", text: $purpose, prompt: Text("e.g. Weekly contract review"))
                    Picker("Duration", selection: $duration) {
                        Text("Allow for 1 hour").tag(PermissionDuration.oneHour)
                        Text("Allow until revoked").tag(PermissionDuration.untilRevoked)
                    }
                }

                Section("Permissions") {
                    ForEach(AgentPermissionScope.grantableContextScopes) { scope in
                        Toggle(scope.title, isOn: Binding(
                            get: { selectedScopes.contains(scope) },
                            set: { on in
                                if on { selectedScopes.insert(scope) } else { selectedScopes.remove(scope) }
                            }
                        ))
                    }
                }

                if selectedScopes.contains(.readAIProfile) {
                    Section("AI Profile Categories") {
                        ForEach(AIProfileCategory.allCases) { cat in
                            Toggle(cat.title, isOn: Binding(
                                get: { selectedCategories.contains(cat) },
                                set: { on in
                                    if on { selectedCategories.insert(cat) } else { selectedCategories.remove(cat) }
                                }
                            ))
                        }
                    }
                }
                if selectedScopes.contains(.writeDrafts) {
                    Section("Draft Output") {
                        Picker("Write destination", selection: $selectedOutputFolder) {
                            Text("Private Inbox (safe default)").tag("")
                            ForEach(approvedFolders, id: \.self) { folder in
                                Text("Folder: \(URL(filePath: folder).lastPathComponent)").tag(folder)
                            }
                        }
                        Text("Agents can create new Markdown drafts only and can never overwrite existing files or write credentials.")
                            .font(.caption2)
                            .foregroundStyle(.secondary)
                    }
                }

                Section("Inference Spend Cap") {
                    Picker("Temporary budget", selection: $selectedInferenceBudgetMicroUSD) {
                        Text("Use Connected Apps limits").tag(UInt64?.none)
                        Text("Up to $0.25").tag(UInt64?.some(250_000))
                        Text("Up to $0.50").tag(UInt64?.some(500_000))
                        Text("Up to $1.00").tag(UInt64?.some(1_000_000))
                        Text("Up to $2.00").tag(UInt64?.some(2_000_000))
                        Text("Up to $5.00").tag(UInt64?.some(5_000_000))
                    }
                    Text("Tightens cloud inference spending for this app while this grant is active.")
                        .font(.caption2)
                        .foregroundStyle(.secondary)
                }
            }
            .formStyle(.grouped)

            Divider()

            HStack {
                Spacer()
                Button("Cancel") { dismiss() }
                Button("Grant Access") {
                    guard let app = selectedApp else { return }
                    door.permissionCenter.grant(
                        appID: app.id,
                        appName: app.name,
                        scopes: selectedScopes,
                        allowedProfileCategories: selectedCategories,
                        allowedOutputFolder: selectedOutputFolder.isEmpty ? nil : selectedOutputFolder,
                        inferenceBudgetMicroUSD: selectedInferenceBudgetMicroUSD,
                        purpose: purpose,
                        duration: duration
                    )
                    dismiss()
                }
                .buttonStyle(.borderedProminent)
                .disabled(selectedApp == nil || selectedScopes.isEmpty || (selectedScopes.contains(.readAIProfile) && selectedCategories.isEmpty))
            }
            .padding(.horizontal, 18)
            .padding(.vertical, 12)
        }
        .frame(width: 480, height: 480)
        .onAppear { selectedAppID = door.apps.first?.id }
    }
}
