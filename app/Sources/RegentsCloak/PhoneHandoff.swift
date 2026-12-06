import AppKit
import CloakChat
import CryptoKit
import Foundation
import Observation
import SwiftUI

@MainActor @Observable
final class PhoneHandoff {
    struct Failure: LocalizedError {
        let message: String
        nonisolated init(_ message: String) { self.message = message }
        var errorDescription: String? { message }
    }
    struct State: Decodable, Sendable {
        var name: String?
        var pending: String?
        var requestID: String?
        var inbox: [PhoneTranscript]?
        var outbox: Int = 0
        var inviting: Bool?
        var sharedFolders: [String]?
    }
    struct Command: Encodable, Sendable {
        let command: String
        var key: String?
        var id: String?
        var transfer: PhoneTranscript?
        var server: String?
        nonisolated init(_ command: String, key: String? = nil, id: String? = nil, transfer: PhoneTranscript? = nil, server: String? = nil) {
            self.command = command; self.key = key; self.id = id; self.transfer = transfer; self.server = server
        }
    }
    private struct Invitation: Decodable { let url: URL; let qrPNG: Data }

    @ObservationIgnored private var host: PhoneScreenshotHost?
    var state = State()
    var invitation: URL?
    var qrImage: NSImage?
    var problem: String?
    var working = false
    @ObservationIgnored private var refreshing = false

    static func collections(_ settings: AppSettings) -> [PhoneScreenshotFolder] {
        let scope = (settings.activeProjectProfileID?.uuidString ?? "global") + "/" + settings.securityProfile.rawValue
        return settings.localContextOptions.approvedFolders.compactMap { PhoneScreenshotFolder(path: $0, scope: scope) }
    }

    func configure(folder: URL, key: SymmetricKey, settings: AppSettings) {
        guard host == nil else { return }
        let storage = folder.appending(path: "phone-handoff.sealed")
        let derived = HKDF<SHA256>.deriveKey(inputKeyMaterial: key, info: Data("cloak-phone-handoff-v1".utf8), outputByteCount: 32)
        host = PhoneScreenshotHost(helper: Bundle.main.bundleURL.appending(path: "Contents/MacOS/cloak-handoff"),
                                   store: storage, key: derived.withUnsafeBytes { Data($0) }) {
            Self.collections(settings)
        }
        if FileManager.default.fileExists(atPath: storage.path) { Task { await refresh() } }
    }

    func share(_ folder: PhoneScreenshotFolder, with pair: String, enabled: Bool) async throws {
        guard let host else { throw Failure("Open saved chats first.") }
        try await host.share(folder: folder.id, with: pair, enabled: enabled)
        await refresh()
    }

    private func run(_ request: Command) async throws -> Data {
        guard let host else { throw Failure("Open saved chats first.") }
        return try await host.command(request)
    }

    func refresh() async {
        guard !refreshing else { return }
        refreshing = true
        defer { refreshing = false }
        do {
            let data = try await run(Command("status"))
            state = try JSONDecoder().decode(State.self, from: data)
            if state.inviting != true { invitation = nil; qrImage = nil }
        } catch { problem = error.localizedDescription }
    }

    func invite(at address: String) async throws {
        guard let url = URLComponents(string: address), url.scheme == "https",
              let host = url.host?.lowercased(), host.hasSuffix(".ts.net"), url.user == nil, url.password == nil,
              ["", "/"].contains(url.path), url.query == nil, url.fragment == nil else {
            throw Failure("Enter your Mac’s HTTPS Tailscale address.")
        }
        let data = try await run(Command("invite", server: address))
        let issued = try JSONDecoder().decode(Invitation.self, from: data)
        invitation = issued.url
        qrImage = NSImage(data: issued.qrPNG)
    }

    func perform(_ request: Command) async throws {
        _ = try await run(request)
        if request.command == "revoke" { invitation = nil }
        await refresh()
    }
}

struct PhoneHandoffView: View {
    @Bindable var chat: Chat
    @Environment(\.dismiss) private var dismiss
    @AppStorage("phoneHandoffTailscaleOrigin") private var origin = ""
    @State private var outgoing: PhoneTranscript?
    @State private var destinationID: String?
    @State private var selectedIncoming: PhoneTranscript?
    @State private var confirmDisconnect = false
    @State private var note: String?

    private var phone: PhoneHandoff { chat.phone }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Text("iPhone handoff").font(.title2.bold())
                Spacer()
                Button("Done") { dismiss() }.keyboardShortcut(.cancelAction)
            }
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    if let snap = outgoing {
                        Text("Send to \(phone.state.name ?? "iPhone")").font(.headline)
                        transcript(snap)
                        HStack {
                            Button("Back") { outgoing = nil }
                            Button("Send reviewed chat") {
                                action {
                                    try await phone.perform(.init("send", id: destinationID, transfer: snap))
                                    outgoing = nil; note = "Waiting for your iPhone to receive this chat."
                                }
                            }.disabled(destinationID != phone.state.requestID || phone.state.name == nil)
                        }
                    } else if let snap = selectedIncoming {
                        Text("From \(phone.state.name ?? "iPhone")").font(.headline)
                        transcript(snap)
                        HStack {
                            Button("Back") { selectedIncoming = nil }
                            Button(snap.messages.last?.role == "user" ? "Answer on this Mac" : "Continue on this Mac") {
                                action {
                                    guard destinationID == phone.state.requestID, phone.state.inbox?.contains(snap) == true else {
                                        throw PhoneHandoff.Failure("This chat is no longer waiting.")
                                    }
                                    try chat.continueOnMac(snap, answer: snap.messages.last?.role == "user")
                                    try await phone.perform(.init("ack", id: snap.id.uuidString))
                                    selectedIncoming = nil; dismiss()
                                }
                            }
                        }
                    } else if let device = phone.state.name {
                        Label(device, systemImage: "iphone")
                        if let pair = phone.state.requestID {
                            Text("Share screenshots from Library").font(.headline)
                            let folders = PhoneHandoff.collections(chat.settings)
                            if folders.isEmpty { Text("Choose a folder in Library first.").foregroundStyle(.secondary) }
                            ForEach(folders) { folder in
                                Toggle(folder.name, isOn: Binding(
                                    get: { phone.state.sharedFolders?.contains(folder.id) == true },
                                    set: { enabled in action { try await phone.share(folder, with: pair, enabled: enabled) } }
                                )).help(folder.url.path)
                            }
                        }
                        if let selected = chat.selected, selected.isLlama,
                           let complete = PhoneTranscript(reviewing: selected, compareLast: false) {
                            Button("Review chat to send") { destinationID = phone.state.requestID; outgoing = complete }
                            if let question = PhoneTranscript(reviewing: selected, compareLast: true) {
                                Button("Compare last question on iPhone") {
                                    destinationID = phone.state.requestID; outgoing = question
                                }
                            }
                        }
                        if phone.state.outbox > 0 { Text("Waiting for iPhone · \(phone.state.outbox)").font(.caption) }
                        ForEach(phone.state.inbox ?? []) { snap in
                            Button("Review received chat · \(snap.title)") {
                                destinationID = phone.state.requestID; selectedIncoming = snap
                            }
                        }
                        comparisons
                        Button("Disconnect iPhone", role: .destructive) { confirmDisconnect = true }
                    } else if let pending = phone.state.pending, let id = phone.state.requestID {
                        Text("Allow \(pending) to exchange reviewed chats with this Mac?")
                        HStack {
                            Button("Decline") { action { try await phone.perform(.init("revoke")) } }
                            Button("Allow iPhone") { action { try await phone.perform(.init("approve", id: id)) } }
                        }
                    } else {
                        Text("Connect both devices to Tailscale. On this Mac, run this command in Terminal.")
                        Text(FileManager.default.isExecutableFile(atPath: "/Applications/Tailscale.app/Contents/MacOS/Tailscale") ? "/Applications/Tailscale.app/Contents/MacOS/Tailscale serve --bg --https=8443 http://127.0.0.1:17654" : "tailscale serve --bg --https=8443 http://127.0.0.1:17654")
                            .font(.system(.callout, design: .monospaced)).textSelection(.enabled)
                        TextField("HTTPS address printed by Tailscale", text: $origin)
                        Button("Create five-minute invitation") { action { try await phone.invite(at: origin) } }
                        if let url = phone.invitation {
                            if let image = phone.qrImage {
                                Image(nsImage: image).interpolation(.none).resizable().scaledToFit()
                                    .frame(width: 208, height: 208).accessibilityLabel("Scan this invitation with your iPhone camera")
                            }
                            Button("Copy invitation") {
                                NSPasteboard.general.clearContents()
                                NSPasteboard.general.setString(url.absoluteString, forType: .string)
                                note = "Paste the invitation in Regents Mobile."
                            }
                        }
                    }
                    if let problem = phone.problem { Text(problem).foregroundStyle(.red).textSelection(.enabled) }
                    if let note { Text(note).font(.callout) }
                }.frame(maxWidth: .infinity, alignment: .leading)
            }
        }
        .padding(20).frame(minWidth: 460, idealWidth: 520, minHeight: 360, idealHeight: 460)
        .confirmationDialog("Disconnect this iPhone and remove waiting transfers?", isPresented: $confirmDisconnect) {
            Button("Disconnect", role: .destructive) { action { try await phone.perform(.init("revoke")) } }
        }
        .task {
            while !Task.isCancelled {
                await phone.refresh()
                do { try await Task.sleep(for: .seconds(2)) } catch { return }
            }
        }
        .disabled(phone.working)
    }

    @ViewBuilder private var comparisons: some View {
        if let current = chat.selected {
            let thread = current.handoffThreadID ?? current.id
            let siblings = chat.conversations.filter { ($0.handoffThreadID ?? $0.id) == thread && $0.id != current.id }
            if let match = current.turns.reversed().first(where: { distinctAnswers(for: $0, in: [current] + siblings).count > 1 }) {
                Text("Compare answers").font(.headline)
                Text(match.original)
                ScrollView(.horizontal) {
                    HStack(alignment: .top, spacing: 18) {
                        ForEach(distinctAnswers(for: match, in: [current] + siblings)) { conversation in
                            if let turn = conversation.turns.first(where: { $0.id == match.id }), let answer = turn.answer {
                                VStack(alignment: .leading, spacing: 6) {
                                    Text(turn.handoffSourceDevice.map { "Via " + $0 } ?? "This Mac").font(.caption.bold())
                                    if let model = turn.handoffModel { Text(model).font(.caption) }
                                    Text(answer).textSelection(.enabled)
                                    Button("Continue with this answer") {
                                        guard chat.draft.isEmpty, chat.localAttachments.isEmpty, !chat.voice.isListening else {
                                            phone.problem = "Finish your draft before switching branches."; return
                                        }
                                        chat.selection = conversation.id; dismiss()
                                    }
                                }.frame(width: 218, alignment: .leading)
                            }
                        }
                    }
                }
            }
        }
    }

    private func distinctAnswers(for question: Turn, in conversations: [Conversation]) -> [Conversation] {
        var seen = Set<UUID>()
        return conversations.filter { conversation in
            guard let turn = conversation.turns.first(where: { $0.id == question.id }),
                  let answer = turn.answer else { return false }
            return seen.insert(PhoneTranscript.answerID(for: turn, answer: answer)).inserted
        }
    }

    @ViewBuilder private func transcript(_ snap: PhoneTranscript) -> some View {
        Text(snap.title).font(.headline)
        ForEach(snap.messages) { message in
            VStack(alignment: .leading, spacing: 3) {
                Text(message.role == "user" ? "You" : message.model ?? "Assistant").font(.caption.bold())
                Text(message.text).textSelection(.enabled)
            }
        }
    }

    private func action(_ operation: @escaping @MainActor () async throws -> Void) {
        guard !phone.working else { return }
        phone.working = true
        phone.problem = nil; note = nil
        Task {
            defer { phone.working = false }
            do { try await operation() } catch { phone.problem = error.localizedDescription }
        }
    }
}
