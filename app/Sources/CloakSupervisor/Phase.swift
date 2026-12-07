import CloakControl

public enum Phase: Sendable, Equatable {
    public enum Goal: Sendable, Equatable { case run, verify }
    public enum Destination: Sendable, Equatable { case paused, ready, needsAttention(Reason), quit, restart }
    public enum Event: Sendable, Equatable { case start, resume, verify, pause, stop, quit, restart, sleep, prepared, failed(Reason), stopped }

    case paused, preparing(Goal), running, ready, stopping(Destination), needsAttention(Reason)

    public func after(_ event: Event) -> Phase? {
        switch (self, event) {
        case (.paused, .start), (.ready, .start), (.needsAttention, .start), (.paused, .resume): .preparing(.run)
        case (.paused, .verify), (.ready, .verify), (.needsAttention, .verify): .preparing(.verify)
        case (.preparing, .start), (.preparing(.run), .resume): .preparing(.run)
        case (.preparing(.verify), .verify), (.running, .start), (.running, .resume): self
        case (.preparing(.run), .prepared): .running
        case (.preparing(.verify), .prepared): .stopping(.ready)
        case (.preparing, .failed(let r)), (.running, .failed(let r)): .stopping(.needsAttention(r))
        case (.preparing, .pause), (.running, .pause), (.preparing, .sleep), (.running, .sleep): .stopping(.paused)
        case (.preparing, .stop), (.running, .stop): .stopping(.ready)
        case (.ready, .pause), (.needsAttention, .pause): .paused
        case (.running, .restart): .stopping(.restart)
        case (.stopping(.restart), .pause), (.stopping(.restart), .sleep): .stopping(.paused)
        case (.stopping(.restart), .stop): .stopping(.ready)
        case (.paused, .pause), (.paused, .stop), (.ready, .stop), (.needsAttention, .stop),
             (.paused, .sleep), (.ready, .sleep), (.needsAttention, .sleep): self
        case (_, .quit): .stopping(.quit)
        case (.stopping(.paused), .stopped): .paused
        case (.stopping(.ready), .stopped): .ready
        case (.stopping(.needsAttention(let r)), .stopped): .needsAttention(r)
        case (.stopping(.restart), .stopped): .preparing(.run)
        default: nil
        }
    }

    func refusal(of command: Event) -> Refusal { (command == .resume && !isStopping) ? .notPaused : .busy }
    public var isSettled: Bool { switch self { case .preparing, .stopping: false; default: true } }
    var isStopping: Bool { if case .stopping = self { true } else { false } }

    public var state: State {
        switch self {
        case .paused: .paused; case .preparing: .preparing; case .running: .running
        case .ready: .ready; case .stopping: .stopping; case .needsAttention: .needsAttention
        }
    }

    public var title: String { self == .stopping(.restart) ? "Restarting" : state.title }

    public var status: Status {
        switch self {
        case .paused, .stopping(.paused), .stopping(.ready), .stopping(.quit), .stopping(.restart): .paused
        case .preparing: .checking
        case .running: .running
        case .ready: .ready
        case .needsAttention(.unsupportedHardware), .stopping(.needsAttention(.unsupportedHardware)): .unsupportedHardware
        case .needsAttention, .stopping(.needsAttention): .failed
        }
    }

    public var reason: Reason? {
        switch self { case .needsAttention(let r), .stopping(.needsAttention(let r)): r; default: nil }
    }

    public var nextAction: NextAction {
        switch self {
        case .paused, .ready: .start
        case .preparing, .stopping: .wait
        case .running: .pause
        case .needsAttention(.unsupportedHardware): .none
        case .needsAttention: .start
        }
    }
}
