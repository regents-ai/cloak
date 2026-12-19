import CloakChat
import CloakSupervisor

extension ModelDownload {
    var preparationLabel: String? {
        guard state == .downloading else { return nil }
        if isVerifying { return "Verifying" }
        if isCheckingLocal { return "Checking this Mac" }
        if done == 0 { return "Connecting" }
        if total > 0 && done == total { return "Verifying" }
        return nil
    }

    var stateWord: (text: String, tone: Tone) {
        if let preparationLabel { return (preparationLabel, .working) }
        if state == .installed, case .mismatch = verification { return ("File mismatch", .blocked) }
        return switch state {
        case .installed: ("Installed", .off)
        case .stopped(nil) where !hasTransfer: ("Not downloaded", .off)
        default: (DownloadSection.status(state), DownloadSection.tone(state))
        }
    }

    var hasTransfer: Bool {
        switch state {
        case .installed: false
        case .stopped(nil): isReplacing || hasPartials || done > 0
        default: true
        }
    }

    var resumeTitle: String {
        switch state {
        case .stopped(.mismatch), .stopped(.failed): "Retry"
        case .stopped(.paused): "Resume"
        default: done > 0 || hasPartials ? "Resume" : "Download"
        }
    }

    func chatStatus(_ supervisor: Supervisor, unfiltered: Bool) -> (text: String, tone: Tone) {
        guard state == .installed else { return stateWord }
        if case .mismatch = verification { return stateWord }
        let adapter = unfiltered ? model.unfilteredLora : nil
        if supervisor.isLocalModelLoading(model, lora: adapter) { return ("Loading", .working) }
        if supervisor.isLocalModelWarm(model, lora: adapter) { return ("Ready", .ready) }
        return stateWord
    }
}

extension Chat.Kind {
    static let agentName = "Agent"
    static let agentSymbol = "hammer"
    static let agentAbout = "Runs multi-step tasks in a sealed space on this Mac over Tor, paid the same way as this chat."
    var name: String { switch self { case .llama: "Local"; case .near: "NEAR AI"; case .token: "Private Cloud"; case .v: "Anon Inference" } }
    var symbol: String { switch self { case .v: "theatermasks"; case .token: "dollarsign.circle"; case .near: "cpu"; case .llama: "laptopcomputer" } }
}

extension Chat.Stop {
    var title: String {
        switch reason {
        case .tooLong: "This message is too long."; case .timedOut: "Prompt rewriting took too long."
        case .refused: "Couldn't rewrite this prompt."; case .cancelled: "Rewriting cancelled."; case .stopped: "The model stopped."
        }
    }
    var detail: String {
        let next = switch reason {
        case .tooLong(let c): "It has \(c.formatted()) characters; the most is \(Rewrite.maxCharacters.formatted()). Shorten it, then try again."
        case .timedOut: "Try again, or shorten it."; case .refused: "Try again."; case .cancelled: ""; case .stopped: "Start Cloak, then try again."
        }
        let back = turn == nil ? "Your message is back in the box." : "The message is as it was."
        return next.isEmpty ? back : back + " " + next
    }
}

extension NearStop {
    var title: String { title(viaTor: false) }
    var words: String { words(viaTor: false) }

    func title(viaTor: Bool) -> String {
        switch kind {
        case .line: "Cloak error"; case .request: "Can't send"; case .fetch: viaTor ? "Tor check failed" : "No proof"
        case .refused: "Proof refused"; case .connect: viaTor ? "Tor connection failed" : "No connection"
        case .pin: "Server changed"; case .send: viaTor ? "Dropped over Tor" : "Interrupted"
        case .status:
            switch code { case 401: "Invalid key"; case 403: viaTor ? "Blocked over Tor" : "Invalid key"; case 429: "Rate limited"; default: "NEAR error" }
        case .reply: "Answer refused"; case .receipt: "Receipt refused"; case .helper: "Damaged"; case .ended: "Stopped"; case .key: "Key unreadable"
        }
    }

    func words(viaTor: Bool) -> String {
        switch kind {
        case .line: "Cloak's request wasn't formed right."; case .request: "This message can't go as it is."
        case .fetch: viaTor ? "Tor couldn't reach NEAR or Intel's attestation servers (slow or blocked Tor exit). Try again for a fresh Tor circuit, or turn off Tor for NEAR in Settings." : "Cloak couldn't fetch NEAR's proof. Try again."
        case .refused: "NEAR's servers don't match what this version of Cloak accepts. Update Cloak."
        case .connect: viaTor ? "The proof passed, but the Tor circuit to NEAR failed. Try again for a fresh Tor exit." : "The proof passed, but Cloak couldn't connect to NEAR."
        case .pin: "NEAR answered from a server other than the one checked."
        case .send: viaTor ? "The Tor circuit dropped before NEAR's answer finished. Try again for a fresh Tor exit." : "The connection dropped before NEAR's answer came."
        case .status:
            switch code {
            case 401: "NEAR didn't accept your key. Replace it in Settings."
            case 403: viaTor ? "NEAR or its firewall rejected this Tor exit (403). Try again for a fresh Tor exit, check your key in Settings, or turn off Tor for NEAR." : "NEAR didn't accept your key. Replace it in Settings."
            case 429: "NEAR is limiting your account. Wait, then send again."
            default: "NEAR answered with error \(code ?? 0)."
            }
        case .reply:
            switch signatureFailure {
            case .invalid: "The signature didn't match this reply, so Cloak blocked it."
            case .requiredButUnavailable: "This policy requires a verified signature, so Cloak blocked the reply."
            case nil: "NEAR's answer didn't open, so it isn't shown."
            }
        case .receipt: "The reply's receipt didn't check out, so it isn't shown. Your message was sent and may have been charged."
        case .helper: "Reinstall Cloak."; case .ended: "The part of Cloak that talks to NEAR quit."; case .key: "The keychain didn't give Cloak your NEAR key."
        }
    }
}

extension Step {
    var label: String {
        switch tool { case "bash": "Ran"; case "read": "Read"; case "edit": "Edited"; case "write": "Wrote"; default: tool.prefix(1).uppercased() + tool.dropFirst() }
    }
}

extension Agent.End {
    var title: String {
        switch self { case .stopped: "Stopped"; case .cloakStopped: "Cloak stopped"; case .unreachable: "No connection"; case .failed: "Not finished" }
    }
    var words: String? {
        switch self {
        case .stopped: nil; case .cloakStopped: "Cloak was paused or stopped, so the task ended."
        case .unreachable: "The agent couldn't reach Cloak."; case .failed(let s): s ?? "The agent stopped before it finished."
        }
    }
}

extension AnswerStop {
    var title: String {
        switch self {
        case .stopped: "Stopped"; case .interrupted: "Interrupted"; case .tooLong: "Too long"
        case .emptyAnswer: "No answer returned"; case .thinkingLimit: "Thinking limit reached"; case .failed: "No answer"
        }
    }
    var words: String? {
        switch self {
        case .stopped: nil; case .interrupted: "Cloak started or stopped while the model was answering. Ask again."
        case .tooLong: "This chat is too long for the model on this Mac. Start a new chat."
        case .emptyAnswer: "The local model finished without an answer. Ask again to retry."
        case .thinkingLimit: "The model spent its thinking budget before writing an answer. Try a simpler question or ask again."
        case .failed(let r): r == .modelUnreadable ? "\(r.title) \(r.remedy)" : "\(r.title) Ask again."
        }
    }
}

extension Chat.Problem {
    var title: String { self == .save ? "Couldn't save this chat." : "Couldn't delete this chat." }
    var detail: String { self == .save ? "Your latest change isn't on disk." : "It's still on this Mac." }
}
