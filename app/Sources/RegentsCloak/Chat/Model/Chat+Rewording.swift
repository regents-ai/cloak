import CloakChat
import CloakSupervisor
import Foundation

/// Rewording the draft and asking for its details.
extension Chat {
    private static let draftRest = Duration.milliseconds(1200)

    func pick(_ pick: DetailPicks.Pick?, at index: Int) {
        picks.pick(pick, at: index)
        if picks.fixed { stopAskingDetails() }
    }

    func askDetails() {
        stopAskingDetails()
        guard !picks.fixed, Details.enoughToAsk(draft), selected.map({ isNear($0) || isLlama($0) }) != true else { return }
        let draft = draft
        detailsAsk = Task {
            guard (try? await Task.sleep(for: Self.draftRest)) != nil, canReword, !picks.fixed else { return }
            askingDetails = true
            let details = try? await supervisor.details(for: draft)
            guard !Task.isCancelled else { return }
            askingDetails = false
            if let details { picks.show(details) }
        }
    }

    private func stopAskingDetails() {
        detailsAsk?.cancel(); detailsAsk = nil; askingDetails = false
    }

    func start(_ conversation: UUID, _ original: String, _ asked: Asked) {
        stopAskingDetails()
        rewording?.task.cancel()
        stops[conversation] = nil
        let token = UUID()
        let task = Task { await reword(original, in: conversation, asked, token: token) }
        rewording = Rewording(id: token, conversation: conversation, original: original, asked: asked, started: .now, task: task)
    }

    private func reword(_ original: String, in id: UUID, _ asked: Asked, token: UUID) async {
        let result: Result<String, RewriteStop>
        do { result = .success(try await supervisor.rewrite([original])[0]) }
        catch { result = .failure(error) }
        guard !Task.isCancelled, rewording?.id == token else { return }
        rewording = nil
        guard var conversation = conversations.first(where: { $0.id == id }) else { return }
        switch result {
        case .success(let reworded):
            let turn: UUID
            if case .again(let again, _) = asked, let index = conversation.turns.firstIndex(where: { $0.id == again }) {
                conversation.turns[index].reworded = reworded; turn = again
            } else {
                if case .new(_, _, let mode, _, _, _) = asked { mark(&conversation, as: mode) }
                let new = Turn(original: original, reworded: reworded)
                conversation.turns.append(new); opened = new.id; turn = new.id
            }
            update(conversation)
            if case .new(_, _, _, true, _, let approvedProvider) = asked { send(turn, in: id, approvedProvider: approvedProvider) }
            else if case .new(_, _, _, false, true, _) = asked { openCloudReview(for: turn, in: id) }
            else if case .again(_, true) = asked { openCloudReview(for: turn, in: id) }
        case .failure(let reason):
            switch asked {
            case .again(let turn, _): stops[id] = Stop(reason: reason, turn: turn)
            case .new(let written, let picked, _, _, _, _):
                stops[id] = Stop(reason: reason, turn: nil, back: Back(draft: written, picks: picked))
                giveBack()
            }
        }
    }

    func giveBack() {
        guard let id = selection, let back = stops[id]?.back else { return }
        stops[id]?.back = nil
        if Self.isBlank(draft) { picks = back.picks; draft = back.draft }
        else { draft += "\n\n" + back.picks.message(back.draft) }
    }
}
