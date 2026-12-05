import CloakChat
import Foundation
import Observation

/// A question kept while its model downloads.
extension Chat {
    /// Puts the waiting question back in its chat's box, unsent: at once
    /// while that chat is shown, else when it next is.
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
        waitingWatch?.cancel()
        waitingWatch = nil
        waitingQuestion = nil
    }

    /// How the waiting question's model stands.
    private enum WaitOutcome: Sendable {
        case waiting, ready, stopped
    }

    private var waitOutcome: WaitOutcome {
        guard let waiting = waitingQuestion,
            let conversation = conversations.first(where: { $0.id == waiting.conversation }),
            kind(of: conversation) == .llama, settings.externalLocalSelection == nil,
            answerDownload === waiting.download
        else { return .stopped }
        if llamaBlock == nil { return .ready }
        switch waiting.download.state {
        case .downloading, .waitingForNetwork, .retrying, .stopped(.paused): return .waiting
        case .installed, .stopped: return .stopped
        }
    }

    /// Asks the waiting question once its model is in place, or puts it back
    /// in the box when the download stops or the chat's mode or model changes.
    func followWaitingQuestion() {
        waitingWatch?.cancel()
        waitingWatch = Task {
            for await outcome in Observations({ self.waitOutcome }) {
                guard !Task.isCancelled, let waiting = waitingQuestion else { return }
                switch outcome {
                case .waiting:
                    continue
                case .ready:
                    dropWaitingQuestion()
                    guard var conversation = conversations.first(where: { $0.id == waiting.conversation }) else { return }
                    let turn = Turn(original: waiting.text, reworded: nil)
                    mark(&conversation, as: .llama)
                    conversation.turns.append(turn)
                    update(conversation)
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
