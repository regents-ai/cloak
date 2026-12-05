import AppKit
import CloakControl
import CloakSupervisor
import SwiftUI

/// Dedicated Feedback pane listing every official channel for bug reports,
/// feature requests, and questions.
struct FeedbackPane: View {
    let supervisor: Supervisor
    let near: NearMode
    @State private var showingDiagnostics = false
    @State private var recentCrash: DiagnosticReport.CrashInfo?

    /// The release, which `build.sh` writes into the app.
    private static let release = (Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String) ?? "0.5.4"
    private static let email = "build@regents.sh"
    // Literal addresses, and a release of digits and dots, so each one always parses.
    private static let emailURL = URL(string: "mailto:build@regents.sh?subject=Cloak%20\(release)%20Feedback")!
    private static let patchbayURL = URL(string: "https://regents.sh/patchbay/cloak")!
    private static let xURL = URL(string: "https://x.com/regents_sh")!
    private static let githubURL = URL(string: "https://github.com/regents-ai/cloak")!

    private static let agentPrompt = """
        Post my feedback about the Regents Cloak Mac app, version \(release), on Patchbay at https://regents.sh/patchbay/cloak. \
        Ask me what I was doing, what happened and what I expected, and post exactly that. \
        Leave out keys, passwords, wallet addresses and what my chats said.
        """

    var body: some View {
        Form {
            Section {
                Text("Tell us about a bug, a question or an idea for Cloak \(Self.release).")
                    .font(.callout)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }

            Section("Diagnostics") {
                LabeledContent {
                    Button("Create Report…") { showingDiagnostics = true }
                } label: {
                    VStack(alignment: .leading, spacing: 2) {
                        HStack(spacing: 6) {
                            Text("Diagnostic Report")
                            if recentCrash != nil {
                                StatusPill("Crash found", .attention)
                            }
                        }
                        Text("Nothing is sent. You read and copy the redacted logs and crash report before you share them.")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                }
            }

            Section("Contact") {
                LabeledContent {
                    HStack(spacing: 6) {
                        CopyButton("Copy Agent Prompt", side: 26, text: Self.agentPrompt)
                        Button("Open Patchbay…") { NSWorkspace.shared.open(Self.patchbayURL) }
                            .buttonStyle(.borderedProminent)
                    }
                } label: {
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Patchbay")
                        Text("regents.sh/patchbay/cloak")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                }

                LabeledContent {
                    HStack(spacing: 6) {
                        CopyButton("Copy Email", side: 26, text: Self.email)
                        Button("Email…") { NSWorkspace.shared.open(Self.emailURL) }
                    }
                } label: {
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Email")
                        Text(Self.email)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                }

                LabeledContent {
                    Button("Open…") { NSWorkspace.shared.open(Self.xURL) }
                } label: {
                    VStack(alignment: .leading, spacing: 2) {
                        Text("X")
                        Text("x.com/regents_sh")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                }

                LabeledContent {
                    Button("Open…") { NSWorkspace.shared.open(Self.githubURL) }
                } label: {
                    VStack(alignment: .leading, spacing: 2) {
                        Text("GitHub")
                        Text("github.com/regents-ai/cloak")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                }
            }

            Section {
                Text("Patchbay, X and GitHub are public. Leave out keys, recovery phrases, wallet addresses and chats.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .sheet(isPresented: $showingDiagnostics) {
            DiagnosticReportSheet(
                supervisor: supervisor,
                negotiatedCryptoSummary: near.negotiatedCryptoSummary
            )
        }
        .task {
            recentCrash = await Task.detached(priority: .utility) {
                DiagnosticReport.latestCrash()
            }.value
        }
    }
}
