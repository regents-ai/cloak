import CloakChat
import Foundation

/// Files attached to a Local message.
extension Chat {
    var attachingLocalFiles: Bool { attachingLocalFileCount > 0 }

    /// True while extracted attachment text for `turn` is still in memory
    /// (cleared when Cloak quits so file contents are not persisted on disk).
    func hasLocalAttachments(for turn: UUID) -> Bool {
        !(turnLocalAttachments[turn] ?? []).isEmpty
    }

    /// Looks up a loaded attachment from a sent turn (while still in memory) for inspection preview.
    func localAttachment(id: UUID, in turn: UUID) -> LocalAttachment? {
        turnLocalAttachments[turn]?.first(where: { $0.id == id })
    }

    /// True when the local composer holds a photo/image that cannot be viewed by the active
    /// text-only local model AND has no extracted OCR text (so sending would silently omit it).
    var hasUnsupportedImageAttachment: Bool {
        !localModelSupportsImages
            && localAttachments.contains(where: { $0.hasImagePayload && !$0.hasExtractedText })
    }

    /// True when an image has OCR text extracted locally, while the active model is text-only
    /// (distinguishing reading text in an image from understanding the image visually).
    var hasOCROnlyImageAttachment: Bool {
        !localModelSupportsImages
            && localAttachments.contains(where: { $0.hasImagePayload && $0.hasExtractedText })
    }

    /// Whether a local audio/video file is currently being transcribed on this Mac.
    var isTranscribingLocally: Bool {
        attachingLocalFiles && attachingMediaFiles
    }

    func resetLocalAttachments() {
        attachGeneration &+= 1
        for task in attachTasks.values { task.cancel() }
        attachTasks.removeAll()
        attachingLocalFileCount = 0
        attachingMediaFiles = false
        localAttachments = []
        localAttachmentError = nil
    }

    /// Attaches one or more local PDF, document, photo, audio/video recording, or text/code files
    /// to the next Local turn. Runs off the main thread so SpeechAnalyzer transcription,
    /// RecognizeDocumentsRequest table extraction, and image encoding never block the UI.
    func attachLocalFiles(_ urls: [URL]) {
        guard !urls.isEmpty else { return }
        localAttachmentError = nil
        attachingLocalFileCount += 1
        let hasMedia = urls.contains { url in
            let ext = url.pathExtension.lowercased()
            return LocalAttachment.audioExtensions.contains(ext) || LocalAttachment.videoExtensions.contains(ext)
        }
        if hasMedia { attachingMediaFiles = true }
        let generation = attachGeneration
        let targetConversation = selection
        let taskID = UUID()
        attachTasks[taskID] = Task { [weak self] in
            let outcome: ([LocalAttachment], [String]) = await Task.detached(priority: .userInitiated) {
                var items: [LocalAttachment] = []
                var errors: [String] = []
                for url in urls {
                    guard !Task.isCancelled else { break }
                    do {
                        items.append(try await LocalAttachment.fromAsync(url: url))
                    } catch is CancellationError {
                        break
                    } catch {
                        errors.append(error.localizedDescription)
                    }
                }
                return (items, errors)
            }.value
            guard let self else { return }
            self.attachTasks[taskID] = nil
            // Drop results cleanly if the user switched conversations, left Local,
            // or submitted a turn while reading so stale work never leaks back.
            guard self.attachGeneration == generation, !Task.isCancelled else { return }
            self.attachingLocalFileCount = max(0, self.attachingLocalFileCount - 1)
            if self.attachingLocalFileCount == 0 {
                self.attachingMediaFiles = false
            }
            guard self.selection == targetConversation,
                let selected = self.selected, self.kind(of: selected) == .llama
            else { return }
            for item in outcome.0 {
                self.localAttachments.removeAll { $0.name == item.name && $0.kind == item.kind }
                self.localAttachments.append(item)
            }
            if !outcome.1.isEmpty {
                self.localAttachmentError = outcome.1.joined(separator: " ")
            }
        }
    }

    func removeLocalAttachment(_ id: UUID) {
        localAttachments.removeAll { $0.id == id }
    }
}
