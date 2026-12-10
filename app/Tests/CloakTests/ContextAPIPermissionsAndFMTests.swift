import CloakChat
import CloakControl
import CloakDoor
import CloakSupervisor
import CryptoKit
import Foundation
import FoundationModels
import Synchronization
import Testing
@Suite("Personal Permission Center, Local Context API (REST & MCP), and Apple FoundationModels")
struct ContextAPIPermissionsAndFMTests {
    // MARK: - Personal Permission Center
    @Test("PermissionCenter fails closed by default, enforces single-use, 1-hour expiry, revocation, and hard-blocked scopes")
    @MainActor
    func permissionCenterEnforcementLifecycle() async throws {
        let root = FileManager.default.temporaryDirectory.appending(path: "cloak-perm-test-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }
        let clock = Mutex(Date(timeIntervalSince1970: 1_750_000_000))
        let center = PermissionCenter(folder: root, now: { clock.withLock { $0 } })
        let appID = UUID()
        // 1. Fail-closed with no interactive prompt and no active grant.
        let deniedNoGrant = await center.authorize(appID: appID, appName: "Claude Code", scope: .readLibraryFiles, endpoint: "/v1/context/search", purpose: "Prepare weekly report")
        if case .denied(let code, _) = deniedNoGrant { #expect(code == "permission_denied") } else { Issue.record("Expected fail-closed denial without grant") }
        // 2. Hard-blocked boundaries can never be granted or authorized.
        let attemptedBadGrant = center.grant(appID: appID, appName: "Claude Code", scopes: [.readFinancialInfo, .externalPublication], duration: .untilRevoked)
        #expect(attemptedBadGrant.scopes.isEmpty); #expect(center.grants.isEmpty)
        let deniedFinancial = await center.authorize(appID: appID, appName: "Claude Code", scope: .readFinancialInfo, endpoint: "/v1/context/financial", purpose: "Read wallet balances")
        if case .denied(let code, _) = deniedFinancial { #expect(code == "permission_forbidden") } else { Issue.record("Expected hard-blocked denial for financial scope") }
        // 3. Single-use interactive approval (`Allow once`) succeeds once and cannot be replayed.
        var promptCalls = 0
        center.onRequestPermission = { prompt in
            promptCalls += 1
            #expect(prompt.appName == "Claude Code"); #expect(prompt.blockedBoundaries.contains(.readFinancialInfo)); #expect(prompt.blockedBoundaries.contains(.externalPublication))
            return promptCalls == 1 ? .allowOnce(categories: [.howIWork]) : .deny
        }
        let onceAllowed = await center.authorize(appID: appID, appName: "Claude Code", scope: .readAIProfile, endpoint: "/v1/context/profile", purpose: "Tailor code review style", requestedCategories: [.howIWork, .aboutMe])
        if case .allowed(let grant) = onceAllowed { #expect(grant.duration == .once); #expect(grant.allowedProfileCategories == [.howIWork]) } else { Issue.record("Expected single-use approval to allow first request") }
        let secondAttempt = await center.authorize(appID: appID, appName: "Claude Code", scope: .readAIProfile, endpoint: "/v1/context/profile", purpose: "Second attempt")
        if case .denied(let code, _) = secondAttempt { #expect(code == "permission_denied") } else { Issue.record("Expected second request after Allow once to re-prompt and be denied") }
        #expect(promptCalls == 2)
        // 4. 1-hour grant succeeds for repeated calls, then expires deterministically at +3601s.
        center.onRequestPermission = { _ in .allowForOneHour(categories: Set(AIProfileCategory.allCases)) }
        let hourFirst = await center.authorize(appID: appID, appName: "Claude Code", scope: .readLibraryFiles, endpoint: "/v1/context/search", purpose: "Check renewal notices")
        guard case .allowed(let hourGrant) = hourFirst else { Issue.record("Expected 1-hour approval"); return }
        #expect(hourGrant.duration == .oneHour)
        center.onRequestPermission = nil
        let hourSecond = await center.authorize(appID: appID, appName: "Claude Code", scope: .readLibraryFiles, endpoint: "/v1/context/search", purpose: "Follow-up search")
        if case .allowed = hourSecond {} else { Issue.record("Expected active 1-hour grant to authorize follow-up request") }
        clock.withLock { $0 = $0.addingTimeInterval(3_601) }
        let afterExpiry = await center.authorize(appID: appID, appName: "Claude Code", scope: .readLibraryFiles, endpoint: "/v1/context/search", purpose: "Expired check")
        if case .denied = afterExpiry {} else { Issue.record("Expected expired 1-hour grant to fail closed") }
        // 5. Persistent grant survives disk reload and stops immediately on revoke.
        let persistent = center.grant(appID: appID, appName: "Claude Code", scopes: [.readProjects], purpose: "Project status", duration: .untilRevoked)
        #expect(FileManager.default.fileExists(atPath: root.appending(path: ".metadata_never_index").path))
        let reloaded = PermissionCenter(folder: root, now: { clock.withLock { $0 } })
        #expect(reloaded.activeGrants(for: appID).contains { $0.id == persistent.id })
        reloaded.revoke(grantID: persistent.id)
        let afterRevoke = await reloaded.authorize(appID: appID, appName: "Claude Code", scope: .readProjects, endpoint: "/v1/context/projects", purpose: "After revoke")
        if case .denied = afterRevoke {} else { Issue.record("Expected revoked grant to fail closed immediately") }
    }
    // MARK: - Live Loopback Context API (REST + Streamable HTTP MCP over Door)
    @Test("Door serves authenticated Local Context API REST and MCP endpoints under PermissionCenter enforcement")
    @MainActor
    func liveDoorContextAPIRESTAndMCPEndToEnd() async throws {
        let root = FileManager.default.temporaryDirectory.appending(path: "cloak-ctx-api-\(UUID().uuidString)")
        let docsDir = root.appending(path: "Contracts", directoryHint: .isDirectory), permDir = root.appending(path: "permissions", directoryHint: .isDirectory)
        let agentsFile = root.appending(path: "agents"), walletDir = root.appending(path: "wallet", directoryHint: .isDirectory), ragDB = root.appending(path: "rag.sqlite")
        try FileManager.default.createDirectory(at: docsDir, withIntermediateDirectories: true)
        try FileManager.default.createDirectory(at: walletDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }
        try "# Office Lease\nMonthly rent is $2,800 due on the 1st of each month.\nAutomatic renewal requires 60 days written notice of nonrenewal.\n".write(to: docsDir.appending(path: "lease.md"), atomically: true, encoding: .utf8)
        try "STRIPE_SECRET=sk_live_never_return_this\n".write(to: docsDir.appending(path: ".env"), atomically: true, encoding: .utf8)
        let rag = LocalFolderRAGIndex(databaseURL: ragDB); _ = rag.indexReport(folders: [docsDir.path])
        let profile = PortableAIProfile(items: [
            AIProfileItem(category: .howIWork, text: "Uses Swift 6 value types and strict concurrency.", reviewState: .approved),
            AIProfileItem(category: .aboutMe, text: "Lives in the Pacific timezone.", reviewState: .approved),
            AIProfileItem(category: .howIWork, text: "Unreviewed pending candidate.", reviewState: .pending),
            AIProfileItem(category: .howIWork, text: "Dismissed candidate.", reviewState: .dismissed),
        ])
        let project = ProjectProfile(name: "Regents Launch", approvedFolders: [docsDir.path], privateTerms: "TopSecretPartnerCodename", route: .local, localNotes: "Focus on local-first ownership and zero silent cloud uploads.")
        let sealingKey = SymmetricKey(size: .bits256), permCenter = PermissionCenter(folder: permDir)
        let snapshot = LocalContextSnapshot(approvedFolders: [docsDir.path], profile: profile, sharedProfileCategories: [.howIWork, .aboutMe, .myInstructions], memoryEnabled: true, memory: .init(user: "Owner: Sean", memory: "Prefer verifiable proofs."), scopedProject: project, ragIndex: rag, taskmarketDataDir: root.path, taskmarketSecurityProfile: "localOnly")
        let parts = Door.Parts(reword: { texts throws(RewriteStop) in texts }, queue: PayQueue { _, _ in throw POSIXError(.EIO) }, exchange: { _, _ in throw POSIXError(.EIO) }, wallet: { nil }, key: { Data() }, sealing: { sealingKey }, macRoute: { .local }, routeAllowed: { $0 == .local ? nil : "Cloud blocked" }, contextProvider: { _ in snapshot })
        let door = Door(file: agentsFile, wallet: walletDir, parts: parts, permissionCenter: permCenter, port: { 0 })
        await door.open(); defer { Task { await door.close() } }; #expect(door.state == Door.State.open)
        let apiKey = try #require(await door.add("Claude Code")), app = try #require(door.apps.first { $0.name == "Claude Code" })
        // 1-4: Unauth 401, cross-origin 403, capabilities 200, ungranted profile 403.
        #expect(try await sendHTTP(method: "GET", url: "\(door.contextBaseURL)/capabilities", apiKey: nil).status == 401)
        #expect(try await sendHTTP(method: "GET", url: "\(door.contextBaseURL)/capabilities", apiKey: apiKey, extraHeaders: ["Origin": "https://evil.example"]).status == 403)
        let caps = try await sendHTTP(method: "GET", url: "\(door.contextBaseURL)/capabilities", apiKey: apiKey); #expect(caps.status == 200)
        let capsJSON = try #require(try JSONSerialization.jsonObject(with: caps.data) as? [String: Any])
        #expect(capsJSON["app_name"] as? String == "Claude Code"); #expect((capsJSON["approved_folder_names"] as? [String]) == ["Contracts"])
        #expect(try await sendHTTP(method: "GET", url: "\(door.contextBaseURL)/profile", apiKey: apiKey).status == 403)
        // 5. Grant narrowed profile + library + projects; check profile filtering and unknown category.
        permCenter.grant(appID: app.id, appName: app.name, scopes: [.readAIProfile, .readLibraryFiles, .readProjects], allowedProfileCategories: [.howIWork], purpose: "Prepare weekly contract brief", duration: .oneHour)
        let profRes = try await sendHTTP(method: "GET", url: "\(door.contextBaseURL)/profile?categories=how_i_work,about_me", apiKey: apiKey, extraHeaders: ["X-Cloak-Purpose": "Format response style"])
        #expect(profRes.status == 200)
        let profJSON = try #require(try JSONSerialization.jsonObject(with: profRes.data) as? [String: Any]), profItems = try #require(profJSON["items"] as? [[String: Any]])
        #expect(profItems.count == 1); #expect((profItems[0]["text"] as? String)?.contains("Swift 6 value types") == true)
        let profMarkdown = (profJSON["markdown"] as? String) ?? ""
        #expect(!profMarkdown.contains("Pacific timezone")); #expect(!profMarkdown.contains("Unreviewed pending")); #expect(!profMarkdown.contains("Dismissed candidate"))
        let bogusCatRes = try await sendHTTP(method: "GET", url: "\(door.contextBaseURL)/profile?categories=nonexistent_category", apiKey: apiKey); #expect(bogusCatRes.status == 200)
        let bogusCatJSON = try #require(try JSONSerialization.jsonObject(with: bogusCatRes.data) as? [String: Any]); #expect((bogusCatJSON["item_count"] as? Int) == 0)
        // 6. POST /v1/context/search returns lease.md and never .env secret.
        let searchBody = try JSONSerialization.data(withJSONObject: ["query": "60 days renewal notice", "max_hits": 4, "purpose": "Check lease deadline"])
        let searchRes = try await sendHTTP(method: "POST", url: "\(door.contextBaseURL)/search", apiKey: apiKey, body: searchBody); #expect(searchRes.status == 200)
        let searchJSON = try #require(try JSONSerialization.jsonObject(with: searchRes.data) as? [String: Any]), hits = try #require(searchJSON["hits"] as? [[String: Any]])
        #expect(hits.contains { ($0["relative_path"] as? String)?.hasSuffix("lease.md") == true })
        let secretSearch = try await sendHTTP(method: "POST", url: "\(door.contextBaseURL)/search", apiKey: apiKey, body: try JSONSerialization.data(withJSONObject: ["query": "STRIPE_SECRET sk_live"]))
        #expect(secretSearch.status == 200); #expect(((try JSONSerialization.jsonObject(with: secretSearch.data) as? [String: Any])?["hit_count"] as? Int) == 0)
        // 7-8. Projects without privateTerms; hard-blocked financial & publish return 403.
        let projRes = try await sendHTTP(method: "GET", url: "\(door.contextBaseURL)/projects", apiKey: apiKey); #expect(projRes.status == 200)
        let projText = String(decoding: projRes.data, as: UTF8.self)
        #expect(projText.contains("Regents Launch")); #expect(projText.contains("local-first ownership")); #expect(!projText.contains("TopSecretPartnerCodename"))
        #expect(try await sendHTTP(method: "GET", url: "\(door.contextBaseURL)/financial", apiKey: apiKey).status == 403)
        #expect(try await sendHTTP(method: "POST", url: "\(door.contextBaseURL)/publish", apiKey: apiKey, body: Data("{}".utf8)).status == 403)
        // 9. Streamable HTTP MCP JSON-RPC 2.0 endpoint (`/v1/context/mcp`).
        let mcpInit = try await sendHTTP(method: "POST", url: door.contextMCPURL, apiKey: apiKey, body: try JSONSerialization.data(withJSONObject: ["jsonrpc": "2.0", "id": 1, "method": "initialize", "params": [:]]))
        #expect(mcpInit.status == 200)
        let mcpInitResult = try #require((try JSONSerialization.jsonObject(with: mcpInit.data) as? [String: Any])?["result"] as? [String: Any])
        #expect((mcpInitResult["serverInfo"] as? [String: Any])?["name"] as? String == "cloak-context")
        let mcpList = try await sendHTTP(method: "POST", url: door.contextMCPURL, apiKey: apiKey, body: try JSONSerialization.data(withJSONObject: ["jsonrpc": "2.0", "id": 2, "method": "tools/list"]))
        let tools = try #require(((try JSONSerialization.jsonObject(with: mcpList.data) as? [String: Any])?["result"] as? [String: Any])?["tools"] as? [[String: Any]])
        let toolNames = Set(tools.compactMap { $0["name"] as? String })
        let expectedTools: Set<String> = [
            "cloak_get_profile", "cloak_search_library", "cloak_get_memory", "cloak_get_projects", "cloak_write_draft",
            "cloak_models_matrix", "cloak_models_adopt_scan", "cloak_sessions_import_scrub",
            "cloak_kv_cache_inspect", "cloak_lora_plan_or_propose", "cloak_speculative_check", "cloak_routines_manage",
            "cloak_tm_status", "cloak_tm_list_tasks", "cloak_tm_get_task", "cloak_tm_list_submissions",
            "cloak_tm_inspect_submission", "cloak_tm_abstract_task", "cloak_tm_draft_task_request",
            "cloak_tm_register_holdout_suite", "cloak_tm_deabstract_submission",
            "cloak_tm_stage_and_check", "cloak_tm_propose_action", "cloak_tm_list_ops", "cloak_tm_get_op",
            "cloak_tm_action_queue", "cloak_tm_poll_events", "cloak_tm_reconcile_op",
            "cloak_tm_search_playbooks", "cloak_tm_record_dead_end", "cloak_tm_notify_match",
        ]
        #expect(toolNames == expectedTools)
        // Verify macOS Door exposes Taskmarket MCP tools under PermissionCenter enforcement!
        let tmStatusRes = try await sendHTTP(method: "POST", url: door.contextMCPURL, apiKey: apiKey, body: try JSONSerialization.data(withJSONObject: ["jsonrpc": "2.0", "id": 10, "method": "tools/call", "params": ["name": "cloak_tm_status", "arguments": [:]]]))
        let tmStatusSC = try #require((((try JSONSerialization.jsonObject(with: tmStatusRes.data) as? [String: Any])?["result"] as? [String: Any])?["structuredContent"] as? [String: Any]))
        #expect(tmStatusSC["enabled"] as? Bool == false)
        // Propose, Clean-Room abstract & Dead-End recording require .writeDrafts (not yet granted -> denied with -32003).
        let tmProposeDenied = try await sendHTTP(method: "POST", url: door.contextMCPURL, apiKey: apiKey, body: try JSONSerialization.data(withJSONObject: ["jsonrpc": "2.0", "id": 11, "method": "tools/call", "params": ["name": "cloak_tm_propose_action", "arguments": ["kind": "claimTask", "taskId": "t-1", "body": [:]]]]))
        #expect(((try JSONSerialization.jsonObject(with: tmProposeDenied.data) as? [String: Any])?["error"] as? [String: Any])?["code"] as? Int == -32003)
        let tmAbstractDenied = try await sendHTTP(method: "POST", url: door.contextMCPURL, apiKey: apiKey, body: try JSONSerialization.data(withJSONObject: ["jsonrpc": "2.0", "id": 12, "method": "tools/call", "params": ["name": "cloak_tm_abstract_task", "arguments": ["brief": "secret"]]]))
        #expect(((try JSONSerialization.jsonObject(with: tmAbstractDenied.data) as? [String: Any])?["error"] as? [String: Any])?["code"] as? Int == -32003)
        let tmDeadEndDenied = try await sendHTTP(method: "POST", url: door.contextMCPURL, apiKey: apiKey, body: try JSONSerialization.data(withJSONObject: ["jsonrpc": "2.0", "id": 13, "method": "tools/call", "params": ["name": "cloak_tm_record_dead_end", "arguments": ["scope": "csv", "title": "t", "avoidanceRule": "r"]]]))
        #expect(((try JSONSerialization.jsonObject(with: tmDeadEndDenied.data) as? [String: Any])?["error"] as? [String: Any])?["code"] as? Int == -32003)
        let mcpCallOK = try await sendHTTP(method: "POST", url: door.contextMCPURL, apiKey: apiKey, body: try JSONSerialization.data(withJSONObject: ["jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": ["name": "cloak_search_library", "arguments": ["query": "monthly rent", "purpose": "Verify lease cost"]]]))
        let mcpCallOKText = String(decoding: mcpCallOK.data, as: UTF8.self)
        #expect(mcpCallOKText.contains("lease.md")); #expect(mcpCallOKText.contains("$2,800"))
        let mcpCallDenied = try await sendHTTP(method: "POST", url: door.contextMCPURL, apiKey: apiKey, body: try JSONSerialization.data(withJSONObject: ["jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": ["name": "cloak_get_memory", "arguments": ["purpose": "Read memory"]]]))
        #expect(((try JSONSerialization.jsonObject(with: mcpCallDenied.data) as? [String: Any])?["error"] as? [String: Any])?["code"] as? Int == -32003)
        // 10. liveActiveGrants excludes paused apps and globally paused Door; health checks don't inflate request counts.
        #expect(door.liveActiveGrants.count == 1)
        door.setAppPaused(app.id, paused: true); #expect(door.liveActiveGrants.isEmpty); #expect(permCenter.activeGrants.count == 1)
        door.setAppPaused(app.id, paused: false); #expect(door.liveActiveGrants.count == 1)
        door.setPaused(true); #expect(door.liveActiveGrants.isEmpty)
        door.setPaused(false); #expect(door.liveActiveGrants.count == 1)
        let reqsBeforeHealth = door.apps.first { $0.id == app.id }?.requests ?? -1
        _ = await door.verifyConnection(using: apiKey)
        #expect(door.apps.first { $0.id == app.id }?.requests == reqsBeforeHealth)
        door.remove(app.id); #expect(permCenter.activeGrants(for: app.id).isEmpty)
    }
    // MARK: - Apple FoundationModels Integration
    @Test("AppleFoundationEngine reports honest system availability, builds @Generable schemas, and fails closed when unready")
    func appleFoundationModelsAvailabilitySchemasAndFailClosed() async throws {
        let liveStatus = AppleFoundationEngine.currentStatus()
        #expect(!liveStatus.pillLabel.isEmpty); #expect(!liveStatus.explanation.isEmpty)
        for unavailable in [AppleFoundationStatus.deviceNotEligible, .appleIntelligenceNotEnabled, .modelNotReady, .unavailable("Test unavailable")] {
            #expect(!unavailable.isAvailable)
            #expect(throws: AppleFoundationError.self) { try AppleFoundationEngine.requireAvailable(status: unavailable) }
        }
        try AppleFoundationEngine.requireAvailable(status: .available)
        #expect(!String(describing: AppleFoundationEngine.GeneratedProfileBatch.generationSchema).isEmpty)
        #expect(!String(describing: AppleFoundationEngine.GeneratedRecipeDraft.generationSchema).isEmpty)
        if !liveStatus.isAvailable {
            await #expect(throws: AppleFoundationError.self) { _ = try await AppleFoundationEngine.draftRecipe(brief: "Find renewal clauses.") }
        } else {
            let drafted = try await AppleFoundationEngine.draftRecipe(brief: "Find annual renewal notice deadlines.")
            #expect(!drafted.title.isEmpty); #expect(!drafted.phrases.isEmpty)
        }
    }
    private func sendHTTP(method: String, url urlString: String, apiKey: String?, body: Data? = nil, extraHeaders: [String: String] = [:]) async throws -> (status: Int, data: Data) {
        var request = URLRequest(url: try #require(URL(string: urlString)))
        request.httpMethod = method; request.timeoutInterval = 10
        if let apiKey { request.setValue("Bearer \(apiKey)", forHTTPHeaderField: "Authorization") }
        if let body { request.httpBody = body; request.setValue("application/json", forHTTPHeaderField: "Content-Type") }
        for (k, v) in extraHeaders { request.setValue(v, forHTTPHeaderField: k) }
        let session = URLSession(configuration: .ephemeral); defer { session.invalidateAndCancel() }
        let (data, response) = try await session.data(for: request)
        return (try #require(response as? HTTPURLResponse).statusCode, data)
    }
}
