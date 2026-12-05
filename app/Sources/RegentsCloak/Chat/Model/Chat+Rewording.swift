import CloakChat
import CloakSupervisor
import Foundation

/// Rewording the draft and asking for its details.
extension Chat {
    /// Picks for a detail of the message being written, or clears its pick.
    /// The first pick fixes the details shown, so none are asked for until
    /// they are cleared.
    func pick(_ pick: DetailPicks.Pick?, at index: Int) {
        picks.pick(pick, at: index)
        if picks.fixed { stopAskingDetails() }
    }

    /// Once the draft has rested a moment, asks the model on this Mac for its
    /// details, in place of any request before. Not while something is
    /// picked, nor unless the draft has a few words, Cloak is running and
    /// nothing is being reworded, nor in a NEAR or Local
    /// conversation. An answer that does not come shows nothing.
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

    /// How long the draft rests unchanged before its details are asked for.
    private static let draftRest = Duration.milliseconds(1200)

    private func stopAskingDetails() {
        detailsAsk?.cancel()
        detailsAsk = nil
        askingDetails = false
    }

    func start(_ conversation: UUID, _ original: String, _ asked: Asked) {
        // A rewrite never waits on a details request.
        stopAskingDetails()
        stops[conversation] = nil
        let task = Task { await reword(original, in: conversation, asked) }
        rewording = Rewording(conversation: conversation, original: original, asked: asked, started: .now, task: task)
    }

    private func reword(_ original: String, in id: UUID, _ asked: Asked) async {
        let result: Result<String, RewriteStop>
        do {
            result = .success(try await supervisor.rewrite([original])[0])
        } catch {
            result = .failure(error)
        }
        rewording = nil
        // A conversation deleted meanwhile takes its rewording with it.
        guard var conversation = conversations.first(where: { $0.id == id }) else { return }
        switch result {
        case .success(let reworded):
            let turn: UUID
            if case .again(let again) = asked, let index = conversation.turns.firstIndex(where: { $0.id == again }) {
                conversation.turns[index].reworded = reworded
                turn = again
            } else {
                if case .new(_, _, let mode, _, _) = asked { mark(&conversation, as: mode) }
                let new = Turn(original: original, reworded: reworded)
                conversation.turns.append(new)
                opened = new.id
                turn = new.id
            }
            update(conversation)
            // A new message pressed as Send, with Review off then, goes now,
            // as if Send were pressed: through the same checks, so one
            // certain to stop stays open, saying why. A card's Reword only
            // rewords.
            if case .new(_, _, _, true, let approvedProvider) = asked {
                send(turn, in: id, approvedProvider: approvedProvider)
            }
        case .failure(let reason):
            switch asked {
            case .again(let turn):
                stops[id] = Stop(reason: reason, turn: turn)
            case .new(let written, let picked, _, _, _):
                stops[id] = Stop(reason: reason, turn: nil, back: Back(draft: written, picks: picked))
                giveBack()
            }
        }
    }

    /// Gives the shown conversation's new message whose rewording stopped
    /// back to the box, as it was written, to be written again; it is never
    /// shown as reworded. Into an empty box with its picks, which go first,
    /// so the draft finds them fixed and no new details are asked for; after
    /// what the box holds otherwise, its picks as lines of its text, so
    /// nothing in the box is lost.
    func giveBack() {
        guard let id = selection, let back = stops[id]?.back else { return }
        stops[id]?.back = nil
        if Self.isBlank(draft) {
            picks = back.picks
            draft = back.draft
        } else {
            draft += "\n\n" + back.picks.message(back.draft)
        }
    }
}
