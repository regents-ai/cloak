import AppKit
import CloakChat
import CloakControl
import CloakDoor
import CloakSupervisor
import OSLog
import SwiftUI

/// The door's port, in Advanced: a field and Save, with what refused the
/// last Save under them until the field changes.
private struct PortRow: View {
    let settings: AppSettings
    let door: Door
    @State private var text = ""
    @State private var problem: String?

    var body: some View {
        Row(
            "Port",
            note: "The port Connected Apps use. Only apps on this Mac can connect."
        ) {
            VStack(alignment: .trailing, spacing: 4) {
                HStack(spacing: 6) {
                    TextField("Port", text: $text, prompt: Text(String(AppSettings.defaultDoorPort)))
                        .labelsHidden()
                        .accessibilityLabel("Local server port")
                        .multilineTextAlignment(.trailing)
                        .frame(width: 80)
                        .onSubmit(save)
                    Button("Save", action: save)
                        .disabled(text == String(settings.doorPort))
                }
                if let problem {
                    Text(problem)
                        .font(.caption)
                        .foregroundStyle(.red)
                }
            }
        }
        .onAppear { text = String(settings.doorPort) }
        .onChange(of: settings.doorPort) {
            text = String(settings.doorPort)
            problem = nil
        }
        .onChange(of: text) { problem = nil }
    }

    private func save() {
        do throws(AppSettings.PortRefusal) {
            try settings.choose(port: text, open: door.state == .open ? door.port : nil)
            text = String(settings.doorPort)
        } catch {
            problem = error.words
        }
    }
}

struct AdvancedPane: View {
    @Bindable var settings: AppSettings
    let prompt: QuickPrompt
    let supervisor: Supervisor
    let door: Door
    let updates: Updates
    @State private var log: Result<[String], any Error>?
    @State private var restoring = false

    var body: some View {
        let commands = supervisor.commands.map(Self.line).joined(separator: "\n")
        let coverEntries = supervisor.coverLog.entries
        let coverLastHour = supervisor.coverLog.countInLastHour()
        Form {
            Section {
                Row(
                    "Cover traffic",
                    note: "Periodically fetches random public web pages over isolated Tor circuits (~3 requests/min) to blur when your real prompts leave this Mac. Toggles live with no restart."
                ) {
                    Switch("Cover traffic", isOn: $settings.cover)
                        .disabled(!settings.securityProfile.allowsAnyCloud || settings.securityProfile.enforcesTorAndCover)
                }
                if settings.securityProfile.enforcesTorAndCover {
                    Label("Always on under \(settings.securityProfile.title).", systemImage: "lock.fill")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                } else if !settings.securityProfile.allowsAnyCloud {
                    Label("Off under \(settings.securityProfile.title).", systemImage: "laptopcomputer")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                VStack(alignment: .leading, spacing: 8) {
                    Text("Opens random public pages, such as Wikipedia and BBC, over Tor. It never sends chat text, keys or personal data.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                    ScrollView {
                        Text(
                            coverEntries.isEmpty
                                ? "Nothing yet. Turn on Cover traffic while Cloak runs to see each request."
                                : coverEntries.map(\.formattedLine).joined(separator: "\n")
                        )
                        .font(.system(.caption, design: .monospaced))
                        .foregroundStyle(coverEntries.isEmpty ? .secondary : .primary)
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .defaultScrollAnchor(.bottom)
                    .frame(height: 140)
                    HStack(spacing: 8) {
                        Text(
                            coverEntries.isEmpty
                                ? "0 entries"
                                : "\(coverEntries.count) \(coverEntries.count == 1 ? "entry" : "entries") · \(coverLastHour) in last hour"
                        )
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .monospacedDigit()
                        Spacer(minLength: 4)
                        Button("Clear Last Hour") {
                            supervisor.coverLog.clearLastHour()
                        }
                        .controlSize(.small)
                        .disabled(coverLastHour == 0)
                        Button("Clear All", role: .destructive) {
                            supervisor.coverLog.clearAll()
                        }
                        .controlSize(.small)
                        .disabled(coverEntries.isEmpty)
                        if !coverEntries.isEmpty {
                            CopyButton("Copy Cover Log", side: 24, text: coverEntries.map(\.formattedLine).joined(separator: "\n"))
                        }
                    }
                }
            } header: {
                Text("Cover Traffic")
            }
            Section("Models") {
                SettingsMenuRow(
                    "Free memory", value: settings.freeMemory.title, selection: $settings.freeMemory,
                    note: "Unloads the local model after idle time to free RAM."
                ) {
                    ForEach(FreeMemory.allCases) { Text($0.title).tag($0) }
                }
                SettingsMenuRow(
                    "NEAR hardware check", value: settings.proofFreshness.title, selection: $settings.proofFreshness,
                    note: "How long NEAR's hardware check stays valid before Cloak checks again.",
                    enabled: settings.securityProfile.allowsNear
                ) {
                    ForEach(ProofFreshness.allCases) { Text($0.title).tag($0) }
                }
                Row("Venice Anonymous", note: "Adds Venice's Anonymous models, run by third-party providers, next to its Private and secure-hardware models.") {
                    Switch("Venice Anonymous", isOn: $settings.veniceAllTiers)
                        .disabled(!settings.securityProfile.allowsTokenInference)
                }
            }
            Section("Shortcut") {
                Row(
                    "Quick Bar",
                    note: "Opens the Quick Bar from any app to start a new chat."
                ) {
                    ShortcutRecorder(shortcut: settings.shortcut, refusal: prompt.refusal, choose: prompt.choose)
                }
            }
            Section("Connected Apps") {
                PortRow(settings: settings, door: door)
            }
            Section("Commands") {
                if commands.isEmpty {
                    Text("Nothing has started yet.")
                        .foregroundStyle(.secondary)
                } else {
                    ScrollView(.horizontal) {
                        Text(commands)
                            .font(.system(.caption, design: .monospaced))
                            .textSelection(.enabled)
                            .fixedSize()
                            .padding(.vertical, 2)
                    }
                    HStack {
                        Spacer()
                        CopyButton("Copy Commands", side: 28, text: commands)
                    }
                }
            }
            Section("Log") {
                let lines = switch log {
                case .success(let lines)?: lines.isEmpty ? "Nothing logged yet." : lines.joined(separator: "\n")
                case .failure?: "Cloak couldn't read its log."
                case nil: ""
                }
                ScrollView {
                    Text(lines)
                        .font(.system(.caption, design: .monospaced))
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                .defaultScrollAnchor(.bottom)
                .frame(height: 180)
                HStack(spacing: 2) {
                    Spacer()
                    SymbolButton("Refresh", symbol: "arrow.clockwise") { Task { await read() } }
                    // Offered once there are lines read to copy.
                    if case .success(let logged)? = log, !logged.isEmpty {
                        CopyButton("Copy Log", side: 28, text: logged.joined(separator: "\n"))
                    }
                }
            }
            Section {
                let note = "Puts every setting in this window back. Your wallet, NEAR key, chats and downloaded models stay as they are."
                HStack(spacing: 2) {
                    Spacer()
                    Button("Restore Defaults…") { restoring = true }
                        .accessibilityHint(note)
                    InfoButton("About Restore Defaults", note: note)
                }
            }
        }
        .task { await read() }
        .alert("Restore Defaults", isPresented: $restoring) {
            Button("Restore Defaults", role: .destructive, action: restore)
            Button("Cancel", role: .cancel) {}
        } message: {
            Text(restored)
        }
    }

    /// What Restore Defaults does.
    private var restored: String {
        "Resets all preferences, shortcuts, and port back to defaults. Your wallets, keys, chats, and downloaded models stay intact."
    }

    private func read() async {
        do {
            log = .success(try await SessionLog.read())
        } catch {
            log = .failure(error)
        }
    }

    private func restore() {
        prompt.choose(nil)
        settings.restore()
        Task { if await LoginItem.fresh() != .off { _ = LoginItem.set(false) } }
        updates.checksAutomatically = false
    }

    /// A command as a shell takes it, so it can be pasted into Terminal:
    /// each word in single quotes when it holds anything a shell reads
    /// specially.
    static func line(_ command: [String]) -> String {
        command.map { word in
            !word.isEmpty && word.allSatisfy { $0.isLetter || $0.isNumber || "-_./:=@%+,".contains($0) }
                ? word : "'" + word.replacing("'", with: #"'\''"#) + "'"
        }
        .joined(separator: " ")
    }
}

/// This session's lines of Cloak's log, oldest first: the time, the part
/// and the message.
enum SessionLog {
    @concurrent static func read() async throws -> [String] {
        let store = try OSLogStore(scope: .currentProcessIdentifier)
        return try store.getEntries(matching: NSPredicate(format: "subsystem == %@", "sh.regents.cloak.app"))
            .compactMap { $0 as? OSLogEntryLog }
            .map {
                let raw = "\($0.date.formatted(.dateTime.hour().minute().second())) \($0.category) \($0.composedMessage)"
                return DiagnosticReport.redact(raw)
            }
    }
}
