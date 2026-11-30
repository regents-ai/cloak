import AppKit
import CloakChat
import CloakDoor
import CloakSupervisor
import SwiftUI

/// The owner's other apps that send through Cloak: the address to point
/// them at, the door's state with the one way on from it (`DoorLine`), each
/// app with a pass of its own, shown once when it is added, and the latest
/// chat requests, each with its texts once reworded, as the app wrote them
/// and as Cloak sent them. The door keeps those in memory only.
struct AgentsView: View {
    let door: Door
    let supervisor: Supervisor
    @Bindable var settings: AppSettings
    /// The download of the model that rewords, for the Start row's fix.
    let download: ModelDownload
    /// Opens the door again, in turn with the app's own opens and closes.
    let openDoor: () -> Void
    let showDetails: () -> Void
    /// Settings, on its Advanced pane, where the port is chosen.
    let showDoorSettings: () -> Void
    /// Opens the unified Funds sheet.
    let showFunds: () -> Void
    /// Nil while no app is being added.
    @State private var adding: Adding?
    @State private var removing: AgentApp?
    /// The request whose texts are open, by its id, so the sheet shows it
    /// as it is now.
    @State private var opened: AgentRequest.ID?
    @State private var checkingConnection = false
    @State private var connectionCheck: Door.ConnectionCheck?

    var body: some View {
        let rail = settings.doorPayment
        let noVMRail = rail == .local || (rail == .near && !settings.nearTor) || (rail == .venice && !settings.tokenTor)
        let line = DoorLine(door.state, running: supervisor.phase == .running || noVMRail)
        Form {
            Section {
                HStack(spacing: 10) {
                    Image(systemName: settings.doorPaused ? "pause.circle.fill" : "checkmark.circle.fill")
                        .font(.title3)
                        .foregroundStyle(settings.doorPaused ? .orange : .green)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(settings.doorPaused ? "Connected apps paused" : "Connected apps active")
                            .font(.callout.weight(.semibold))
                        Text(
                            settings.doorPaused
                                ? "New and queued requests through Cloak are blocked. Local chat stays ready."
                                : "Stops new requests through Cloak and cancels queued requests. Requests already sent may still incur charges."
                        )
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                    }
                    Spacer(minLength: 8)
                    Button(settings.doorPaused ? "Resume" : "Pause connected apps") {
                        settings.doorPaused.toggle()
                    }
                    .controlSize(.small)
                }
                .padding(.vertical, 2)
            }
            connectionSection(line: line)
            privacyShieldSection
            spendGuardrailsSection
            if let problem = door.problem {
                Section {
                    HStack(spacing: 8) {
                        Label(problem, systemImage: "exclamationmark.triangle.fill")
                            .symbolRenderingMode(.multicolor)
                        Spacer()
                        Button("Try Again") { Task { await door.load() } }
                    }
                }
            }
            Section {
                if door.apps.isEmpty {
                    Text("Add an app to create a local API key for Claude Code, OpenCode, Goose, Cursor, Cline, or other compatible tools.")
                        .font(.callout)
                        .foregroundStyle(.secondary)
                }
                ForEach(door.apps) { app in
                    AppRow(app: app) { removing = app }
                }
            } header: {
                HStack {
                    Text("Apps")
                    Spacer()
                    SymbolButton("Add", symbol: "plus") { adding = .naming(stop: nil) }
                }
            }
            Section {
                if door.requests.isEmpty {
                    Text("Nothing sent yet.")
                        .foregroundStyle(.secondary)
                } else {
                    // Drawn again each minute, so the last 24 hours stay true.
                    TimelineView(.everyMinute) { context in
                        let summary = summary(at: context.date)
                        LabeledContent("24 hours") {
                            Text(summary.joined(separator: " · "))
                                .accessibilityLabel(summary.joined(separator: ", "))
                        }
                    }
                    ForEach(door.requests.prefix(Door.latest)) { request in
                        RequestRow(
                            request: request, sender: door.sender(of: request),
                            open: request.messages.isEmpty ? nil : { opened = request.id })
                    }
                }
            } header: {
                HStack(spacing: 2) {
                    Text("Activity")
                    InfoButton("About Activity", note: "Kept in memory only, and gone when Cloak quits.")
                }
            }
        }
        .task {
            await door.load()
            await door.refreshSpendSnapshot()
        }
        .textSelection(.enabled)
        .sheet(item: $adding) { stage in
            AddApp(door: door, adding: stage) { adding = $0 }
        }
        // The request as it is now in the door's list, which keeps the
        // latest 200; it closes once the request is gone from there.
        .sheet(
            item: Binding(
                get: { opened.flatMap { id in door.requests.first { $0.id == id } } },
                set: { opened = $0?.id })
        ) { request in
            RequestTexts(request: request, sender: door.sender(of: request))
        }
        .confirmationDialog(
            "Remove \(removing?.name ?? "")?",
            isPresented: Binding(get: { removing != nil }, set: { if !$0 { removing = nil } }), presenting: removing
        ) { app in
            Button("Remove", role: .destructive) { door.remove(app.id) }
        } message: { _ in
            Text("Its API key stops working at once.")
        }
    }

    @ViewBuilder
    private func connectionSection(line: DoorLine) -> some View {
        let claudeBullets = [
            "Serves /v1/messages (including ?beta=true) and local /v1/messages/count_tokens on localhost only.",
            "Translates Anthropic system, text, base64 images, tool_use, and tool_result blocks while rewriting only your prompts on-device.",
            "Unknown Claude model aliases automatically map to your selected billing rail's default model (or the Model override below).",
            "Run: ANTHROPIC_BASE_URL=\(door.baseURL) ANTHROPIC_API_KEY=<key> CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1 claude",
        ]
        Section {
            LabeledContent {
                Copyable(text: door.address)
            } label: {
                HStack(spacing: 2) {
                    Text("OpenAI Base URL")
                    InfoButton(
                        "About OpenAI Base URL",
                        hint: "OpenAI-compatible local endpoint. Rewrites user prompts locally and routes over Tor."
                    ) {
                        BulletNote(
                            "OpenAI-Compatible Endpoint",
                            bullets: [
                                "Serves /v1/chat/completions and /v1/models on localhost only.",
                                "Rewrites user messages only (system, assistant, and tool payloads pass unchanged); up to 4,096 messages / 8 MiB rewritten.",
                                "Accepts stream: true, waits for the complete answer over Tor, and returns it as a single SSE chunk + [DONE].",
                                "Accepts Authorization: Bearer <key> or x-api-key: <key>.",
                            ])
                    }
                }
            }
            LabeledContent {
                Copyable(text: door.baseURL)
            } label: {
                HStack(spacing: 2) {
                    Text("Claude Code URL")
                    InfoButton(
                        "About Claude Code Compatibility",
                        hint: "Anthropic Messages API endpoint for Claude Code (ANTHROPIC_BASE_URL)."
                    ) {
                        BulletNote("Claude Code / Anthropic Messages API", bullets: claudeBullets)
                    }
                }
            }
            LabeledContent("Billing / Rail") {
                let allowedRails = DoorPayment.allCases.filter { $0.isAllowed(in: settings.securityProfile) }
                Picker("Billing / Rail", selection: $settings.doorPayment) {
                    ForEach(allowedRails) { rail in
                        Text(rail.title).tag(rail)
                    }
                }
                .labelsHidden()
                .frame(maxWidth: 240)
            }
            if settings.securityProfile != .privateCloud {
                Label(
                    "Security Profile (\(settings.securityProfile.shortTitle)) restricts Connected Apps to \(DoorPayment.allCases.filter { $0.isAllowed(in: settings.securityProfile) }.map(\.shortTitle).joined(separator: " & ")).",
                    systemImage: settings.securityProfile.symbol
                )
                .font(.caption)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            }
            let railCaption: (String, String) = switch settings.doorPayment {
            case .local:
                if let ext = settings.externalLocalSelection {
                    ("laptopcomputer", "Routing to \(ext.displayName) via \(ext.serverName) on 127.0.0.1 ($0/token, no Tor/VM). Privacy Shield still scans prompts & tool outputs.")
                } else {
                    ("laptopcomputer", "Running 100% on this Mac via Cloak's local worker ($0/token, no Tor/VM). Privacy Shield still scans prompts & tool outputs.")
                }
            case .near:
                ("cpu", "Routes through hardware-attested NEAR AI Gateway (Intel TDX + NVIDIA GPU, E2EE v2) with your NEAR API key and Privacy Shield.")
            case .venice:
                ("dollarsign.circle", "Routes through Venice AI (\(settings.venicePays == .key ? "API key" : "Base USDC wallet"), \(settings.tokenTor ? "Tor" : "direct HTTPS")) with Local Rewrite + Privacy Shield + Spend Guardrails.")
            case .tempo:
                ("dollarsign.circle", "Routes through Boundless (Tempo USDC.e over Tor) with Local Rewrite + Privacy Shield + Spend Guardrails.")
            case .zkapi:
                ("theatermasks", "Routes through zkAPI Anon Inference (fresh one-time ZK keys over Tor) with Local Rewrite + Privacy Shield + Spend Guardrails.")
            }
            Label(railCaption.1, systemImage: railCaption.0)
                .font(.caption)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            LabeledContent {
                TextField("Model override", text: $settings.doorModel, prompt: Text("Auto"))
                    .labelsHidden()
                    .textFieldStyle(.roundedBorder)
                    .font(.callout.monospaced())
                    .frame(maxWidth: 220)
            } label: {
                HStack(spacing: 2) {
                    Text("Model override")
                    InfoButton(
                        "About Model Override",
                        note: "Optional provider model ID. Leave blank for Auto — requested models pass through, and unknown Claude aliases map to your billing rail's default model."
                    )
                }
            }
            LabeledContent("Status") {
                HStack(spacing: 10) {
                    switch line {
                    case .open:
                        Label("Open", systemImage: "circle.fill")
                            .foregroundStyle(.green)
                        Button {
                            checkingConnection = true
                            connectionCheck = nil
                            Task {
                                let result = await door.verifyConnection()
                                connectionCheck = result
                                checkingConnection = false
                            }
                        } label: {
                            if checkingConnection {
                                HStack(spacing: 4) {
                                    ProgressView()
                                        .controlSize(.mini)
                                    Text("Testing…")
                                }
                            } else {
                                Text("Test Connection")
                            }
                        }
                        .disabled(checkingConnection)
                    case .stopped:
                        Text("Closed")
                            .foregroundStyle(.secondary)
                    case .opening:
                        HStack(spacing: 4) {
                            ProgressView()
                                .controlSize(.mini)
                            Text("Opening")
                        }
                        .foregroundStyle(.secondary)
                        .accessibilityElement(children: .combine)
                    case .refused:
                        Label("Can't open", systemImage: "exclamationmark.triangle.fill")
                            .symbolRenderingMode(.multicolor)
                    }
                }
            }
            if let check = connectionCheck {
                HStack(spacing: 6) {
                    Image(systemName: check.ok ? "checkmark.circle.fill" : "exclamationmark.triangle.fill")
                        .foregroundStyle(check.ok ? .green : .orange)
                    Text(check.summary)
                        .font(.callout)
                        .foregroundStyle(.secondary)
                }
            }
            switch line {
            case .open, .opening:
                EmptyView()
            case .stopped:
                StartRow(supervisor: supervisor, download: download, showDetails: showDetails)
            case .refused(let refusal):
                HStack(spacing: 8) {
                    Text(refusal.words)
                        .foregroundStyle(.secondary)
                    Spacer()
                    if case .portTaken = refusal {
                        Button("Change Port…", action: showDoorSettings)
                    }
                    Button("Try Again", action: openDoor)
                }
            }
            LabeledContent("Funds") {
                Button("Manage Funds…", action: showFunds)
            }
        }
    }

    @ViewBuilder
    private var privacyShieldSection: some View {
        Section {
            LabeledContent {
                Toggle("Block secrets", isOn: $settings.doorBlockSecrets)
                    .toggleStyle(.switch)
                    .labelsHidden()
            } label: {
                VStack(alignment: .leading, spacing: 2) {
                    HStack(spacing: 2) {
                        Text("Block secrets")
                        InfoButton(
                            "About Block secrets",
                            hint: "Stops a request when Cloak detects a credential or recovery phrase."
                        ) {
                            BulletNote(
                                "Block secrets",
                                bullets: [
                                    "Checks messages, system prompts, tool definitions, and tool results locally before sending or paying.",
                                    "Blocks PEM private keys, AWS/OpenAI/Anthropic/GitHub/Stripe/Slack tokens, JWTs, wallet private keys, and .env secrets before dispatch.",
                                    "Secrets are never logged, persisted, or restored in replies.",
                                ])
                        }
                    }
                    Text("Stops a request when Cloak detects a credential or recovery phrase.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
            }
            LabeledContent {
                Toggle("Replace personal details", isOn: $settings.doorMaskEntities)
                    .toggleStyle(.switch)
                    .labelsHidden()
            } label: {
                VStack(alignment: .leading, spacing: 2) {
                    HStack(spacing: 2) {
                        Text("Replace personal details")
                        InfoButton(
                            "About Replace personal details",
                            hint: "Replaces detected details and the terms you selected with placeholders."
                        ) {
                            BulletNote(
                                "Replace personal details",
                                bullets: [
                                    "Replaces emails, Ethereum addresses, ENS names, /Users/... paths, non-loopback IPs, optional neural PII detections, and your Private Terms with placeholders ([PERSON_1], [ORG_1], [PATH_1]).",
                                    "Alias maps stay strictly in memory and are wiped when a conversation ends or Cloak stops.",
                                    "A completed scan reports what was replaced; it is not proof that every identifying detail was removed.",
                                ])
                        }
                    }
                    Text("Replaces detected details and the terms you selected with placeholders.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
            }
            if settings.doorMaskEntities {
                LabeledContent {
                    TextField(
                        "Private terms",
                        text: $settings.doorPrivateTerms,
                        prompt: Text("e.g. Acme Labs, cedar-relay, alice.eth"))
                        .labelsHidden()
                        .textFieldStyle(.roundedBorder)
                        .font(.callout)
                        .frame(maxWidth: 280)
                } label: {
                    HStack(spacing: 2) {
                        Text("Private terms")
                        InfoButton(
                            "About Private Terms",
                            note: "Comma-separated names, companies, or private repo slugs to replace with placeholders before sending."
                        )
                    }
                }
                if let project = settings.activeProjectProfile, !project.parsedPrivateTerms.isEmpty {
                    let count = project.parsedPrivateTerms.count
                    Label(
                        "Active project “\(project.name)” adds \(count) shielded \(count == 1 ? "term" : "terms") automatically.",
                        systemImage: "folder.badge.gearshape"
                    )
                    .font(.caption)
                    .foregroundStyle(.secondary)
                }
                neuralPIIRow
            }
            LabeledContent {
                Picker("Rewrite wording", selection: $settings.promptRewriting) {
                    ForEach(PromptRewriting.allCases.filter { !settings.securityProfile.enforcesPromptRewriting || $0 != .off }) {
                        Text($0.title).tag($0)
                    }
                }
                .labelsHidden()
                .frame(maxWidth: 200)
            } label: {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Rewrite wording")
                    Text("Rephrases the request locally while preserving its meaning.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
            }
            LabeledContent {
                Text(settings.doorMaskEntities ? "Active for displayed replies" : "Off")
                    .font(.callout)
                    .foregroundStyle(settings.doorMaskEntities ? .green : .secondary)
            } label: {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Restore names in replies")
                    Text("Restores recognized placeholders in the displayed reply. Secret values and tool-call arguments are never auto-restored.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
            }
        } header: {
            Text("Privacy Shield (Chat & Connected Apps)")
        } footer: {
            Text("Cloak replaces selected or detected details before sending, then restores recognized placeholders in the reply you see. On-this-Mac chats stay strictly local.")
        }
    }

    @ViewBuilder
    private var neuralPIIRow: some View {
        let neural = NeuralPIIManager.shared
        VStack(alignment: .leading, spacing: 6) {
            LabeledContent {
                Toggle(
                    "Neural PII Detector",
                    isOn: Binding(
                        get: { settings.doorNeuralPII },
                        set: { enabled in
                            settings.doorNeuralPII = enabled
                            if enabled {
                                if neural.isInstalledOnDisk {
                                    neural.refreshInstallState(loadIfPresent: true)
                                } else {
                                    neural.downloadAndLoad()
                                }
                            } else {
                                neural.unloadModel()
                            }
                        })
                )
                .toggleStyle(.switch)
                .labelsHidden()
            } label: {
                HStack(spacing: 2) {
                    Text("On-device Neural PII Detector")
                    InfoButton(
                        "About On-device Neural PII Detector",
                        hint: "Runs an offline ~12 MB neural NER model on Apple Silicon CPU to redact & rehydrate people, organizations, phones, addresses, and IDs."
                    ) {
                        BulletNote(
                            "On-device Neural PII Detector (NewmeanPII)",
                            bullets: [
                                "Runs a pure-C quantized transformer (~12.1 MB, Apache-2.0) 100% locally on your Mac's CPU in ~10–15 ms — zero cloud calls, Python, or external daemons.",
                                "Automatically masks people, organizations, phone numbers, street addresses, IDs, financial accounts, and dates of birth into reversible aliases ([PERSON_1], [ORG_1], [PHONE_1], [ADDRESS_1]) before sending.",
                                "Rehydrates aliases back to original text in human-facing assistant replies while intentionally never rehydrating model-generated tool_calls arguments or blocked secrets.",
                                "Weights are downloaded explicitly on demand (SHA-256 verified) into Cloak's Application Support folder and never downloaded silently.",
                            ])
                    }
                }
            }
            HStack(spacing: 8) {
                switch neural.status {
                case .notDownloaded:
                    Text("Not downloaded (\(neural.formattedSize) · SHA-256 verified)")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                    Spacer()
                    Button("Download Model") {
                        settings.doorNeuralPII = true
                        neural.downloadAndLoad()
                    }
                    .controlSize(.small)
                case .installed:
                    Label(
                        "Installed on-device (\(neural.formattedSize)) — toggle on to enable",
                        systemImage: "shield"
                    )
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    Spacer()
                    Button("Remove", role: .destructive) {
                        settings.doorNeuralPII = false
                        neural.removeModel()
                    }
                    .controlSize(.small)
                case .downloading:
                    ProgressView()
                        .controlSize(.mini)
                    Text("Downloading & verifying \(neural.formattedSize) neural PII model…")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                    Spacer()
                case .loading:
                    ProgressView()
                        .controlSize(.mini)
                    Text("Loading verified on-device model…")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                    Spacer()
                case .ready:
                    Label(
                        settings.doorNeuralPII
                            ? "Active on-device (\(neural.formattedSize) · redacts & rehydrates prose)"
                            : "Installed on-device (\(neural.formattedSize)) — toggle on to enable",
                        systemImage: settings.doorNeuralPII ? "checkmark.shield.fill" : "shield"
                    )
                    .font(.caption)
                    .foregroundStyle(settings.doorNeuralPII ? .green : .secondary)
                    Spacer()
                    Button("Remove", role: .destructive) {
                        settings.doorNeuralPII = false
                        neural.removeModel()
                    }
                    .controlSize(.small)
                case .failed(let message):
                    Label(message, systemImage: "exclamationmark.triangle.fill")
                        .font(.caption)
                        .foregroundStyle(.orange)
                        .lineLimit(2)
                    Spacer()
                    Button("Retry Download") {
                        settings.doorNeuralPII = true
                        neural.downloadAndLoad()
                    }
                    .controlSize(.small)
                }
            }
            if settings.doorNeuralPII {
                LabeledContent("On inspection error") {
                    Picker("On inspection error", selection: $settings.doorNeuralPIIFailurePolicy) {
                        Text("Block cloud sends").tag(NeuralPIIFailurePolicy.block)
                        Text("Degraded (regex-only)").tag(NeuralPIIFailurePolicy.allowDegradedRegexOnly)
                    }
                    .labelsHidden()
                    .pickerStyle(.segmented)
                    .frame(maxWidth: 310)
                }
                .padding(.top, 2)
                Text(
                    settings.doorNeuralPIIFailurePolicy == .block
                        ? "Fail-closed (default): cloud sends are blocked if Neural PII is unloaded or fails inference."
                        : "Degraded opt-in: cloud sends continue with deterministic regex + Private Terms masking and are visibly tagged degraded-regex-only."
                )
                .font(.caption)
                .foregroundStyle(.secondary)
            }
        }
        .onAppear {
            neural.refreshInstallState(loadIfPresent: settings.doorNeuralPII)
        }
    }

    @ViewBuilder
    private var spendGuardrailsSection: some View {
        let snapshot = door.spendSnapshot
        let dailyLimit = ArcUSDC.parseUSD(settings.spendDailyLimitUSD)?.microUnits ?? SpendPolicy.defaultDailyLimitMicroUSD
        let perCallValid = ArcUSDC.parseUSD(settings.spendPerCallLimitUSD) != nil
        let dailyValid = ArcUSDC.parseUSD(settings.spendDailyLimitUSD) != nil
        Section {
            if let corruption = snapshot.corruption {
                VStack(alignment: .leading, spacing: 8) {
                    HStack(alignment: .top, spacing: 8) {
                        Image(systemName: "exclamationmark.triangle.fill")
                            .foregroundStyle(.orange)
                        VStack(alignment: .leading, spacing: 3) {
                            Text("Spending Ledger Quarantined")
                                .font(.callout.weight(.semibold))
                            Text(
                                "Cloak could not verify your local spending history (\(corruption.reason)). "
                                    + (corruption.quarantinedFile.map { "The unreadable file was preserved at \($0.lastPathComponent). " } ?? "")
                                    + "Paid cloud requests under Spend Guardrails stay blocked until you reset the ledger."
                            )
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                        }
                    }
                    HStack(spacing: 8) {
                        if let backup = corruption.quarantinedFile {
                            Button("Reveal Backup") {
                                NSWorkspace.shared.activateFileViewerSelecting([backup])
                            }
                            .controlSize(.small)
                        }
                        Button("Reset Ledger & Resume") {
                            Task { await door.recoverCorruptSpendLedger() }
                        }
                        .controlSize(.small)
                        .buttonStyle(.borderedProminent)
                    }
                }
                .padding(10)
                .background(.orange.opacity(0.10), in: RoundedRectangle(cornerRadius: 8))
            }
            LabeledContent {
                Toggle("Enforce spending limits", isOn: $settings.spendGuardEnabled)
                    .toggleStyle(.switch)
                    .labelsHidden()
            } label: {
                HStack(spacing: 2) {
                    Text("Enforce local limits")
                    InfoButton(
                        "About Spend Guardrails",
                        hint: "Deterministic spending caps enforced in Swift outside the model — agents cannot bypass them."
                    ) {
                        BulletNote(
                            "Deterministic Local Spend Guardrails",
                            bullets: [
                                "Checks chain ID, allowed networks, model pricing (plus zkAPI protocol request caps), prompt length, and max_tokens before sending.",
                                "When max_tokens is omitted, injects an output token cap bounded to your remaining budget; records full uncapped token usage from replies.",
                                "Post-payment parse failures or timeouts stay conservatively counted as ambiguous spend — never silently refunded to the daily cap.",
                                "Note: Token-bounded caps estimate provider billing locally; keep wallet balances small for hard on-chain bounds.",
                            ])
                    }
                }
            }
            if settings.spendGuardEnabled {
                LabeledContent("Daily budget (USD)") {
                    HStack(spacing: 6) {
                        Text("$")
                            .foregroundStyle(.secondary)
                        TextField("Daily budget", text: $settings.spendDailyLimitUSD, prompt: Text("5.00"))
                            .labelsHidden()
                            .textFieldStyle(.roundedBorder)
                            .font(.callout.monospaced())
                            .frame(width: 96)
                        if !dailyValid {
                            Image(systemName: "exclamationmark.triangle.fill")
                                .foregroundStyle(.orange)
                                .tip("Enter a valid USD amount like 5.00")
                        }
                    }
                }
                LabeledContent("Max per call (USD)") {
                    HStack(spacing: 6) {
                        Text("$")
                            .foregroundStyle(.secondary)
                        TextField("Max per call", text: $settings.spendPerCallLimitUSD, prompt: Text("0.50"))
                            .labelsHidden()
                            .textFieldStyle(.roundedBorder)
                            .font(.callout.monospaced())
                            .frame(width: 96)
                        if !perCallValid {
                            Image(systemName: "exclamationmark.triangle.fill")
                                .foregroundStyle(.orange)
                                .tip("Enter a valid USD amount like 0.50")
                        }
                    }
                }
                LabeledContent {
                    HStack(spacing: 6) {
                        ForEach(PaymentNetwork.all) { net in
                            let allowed = settings.spendAllowedNetworks.contains(net.id)
                            Button {
                                var next = settings.spendAllowedNetworks
                                if allowed { next.remove(net.id) } else { next.insert(net.id) }
                                settings.spendAllowedNetworks = next
                            } label: {
                                Text(net.name)
                                    .font(.caption.weight(.medium))
                                    .padding(.horizontal, 9)
                                    .padding(.vertical, 4)
                                    .background(
                                        Capsule().fill(allowed ? Color.accentColor.opacity(0.18) : Color.primary.opacity(0.05))
                                    )
                                    .overlay(
                                        Capsule().strokeBorder(
                                            allowed ? Color.accentColor.opacity(0.6) : Color.primary.opacity(0.12),
                                            lineWidth: 0.75)
                                    )
                                    .foregroundStyle(allowed ? Color.primary : Color.secondary)
                            }
                            .buttonStyle(.plain)
                            .tip("\(net.name) (chain \(net.chainID)\(net.circleDomain.map { ", Circle domain \($0)" } ?? "")): \(net.roleSummary)")
                        }
                    }
                } label: {
                    HStack(spacing: 2) {
                        Text("Allowed networks")
                        InfoButton(
                            "About Payment Networks",
                            note: "Ethereum (1), Base (8453), Tempo (4217), and Arc (5042). Arc uses USDC gas with public settlement (not anonymous)."
                        )
                    }
                }
                LabeledContent("Today") {
                    if snapshot.corruption != nil {
                        Text("Blocked · ledger quarantined")
                            .font(.callout.weight(.medium))
                            .foregroundStyle(.orange)
                    } else {
                        let spent = ArcUSDC(microUnits: snapshot.spentTodayMicroUSD).formattedUSD
                        let remaining = ArcUSDC(microUnits: snapshot.remainingTodayMicroUSD(limit: dailyLimit)).formattedUSD
                        Text("\(spent) spent · \(remaining) left")
                            .font(.callout.monospacedDigit())
                            .foregroundStyle(.secondary)
                    }
                }
            }
            if !snapshot.recentReceipts.isEmpty {
                ForEach(snapshot.recentReceipts.prefix(5)) { receipt in
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(receipt.service)
                                .fontWeight(.medium)
                            Text("\(PaymentNetwork.network(for: receipt.network).name) · \(receipt.asset) · \(receipt.leavesThisMac)")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                        Spacer()
                        VStack(alignment: .trailing, spacing: 2) {
                            let micro = receipt.actualChargeMicroUSD ?? receipt.authorizedMaxMicroUSD
                            Text(ArcUSDC(microUnits: micro).formattedUSD)
                                .font(.callout.monospacedDigit())
                            Text(receipt.status.rawValue.capitalized)
                                .font(.caption)
                                .foregroundStyle(
                                    receipt.status == .settled
                                        ? Color.green
                                        : (receipt.status == .ambiguous ? Color.orange : Color.secondary))
                        }
                    }
                }
            }
        } header: {
            HStack {
                Text("Spend Guardrails")
                Spacer()
                if !snapshot.recentReceipts.isEmpty {
                    Button("Clear Receipts") {
                        Task { await door.clearSpendReceipts() }
                    }
                    .buttonStyle(.borderless)
                    .font(.caption)
                }
            }
        }
    }

    /// The requests listed in the 24 hours to `now`, and the share of those
    /// finished that were answered, rounded down so a stop never shows as
    /// 100%.
    private func summary(at now: Date) -> [String] {
        let recent = door.requests.filter { now.timeIntervalSince($0.started) < 24 * 60 * 60 }
        guard !recent.isEmpty else { return ["None"] }
        let count = recent.count == 1 ? "1 request" : "\(recent.count.formatted()) requests"
        let finished = recent.filter { $0.stage != .rewording && $0.stage != .sending }
        guard !finished.isEmpty else { return [count] }
        let answered = Double(finished.count { $0.stage == .answered }) / Double(finished.count)
        return [count, "\(answered.formatted(.percent.precision(.fractionLength(0)).rounded(rule: .down))) answered"]
    }
}

/// The door's state as the Agents window shows it, read in one place, each
/// with the one way on from it, by the rule the rest of the app uses for a
/// start that stopped (`Fix`): while Cloak isn't running, the Start row,
/// with Start or the start's own fix; for a refusal, Try Again, and, while
/// another app holds the port, the way to the port beside it.
private enum DoorLine {
    case open
    /// Cloak isn't running, so the door is closed.
    case stopped
    /// Cloak is running and the door isn't open yet.
    case opening
    /// The door couldn't open.
    case refused(Door.Refusal)

    init(_ state: Door.State, running: Bool) {
        switch state {
        case .open: self = .open
        case .closed: self = running ? .opening : .stopped
        case .refused(let refusal): self = .refused(refusal)
        }
    }
}

private extension Door.Refusal {
    var words: String {
        switch self {
        case .appsUnread: "Cloak couldn't read your apps, so they can't connect."
        case .portTaken(let port): "Another app is using port \(String(port)). Choose another, or quit that app."
        case .address: "The address couldn't be opened."
        }
    }
}

private extension Door {
    /// Who sent `request`, by name.
    func sender(of request: AgentRequest) -> String {
        switch request.sender {
        case .app(let id): apps.first { $0.id == id }?.name ?? "Removed app"
        case .agent: "Cloak agent"
        }
    }
}

/// One chat request: who sent it, its model, how many messages went
/// reworded and how long it took, and where it is now. With its texts, the
/// whole row is a button, with a chevron, that opens them.
private struct RequestRow: View {
    let request: AgentRequest
    let sender: String
    /// Nil while the request has no texts to show.
    let open: (() -> Void)?

    var body: some View {
        // Drawn again each minute, so "2 minutes ago" stays true.
        TimelineView(.everyMinute) { _ in
            let when = request.started.formatted(.relative(presentation: .named))
            let words = ([stageWords] + details + [when]).joined(separator: ", ")
            if let open {
                Button(action: open) {
                    row(when: when)
                        .contentShape(.rect)
                }
                .buttonStyle(.plain)
                .hover(RoundedRectangle(cornerRadius: 6), outset: 4)
                .accessibilityLabel(sender)
                .accessibilityValue(words)
                .accessibilityHint("Shows what the app wrote and what Cloak sent.")
            } else {
                row(when: when)
                    .accessibilityElement(children: .ignore)
                    .accessibilityLabel(sender)
                    .accessibilityValue(words)
            }
        }
    }

    private func row(when: String) -> some View {
        HStack(alignment: .firstTextBaseline) {
            VStack(alignment: .leading, spacing: 2) {
                Text(sender)
                    .fontWeight(.medium)
                if !details.isEmpty {
                    Text(details.joined(separator: " · "))
                        .font(.callout)
                        .foregroundStyle(.secondary)
                }
            }
            Spacer()
            VStack(alignment: .trailing, spacing: 2) {
                stage
                Text(when)
            }
            .font(.callout)
            .foregroundStyle(.secondary)
            if open != nil {
                Image(systemName: "chevron.right")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(.tertiary)
            }
        }
    }

    @ViewBuilder
    private var stage: some View {
        switch request.stage {
        case .rewording, .sending:
            HStack(spacing: 4) {
                ProgressView()
                    .controlSize(.mini)
                Text(stageWords)
            }
        case .answered:
            Text(stageWords)
        case .stopped(let words):
            Label {
                Text("Stopped")
            } icon: {
                Image(systemName: "exclamationmark.circle.fill")
                    .foregroundStyle(.orange)
            }
            .tip(words)
        case .left(let paid):
            Label {
                Text("Disconnected")
            } icon: {
                Image(systemName: "minus.circle.fill")
                    .foregroundStyle(paid ? AnyShapeStyle(.orange) : AnyShapeStyle(.secondary))
            }
            .tip(Self.left(paid: paid))
        }
    }

    private var stageWords: String {
        switch request.stage {
        case .rewording: "Rewording"
        case .sending: "Sending"
        case .answered: "Answered"
        case .stopped(let words): "Stopped: \(words)"
        case .left(let paid): "Disconnected: \(Self.left(paid: paid))"
        }
    }

    private static func left(paid: Bool) -> String {
        paid
            ? "The app disconnected after this was sent. It was paid for, and the answer went unread."
            : "The app disconnected before this was sent. Nothing was paid."
    }

    /// The model once read, the messages reworded once all are, and the time
    /// taken once finished.
    private var details: [String] {
        var details = [String]()
        if let model = request.model { details.append(model) }
        switch request.reworded {
        case nil: break
        case 0: details.append("nothing reworded")
        case 1: details.append("1 message reworded")
        case let count?: details.append("\(count.formatted()) messages reworded")
        }
        if let shielded = request.shielded, shielded > 0 {
            details.append("\(shielded.formatted()) shielded")
        }
        if let blocked = request.blockedSecret, !blocked.isEmpty {
            details.append("secret blocked")
        }
        if let degraded = request.privacyDegraded, !degraded.isEmpty {
            if case .stopped = request.stage {
                details.append("neural PII blocked")
            } else {
                details.append("degraded (regex-only)")
            }
        }
        if let took = request.took {
            details.append(took.formatted(.units(allowed: [.minutes, .seconds], width: .wide, fractionalPart: .show(length: 1))))
        }
        return details
    }
}

/// One request's user messages, the newest first: each as the app wrote it
/// and as Cloak sent it, in the boxes Chat's cards use, with the words
/// taken out and put in marked; one sent as written is shown once.
private struct RequestTexts: View {
    let request: AgentRequest
    let sender: String
    @Environment(\.dismiss) private var dismiss

    /// False for a request that stopped, or whose app left before it was
    /// sent: it may not have left this Mac, so its texts are called
    /// reworded, not sent.
    private var went: Bool {
        switch request.stage {
        case .stopped, .left(paid: false): false
        case .rewording, .sending, .answered, .left(paid: true): true
        }
    }

    var body: some View {
        let when = request.started.formatted(date: .abbreviated, time: .shortened)
        VStack(alignment: .leading, spacing: 0) {
            VStack(alignment: .leading, spacing: 2) {
                Text(sender)
                    .font(.headline)
                Text(request.model.map { "\($0) · \(when)" } ?? when)
                    .font(.callout)
                    .foregroundStyle(.secondary)
            }
            .accessibilityElement(children: .combine)
            .accessibilityAddTraits(.isHeader)
            .padding(20)
            Divider()
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    // Newer requests have pushed this one's texts out since
                    // it was opened.
                    if request.messages.isEmpty {
                        Text("Cloak keeps the texts of the latest \(Door.latest) requests only.")
                            .foregroundStyle(.secondary)
                    }
                    ForEach(Array(request.messages.enumerated().reversed()), id: \.offset) { _, message in
                        MessageTexts(message: message, went: went)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(20)
            }
            Divider()
            HStack {
                Spacer()
                Button("Done") { dismiss() }
                    .keyboardShortcut(.defaultAction)
            }
            .padding(.horizontal, 20)
            .padding(.vertical, 16)
        }
        // As tall as what it shows, up to the Agents window's height; past
        // that, the messages scroll.
        .frame(width: 500)
        .frame(maxHeight: 540)
        // Escape closes it too; Return is Done's.
        .onExitCommand { dismiss() }
    }
}

/// One user message: Written above Sent, as Chat marks them, or Written
/// alone when it went as written.
private struct MessageTexts: View {
    let message: AgentRequest.Message
    /// False for a request that stopped (`RequestTexts.went`).
    let went: Bool

    var body: some View {
        let sent = went ? "Sent" : "Reworded"
        Card {
            if message.written == message.sent {
                Pane(title: "Written", count: nil, mark: .removed) {
                    TextBox(text: .constant(message.written), label: "Written", editable: false)
                }
                Text(went ? "Sent as written" : "Not reworded")
                    .font(.callout)
                    .foregroundStyle(.secondary)
            } else {
                let diff = WordDiff(original: message.written, reworded: message.sent)
                Pane(title: "Written", count: diff.removed.count, mark: .removed) {
                    TextBox(text: .constant(message.written), label: "Written", editable: false, marks: diff.removed, mark: .removed)
                }
                Pane(title: sent, count: diff.added.count, mark: .added) {
                    TextBox(text: .constant(message.sent), label: sent, editable: false, marks: diff.added, mark: .added)
                }
            }
        }
        .accessibilityElement(children: .contain)
    }
}

/// One app: its name, when it was added, and its use.
private struct AppRow: View {
    let app: AgentApp
    let remove: () -> Void

    var body: some View {
        HStack(alignment: .firstTextBaseline) {
            VStack(alignment: .leading, spacing: 2) {
                Text(app.name)
                    .fontWeight(.medium)
                // Drawn again each minute, so "last used" stays true.
                TimelineView(.everyMinute) { _ in
                    Text(use)
                        .font(.callout)
                        .foregroundStyle(.secondary)
                }
            }
            .accessibilityElement(children: .combine)
            Spacer()
            Button(action: remove) {
                // A larger target than the icon alone.
                Label("Remove", systemImage: "trash")
                    .labelStyle(.iconOnly)
                    .frame(width: 24, height: 24)
                    .contentShape(.rect)
            }
            .buttonStyle(.borderless)
            .hover(Circle())
            .tip("Remove")
        }
    }

    private var use: String {
        let added = "Added \(app.added.formatted(date: .abbreviated, time: .omitted))"
        let requests = app.requests == 1 ? "1 request" : "\(app.requests.formatted()) requests"
        let last = app.lastUsed.map { "last used \($0.formatted(.relative(presentation: .named)))" } ?? "not used yet"
        return "\(added) · \(requests) · \(last)"
    }
}

/// Adding an app, from its name to its pass, as one value. The window
/// keeps it, not the sheet, and nothing closes the sheet while the app is
/// being kept, so a pass that was made is always shown, once.
private enum Adding: Identifiable {
    /// Asking the app's name; with the door's words when the last Add
    /// could not keep it.
    case naming(stop: String?)
    /// Keeping the app named.
    case keeping(name: String)
    /// Kept: its pass, shown this once.
    case kept(name: String, pass: String)

    /// Every stage is the one sheet, which stays as it was while it closes.
    var id: Int { 0 }
}

private enum ClientPreset: String, CaseIterable, Identifiable {
    case claudeCode = "Claude Code"
    case openCode = "OpenCode"
    case goose = "Goose"
    case openAI = "OpenAI / Other"

    var id: Self { self }

    static func inferred(from appName: String) -> ClientPreset {
        let lower = appName.lowercased()
        if lower.contains("opencode") || lower.contains("open code") { return .openCode }
        if lower.contains("goose") { return .goose }
        if lower.contains("claude") { return .claudeCode }
        return .openAI
    }

    @MainActor
    func snippet(door: Door, pass: String) -> (title: String, text: String, note: String) {
        switch self {
        case .claudeCode:
            return (
                "Claude Code Quickstart",
                "ANTHROPIC_BASE_URL=\(door.baseURL) ANTHROPIC_API_KEY=\(pass) CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1 claude",
                "Runs Claude Code against Cloak's local Anthropic /v1/messages adapter with telemetry disabled."
            )
        case .openCode:
            return (
                "opencode.json Provider Block",
                #"""
                {
                  "provider": {
                    "cloak": {
                      "npm": "@ai-sdk/openai-compatible",
                      "name": "Cloak",
                      "options": {
                        "baseURL": "\#(door.address)",
                        "apiKey": "\#(pass)"
                      }
                    }
                  }
                }
                """#,
                "Add to opencode.json (or ~/.config/opencode/opencode.json), then select the Cloak provider in OpenCode."
            )
        case .goose:
            return (
                "Goose Session Command",
                "GOOSE_PROVIDER=openai OPENAI_HOST=\(door.baseURL) OPENAI_BASE_PATH=v1/chat/completions OPENAI_API_KEY=\(pass) goose session",
                "Launches Goose using Cloak's localhost OpenAI endpoint (or configure these values via `goose configure`)."
            )
        case .openAI:
            return (
                "OpenAI-Compatible Environment",
                "OPENAI_BASE_URL=\(door.address) OPENAI_API_KEY=\(pass)",
                "Works with Cursor, Cline, Continue, Aider, Zed ACP agents, and OpenAI SDKs."
            )
        }
    }
}

/// Asks the app's name, then shows its pass once, with the address. While
/// the app is kept there is no Cancel: the door keeps it either way.
private struct AddApp: View {
    let door: Door
    let adding: Adding
    /// The next stage; nil closes the sheet.
    let move: (Adding?) -> Void
    @State private var name = ""
    @State private var preset: ClientPreset = .claudeCode

    private static let quickNames = ["Claude Code", "OpenCode", "Goose", "Cursor", "Cline"]

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            switch adding {
            case .kept(let name, let pass):
                let guide = preset.snippet(door: door, pass: pass)
                Text(name)
                    .font(.headline)
                VStack(alignment: .leading, spacing: 4) {
                    Text("API Key")
                        .font(.subheadline.weight(.semibold))
                    Copyable(text: pass)
                }
                VStack(alignment: .leading, spacing: 4) {
                    Text("OpenAI Base URL")
                        .font(.subheadline.weight(.semibold))
                    Copyable(text: door.address)
                }
                VStack(alignment: .leading, spacing: 8) {
                    Picker("Setup", selection: $preset) {
                        ForEach(ClientPreset.allCases) { item in
                            Text(item.rawValue).tag(item)
                        }
                    }
                    .pickerStyle(.segmented)
                    .labelsHidden()
                    Text(guide.title)
                        .font(.subheadline.weight(.semibold))
                    Copyable(text: guide.text)
                    Text(guide.note)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                Text("Copy the API key now: Cloak shows it only once.")
                    .foregroundStyle(.secondary)
                HStack {
                    Spacer()
                    Button("Done") { move(nil) }
                        .keyboardShortcut(.defaultAction)
                }
            case .naming(let stop):
                Text("New App")
                    .font(.headline)
                field
                HStack(spacing: 6) {
                    ForEach(Self.quickNames, id: \.self) { label in
                        Button(label) {
                            name = label
                            preset = ClientPreset.inferred(from: label)
                        }
                        .buttonStyle(.bordered)
                        .controlSize(.small)
                    }
                }
                if let stop {
                    Text(stop)
                        .foregroundStyle(.secondary)
                }
                HStack {
                    Spacer()
                    Button("Cancel") { move(nil) }
                        .keyboardShortcut(.cancelAction)
                    Button("Add", action: add)
                        .keyboardShortcut(.defaultAction)
                        .disabled(name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }
            case .keeping:
                Text("New App")
                    .font(.headline)
                field
                    .disabled(true)
                HStack {
                    Spacer()
                    ProgressView()
                        .controlSize(.small)
                        .accessibilityLabel("Adding")
                }
            }
        }
        .padding(20)
        .frame(width: 520)
        // Its own height, so the pass and the words under it wrap in full.
        .fixedSize(horizontal: false, vertical: true)
        .interactiveDismissDisabled(isKeeping)
    }

    private var field: some View {
        TextField("Name", text: $name)
            .textFieldStyle(.roundedBorder)
            .accessibilityLabel("App name")
            .onSubmit(add)
    }

    private var isKeeping: Bool {
        if case .keeping = adding { true } else { false }
    }

    private func add() {
        let trimmed = name.trimmingCharacters(in: .whitespacesAndNewlines)
        guard case .naming = adding, !trimmed.isEmpty else { return }
        preset = ClientPreset.inferred(from: trimmed)
        move(.keeping(name: trimmed))
        Task {
            if let pass = await door.add(trimmed) {
                move(.kept(name: trimmed, pass: pass))
            } else {
                move(.naming(stop: door.problem))
            }
        }
    }
}

/// Text to paste elsewhere, in full, with Copy.
struct Copyable: View {
    let text: String

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 4) {
            Text(text)
                .font(.body.monospaced())
                .textSelection(.enabled)
            CopyButton(text: text)
        }
    }
}
