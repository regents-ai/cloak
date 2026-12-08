import AppKit
import CloakChat
import CloakControl
import CloakDoor
import CloakSupervisor
import OSLog
import SwiftUI

private struct PortRow: View {
    let settings: AppSettings; let door: Door
    @State private var text = ""; @State private var problem: String?

    var body: some View {
        Row("Port", note: "The port Connected Apps use. Only apps on this Mac can connect.") {
            VStack(alignment: .trailing, spacing: 4) {
                HStack(spacing: 6) {
                    TextField("Port", text: $text, prompt: Text(String(AppSettings.defaultDoorPort)))
                        .labelsHidden().accessibilityLabel("Local server port").multilineTextAlignment(.trailing).frame(width: 80).onSubmit(save)
                    Button("Save", action: save).disabled(text == String(settings.doorPort))
                }
                if let problem { Text(problem).font(.caption).foregroundStyle(.red) }
            }
        }
        .onAppear { text = String(settings.doorPort) }
        .onChange(of: settings.doorPort) { text = String(settings.doorPort); problem = nil }
        .onChange(of: text) { problem = nil }
    }

    private func save() {
        do throws(AppSettings.PortRefusal) {
            try settings.choose(port: text, open: door.state == .open ? door.port : nil)
            text = String(settings.doorPort)
        } catch { problem = error.words }
    }
}

struct AdvancedPane: View {
    @Bindable var settings: AppSettings
    let prompt: QuickPrompt; let supervisor: Supervisor; let door: Door; let updates: Updates
    @State private var log: Result<[String], any Error>?; @State private var restoring = false
    @State private var readingLog = false; @State private var logUpdatedAt: Date?

    var body: some View {
        let commands = supervisor.commands.map(Self.line).joined(separator: "\n")
        let coverEntries = supervisor.coverLog.entries, coverLastHour = supervisor.coverLog.countInLastHour()
        ScrollViewReader { proxy in
        Form {
            Section("Cover Traffic") {
                Row("Cover traffic", note: "Periodically fetches random public web pages over isolated Tor circuits (~3 requests/min) to blur when your real prompts leave this Mac. Toggles live with no restart.") {
                    Switch("Cover traffic", isOn: $settings.cover)
                        .disabled(!settings.securityProfile.allowsAnyCloud || settings.securityProfile.enforcesTorAndCover)
                }
                if settings.securityProfile.enforcesTorAndCover {
                    Label("Always on under \(settings.securityProfile.title).", systemImage: "lock.fill").font(.caption).foregroundStyle(.secondary)
                } else if !settings.securityProfile.allowsAnyCloud {
                    Label("Off under \(settings.securityProfile.title).", systemImage: "laptopcomputer").font(.caption).foregroundStyle(.secondary)
                }
                VStack(alignment: .leading, spacing: 8) {
                    Text("Opens random public pages, such as Wikipedia and BBC, over Tor. It never sends chat text, keys or personal data.").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    ScrollView {
                        Text(coverEntries.isEmpty ? "Nothing yet. Turn on Cover traffic while Cloak runs to see each request." : coverEntries.map(\.formattedLine).joined(separator: "\n"))
                            .font(.system(.caption, design: .monospaced)).foregroundStyle(coverEntries.isEmpty ? .secondary : .primary)
                            .textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
                    }.defaultScrollAnchor(.bottom).frame(height: 140)
                    HStack(spacing: 8) {
                        Text(coverEntries.isEmpty ? "0 entries" : "\(coverEntries.count) \(coverEntries.count == 1 ? "entry" : "entries") · \(coverLastHour) in last hour")
                            .font(.caption).foregroundStyle(.secondary).monospacedDigit()
                        Spacer(minLength: 4)
                        Button("Clear Last Hour") { supervisor.coverLog.clearLastHour() }.controlSize(.small).disabled(coverLastHour == 0)
                        Button("Clear All", role: .destructive) { supervisor.coverLog.clearAll() }.controlSize(.small).disabled(coverEntries.isEmpty)
                        if !coverEntries.isEmpty { CopyButton("Copy Cover Log", side: 24, text: coverEntries.map(\.formattedLine).joined(separator: "\n")) }
                    }
                }
            }
            Section("Models") {
                SettingsMenuRow("Free memory", value: settings.freeMemory.title, selection: $settings.freeMemory, note: "Unloads the local model after idle time to free RAM.") {
                    ForEach(FreeMemory.allCases) { Text($0.title).tag($0) }
                }
                SettingsMenuRow("NEAR hardware check", value: settings.proofFreshness.title, selection: $settings.proofFreshness, note: "How long NEAR's hardware check stays valid before Cloak checks again.", enabled: settings.securityProfile.allowsNear) {
                    ForEach(ProofFreshness.allCases) { Text($0.title).tag($0) }
                }
                Row("Venice Anonymous", note: "Adds Venice's Anonymous models, run by third-party providers, next to its Private and secure-hardware models.") {
                    Switch("Venice Anonymous", isOn: $settings.veniceAllTiers).disabled(!settings.securityProfile.allowsTokenInference)
                }
                Row("Persist encrypted KV cache", note: "Keep AEAD-encrypted prompt prefix caches across restarts using Keychain. Off by default (ephemeral key shredded on quit and Emergency Lock).") {
                    HStack(spacing: 8) {
                        Button("Shred Now") { _ = supervisor.shredEncryptedKVCache(force: true) }.controlSize(.small)
                        Switch("Persist encrypted KV cache", isOn: $settings.persistEncryptedKVCache)
                    }
                }
            }
            Section("Shortcut") {
                Row("Quick Bar", note: "Opens the Quick Bar from any app to start a new chat.") {
                    ShortcutRecorder(shortcut: settings.shortcut, refusal: prompt.refusal, choose: prompt.choose)
                }
            }
            Section("Connected Apps") {
                PortRow(settings: settings, door: door)
                    .id("door-port")
                    .arrivalPulse(.advancedPort, cornerRadius: 8)
            }
            Section("Commands") {
                if commands.isEmpty { Text("Nothing has started yet.").foregroundStyle(.secondary) }
                else {
                    ScrollView(.horizontal) { Text(commands).font(.system(.caption, design: .monospaced)).textSelection(.enabled).fixedSize().padding(.vertical, 2) }
                    HStack { Spacer(); CopyButton("Copy Commands", side: 28, text: commands) }
                }
            }
            Section("Log") {
                let lines = switch log {
                case .success(let l)?: l.isEmpty ? "Nothing logged yet." : l.joined(separator: "\n")
                case .failure?: "Cloak couldn't read its log."
                case nil: ""
                }
                ScrollView { Text(lines).font(.system(.caption, design: .monospaced)).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading) }
                    .defaultScrollAnchor(.bottom).frame(height: 180)
                HStack(spacing: 6) {
                    if let logUpdatedAt, !readingLog {
                        Text("Updated \(logUpdatedAt.formatted(date: .omitted, time: .standard))").font(.caption2.monospacedDigit()).foregroundStyle(.secondary)
                    }
                    Spacer()
                    if readingLog { ProgressView().controlSize(.mini) }
                    SymbolButton("Refresh Log", symbol: "arrow.clockwise") { Task { await read() } }.disabled(readingLog)
                    if case .success(let logged)? = log, !logged.isEmpty { CopyButton("Copy Log", side: 28, text: logged.joined(separator: "\n")) }
                }
            }
            Section {
                let note = "Puts every setting in this window back. Your wallet, NEAR key, chats and downloaded models stay as they are."
                HStack(spacing: 2) { Spacer(); Button("Restore Defaults…") { restoring = true }.accessibilityHint(note); InfoButton("About Restore Defaults", note: note) }
            }
        }
        .onAppear { scrollToPortIfNeeded(proxy: proxy) }
        .onChange(of: ArrivalCueStore.shared.activeToken) { _, _ in scrollToPortIfNeeded(proxy: proxy) }
        }
        .task { await read() }
        .alert("Restore Defaults", isPresented: $restoring) {
            Button("Restore Defaults", role: .destructive, action: restore); Button("Cancel", role: .cancel) {}
        } message: { Text("Resets all preferences, shortcuts, and port back to defaults. Your wallets, keys, chats, and downloaded models stay intact.") }
    }

    private func scrollToPortIfNeeded(proxy: ScrollViewProxy) {
        guard ArrivalCueStore.shared.isFresh(.advancedPort) else { return }
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.08) {
            withAnimation(Motion.settle) { proxy.scrollTo("door-port", anchor: .center) }
        }
    }

    private func read() async {
        readingLog = true; defer { readingLog = false }
        do { log = .success(try await SessionLog.read()); logUpdatedAt = .now } catch { log = .failure(error) }
    }

    private func restore() {
        prompt.choose(nil); settings.restore()
        Task { if await LoginItem.fresh() != .off { _ = LoginItem.set(false) } }
        updates.checksAutomatically = false
    }

    static func line(_ command: [String]) -> String {
        command.map { w in !w.isEmpty && w.allSatisfy { $0.isLetter || $0.isNumber || "-_./:=@%+,".contains($0) } ? w : "'" + w.replacing("'", with: #"'\''"#) + "'" }.joined(separator: " ")
    }
}

enum SessionLog {
    @concurrent static func read() async throws -> [String] {
        try OSLogStore(scope: .currentProcessIdentifier)
            .getEntries(matching: NSPredicate(format: "subsystem == %@", "sh.regents.cloak.app"))
            .compactMap { $0 as? OSLogEntryLog }
            .map { DiagnosticReport.redact("\($0.date.formatted(.dateTime.hour().minute().second())) \($0.category) \($0.composedMessage)") }
    }
}
