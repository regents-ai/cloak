#if DEBUG || CLOAK_SHIELDED_WALLET_DEV
import CloakChat
import SwiftUI

/// Display data for the existing Work switch. Never share the owner's workspace or open the CLI.
struct VisaBreakPreview: View {
    static let draftModels = [
        BoundlessMode.Model(id: "demo/short", pricing: .init(input: 1, output: 4)),
        BoundlessMode.Model(id: "demo/" + String(repeating: "長いモデル名", count: 18), pricing: nil),
        BoundlessMode.Model(id: "demo/high-rate", pricing: .init(input: 120, output: 500))
    ]
    let settings: AppSettings
    @State private var workspace: VisaWorkspace
    @State private var widthMode = 0
    @State private var large = false
    @State private var dark = false
    @State private var rtl = false

    init(settings: AppSettings, mode: BreakUIDatasetMode) {
        self.settings = settings
        let model = VisaWorkspace()
        model.preview(Self.sample(mode), project: settings.activeProjectProfileID)
        _workspace = State(initialValue: model)
    }

    var body: some View {
        VStack(spacing: 0) {
            TMFlowLayout(spacing: 10) {
                Text("Preview only").font(.caption.weight(.semibold))
                Picker("Width", selection: $widthMode) {
                    Text("Full").tag(0)
                    Text("680 pt").tag(1)
                    Text("320 pt").tag(2)
                }
                .pickerStyle(.segmented)
                .frame(maxWidth: 210)
                Toggle("Large text", isOn: $large)
                Toggle("Dark", isOn: $dark)
                Toggle("RTL", isOn: $rtl)
            }
            .controlSize(.small)
            .padding(.horizontal, 12)
            .padding(.vertical, 6)

            VisaTab(
                settings: settings,
                workspace: workspace,
                isVisible: true,
                compose: nil,
                previews: [],
                openTaskmarket: {},
                onExternalURL: { _ in }
            )
            .frame(maxWidth: widthMode == 2 ? 320 : (widthMode == 1 ? 680 : .infinity))
            .font(large ? .system(size: 24) : .body)
            .environment(\.colorScheme, dark ? .dark : .light)
            .environment(\.layoutDirection, rtl ? .rightToLeft : .leftToRight)
            .background(dark ? Color(red: 0.055, green: 0.059, blue: 0.078) : Color.white)
        }
        .padding(.bottom, 42)
    }

    private static func sample(_ mode: BreakUIDatasetMode) -> VisaSnapshot {
        let extreme = mode == .worst || mode == .huge
        let count = mode == .empty ? 0 : mode == .one ? 1 : mode == .huge ? 1000 : extreme ? 8 : 3
        let now = Int64(Date.now.timeIntervalSince1970)
        let titles = [
            "Technical editing for the Northwind Industries holdings report · 王秀英 · 👩🏽‍💻 Priya",
            "J",
            "Đặng Thị Ngọc Hân",
            "نور الهدى عبد الرحمن",
            "Q3 Board Deck",
            "Q3 Board Deck",
            "Benachrichtigungseinstellungen",
            "Guide **Draft** &amp; <b>example</b>",
        ]
        let digest = "d81c62098c325c0228408e466901e180ce01520412c43eb6d90bf5c954180d13"
        let file = VisaSnapshot.Artifact(
            name: "Q3 Board Deck — FINAL (revised) v12 [approved by legal].pdf",
            mime: "application/pdf",
            digest: digest,
            size: 8_388_608,
            flagged: true,
            scrubbed: true
        )
        let outcomes: [VisaSnapshot.Submission.Outcome] = [.unknown, .waiting, .submitted, .declined]
        var listings: [VisaSnapshot.Listing] = []
        var drafts: [String: VisaSnapshot.Draft] = [:]
        var submissions: [VisaSnapshot.Submission] = []
        var proposals: [VisaSnapshot.Proposal] = []
        var activity: [VisaSnapshot.Event] = []
        for index in 0..<count {
            let id = "TSK-DEMO\(index + 1)"
            let title = extreme ? titles[index % titles.count] : "Edit chapter \(index + 1)"
            let task = VisaBrief(
                id: id,
                title: title,
                description: extreme && index == 0
                    ? String(repeating: "Check the captions and literal **formatting** in section 12.\n", count: 34)
                    : "Check the headings and send a short summary.",
                flagged: extreme && index == 2,
                source: "preview",
                reward: extreme ? (index == 1 ? nil : 12_345_678_900_001) : 1_250_000,
                due: index == 1 ? nil : now + (extreme && index != 0 ? -3600 : 7200),
                reviewSeconds: extreme ? UInt64.max : 3600
            )
            listings.append(
                .init(
                    task: task,
                    deposit: index == 1 ? nil : 0,
                    feeCap: index == 0 ? 0 : nil,
                    visibility: nil,
                    verifiedWorker: true,
                    eligible: index == 0
                )
            )
            let usesFile = extreme && index == 1
            drafts[id] = .init(
                files: usesFile ? [file] : [],
                task: task,
                text: usesFile ? "" : "Chapter \(index + 1) reviewed.",
                revision: 1,
                updated: now - Int64(index) * 3600
            )
            submissions.append(
                .init(
                    id: UUID(),
                    task: id,
                    title: title,
                    updated: now - Int64(index) * 60,
                    outcome: index == 0 ? .declined : outcomes[index % outcomes.count]
                )
            )
            if index < 12 {
                proposals.append(
                    .init(
                        id: "prop-\(index + 1)",
                        project: "personal",
                        taskId: id,
                        taskTitle: title,
                        draftRevision: 1,
                        draftSha256: "sha256:\(digest)",
                        termsSha256: "sha256:\(digest)",
                        exactEffect: "Submit rev 1 of '\(title)' via Visa with a 0 OUSD fee limit",
                        rationale: "Checked locally by Claude Code with zero secrets found.",
                        proposedBy: "Claude Code",
                        status: "pending",
                        createdAt: "2026-12-16T08:00:00Z",
                        expiresAt: "2026-12-16T08:30:00Z",
                        policyEpoch: 4,
                        postureHash: "sha256:\(digest)",
                        maxCostMicroUsd: 0
                    )
                )
            }
            if index < 100 {
                activity.append(.init(title: "Draft saved locally (\(id))", time: now - Int64(index) * 90))
            }
        }
        let account = VisaSnapshot.Account(
            agent: "preview-agent-\(digest)",
            name: extreme ? "Aleksandra Wiśniewska-Kowalczyk · نور الهدى" : "Jo",
            wallet: "",
            directory: extreme
                ? "https://directory.northwind-industries-holdings.example.com"
                : "Unverified",
            balance: extreme ? UInt64.max : 0,
            allowance: nil,
            refreshed: now - 86_400
        )
        let previewInspection = VisaSnapshot.Inspection(
            state: mode == .empty ? .notInstalled : .ready,
            version: mode == .empty ? nil : "5.0.1",
            expectedVersion: "5.0.1",
            fingerprint: mode == .empty ? nil : digest,
            nodeVerified: true,
            entryVerified: mode != .empty,
            dependenciesVerified: mode != .empty,
            canInstall: true,
            ready: mode != .empty,
            detail: mode == .empty
                ? "Install Visa CLI 5.0.1 to verify your Visa card and connect."
                : "Visa CLI 5.0.1 is verified and ready to connect."
        )
        return VisaSnapshot(
            reviewClean: nil,
            settingUp: false,
            link: nil,
            enabled: false,
            disclosure: nil,
            workspace: .init(
                drafts: drafts,
                results: listings,
                searched: now,
                query: extreme ? "編集" : "",
                alternative: false,
                partial: extreme,
                unrestricted: false
            ),
            account: mode == .empty ? nil : account,
            inspection: previewInspection,
            message: nil,
            activity: activity,
            submissions: submissions,
            proposals: proposals,
            policyEpoch: 4,
            postureHash: "sha256:\(digest)"
        )
    }
}
#endif
