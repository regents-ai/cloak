import AppKit
import CloakChat
import CloakControl
import CryptoKit
import Foundation
import QuartzCore

/// Isolated dev-only micro-benchmark runner triggered strictly when `Places.isDev`
/// is true and `CLOAK_PERF_BENCH_OUT` points to an output JSON path.
@MainActor
enum PerfBench {
    static var outputPath: String? {
        guard Places.isDev, let raw = ProcessInfo.processInfo.environment["CLOAK_PERF_BENCH_OUT"], !raw.isEmpty else { return nil }
        return raw
    }

    static var isActive: Bool { outputPath != nil }
    static var launchCodeBeginMs: Double = 0
    static var menuBarReadyMs: Double = 0

    static func runIfRequested(delegate: AppDelegate) {
        guard let path = outputPath else { return }
        Task { @MainActor in
            let metrics = await execute(delegate: delegate)
            do {
                let data = try JSONSerialization.data(withJSONObject: metrics, options: [.prettyPrinted, .sortedKeys])
                try data.write(to: URL(fileURLWithPath: path), options: .atomic)
            } catch {
                fputs("PerfBench failed to write \(path): \(error)\n", stderr)
            }
            exit(0)
        }
    }

    private static func measureDrawn(_ action: @MainActor () -> Void) async -> Double {
        let clock = ContinuousClock(), start = clock.now
        action()
        CATransaction.flush()
        await withCheckedContinuation { (c: CheckedContinuation<Void, Never>) in
            DispatchQueue.main.async { CATransaction.flush(); DispatchQueue.main.async { c.resume() } }
        }
        let elapsed = clock.now - start
        return Double(elapsed.components.seconds) * 1000.0 + Double(elapsed.components.attoseconds) / 1e15
    }

    private static func settle() async { try? await Task.sleep(for: .milliseconds(40)) }

    private static func record(_ key: String, into results: inout [String: Double], _ action: @MainActor () -> Void) async {
        results[key] = await measureDrawn(action)
        await settle()
    }

    private static func makeHeavyConversation(titlePrefix: String, mode: Chat.Kind, turns: Int = 50) -> Conversation {
        var conversation = Conversation()
        switch mode {
        case .llama: conversation.llama = true
        case .near: conversation.near = true
        case .token: conversation.token = true
        case .v: break
        }
        for i in 1...turns {
            let reworded = mode == .v ? "\(titlePrefix) inquiry #\(i): compare privacy guarantees, budget limits, and response latency across modules." : nil
            var turn = Turn(
                original: "\(titlePrefix) message #\(i): compare the local privacy guarantee, token budget, and streaming latency when handling `sk-example-token-\(i)` across modules.",
                reworded: reworded)
            turn.answer = """
            ### Answer \(i)

            Here is a concise breakdown for turn **\(i)** with inline math \\(E = mc^2 + \\alpha_{i}\\) and `inline_code_\(i)`:

            - First point covering local-first isolation and zero outbound leakage.
            - Second point with a link label [Regents Docs](https://regents.sh/docs/cloak).

            ```swift
            func frameBudget(hz: Double) -> Double {
                1000.0 / hz // 8.33ms at 120Hz
            }
            ```
            """
            conversation.turns.append(turn)
        }
        return conversation
    }

    private static func execute(delegate: AppDelegate) async -> [String: Any] {
        var results: [String: Double] = [
            "launch_code_begin_ms": (launchCodeBeginMs * 100).rounded() / 100,
            "menu_bar_ready_ms": (menuBarReadyMs * 100).rounded() / 100,
            "launch_cloak_share_ms": ((menuBarReadyMs - launchCodeBeginMs) * 100).rounded() / 100,
        ]
        let benchDir = FileManager.default.temporaryDirectory.appending(path: "cloak-perf-chats-\(UUID().uuidString)", directoryHint: .isDirectory)
        try? FileManager.default.createDirectory(at: benchDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: benchDir) }

        await record("chat_first_open_ms", into: &results) { delegate.showChat() }

        let chat = delegate.conversations
        let emptyA = Conversation(), emptyB = Conversation()
        let heavyLocalA = makeHeavyConversation(titlePrefix: "Local Architecture", mode: .llama, turns: 50)
        let heavyLocalB = makeHeavyConversation(titlePrefix: "Local Security", mode: .llama, turns: 50)
        let heavyCloud = makeHeavyConversation(titlePrefix: "Rewritten Audit", mode: .v, turns: 30)
        var seeded: [Conversation] = [emptyA, emptyB, heavyLocalA, heavyLocalB, heavyCloud]
        for idx in 1...25 { seeded.append(makeHeavyConversation(titlePrefix: "Sidebar Thread \(idx)", mode: .llama, turns: 6)) }
        chat.settings.savedChats = false
        chat.access = .open(ConversationStore(folder: benchDir, key: SymmetricKey(size: .bits256)))
        chat.conversations = seeded; chat.selection = emptyA.id
        await settle()

        await record("chat_switch_empty_ms", into: &results) { chat.selection = emptyB.id }
        await record("chat_switch_50turns_local_a_ms", into: &results) { chat.selection = heavyLocalA.id }
        await record("chat_switch_50turns_local_b_ms", into: &results) { chat.selection = heavyLocalB.id }
        await record("chat_switch_30turns_worddiff_ms", into: &results) { chat.selection = heavyCloud.id }

        chat.selection = emptyA.id; await settle()
        await record("chat_mode_switch_near_ms", into: &results) { chat.selectMode(.near) }
        await record("chat_mode_switch_local_ms", into: &results) { chat.selectMode(.llama) }

        var convCopy = Conversation(); convCopy.llama = true
        let streamTurn = Turn(original: "Stream performance benchmark prompt", reworded: nil)
        convCopy.turns.append(streamTurn)
        chat.conversations.insert(convCopy, at: 0); chat.selection = convCopy.id; await settle()
        chat.answering[convCopy.id] = Chat.Answering(turn: streamTurn.id, started: .now, stage: .answering, didColdStart: false, partial: "", task: Task<Void, Never> {})
        var accumulated = "", maxTokenMs = 0.0, totalTokenMs = 0.0
        let sampleChunk = "Fast 120fps streaming token with `code` and **bold** text across paragraphs.\n\n"
        for step in 1...40 {
            accumulated += "\(step). \(sampleChunk)"
            let dt = await measureDrawn { chat.answering[convCopy.id]?.partial = accumulated }
            maxTokenMs = max(maxTokenMs, dt); totalTokenMs += dt
        }
        chat.answering[convCopy.id] = nil
        results["chat_stream_40steps_avg_ms"] = totalTokenMs / 40.0
        results["chat_stream_40steps_max_ms"] = maxTokenMs
        await settle()

        NSApp.windows.first { $0.title == "Chat" }?.close(); await settle()
        await record("chat_reopen_ms", into: &results) { delegate.showChat() }
        await record("settings_first_open_ms", into: &results) { delegate.showSettings() }

        await record("settings_pane_llama_cold_ms", into: &results) { delegate.settingsSelection.pane = .llama }
        await record("settings_pane_cloud_cold_ms", into: &results) { delegate.settingsSelection.pane = .privateCloud }
        await record("settings_pane_apps_cold_ms", into: &results) { delegate.settingsSelection.pane = .connectedApps }
        #if DARKBLOOM
        await record("settings_pane_darkbloom_cold_ms", into: &results) {
            delegate.settingsSelection.pane = .general; delegate.settingsSelection.generalTab = .darkbloom
        }
        #endif
        await record("settings_pane_general_warm_ms", into: &results) { delegate.settingsSelection.pane = .general }
        await record("settings_pane_llama_warm_ms", into: &results) { delegate.settingsSelection.pane = .llama }
        await record("settings_pane_apps_warm_ms", into: &results) { delegate.settingsSelection.pane = .connectedApps }

        delegate.settingsSelection.pane = .general; await settle()
        await record("general_tab_status_cold_ms", into: &results) { delegate.settingsSelection.generalTab = .status }
        await record("general_tab_advanced_cold_ms", into: &results) { delegate.settingsSelection.generalTab = .advanced }
        await record("general_tab_feedback_cold_ms", into: &results) { delegate.settingsSelection.generalTab = .feedback }
        await record("general_tab_preferences_warm_ms", into: &results) { delegate.settingsSelection.generalTab = .preferences }
        await record("general_tab_status_warm_ms", into: &results) { delegate.settingsSelection.generalTab = .status }

        delegate.settingsSelection.pane = .llama; await settle()
        await record("local_tab_voice_cold_ms", into: &results) { delegate.settingsSelection.localTab = .voiceNotes }
        await record("local_tab_access_cold_ms", into: &results) { delegate.settingsSelection.localTab = .localAccess }
        await record("local_tab_projects_cold_ms", into: &results) { delegate.settingsSelection.localTab = .projects }
        await record("local_tab_offline_cold_ms", into: &results) { delegate.settingsSelection.localTab = .offlineData }
        await record("local_tab_models_warm_ms", into: &results) { delegate.settingsSelection.localTab = .models }

        NSApp.windows.first { $0.title == "Settings" }?.close(); await settle()
        await record("settings_reopen_ms", into: &results) { delegate.showSettings() }

        await record("workspace_first_open_ms", into: &results) { delegate.showLocalWorkspace() }
        NSApp.windows.first { $0.title == "Library" || $0.title == "Local AI & Data" }?.close(); await settle()
        await record("workspace_reopen_ms", into: &results) { delegate.showLocalWorkspace() }

        await record("quickbar_first_open_ms", into: &results) { delegate.toggleQuickBar() }
        delegate.toggleQuickBar(); await settle()
        await record("quickbar_reopen_ms", into: &results) { delegate.toggleQuickBar() }
        delegate.toggleQuickBar()

        return results.mapValues { ($0 * 100).rounded() / 100 }
    }
}
