import CloakControl
import CloakSupervisor
import Foundation
import Testing

@Suite("Window Navigation & Anti-Squish")
struct WindowNavigationTests {
    @Test("All 5 operational spheres have unique titles, symbols, and shortcut digits")
    func spheresAreUniqueAndOrdered() {
        let spheres = CloakSphere.allCases
        #expect(spheres == [.chat, .local, .cloudAndCredits, .connectedApps, .privateFunds])
        #expect(Set(spheres.map(\.railLabel)).count == spheres.count)
        #expect(Set(spheres.map(\.fullTitle)).count == spheres.count)
        #expect(Set(spheres.map(\.symbol)).count == spheres.count)
        #expect(spheres.map(\.shortcutDigit) == [1, 2, 3, 4, 5])
    }

    @Test("Window clamping prevents sidebars from squishing below legible floors")
    func windowMinSizeClampsSquishedFrames() {
        let squishedMain = CloakWindowMinSize.clamp(
            width: 180, height: 400,
            minWidth: CloakWindowMinSize.mainWindowWidth,
            minHeight: CloakWindowMinSize.mainWindowHeight
        )
        #expect(squishedMain.width == 860)
        #expect(squishedMain.height == 540)

        let normalMain = CloakWindowMinSize.clamp(
            width: 1200, height: 780,
            minWidth: CloakWindowMinSize.mainWindowWidth,
            minHeight: CloakWindowMinSize.mainWindowHeight
        )
        #expect(normalMain.width == 1200)
        #expect(normalMain.height == 780)

        let squishedSettings = CloakWindowMinSize.clamp(
            width: 240, height: 300,
            minWidth: CloakWindowMinSize.settingsWidth,
            minHeight: CloakWindowMinSize.settingsHeight
        )
        #expect(squishedSettings.width == 700)
        #expect(squishedSettings.height == 480)

        let squishedPopout = CloakWindowMinSize.clamp(
            width: 200, height: 220,
            minWidth: CloakWindowMinSize.popoutChatWidth,
            minHeight: CloakWindowMinSize.popoutChatHeight
        )
        #expect(squishedPopout.width == 480)
        #expect(squishedPopout.height == 460)
    }

    @Test("Navigation return link, collapsible chat drawer, and single-conversation pop-out transitions")
    func navigationLifecycleTransitions() {
        var state = CloakNavigationState()
        #expect(state.sphere == .chat)
        #expect(state.chatDrawerOpen)
        #expect(state.poppedOutConversationID == nil)

        state.toggleChatDrawer()
        #expect(!state.chatDrawerOpen)

        let backToFiles = CloakReturnLink(sphere: .local, localPageRaw: "Files & Search", label: "Files & Search")
        state.navigate(to: .local, returnTo: backToFiles)
        #expect(state.returnLink == backToFiles)

        let followed = state.followReturnLink()
        #expect(followed == backToFiles)
        #expect(state.sphere == .local)
        #expect(state.returnLink == nil)

        let threadA = UUID()
        let threadB = UUID()
        state.popOutConversation(threadA)
        #expect(state.poppedOutConversationID == threadA)
        let closedOther = state.handleDeletedConversation(threadB)
        #expect(!closedOther)
        #expect(state.poppedOutConversationID == threadA)

        let returned = state.dockConversation()
        #expect(returned == threadA)
        #expect(state.poppedOutConversationID == nil)
        #expect(state.sphere == .chat)

        state.popOutConversation(threadB)
        let closedActive = state.handleDeletedConversation(threadB)
        #expect(closedActive)
        #expect(state.poppedOutConversationID == nil)
    }

    @Test("NetworkTrafficMonitor parses nettop rows and flags Local Only and Tor Only leaks")
    func networkTelemetryParsesNettopAndDetectsLeaks() {
        let row = NetworkTrafficMonitor.parseNettopLine("python3.14.5855,25863,9547,")
        #expect(row?.name == "python3.14" && row?.pid == 5855 && row?.bytesIn == 25_863 && row?.bytesOut == 9_547)
        #expect(NetworkTrafficMonitor.parseNettopLine(",bytes_in,bytes_out,") == nil)
        #expect(NetworkTrafficMonitor.isTorProcess(pid: 42, name: "tor", knownTorPIDs: []))
        #expect(NetworkTrafficMonitor.isTorProcess(pid: 99, name: "custom", knownTorPIDs: [99]))
        let dirSock = NetworkTrafficMonitor.ExternalSocket(pid: 10, processName: "RegentsCloak", remoteAddress: "1.1.1.1", remotePort: 443, isTor: false)
        let torSock = NetworkTrafficMonitor.ExternalSocket(pid: 11, processName: "tor", remoteAddress: "185.220.101.1", remotePort: 9001, isTor: true)
        #expect(NetworkTrafficMonitor.evaluatePolicy(profileRaw: "localOnly", torState: .off, torBps: 0, directBps: 0, externalSockets: []).0 == .quiet)
        #expect(NetworkTrafficMonitor.evaluatePolicy(profileRaw: "localOnly", torState: .off, torBps: 0, directBps: 256, externalSockets: [dirSock]).0 == .localOnlyLeak)
        #expect(NetworkTrafficMonitor.evaluatePolicy(profileRaw: "anonCloud", torState: .on, torBps: 1024, directBps: 0, externalSockets: [torSock]).0 == .torActive)
        #expect(NetworkTrafficMonitor.evaluatePolicy(profileRaw: "anonCloud", torState: .on, torBps: 1024, directBps: 64, externalSockets: [dirSock]).0 == .torOnlyDirectLeak)
        #expect(NetworkTrafficMonitor.evaluatePolicy(profileRaw: "privateCloud", torState: .off, torBps: 0, directBps: 128, externalSockets: [dirSock]).0 == .directActive)
    }
}
