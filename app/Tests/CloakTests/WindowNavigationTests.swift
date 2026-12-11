import CloakChat
import CloakControl
import CloakFFI
import CloakSupervisor
import Darwin
import Foundation
import Testing
@Suite("Window Navigation, Local Work & Fail-Closed Spend Persistence")
struct WindowNavigationTests {
    @Test("All 6 operational spheres have unique titles, symbols, and shortcut digits")
    func spheresAreUniqueAndOrdered() {
        let spheres = CloakSphere.allCases
        #expect(spheres == [.chat, .local, .cloudAndCredits, .connectedApps, .privateFunds, .localWork])
        #expect(Set(spheres.map(\.railLabel)).count == spheres.count)
        #expect(Set(spheres.map(\.fullTitle)).count == spheres.count)
        #expect(Set(spheres.map(\.symbol)).count == spheres.count)
        #expect(spheres.map(\.shortcutDigit) == [1, 2, 3, 4, 5, 6])
        #expect(CloakSphere.cloudAndCredits.railLabel == "Cloud")
        #expect(CloakSphere.cloudAndCredits.fullTitle == "Cloud AI")
        #expect(CloakSphere.localWork.railLabel == "Work")
        #expect(CloakSphere.localWork.fullTitle == "Local Work")
    }
    @Test("SpendLedger fails closed and rolls back in-memory reservation when ledger path is unwriteable")
    func spendLedgerFailsClosedOnPersistenceError() async throws {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("cloak-spend-ro-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        // Place a regular file as the parent path so init sees no ledger file, then atomic write fails deterministically.
        let blockerFile = dir.appendingPathComponent("not-a-directory")
        try Data("block".utf8).write(to: blockerFile)
        let unwriteableFile = blockerFile.appendingPathComponent("spend-receipts.json")
        let ledger = SpendLedger(file: unwriteableFile)
        let quote = SpendQuote(
            idempotencyKey: "persist-fail-1", service: "Taskmarket", provider: "taskmarket",
            network: .base, expectedChainID: 8453, asset: "USDC", maxMicroUSD: 100_000, leavesThisMac: "test"
        )
        let decision = await ledger.authorize(quote, policy: SpendPolicy(enabled: true))
        guard case .rejected(.persistenceFailed(let reason)) = decision else {
            Issue.record("Expected .rejected(.persistenceFailed), got \(decision)")
            return
        }
        #expect(!reason.isEmpty)
        #expect(await ledger.allReceipts().isEmpty)
        #expect(await ledger.snapshot().reservedMicroUSD == 0)
        // Also verify a failed settle() persistence blocks subsequent authorizations fail-closed.
        let liveDir = dir.appendingPathComponent("live-ro")
        try FileManager.default.createDirectory(at: liveDir, withIntermediateDirectories: true)
        let liveFile = liveDir.appendingPathComponent("spend-receipts.json")
        let liveLedger = SpendLedger(file: liveFile)
        let ok = await liveLedger.authorize(quote, policy: SpendPolicy(enabled: true))
        guard case .approved(let resID) = ok else { Issue.record("Expected initial approval, got \(ok)"); return }
        try FileManager.default.removeItem(at: liveFile)
        try FileManager.default.createDirectory(at: liveFile, withIntermediateDirectories: true)
        await liveLedger.settle(reservationID: resID, actualMicroUSD: 50_000)
        #expect(await liveLedger.persistenceError() != nil)
        let quote2 = SpendQuote(
            idempotencyKey: "persist-fail-2", service: "Taskmarket", provider: "taskmarket",
            network: .base, expectedChainID: 8453, asset: "USDC", maxMicroUSD: 100_000, leavesThisMac: "test"
        )
        let blocked = await liveLedger.authorize(quote2, policy: SpendPolicy(enabled: true))
        guard case .rejected(.persistenceFailed) = blocked else {
            Issue.record("Expected .rejected(.persistenceFailed) after failed settle persist, got \(blocked)")
            return
        }
    }
    @Test("CloakFFI taskmarket.snapshot round-trips with XMTP excluded and default gate closed")
    func taskmarketSnapshotFFIRoundTrip() throws {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("cloak-tm-ffi-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: dir) }
        struct Req: Encodable { let dataDir: String }
        struct Gate: Decodable { let allowed: Bool; let computePolicy: String }
        struct Caps: Decodable { let xmtpEnabled: Bool; let stake: String; let paidBid: String }
        struct Snap: Decodable { let networkGate: Gate; let capabilities: Caps }
        let snap: Snap = try CloakFFI.invoke("taskmarket.snapshot", params: Req(dataDir: dir.path))
        #expect(!snap.networkGate.allowed)
        #expect(snap.networkGate.computePolicy == "localOnly")
        #expect(!snap.capabilities.xmtpEnabled)
        #expect(snap.capabilities.stake == "unsupported")
        #expect(snap.capabilities.paidBid == "unsupported")
    }
    @Test("CloakFFI taskmarket.create_wallet creates vault-sealed checksummed wallet with zero plaintext key")
    func taskmarketCreateWalletVaultSealedZeroPlaintext() throws {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("cloak-tm-wallet-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: dir) }
        struct DirReq: Encodable { let dataDir: String }
        struct ImportReq: Encodable { let dataDir, privateKeyHex: String }
        struct WalletStatus: Decodable { let configured, keyStoredInVault, dedicatedTaskmarketWallet: Bool; let walletAddress: String?; let secretBacking: String }
        struct Snap: Decodable { let walletStatus: WalletStatus }
        let st: WalletStatus = try CloakFFI.invoke("taskmarket.create_wallet", params: DirReq(dataDir: dir.path))
        let addr = try #require(st.walletAddress)
        #expect(st.configured && st.keyStoredInVault && st.dedicatedTaskmarketWallet && !st.secretBacking.isEmpty)
        #expect(addr.hasPrefix("0x") && addr.count == 42 && addr.dropFirst(2).allSatisfy(\.isHexDigit))
        let snap: Snap = try CloakFFI.invoke("taskmarket.snapshot", params: DirReq(dataDir: dir.path))
        #expect(snap.walletStatus.keyStoredInVault && snap.walletStatus.walletAddress == addr)
        let sealURL = dir.appendingPathComponent("taskmarket/wallet.seal")
        #expect(FileManager.default.fileExists(atPath: sealURL.path))
        let knownKey = "11223344556677889900aabbccddeeff11223344556677889900aabbccddeeff"
        let imp: WalletStatus = try CloakFFI.invoke("taskmarket.import_wallet", params: ImportReq(dataDir: dir.path, privateKeyHex: "0x" + knownKey))
        let impAddr = try #require(imp.walletAddress)
        #expect(imp.configured && imp.keyStoredInVault && impAddr.hasPrefix("0x") && impAddr.count == 42 && impAddr != impAddr.lowercased())
        let tmDir = dir.appendingPathComponent("taskmarket")
        for file in (try FileManager.default.contentsOfDirectory(at: tmDir, includingPropertiesForKeys: nil)) {
            if let data = try? Data(contentsOf: file) {
                #expect(!String(decoding: data, as: UTF8.self).lowercased().contains(knownKey))
            }
        }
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
        let squishedCredits = CloakWindowMinSize.clamp(
            width: 120, height: 200,
            minWidth: CloakWindowMinSize.creditsWidth,
            minHeight: CloakWindowMinSize.creditsHeight
        )
        #expect(squishedCredits.width == 600)
        #expect(squishedCredits.height == 520)
        let squishedDarkbloom = CloakWindowMinSize.clamp(
            width: 140, height: 180,
            minWidth: CloakWindowMinSize.darkbloomWidth,
            minHeight: CloakWindowMinSize.darkbloomHeight
        )
        #expect(squishedDarkbloom.width == 520)
        #expect(squishedDarkbloom.height == 560)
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
        #expect(state.chatDrawerOpen)
        state.popOutConversation(threadB)
        let closedActive = state.handleDeletedConversation(threadB)
        #expect(closedActive)
        #expect(state.poppedOutConversationID == nil)
    }
    @Test("Chat always opens with thread view visible and double-clicking Chat rail toggles threads")
    func chatAlwaysOpensThreadsAndDoubleClickToggles() {
        var state = CloakNavigationState()
        var enteredOnClick1 = false
        #expect(state.sphere == .chat && state.chatDrawerOpen)
        // Double-clicking Chat while already on Chat toggles thread drawer closed, then back open.
        state.handleChatRailClick(isDoubleClick: false, enteredChatOnFirstClick: &enteredOnClick1)
        #expect(state.chatDrawerOpen)
        state.handleChatRailClick(isDoubleClick: true, enteredChatOnFirstClick: &enteredOnClick1)
        #expect(!state.chatDrawerOpen)
        state.handleChatRailClick(isDoubleClick: false, enteredChatOnFirstClick: &enteredOnClick1)
        state.handleChatRailClick(isDoubleClick: true, enteredChatOnFirstClick: &enteredOnClick1)
        #expect(state.chatDrawerOpen)
        // Collapse drawer, leave Chat, and return — Chat must ALWAYS re-open with threads visible.
        state.toggleChatDrawer()
        #expect(!state.chatDrawerOpen)
        state.navigate(to: .local)
        state.navigate(to: .chat)
        #expect(state.sphere == .chat && state.chatDrawerOpen)
        // Collapse drawer, leave Chat, and double-click Chat rail — must enter Chat with threads OPEN (never immediately collapse).
        state.toggleChatDrawer()
        #expect(!state.chatDrawerOpen)
        state.navigate(to: .cloudAndCredits)
        state.handleChatRailClick(isDoubleClick: false, enteredChatOnFirstClick: &enteredOnClick1)
        #expect(state.sphere == .chat && state.chatDrawerOpen && enteredOnClick1)
        state.handleChatRailClick(isDoubleClick: true, enteredChatOnFirstClick: &enteredOnClick1)
        #expect(state.sphere == .chat && state.chatDrawerOpen && !enteredOnClick1)
        // Explicit openChat() always reveals the thread drawer even if already on Chat with drawer hidden.
        state.toggleChatDrawer()
        #expect(!state.chatDrawerOpen)
        state.openChat()
        #expect(state.sphere == .chat && state.chatDrawerOpen)
        // Return link back to Chat also opens thread drawer.
        state.toggleChatDrawer()
        state.navigate(to: .cloudAndCredits, returnTo: CloakReturnLink(sphere: .chat, label: "Chat"))
        _ = state.followReturnLink()
        #expect(state.sphere == .chat && state.chatDrawerOpen)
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
        #expect(NetworkTrafficMonitor.evaluatePolicy(profileRaw: "localOnly", torState: .off, torBps: 0, directBps: 4096, externalSockets: [dirSock], provisioningActive: true, offlineSessionEnforced: false).0 == .authorizedProvisioning)
        #expect(NetworkTrafficMonitor.evaluatePolicy(profileRaw: "localOnly", torState: .off, torBps: 0, directBps: 256, externalSockets: [dirSock], provisioningActive: true, offlineSessionEnforced: true).0 == .offlineSessionLeak)
        #expect(NetworkTrafficMonitor.evaluatePolicy(profileRaw: "anonCloud", torState: .on, torBps: 1024, directBps: 0, externalSockets: [torSock]).0 == .torActive)
        #expect(NetworkTrafficMonitor.evaluatePolicy(profileRaw: "anonCloud", torState: .on, torBps: 1024, directBps: 64, externalSockets: [dirSock]).0 == .torOnlyDirectLeak)
        #expect(NetworkTrafficMonitor.evaluatePolicy(profileRaw: "privateCloud", torState: .off, torBps: 0, directBps: 128, externalSockets: [dirSock]).0 == .directActive)
        #expect(NetworkTrafficMonitor.evaluatePolicy(profileRaw: "privateCloud", torState: .off, torBps: 0, directBps: 512, externalSockets: [dirSock], p2pDownloadGrantActive: true).0 == .authorizedP2pTransfer)
        #expect(NetworkTrafficMonitor.evaluatePolicy(profileRaw: "privateCloud", torState: .off, torBps: 0, directBps: 512, externalSockets: [dirSock], p2pSharingGrantActive: true).0 == .authorizedModelSharing)
        #expect(NetworkTrafficMonitor.evaluatePolicy(profileRaw: "localOnly", torState: .off, torBps: 0, directBps: 512, externalSockets: [dirSock], provisioningActive: true, p2pDownloadGrantActive: true).0 == .localOnlyLeak)
        #expect(NetworkTrafficMonitor.evaluatePolicy(profileRaw: "privateCloud", torState: .off, torBps: 0, directBps: 512, externalSockets: [dirSock], offlineSessionEnforced: true, p2pSharingGrantActive: true).0 == .offlineSessionLeak)
    }

    @Test("NetworkTrafficMonitor uses in-process NetworkStatistics without spawning nettop")
    @MainActor
    func networkTelemetryUsesInProcessNStatWithZeroNettopChildren() async throws {
        let monitor = NetworkTrafficMonitor()
        monitor.start {
            NetworkTrafficMonitor.PolicyInput(profileRaw: "localOnly", cloudTorRunning: false, cloudTorStarting: false, walletTorRunning: false, walletTorStarting: false, knownTorPIDs: [])
        }
        defer { monitor.stop() }
        // The first sample lands a second after start; on a busy Mac it can take several more.
        for _ in 0..<200 where !monitor.snapshot.watcherActive { try await Task.sleep(for: .milliseconds(100)) }
        #expect(monitor.snapshot.watcherActive)
        #expect(monitor.snapshot.backend.contains("in-process"))
        #expect(!monitor.snapshot.backend.contains("nettop"))
        // Verify zero child /usr/bin/nettop processes were spawned under this process.
        let needed = proc_listchildpids(getpid(), nil, 0)
        var pids = [pid_t](repeating: 0, count: max(Int(needed) + 16, 16))
        let count = pids.withUnsafeMutableBytes { proc_listchildpids(getpid(), $0.baseAddress, Int32($0.count)) }
        for pid in pids.prefix(max(0, Int(count))) where pid > 0 {
            var buf = [UInt8](repeating: 0, count: 4 * Int(MAXPATHLEN))
            let len = proc_pidpath(pid, &buf, UInt32(buf.count))
            if len > 0 {
                let path = String(decoding: buf.prefix(Int(len)), as: UTF8.self)
                #expect(!path.hasSuffix("/nettop"), "NetworkTrafficMonitor must never spawn /usr/bin/nettop")
            }
        }
    }

    @Test("Modal outside-click guard closes idle sheets, blocks while editing/IME/busy, and cleans up tokens")
    func modalOutsideClickAndEditingGuardStateMachine() {
        var guardState = CloakModalDismissGuardState()
        let sheetID = 42
        let parent = CloakModalDismissGuardState.Rect(x: 0, y: 0, width: 1080, height: 680)
        let sheet = CloakModalDismissGuardState.Rect(x: 160, y: 80, width: 760, height: 520)

        // Idle outside click on parent backdrop dismisses the top sheet.
        #expect(CloakModalDismissGuardState.evaluateOutsideClick(
            clickX: 40, clickY: 300, topSheetFrame: sheet, clickedWindowFrame: parent,
            isAncestorOfTopSheet: true, isEligibleSwiftUISheet: true,
            hasInteractiveChildPopover: false, isTopLeftTrafficLight: false,
            isEditingOrBusy: guardState.isEditingOrBusy(sheetID: sheetID)
        ) == .dismissTopSheet)

        // Clicking inside the sheet, on a child popover, on traffic lights, or on a non-ancestor is ignored.
        #expect(CloakModalDismissGuardState.evaluateOutsideClick(
            clickX: 400, clickY: 300, topSheetFrame: sheet, clickedWindowFrame: parent,
            isAncestorOfTopSheet: true, isEligibleSwiftUISheet: true,
            hasInteractiveChildPopover: false, isTopLeftTrafficLight: false, isEditingOrBusy: false
        ) == .ignore)
        #expect(CloakModalDismissGuardState.evaluateOutsideClick(
            clickX: 40, clickY: 300, topSheetFrame: sheet, clickedWindowFrame: parent,
            isAncestorOfTopSheet: true, isEligibleSwiftUISheet: true,
            hasInteractiveChildPopover: true, isTopLeftTrafficLight: false, isEditingOrBusy: false
        ) == .ignore)
        #expect(CloakModalDismissGuardState.evaluateOutsideClick(
            clickX: 20, clickY: 660, topSheetFrame: sheet, clickedWindowFrame: parent,
            isAncestorOfTopSheet: true, isEligibleSwiftUISheet: true,
            hasInteractiveChildPopover: false, isTopLeftTrafficLight: true, isEditingOrBusy: false
        ) == .ignore)

        // Pre-filled baseline text does NOT block until actually edited; typing blocks; reverting unblocks.
        guardState.recordBaselineIfNeeded(sheetID: sheetID, controlID: 101, value: "https://openface.co")
        #expect(!guardState.isEditingOrBusy(sheetID: sheetID))
        guardState.updateTextValue(sheetID: sheetID, controlID: 101, value: "https://custom.mirror")
        #expect(guardState.isEditingOrBusy(sheetID: sheetID))
        #expect(CloakModalDismissGuardState.evaluateOutsideClick(
            clickX: 40, clickY: 300, topSheetFrame: sheet, clickedWindowFrame: parent,
            isAncestorOfTopSheet: true, isEligibleSwiftUISheet: true,
            hasInteractiveChildPopover: false, isTopLeftTrafficLight: false,
            isEditingOrBusy: guardState.isEditingOrBusy(sheetID: sheetID)
        ) == .blockedByEditing)
        guardState.updateTextValue(sheetID: sheetID, controlID: 101, value: "https://openface.co")
        #expect(!guardState.isEditingOrBusy(sheetID: sheetID))

        // Explicit token locks (e.g. multiple subviews inside Funds) compose cleanly and release on disappear.
        let tokA = UUID(), tokB = UUID()
        guardState.setExplicitGuard(sheetID: sheetID, token: tokA, isEditing: true)
        guardState.setExplicitGuard(sheetID: sheetID, token: tokB, isEditing: true)
        guardState.removeExplicitGuard(sheetID: sheetID, token: tokA)
        #expect(guardState.isEditingOrBusy(sheetID: sheetID))
        guardState.removeExplicitGuard(sheetID: sheetID, token: tokB)
        #expect(!guardState.isEditingOrBusy(sheetID: sheetID))

        // Active IME composition blocks until cleared; clearSheet purges all state.
        guardState.setIMEActive(sheetID: sheetID, active: true)
        #expect(guardState.isEditingOrBusy(sheetID: sheetID))
        guardState.clearSheet(sheetID)
        #expect(!guardState.isEditingOrBusy(sheetID: sheetID))
    }

    @Test("Break-UI modal model contracts: live notes spacing, lossless USD parsing, diff cap, ETA rollup, zero-savings")
    func breakUIModalModelRegressionContracts() throws {
        // #1: live ProjectProfile note clamping preserves trailing space & newline; Save trims & enforces caps.
        #expect(ProjectProfile.clampLength("Sam ", limit: ProjectProfile.localNotesLimit) == "Sam ")
        #expect(ProjectProfile.clampLength("Line 1\n", limit: ProjectProfile.localNotesLimit) == "Line 1\n")
        #expect(ProjectProfile.clampLength(String(repeating: "a", count: 2_000), limit: ProjectProfile.localNotesLimit).count == ProjectProfile.localNotesLimit)
        let prof = ProjectProfile(name: String(repeating: "x", count: 300), doorModelOverride: String(repeating: "m", count: 300), localNotes: "  hello \n")
        #expect(prof.name.count == ProjectProfile.nameLimit)
        #expect(prof.doorModelOverride.count == ProjectProfile.doorModelOverrideLimit)
        #expect(prof.localNotes == "hello")

        // #2: ArcUSDC preserves sub-cent $0.005 without rounding to $0.01 and rejects European comma decimal "1,50".
        #expect(ArcUSDC(microUnits: 5_000).plainUSDString == "0.005")
        #expect(ArcUSDC(microUnits: 1_250_000).plainUSDString == "1.25")
        #expect(ArcUSDC.parseUSD("1,50") == nil)
        #expect(ArcUSDC.parseUSD("1,250.50")?.microUnits == 1_250_500_000)

        // #53: WordDiff skips O(N*M) Myers diff above 2,000 words.
        let huge = Array(repeating: "word", count: WordDiff.maxDiffWords + 1).joined(separator: " ")
        let diff = WordDiff(original: huge, reworded: huge + " extra")
        #expect(diff.tooLargeForDiff)
        #expect(diff.removed.isEmpty && diff.added.isEmpty)

        // #56: SurplusTurnReceipt omits "(-0%)" when list == buyer.
        let equalReceipt = SurplusTurnReceipt(requestID: nil, servedBy: nil, providerFamily: nil, privacyLevel: nil, attempts: nil, routingDecisionMs: nil, buyerCostMicro: 1_000, listCostMicro: 1_000, adaptedParams: nil, paymentTxHash: nil, modelRequested: "m", timestamp: .now)
        #expect(equalReceipt.savingsPercent == nil)

        // #57: RelayBridgeQuote rolls seconds into minutes and hours.
        func makeQuote(_ seconds: UInt64) throws -> RelayBridgeQuote {
            let json = #"{"requestId":"r","originChainId":8453,"destinationChainId":1,"executionKind":"depositAddress","amountInAtomic":"0","amountInFormatted":"0","amountInSymbol":"USDC","amountInUsd":"0","amountOutFormatted":"0","amountOutSymbol":"USDC","amountOutUsd":"0","relayerFeeUsd":"0","gasFeeUsd":"0","timeEstimateSeconds":\#(seconds)}"#
            return try JSONDecoder().decode(RelayBridgeQuote.self, from: Data(json.utf8))
        }
        #expect(try makeQuote(1_284).formattedETA == "~21 min")
        #expect(try makeQuote(3_660).formattedETA == "~1 hr 1 min")
    }
}
