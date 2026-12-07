import AppKit
import CloakControl

// AppleScript commands exposed via RegentsCloak.sdef (start, pause, show windows).

@objc(CloakStartCommand) final class StartCommand: NSScriptCommand {
    override func performDefaultImplementation() -> Any? { refuse(MainActor.assumeIsolated { AppDelegate.current.supervisor.send(.start) }); return nil }
}

@objc(CloakPauseCommand) final class PauseCommand: NSScriptCommand {
    override func performDefaultImplementation() -> Any? { refuse(MainActor.assumeIsolated { AppDelegate.current.supervisor.send(.pause) }); return nil }
}

@objc(CloakShowChatCommand) final class ShowChatCommand: NSScriptCommand {
    override func performDefaultImplementation() -> Any? { MainActor.assumeIsolated { AppDelegate.current.showChat() }; return nil }
}

@objc(CloakShowAgentsCommand) final class ShowAgentsCommand: NSScriptCommand {
    override func performDefaultImplementation() -> Any? { MainActor.assumeIsolated { AppDelegate.current.showAgents() }; return nil }
}

#if DARKBLOOM
@objc(CloakShowDarkbloomCommand) final class ShowDarkbloomCommand: NSScriptCommand {
    override func performDefaultImplementation() -> Any? { MainActor.assumeIsolated { AppDelegate.current.showDarkbloom() }; return nil }
}
#endif

@objc(CloakShowDetailsCommand) final class ShowDetailsCommand: NSScriptCommand {
    override func performDefaultImplementation() -> Any? { MainActor.assumeIsolated { AppDelegate.current.showDetails() }; return nil }
}

@objc(CloakShowSettingsCommand) final class ShowSettingsCommand: NSScriptCommand {
    override func performDefaultImplementation() -> Any? { MainActor.assumeIsolated { AppDelegate.current.showSettings() }; return nil }
}

extension NSScriptCommand {
    fileprivate func refuse(_ refusal: Refusal?) {
        guard let refusal else { return }
        scriptErrorNumber = errAEEventFailed; scriptErrorString = refusal.title
    }
}
