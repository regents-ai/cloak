import CloakControl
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
}
