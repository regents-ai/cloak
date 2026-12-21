import AppKit
import CloakChat
import Foundation

extension BoundlessMode {
    func confirm(title: String, text: String, action: String, preview: String? = nil, accessory: NSView? = nil) async -> Bool {
        guard reviewWindow == nil, !Task.isCancelled else { return false }
        let alert = NSAlert()
        alert.messageText = title
        alert.informativeText = text
        alert.addButton(withTitle: action).keyEquivalent = ""
        alert.addButton(withTitle: "Cancel").keyEquivalent = "\u{1b}"
        alert.window.defaultButtonCell = nil
        alert.accessoryView = accessory
        if let preview {
            let scroll = NSScrollView(frame: NSRect(x: 0, y: 0, width: 424, height: 170))
            let view = NSTextView(frame: scroll.bounds)
            view.string = preview
            view.isEditable = false
            view.isSelectable = true
            view.textContainerInset = NSSize(width: 8, height: 8)
            view.font = .systemFont(ofSize: 13)
            scroll.documentView = view
            scroll.hasVerticalScroller = true
            alert.accessoryView = scroll
        }
        reviewWindow = alert
        defer { reviewWindow = nil }
        if !NSApp.isActive {
            NSApp.activate(ignoringOtherApps: true)
            if let window = NSApp.keyWindow ?? NSApp.mainWindow {
                window.makeKeyAndOrderFront(nil)
            } else {
                AppDelegate.current?.mainWindow.show()
            }
        }
        if let window = NSApp.keyWindow ?? NSApp.mainWindow, window.isVisible, window.attachedSheet == nil {
            return await withTaskCancellationHandler {
                await alert.beginSheetModal(for: window) == .alertFirstButtonReturn
            } onCancel: { [weak self] in
                Task { @MainActor in
                    guard let sheet = self?.reviewWindow?.window, sheet === alert.window, let parent = sheet.sheetParent else { return }
                    parent.endSheet(sheet, returnCode: .cancel)
                }
            }
        }
        return await withTaskCancellationHandler {
            // Present outside the current main-queue task so Stop and quote
            // expiry can still reach the Mac when no window can host a sheet.
            await withCheckedContinuation { result in
                RunLoop.main.perform {
                    MainActor.assumeIsolated {
                        result.resume(returning: alert.runModal() == .alertFirstButtonReturn)
                    }
                }
            }
        } onCancel: {
            RunLoop.main.perform(inModes: [.modalPanel, .default]) {
                MainActor.assumeIsolated {
                    if NSApp.modalWindow === alert.window { NSApp.abortModal() }
                }
            }
        }
    }

    private struct Completion: Decodable {
        struct Choice: Decodable {
            struct Message: Decodable {
                struct Tool: Decodable { let id: String? }
                let content: String?
                let tool_calls: [Tool]?
                var hasTool: Bool { tool_calls?.contains { $0.id?.isEmpty == false } == true }
            }
            let message, delta: Message?
        }
        let choices: [Choice]?
        let model: String?
        let error: Problem?
        struct Problem: Decodable {}
    }

    /// Keep the same reader open after [DONE]. Only an actual SSE comment can
    /// report a refund. Text produced by the model is never parsed as a receipt.
    @MainActor
    private final class Reader {
        var task: Task<Void, any Error>?
        var timeout: Task<Void, Never>?
        var finished = false
        var partial = Data()
        var event = Data()
        var text = ""
        var receivedCall = false
        var tail = 0
        var conflict = false
        var item: BoundlessReceipt
        let cap: UInt64?

        init(_ item: BoundlessReceipt, cap: UInt64?) {
            self.item = item
            self.cap = cap
        }

        func line(_ bytes: Data, mode: BoundlessMode, call: Request) throws {
            guard let line = String(data: bytes, encoding: .utf8) else { throw Failure("Unreadable response.") }
            if line.hasPrefix(": x402 ") {
                let report = try? BoundlessPayment.refund(line, amount: item.amount, cap: cap)
                if report == nil || (item.reportedRefund != nil && item.reportedRefund != report) { conflict = true }
                item.reportedRefund = conflict ? nil : report
                try mode.save(item)
                if finished, !conflict, report != nil {
                    timeout?.cancel()
                    task?.cancel()
                }
                return
            }
            guard !finished else { return }
            if line.hasPrefix("data:") {
                let payload = line.dropFirst(5)
                if !event.isEmpty { event.append(10) }
                event.append(contentsOf: (payload.first == " " ? payload.dropFirst() : payload).utf8)
                if event.count > 1 << 20 { throw Failure("The response was too large.") }
                return
            }
            guard line.isEmpty, !event.isEmpty else { return }
            defer { event.removeAll(keepingCapacity: true) }
            if event == Data("[DONE]".utf8) {
                finished = true
                mode.status = "Checking receipt…"
                timeout = Task { [weak self] in
                    do { try await Task.sleep(for: .seconds(15)) } catch { return }
                    self?.task?.cancel()
                }
                return
            }
            let chunk = try JSONDecoder().decode(Completion.self, from: event)
            guard chunk.error == nil, chunk.model == nil || chunk.model == call.model else {
                throw Failure("The response didn’t match the requested model.")
            }
            if call.app?.agent == true, chunk.choices?.first?.delta?.hasTool == true { receivedCall = true }
            if let value = chunk.choices?.first?.delta?.content, !value.isEmpty {
                text += value
                call.progress(text)
            }
        }

        func read(_ reply: SurplusResponse, mode: BoundlessMode, call: Request) async throws {
            let version = mode.revision
            var total = 0
            for try await piece in reply.body {
                try mode.check(version, item.rail)
                total += piece.count
                if total > 8 << 20 { throw Failure("The response was too large.") }
                // The piece containing [DONE] can also contain most of the answer.
                let readingTrailer = finished
                partial.append(piece)
                while let end = partial.firstIndex(of: 10) {
                    let bytes = partial[..<end]
                    try line(bytes.last == 13 ? bytes.dropLast() : bytes, mode: mode, call: call)
                    partial.removeSubrange(...end)
                }
                if partial.count > 1 << 20 { throw Failure("The response was too large.") }
                if readingTrailer {
                    tail += piece.count
                    if tail > 16_384 { break }
                } else {
                    try await call.sink?(piece)
                }
            }
            if !partial.isEmpty { try line(partial, mode: mode, call: call) }
            if !event.isEmpty { try line(Data(), mode: mode, call: call) }
        }
    }

    func consume(_ reply: SurplusResponse, call: Request,
                 item: inout BoundlessReceipt, cap: UInt64? = nil) async throws -> (text: String, bytes: Data) {
        guard call.stream else {
            let bytes = try await Self.data(reply, limit: 8 << 20)
            let value = try JSONDecoder().decode(Completion.self, from: bytes)
            guard value.error == nil, value.model == nil || value.model == call.model,
                  let message = value.choices?.first?.message,
                  message.content?.isEmpty == false || (call.app?.agent == true && message.hasTool) else {
                throw Failure("No matching answer was returned.")
            }
            return (message.content ?? "", bytes)
        }
        let reader = Reader(item, cap: cap)
        let task = Task { try await reader.read(reply, mode: self, call: call) }
        reader.task = task
        defer {
            reader.task = nil
            reader.timeout?.cancel()
        }
        do { try await withTaskCancellationHandler { try await task.value } onCancel: { task.cancel() } }
        catch {
            let hasAnswer = reader.finished && (!reader.text.isEmpty || reader.receivedCall)
            if !hasAnswer { throw error }
        }
        item = reader.item
        guard reader.finished, !reader.text.isEmpty || reader.receivedCall else { throw Failure("The answer was interrupted.") }
        return (reader.text, Data())
    }
}
