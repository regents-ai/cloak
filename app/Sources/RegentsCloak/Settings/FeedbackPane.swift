import AppKit
import CloakControl
import CloakSupervisor
import SwiftUI

struct FeedbackPane: View {
    let supervisor: Supervisor; let near: NearMode
    #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
    @AppStorage(BreakUIStore.showBarKey) private var showTestingBar = true
    #endif
    @State private var showingDiagnostics = false
    @State private var showingFeedbackSheet = false
    @State private var capturedScreen: (image: NSImage, pngData: Data)?
    @State private var recentCrash: DiagnosticReport.CrashInfo?
    @State private var copiedAgentPrompt = false
    @State private var confirmExternalURL: URL?

    private static let release = FeedbackBugReportSheet.release
    private static let email = FeedbackBugReportSheet.email
    private static let emailURL = URL(string: "mailto:build@regents.sh?subject=Cloak%20\(release)%20Feedback")!
    private static let patchbayURL = FeedbackBugReportSheet.patchbayURL
    private static let xURL = FeedbackBugReportSheet.xURL
    private static let githubURL = URL(string: "https://github.com/regents-ai/cloak")!
    private static let agentPrompt = "Post my feedback about the Regents Cloak Mac app, version \(release), on Patchbay at https://regents.sh/patchbay/cloak. Ask me what I was doing, what happened and what I expected, and post exactly that. Leave out keys, passwords, wallet addresses and what my chats said."

    var body: some View {
        Form {
            Section {
                ActionRow(title: "Feedback & Bug Report", subtitle: "Write feedback, attach images (up to 25 MB), or capture the current Cloak screen.") {
                    Button("Open Form…") {
                        capturedScreen = CloakWindowSnapshot.captureActiveWindow()
                        showingFeedbackSheet = true
                    }.buttonStyle(.cloakProminent)
                }
            }
            #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
            Toggle("Show testing bar", isOn: $showTestingBar)
            #endif
            Section("Diagnostics") {
                ActionRow(title: "Diagnostic Report", subtitle: "Nothing is sent. You read and copy the redacted logs and crash report before you share them.") {
                    if recentCrash != nil { StatusPill("Crash found", .attention) }
                    Button("Create Report…") { showingDiagnostics = true }
                }
            }
            Section("Contact") {
                ActionRow(title: "Post on regents.sh/patchbay board", subtitle: "regents.sh/patchbay/cloak") {
                    CopyButton("Copy Board URL", side: 26, text: FeedbackBugReportSheet.patchbayURLString)
                    Button {
                        Clipboard.copy(Self.agentPrompt); copiedAgentPrompt = true
                        Task { try? await Task.sleep(for: .seconds(1.5)); copiedAgentPrompt = false }
                    } label: { Label(copiedAgentPrompt ? "Copied" : "Agent copy", systemImage: copiedAgentPrompt ? "checkmark" : "doc.on.doc") }
                        .controlSize(.small).tip("Copy a ready-to-paste prompt for your AI agent to post feedback on Patchbay.")
                    Button("Open Patchbay…") { confirmExternalURL = Self.patchbayURL }.buttonStyle(.cloakProminent)
                }
                ActionRow(title: "Email", subtitle: Self.email) {
                    CopyButton("Copy Email", side: 26, text: Self.email)
                    Button("Email…") { NSWorkspace.shared.open(Self.emailURL) }
                }
                ActionRow(title: "X", subtitle: "x.com/regents_sh") {
                    Button { confirmExternalURL = Self.xURL } label: { HStack(spacing: 5) { XBrandIcon(size: 12); Text("Open…") } }
                }
                ActionRow(title: "GitHub", subtitle: "github.com/regents-ai/cloak") { Button("Open…") { confirmExternalURL = Self.githubURL } }
            }
            Section { Text("Patchbay, X and GitHub are public. Leave out keys, recovery phrases, wallet addresses and chats.").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) }
        }
        .sheet(isPresented: $showingDiagnostics) { DiagnosticReportSheet(supervisor: supervisor, negotiatedCryptoSummary: near.negotiatedCryptoSummary) }
        .sheet(isPresented: $showingFeedbackSheet) { FeedbackBugReportSheet(initialScreenCapture: capturedScreen, onClose: { showingFeedbackSheet = false }) }
        .cloakExternalBrowserSheet($confirmExternalURL)
        .task { recentCrash = await Task.detached(priority: .utility) { DiagnosticReport.latestCrash() }.value }
    }
}
