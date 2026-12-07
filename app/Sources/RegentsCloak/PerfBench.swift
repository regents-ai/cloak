import AppKit
import CloakChat
import CloakControl
import CryptoKit
import Foundation
import QuartzCore

/// Isolated dev-only micro-benchmark runner triggered strictly when
/// `Places.isDev` is true and `CLOAK_PERF_BENCH_OUT` points to an output JSON path.
/// Measures real wall-clock main-thread + AppKit layout + Core Animation display
/// latency across cold launch, window opens, Settings panes/tabs, Local AI & Data,
/// Quick Bar, empty & 50-turn rich chat switches, and 60-token streaming hitches.
@MainActor
enum PerfBench {
    static var outputPath: String? {
        guard Places.isDev else { return nil }
        guard let raw = ProcessInfo.processInfo.environment["CLOAK_PERF_BENCH_OUT"], !raw.isEmpty else {
            return nil
        }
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
            // Terminate directly so we don't block on background shutdown timers.
            exit(0)
        }
    }

    /// Runs `action` synchronously on the main actor and measures elapsed ms until
    /// layout + Core Animation commit complete (two main-queue turns after `CATransaction.flush()`,
    /// matching `Speed.untilDrawn` plus real Core Animation commit).
    private static func measureDrawn(_ action: @MainActor () -> Void) async -> Double {
        let clock = ContinuousClock()
        let start = clock.now
        action()
        CATransaction.flush()
        await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
            DispatchQueue.main.async {
                CATransaction.flush()
                DispatchQueue.main.async {
                    continuation.resume()
                }
            }
        }
        let elapsed = clock.now - start
        return Double(elapsed.components.seconds) * 1000.0 + Double(elapsed.components.attoseconds) / 1e15
    }

    private static func settle() async {
        try? await Task.sleep(for: .milliseconds(40))
    }

    /// Builds a realistic 50-turn rich conversation (Markdown headings, lists, code, LaTeX, WordDiff).
    private static func makeHeavyConversation(titlePrefix: String, mode: Chat.Kind, turns: Int = 50) -> Conversation {
        var conversation = Conversation()
        switch mode {
        case .llama: conversation.llama = true
        case .near: conversation.near = true
        case .token: conversation.token = true
        case .v: break
        }
        for i in 1...turns {
            let reworded = mode == .v
                ? "\(titlePrefix) inquiry #\(i): compare privacy guarantees, budget limits, and response latency across modules."
                : nil
            var turn = Turn(
                original: "\(titlePrefix) message #\(i): compare the local privacy guarantee, token budget, and streaming latency when handling `sk-example-token-\(i)` across modules.",
                reworded: reworded
            )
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
        var results: [String: Double] = [:]
        results["launch_code_begin_ms"] = (launchCodeBeginMs * 100).rounded() / 100
        results["menu_bar_ready_ms"] = (menuBarReadyMs * 100).rounded() / 100
        results["launch_cloak_share_ms"] = ((menuBarReadyMs - launchCodeBeginMs) * 100).rounded() / 100

        // Seed an in-memory ephemeral ConversationStore in /tmp (zero Keychain touches!)
        let benchDir = FileManager.default.temporaryDirectory
            .appending(path: "cloak-perf-chats-\(UUID().uuidString)", directoryHint: .isDirectory)
        try? FileManager.default.createDirectory(at: benchDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: benchDir) }

        // 1. Cold open Chat window (measures full AppWindow + Chat creation + first draw)
        results["chat_first_open_ms"] = await measureDrawn {
            delegate.showChat()
        }
        await settle()

        // Open the in-memory store with 30 threads (including two 50-turn rich threads + two empty threads)
        let chat = delegate.conversations
        let ephemeralStore = ConversationStore(folder: benchDir, key: SymmetricKey(size: .bits256))
        let emptyA = Conversation()
        let emptyB = Conversation()
        let heavyLocalA = makeHeavyConversation(titlePrefix: "Local Architecture", mode: .llama, turns: 50)
        let heavyLocalB = makeHeavyConversation(titlePrefix: "Local Security", mode: .llama, turns: 50)
        let heavyCloud = makeHeavyConversation(titlePrefix: "Rewritten Audit", mode: .v, turns: 30)
        var seeded: [Conversation] = [emptyA, emptyB, heavyLocalA, heavyLocalB, heavyCloud]
        for idx in 1...25 {
            seeded.append(makeHeavyConversation(titlePrefix: "Sidebar Thread \(idx)", mode: .llama, turns: 6))
        }
        chat.settings.savedChats = false
        chat.access = .open(ephemeralStore)
        chat.conversations = seeded
        chat.selection = emptyA.id
        await settle()

        // 2. Chat switches (empty -> empty, empty -> 50-turn, 50-turn -> 50-turn, 50-turn -> 30-turn WordDiff)
        results["chat_switch_empty_ms"] = await measureDrawn {
            chat.selection = emptyB.id
        }
        await settle()

        results["chat_switch_50turns_local_a_ms"] = await measureDrawn {
            chat.selection = heavyLocalA.id
        }
        await settle()

        results["chat_switch_50turns_local_b_ms"] = await measureDrawn {
            chat.selection = heavyLocalB.id
        }
        await settle()

        results["chat_switch_30turns_worddiff_ms"] = await measureDrawn {
            chat.selection = heavyCloud.id
        }
        await settle()

        // 3. Mode switch on empty chat
        chat.selection = emptyA.id
        await settle()
        results["chat_mode_switch_near_ms"] = await measureDrawn {
            chat.selectMode(.near)
        }
        await settle()
        results["chat_mode_switch_local_ms"] = await measureDrawn {
            chat.selectMode(.llama)
        }
        await settle()

        // 4. Streaming 40 chunks into active local turn: measure average & max frame time
        var convCopy = Conversation()
        convCopy.llama = true
        let streamTurn = Turn(original: "Stream performance benchmark prompt", reworded: nil)
        convCopy.turns.append(streamTurn)
        chat.conversations.insert(convCopy, at: 0)
        chat.selection = convCopy.id
        await settle()
        let dummyTask = Task<Void, Never> {}
        chat.answering[convCopy.id] = Chat.Answering(
            turn: streamTurn.id, started: .now, stage: .answering, didColdStart: false, partial: "", task: dummyTask
        )
        var accumulated = ""
        var maxTokenMs = 0.0
        var totalTokenMs = 0.0
        let sampleChunk = "Fast 120fps streaming token with `code` and **bold** text across paragraphs.\n\n"
        for step in 1...40 {
            accumulated += "\(step). \(sampleChunk)"
            let dt = await measureDrawn {
                chat.answering[convCopy.id]?.partial = accumulated
            }
            maxTokenMs = max(maxTokenMs, dt)
            totalTokenMs += dt
        }
        chat.answering[convCopy.id] = nil
        results["chat_stream_40steps_avg_ms"] = totalTokenMs / 40.0
        results["chat_stream_40steps_max_ms"] = maxTokenMs
        await settle()

        // Close & reopen Chat
        NSApp.windows.first(where: { $0.title == "Chat" })?.close()
        await settle()
        results["chat_reopen_ms"] = await measureDrawn {
            delegate.showChat()
        }
        await settle()

        // 5. Cold open Settings window (General → Preferences)
        results["settings_first_open_ms"] = await measureDrawn {
            delegate.showSettings()
        }
        await settle()

        // 6. Settings sidebar pane switches (cold first visits)
        results["settings_pane_llama_cold_ms"] = await measureDrawn {
            delegate.settingsSelection.pane = .llama
        }
        await settle()

        results["settings_pane_cloud_cold_ms"] = await measureDrawn {
            delegate.settingsSelection.pane = .privateCloud
        }
        await settle()

        results["settings_pane_apps_cold_ms"] = await measureDrawn {
            delegate.settingsSelection.pane = .connectedApps
        }
        await settle()

        #if DARKBLOOM
        results["settings_pane_darkbloom_cold_ms"] = await measureDrawn {
            delegate.settingsSelection.pane = .general
            delegate.settingsSelection.generalTab = .darkbloom
        }
        await settle()
        #endif

        // Warm switches back between Settings panes
        results["settings_pane_general_warm_ms"] = await measureDrawn {
            delegate.settingsSelection.pane = .general
        }
        await settle()

        results["settings_pane_llama_warm_ms"] = await measureDrawn {
            delegate.settingsSelection.pane = .llama
        }
        await settle()

        results["settings_pane_apps_warm_ms"] = await measureDrawn {
            delegate.settingsSelection.pane = .connectedApps
        }
        await settle()

        // 7. Settings General sub-tabs (cold + warm)
        delegate.settingsSelection.pane = .general
        await settle()
        results["general_tab_status_cold_ms"] = await measureDrawn {
            delegate.settingsSelection.generalTab = .status
        }
        await settle()
        results["general_tab_advanced_cold_ms"] = await measureDrawn {
            delegate.settingsSelection.generalTab = .advanced
        }
        await settle()
        results["general_tab_feedback_cold_ms"] = await measureDrawn {
            delegate.settingsSelection.generalTab = .feedback
        }
        await settle()
        results["general_tab_preferences_warm_ms"] = await measureDrawn {
            delegate.settingsSelection.generalTab = .preferences
        }
        await settle()
        results["general_tab_status_warm_ms"] = await measureDrawn {
            delegate.settingsSelection.generalTab = .status
        }
        await settle()

        // 8. Settings Local Models sub-tabs (cold + warm)
        delegate.settingsSelection.pane = .llama
        await settle()
        results["local_tab_voice_cold_ms"] = await measureDrawn {
            delegate.settingsSelection.localTab = .voiceNotes
        }
        await settle()
        results["local_tab_access_cold_ms"] = await measureDrawn {
            delegate.settingsSelection.localTab = .localAccess
        }
        await settle()
        results["local_tab_projects_cold_ms"] = await measureDrawn {
            delegate.settingsSelection.localTab = .projects
        }
        await settle()
        results["local_tab_offline_cold_ms"] = await measureDrawn {
            delegate.settingsSelection.localTab = .offlineData
        }
        await settle()
        results["local_tab_models_warm_ms"] = await measureDrawn {
            delegate.settingsSelection.localTab = .models
        }
        await settle()

        // Close & reopen Settings
        NSApp.windows.first(where: { $0.title == "Settings" })?.close()
        await settle()
        results["settings_reopen_ms"] = await measureDrawn {
            delegate.showSettings()
        }
        await settle()

        // 9. Local AI & Data window cold open + reopen
        results["workspace_first_open_ms"] = await measureDrawn {
            delegate.showLocalWorkspace()
        }
        await settle()
        NSApp.windows.first(where: { $0.title == "Local AI & Data" })?.close()
        await settle()
        results["workspace_reopen_ms"] = await measureDrawn {
            delegate.showLocalWorkspace()
        }
        await settle()

        // 10. Quick Bar toggle (first open + reopen)
        results["quickbar_first_open_ms"] = await measureDrawn {
            delegate.toggleQuickBar()
        }
        await settle()
        delegate.toggleQuickBar()
        await settle()
        results["quickbar_reopen_ms"] = await measureDrawn {
            delegate.toggleQuickBar()
        }
        await settle()
        delegate.toggleQuickBar()

        // Round all values to 2 decimals for clean JSON comparison
        var rounded: [String: Any] = [:]
        for (k, v) in results {
            rounded[k] = (v * 100).rounded() / 100
        }
        return rounded
    }
}
