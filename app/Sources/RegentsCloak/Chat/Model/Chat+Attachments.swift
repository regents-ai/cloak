import CloakChat
import Foundation

/// Files attached to a Local message.
extension Chat {
    var attachingLocalFiles: Bool { attachingLocalFileCount > 0 }
    func hasLocalAttachments(for turn: UUID) -> Bool { !(turnLocalAttachments[turn] ?? []).isEmpty }
    func localAttachment(id: UUID, in turn: UUID) -> LocalAttachment? { turnLocalAttachments[turn]?.first { $0.id == id } }
    var hasUnsupportedImageAttachment: Bool { !localModelSupportsImages && localAttachments.contains { $0.hasImagePayload && !$0.hasExtractedText } }
    var hasOCROnlyImageAttachment: Bool { !localModelSupportsImages && localAttachments.contains { $0.hasImagePayload && $0.hasExtractedText } }
    var isTranscribingLocally: Bool { attachingLocalFiles && attachingMediaFiles }

    func resetLocalAttachments() {
        attachGeneration &+= 1
        attachTasks.values.forEach { $0.cancel() }
        attachTasks.removeAll()
        attachingLocalFileCount = 0; attachingMediaFiles = false; localAttachments = []; localAttachmentError = nil
    }

    func attachLocalFiles(_ urls: [URL]) {
        guard !urls.isEmpty else { return }
        localAttachmentError = nil
        attachingLocalFileCount += 1
        if urls.contains(where: {
            let ext = $0.pathExtension.lowercased()
            return LocalAttachment.audioExtensions.contains(ext) || LocalAttachment.videoExtensions.contains(ext)
        }) { attachingMediaFiles = true }
        let generation = attachGeneration, targetConversation = selection, taskID = UUID()
        attachTasks[taskID] = Task { [weak self] in
            let outcome: ([LocalAttachment], [String]) = await Task.detached(priority: .userInitiated) {
                var items: [LocalAttachment] = [], errors: [String] = []
                for url in urls {
                    guard !Task.isCancelled else { break }
                    do { items.append(try await LocalAttachment.fromAsync(url: url)) }
                    catch is CancellationError { break }
                    catch { errors.append(error.localizedDescription) }
                }
                return (items, errors)
            }.value
            guard let self else { return }
            self.attachTasks[taskID] = nil
            guard self.attachGeneration == generation, !Task.isCancelled else { return }
            self.attachingLocalFileCount = max(0, self.attachingLocalFileCount - 1)
            if self.attachingLocalFileCount == 0 { self.attachingMediaFiles = false }
            guard self.selection == targetConversation, let selected = self.selected, self.kind(of: selected) == .llama else { return }
            for item in outcome.0 {
                self.localAttachments.removeAll { $0.name == item.name && $0.kind == item.kind }
                self.localAttachments.append(item)
            }
            if !outcome.1.isEmpty { self.localAttachmentError = outcome.1.joined(separator: " ") }
        }
    }

    func removeLocalAttachment(_ id: UUID) { localAttachments.removeAll { $0.id == id } }
}
