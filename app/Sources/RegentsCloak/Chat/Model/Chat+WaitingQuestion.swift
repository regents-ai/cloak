import CloakChat
import Foundation
import Observation

/// A question kept while its model downloads.
extension Chat {
    func cancelWaitingQuestion() {
        guard let waiting = waitingQuestion else { return }
        dropWaitingQuestion()
        returnedQuestion = (waiting.conversation, waiting.text)
        giveBackQuestion()
    }

    func giveBackQuestion() {
        guard let returned = returnedQuestion, returned.conversation == selection else { return }
        returnedQuestion = nil
        draft = Self.isBlank(draft) ? returned.text : returned.text + "\n\n" + draft
    }

    func dropWaitingQuestion() {
        waitingWatch?.cancel(); waitingWatch = nil; waitingQuestion = nil
    }

    private enum WaitOutcome: Sendable { case waiting, ready, stopped }

    private func waitOutcome(adapter: String?) -> WaitOutcome {
        guard let waiting = waitingQuestion,
              let conversation = conversations.first(where: { $0.id == waiting.conversation }),
              kind(of: conversation) == .llama, settings.externalLocalSelection == nil,
              answerDownload === waiting.download, activeUnfilteredLora?.name == adapter else { return .stopped }
        if llamaBlock == nil { return .ready }
        switch waiting.download.state {
        case .downloading, .waitingForNetwork, .retrying, .stopped(.paused): return .waiting
        case .installed, .stopped: return .stopped
        }
    }

    func followWaitingQuestion() {
        waitingWatch?.cancel()
        let adapter = activeUnfilteredLora?.name
        waitingWatch = Task {
            for await _ in Observations({ self.waitOutcome(adapter: adapter) }) {
                guard !Task.isCancelled, let waiting = waitingQuestion else { return }
                switch waitOutcome(adapter: adapter) {
                case .waiting: continue
                case .ready:
                    dropWaitingQuestion()
                    guard var conversation = conversations.first(where: { $0.id == waiting.conversation }) else { return }
                    let turn = Turn(original: waiting.text, reworded: nil)
                    mark(&conversation, as: .llama); conversation.turns.append(turn); update(conversation)
                    ask(turn.id, in: conversation.id)
                    return
                case .stopped:
                    cancelWaitingQuestion()
                    return
                }
            }
        }
    }
}
