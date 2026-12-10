import CloakChat
import CloakFFI
import Foundation

public struct LocalContextSnapshot: Sendable {
    public let approvedFolders: [String]
    public let profile: PortableAIProfile
    public let sharedProfileCategories: Set<AIProfileCategory>
    public let memoryEnabled: Bool
    public let memory: LocalMemoryStore.Contents
    public let scopedProject: ProjectProfile?
    public let ragIndex: LocalFolderRAGIndex
    public let inboxStore: PrivateInboxStore
    public let taskmarketDataDir: String?
    public let taskmarketSecurityProfile: String?
    public let taskmarketTorSocketProvider: (@MainActor @Sendable () -> String?)?
    public let onTaskmarketProposal: (@MainActor @Sendable ([String: Any]) -> Void)?

    public init(
        approvedFolders: [String] = [], profile: PortableAIProfile = .empty,
        sharedProfileCategories: Set<AIProfileCategory> = Set(AIProfileCategory.allCases),
        memoryEnabled: Bool = false, memory: LocalMemoryStore.Contents = .init(),
        scopedProject: ProjectProfile? = nil, ragIndex: LocalFolderRAGIndex = .shared,
        inboxStore: PrivateInboxStore = .shared,
        taskmarketDataDir: String? = nil, taskmarketSecurityProfile: String? = nil,
        taskmarketTorSocketProvider: (@MainActor @Sendable () -> String?)? = nil,
        onTaskmarketProposal: (@MainActor @Sendable ([String: Any]) -> Void)? = nil
    ) {
        self.approvedFolders = approvedFolders.map(LocalFolderRAGIndex.canonicalPath).filter { !$0.isEmpty }
        self.profile = profile; self.sharedProfileCategories = sharedProfileCategories
        self.memoryEnabled = memoryEnabled; self.memory = memory; self.scopedProject = scopedProject
        self.ragIndex = ragIndex; self.inboxStore = inboxStore
        self.taskmarketDataDir = taskmarketDataDir; self.taskmarketSecurityProfile = taskmarketSecurityProfile
        self.taskmarketTorSocketProvider = taskmarketTorSocketProvider; self.onTaskmarketProposal = onTaskmarketProposal
    }

    public static let empty = LocalContextSnapshot()
}

@MainActor
enum LocalContextAPI {
    static let maxSearchHits = 12
    private struct APIError: Error { let status: Int; let code: String; let message: String }

    static func handle(
        _ request: HTTPRequest, body: [UInt8], app: AgentApp,
        permissionCenter: PermissionCenter, snapshot: LocalContextSnapshot
    ) async -> HTTPResponse {
        let query = parseQueryItems(from: request.target)
        let purpose = query["purpose"] ?? request.headers["x-cloak-purpose"]
        switch (request.method, request.path) {
        case ("GET", "/v1/context/capabilities"):
            return capabilitiesResponse(app: app, pc: permissionCenter, snapshot: snapshot)
        case ("GET", "/v1/context/profile"):
            return respond(await profileData(app: app, endpoint: "/v1/context/profile", purpose: purpose, requestedCategories: parseCategories(query["categories"]), pc: permissionCenter, snapshot: snapshot))
        case ("GET", "/v1/context/memory"):
            return respond(await memoryData(app: app, endpoint: "/v1/context/memory", purpose: purpose, pc: permissionCenter, snapshot: snapshot))
        case ("GET", "/v1/context/projects"):
            return respond(await projectsData(app: app, endpoint: "/v1/context/projects", purpose: purpose, pc: permissionCenter, snapshot: snapshot))
        case ("POST", "/v1/context/search"):
            guard let obj = try? JSONSerialization.jsonObject(with: Data(body)) as? [String: Any], let q = obj["query"] as? String else {
                return errorJSON(400, "invalid_request", "Send JSON containing a \"query\" string.")
            }
            return respond(await searchData(query: q, maxHits: (obj["max_hits"] as? Int) ?? 6, purpose: (obj["purpose"] as? String) ?? request.headers["x-cloak-purpose"], endpoint: "/v1/context/search", app: app, pc: permissionCenter, snapshot: snapshot))
        case ("POST", "/v1/context/drafts"):
            guard let obj = try? JSONSerialization.jsonObject(with: Data(body)) as? [String: Any],
                  let title = obj["title"] as? String, let content = obj["content"] as? String else {
                return errorJSON(400, "invalid_request", "Send JSON containing \"title\" and \"content\" strings.")
            }
            return respond(await writeDraftData(title: title, content: content, folderName: obj["folder_name"] as? String, purpose: (obj["purpose"] as? String) ?? request.headers["x-cloak-purpose"], endpoint: "/v1/context/drafts", app: app, pc: permissionCenter, snapshot: snapshot))
        case ("POST", "/v1/context/mcp"):
            return await mcpResponse(body: body, headerPurpose: request.headers["x-cloak-purpose"], app: app, pc: permissionCenter, snapshot: snapshot, allowedTools: nil, remoteLease: nil)
        case (_, "/v1/context/financial"):
            return await denyHardBlocked(.readFinancialInfo, path: "/v1/context/financial", fallback: "Private financial information is not permitted.", app: app, purpose: purpose, pc: permissionCenter)
        case (_, "/v1/context/publish"):
            return await denyHardBlocked(.externalPublication, path: "/v1/context/publish", fallback: "External publication is not permitted.", app: app, purpose: purpose, pc: permissionCenter)
        case (_, "/v1/context/capabilities"), (_, "/v1/context/profile"), (_, "/v1/context/memory"),
             (_, "/v1/context/projects"), (_, "/v1/context/search"), (_, "/v1/context/drafts"), (_, "/v1/context/mcp"):
            return errorJSON(405, "method_not_allowed", "Method not allowed.")
        default:
            return errorJSON(404, "not_found", "Cloak Context API serves /v1/context/capabilities, /v1/context/profile, /v1/context/memory, /v1/context/projects, /v1/context/search, /v1/context/drafts, and /v1/context/mcp.")
        }
    }

    private static func denyHardBlocked(_ scope: AgentPermissionScope, path: String, fallback: String, app: AgentApp, purpose: String?, pc: PermissionCenter) async -> HTTPResponse {
        if case .denied(let code, let msg) = await pc.authorize(appID: app.id, appName: app.name, scope: scope, endpoint: path, purpose: purpose) {
            return errorJSON(403, code, msg)
        }
        return errorJSON(403, "permission_forbidden", fallback)
    }

    private static func capabilitiesResponse(app: AgentApp, pc: PermissionCenter, snapshot: LocalContextSnapshot) -> HTTPResponse {
        let grants: [[String: Any]] = pc.activeGrants(for: app.id).map { g in
            var d: [String: Any] = [
                "id": g.id.uuidString, "scopes": g.scopes.map(\.rawValue).sorted(),
                "allowed_profile_categories": AIProfileCategory.allCases.filter { g.allowedProfileCategories.contains($0) }.map(\.rawValue),
                "duration": g.duration.rawValue, "expiry": g.expirySummary(),
            ]
            if let out = g.allowedOutputFolder { d["allowed_output_folder_name"] = URL(filePath: out).lastPathComponent }
            if let rem = g.remainingInferenceBudgetMicroUSD { d["remaining_inference_budget_micro_usd"] = rem }
            return d
        }
        var payload: [String: Any] = [
            "app_id": app.id.uuidString, "app_name": app.name,
            "endpoints": ["capabilities": "/v1/context/capabilities", "profile": "/v1/context/profile", "memory": "/v1/context/memory", "projects": "/v1/context/projects", "search": "/v1/context/search", "drafts": "/v1/context/drafts", "mcp": "/v1/context/mcp"],
            "active_grants": grants, "hard_blocked_scopes": AgentPermissionScope.hardBlockedScopes.map(\.rawValue),
            "approved_folder_names": snapshot.approvedFolders.map { URL(filePath: $0).lastPathComponent },
            "mcp_tools": allMcpToolDefinitions().compactMap { $0["name"] as? String },
        ]
        if let rem = pc.activeInferenceBudgetRemainingMicroUSD(for: app.id) { payload["remaining_inference_budget_micro_usd"] = rem }
        return okJSON(payload)
    }

    private static func profileData(app: AgentApp, endpoint: String, purpose: String?, requestedCategories: Set<AIProfileCategory>, pc: PermissionCenter, snapshot: LocalContextSnapshot) async -> Result<[String: Any], APIError> {
        switch await pc.authorize(appID: app.id, appName: app.name, scope: .readAIProfile, endpoint: endpoint, purpose: purpose, requestedCategories: requestedCategories) {
        case .denied(let c, let m): return .failure(APIError(status: 403, code: c, message: m))
        case .allowed(let grant):
            let effective = requestedCategories.intersection(grant.allowedProfileCategories).intersection(snapshot.sharedProfileCategories)
            let ordered = AIProfileCategory.allCases.filter { effective.contains($0) }
            let items = snapshot.profile.activeItems(categories: effective).map { ["id": $0.id.uuidString, "category": $0.category.rawValue, "category_title": $0.category.title, "text": $0.text] as [String: Any] }
            pc.appendOutcomeAudit(appID: app.id, appName: app.name, endpoint: endpoint, scope: .readAIProfile, purpose: purpose, detail: "Returned \(items.count) approved profile \(items.count == 1 ? "item" : "items") across \(ordered.count) \(ordered.count == 1 ? "category" : "categories").")
            return .success(["categories": ordered.map(\.rawValue), "item_count": items.count, "items": items, "markdown": snapshot.profile.exportMarkdown(categories: effective)])
        }
    }

    private static func memoryData(app: AgentApp, endpoint: String, purpose: String?, pc: PermissionCenter, snapshot: LocalContextSnapshot) async -> Result<[String: Any], APIError> {
        switch await pc.authorize(appID: app.id, appName: app.name, scope: .readMemory, endpoint: endpoint, purpose: purpose) {
        case .denied(let c, let m): return .failure(APIError(status: 403, code: c, message: m))
        case .allowed:
            guard snapshot.memoryEnabled else { return .failure(APIError(status: 403, code: "memory_disabled", message: "Local Memory sharing is turned off in Cloak.")) }
            pc.appendOutcomeAudit(appID: app.id, appName: app.name, endpoint: endpoint, scope: .readMemory, purpose: purpose, detail: "Returned USER.md (\(snapshot.memory.user.count) chars) and MEMORY.md (\(snapshot.memory.memory.count) chars).")
            return .success(["user_md": snapshot.memory.user, "memory_md": snapshot.memory.memory])
        }
    }

    private static func projectsData(app: AgentApp, endpoint: String, purpose: String?, pc: PermissionCenter, snapshot: LocalContextSnapshot) async -> Result<[String: Any], APIError> {
        switch await pc.authorize(appID: app.id, appName: app.name, scope: .readProjects, endpoint: endpoint, purpose: purpose) {
        case .denied(let c, let m): return .failure(APIError(status: 403, code: c, message: m))
        case .allowed:
            guard let project = snapshot.scopedProject else {
                pc.appendOutcomeAudit(appID: app.id, appName: app.name, endpoint: endpoint, scope: .readProjects, purpose: purpose, detail: "No active project assigned.")
                return .success(["project": NSNull()])
            }
            pc.appendOutcomeAudit(appID: app.id, appName: app.name, endpoint: endpoint, scope: .readProjects, purpose: purpose, detail: "Returned project summary for \(project.name).")
            return .success(["project": ["id": project.id.uuidString, "name": project.name, "local_notes": project.localNotes, "approved_folder_names": project.approvedFolders.map { URL(filePath: $0).lastPathComponent }, "route": project.route.rawValue] as [String: Any]])
        }
    }

    private static func searchData(query: String, maxHits: Int, purpose: String?, endpoint: String, app: AgentApp, pc: PermissionCenter, snapshot: LocalContextSnapshot) async -> Result<[String: Any], APIError> {
        let trimmed = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, trimmed.count <= 1_000 else {
            return .failure(APIError(status: 400, code: "invalid_query", message: "Provide a search query of 1–1,000 characters."))
        }
        switch await pc.authorize(appID: app.id, appName: app.name, scope: .readLibraryFiles, endpoint: endpoint, purpose: purpose ?? "Search approved Library files", folderNames: snapshot.approvedFolders.map { URL(filePath: $0).lastPathComponent }) {
        case .denied(let c, let m): return .failure(APIError(status: 403, code: c, message: m))
        case .allowed(let grant):
            let folders = grant.allowedFolders.isEmpty ? snapshot.approvedFolders : snapshot.approvedFolders.filter { Set(grant.allowedFolders).contains($0) }
            guard !folders.isEmpty else {
                pc.appendOutcomeAudit(appID: app.id, appName: app.name, endpoint: endpoint, scope: .readLibraryFiles, purpose: purpose, detail: "0 folders approved for this app.")
                return .success(["query": trimmed, "folder_count": 0, "hit_count": 0, "hits": [] as [[String: Any]]])
            }
            let limit = max(1, min(maxHits, maxSearchHits)); let rag = snapshot.ragIndex
            let verified = await Task.detached(priority: .userInitiated) {
                rag.search(query: trimmed, folders: folders, limit: limit, refreshIndex: true, includeWikilinkNeighbors: false)
                    .filter { LocalLibraryOriginal.read($0, folders: folders) != nil }
            }.value
            let hits: [[String: Any]] = verified.map { ["relative_path": $0.relativePath, "citation": $0.citation, "header": $0.formattedHeader, "snippet": $0.snippet, "passage": $0.passage, "score": $0.score] }
            pc.appendOutcomeAudit(appID: app.id, appName: app.name, endpoint: endpoint, scope: .readLibraryFiles, purpose: purpose, detail: "Returned \(hits.count) verified \(hits.count == 1 ? "passage" : "passages") from \(folders.count) \(folders.count == 1 ? "folder" : "folders").")
            return .success(["query": trimmed, "folder_count": folders.count, "hit_count": hits.count, "hits": hits])
        }
    }

    private static func writeDraftData(title: String, content: String, folderName: String?, purpose: String?, endpoint: String, app: AgentApp, pc: PermissionCenter, snapshot: LocalContextSnapshot) async -> Result<[String: Any], APIError> {
        let cleanTitle = title.trimmingCharacters(in: .whitespacesAndNewlines)
        let cleanContent = content.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !cleanTitle.isEmpty, cleanTitle.count <= 120 else { return .failure(APIError(status: 400, code: "invalid_title", message: "Provide a draft title of 1–120 characters.")) }
        guard !cleanContent.isEmpty, cleanContent.count <= 40_000 else { return .failure(APIError(status: 400, code: "invalid_content", message: "Provide draft content of 1–40,000 characters.")) }
        let secretHits = PrivacyShield.detectSecrets(in: cleanContent)
        if !secretHits.isEmpty {
            let kinds = Array(Set(secretHits.map(\.kind))).sorted().joined(separator: ", ")
            return .failure(APIError(status: 400, code: "secret_detected", message: "Refused to write draft containing credentials (\(kinds)). Remove secrets first."))
        }
        let requestedFolder = folderName?.trimmingCharacters(in: .whitespacesAndNewlines)
        let wantsFolder = (requestedFolder?.isEmpty == false)
        if let f = requestedFolder, wantsFolder, f.contains("/") || f.contains("\\") || f.contains("..") {
            return .failure(APIError(status: 403, code: "folder_not_approved", message: "Specify a single approved Library folder name without path separators."))
        }
        let resolved = wantsFolder ? snapshot.approvedFolders.first { URL(filePath: $0).lastPathComponent.compare(requestedFolder!, options: .caseInsensitive) == .orderedSame } : nil
        if wantsFolder && resolved == nil { return .failure(APIError(status: 403, code: "folder_not_approved", message: "That output folder is not approved in Cloak Library.")) }
        let destLabel = resolved.map { URL(filePath: $0).lastPathComponent } ?? "Private Inbox"
        switch await pc.authorize(appID: app.id, appName: app.name, scope: .writeDrafts, endpoint: endpoint, purpose: purpose ?? "Save draft \"\(cleanTitle)\" to \(destLabel)", outputDestinationLabel: destLabel, allowedOutputFolder: resolved) {
        case .denied(let c, let m): return .failure(APIError(status: 403, code: c, message: m))
        case .allowed(let grant):
            let targetFolderPath: String?
            if let gf = grant.allowedOutputFolder {
                if let resolved, resolved != gf { return .failure(APIError(status: 403, code: "folder_not_approved", message: "This grant only allows writing drafts to \(URL(filePath: gf).lastPathComponent).")) }
                guard snapshot.approvedFolders.contains(gf) else { return .failure(APIError(status: 403, code: "folder_not_approved", message: "Granted output folder is no longer approved in Cloak.")) }
                targetFolderPath = gf
            } else if resolved != nil {
                return .failure(APIError(status: 403, code: "folder_not_approved", message: "This grant only permits saving drafts to Private Inbox. Grant a specific approved output folder in Cloak Permissions to write into Library folders."))
            } else { targetFolderPath = nil }
            do {
                if let folderPath = targetFolderPath {
                    let savedURL = try snapshot.inboxStore.saveToApprovedLibraryFolder(item: PrivateInboxItem(title: cleanTitle, body: cleanContent, source: .note, sourceName: "Agent: \(app.name)"), folderPath: folderPath, approvedFolders: snapshot.approvedFolders)
                    let rag = snapshot.ragIndex; Task.detached(priority: .utility) { _ = rag.indexReport(folders: [folderPath]) }
                    let folderNameOut = URL(filePath: folderPath).lastPathComponent
                    pc.appendOutcomeAudit(appID: app.id, appName: app.name, endpoint: endpoint, scope: .writeDrafts, purpose: purpose, detail: "Saved new draft \(savedURL.lastPathComponent) to \(folderNameOut) (\(cleanContent.count) chars).")
                    return .success(["destination": "approved_folder", "folder_name": folderNameOut, "file_name": savedURL.lastPathComponent, "title": cleanTitle, "characters": cleanContent.count])
                } else {
                    let saved = try snapshot.inboxStore.capture(title: cleanTitle, body: cleanContent, source: .note, sourceName: "Agent: \(app.name)")
                    pc.appendOutcomeAudit(appID: app.id, appName: app.name, endpoint: endpoint, scope: .writeDrafts, purpose: purpose, detail: "Saved draft \"\(saved.title)\" to Private Inbox (\(cleanContent.count) chars).")
                    return .success(["destination": "private_inbox", "item_id": saved.id.uuidString, "title": saved.title, "characters": cleanContent.count])
                }
            } catch { return .failure(APIError(status: 500, code: "write_failed", message: error.localizedDescription)) }
        }
    }

    static func handleRemoteBridge(
        _ request: HTTPRequest, body: [UInt8], lease: HermesRemoteMcpValidatedDTO, dataDir: String,
        permissionCenter: PermissionCenter, snapshot: LocalContextSnapshot
    ) async -> HTTPResponse {
        let syntheticApp = AgentApp(
            id: UUID(uuidString: lease.leaseId) ?? UUID(),
            name: "[Remote Agent: \(lease.label)]",
            added: .now,
            fingerprint: Data()
        )
        let allowed = Set(lease.allowedTools)
        switch (request.method, request.path) {
        case ("GET", "/v1/context/capabilities"):
            return okJSON([
                "app_id": syntheticApp.id.uuidString,
                "app_name": syntheticApp.name,
                "remote_bridge": true,
                "endpoints": ["capabilities": "/v1/context/capabilities", "mcp": "/v1/context/mcp"],
                "allowed_tools": lease.allowedTools,
                "hard_blocked_scopes": AgentPermissionScope.hardBlockedScopes.map(\.rawValue),
            ])
        case ("POST", "/v1/context/mcp"):
            return await mcpResponse(
                body: body, headerPurpose: request.headers["x-cloak-purpose"],
                app: syntheticApp, pc: permissionCenter, snapshot: snapshot,
                allowedTools: allowed, remoteLease: (leaseID: lease.leaseId, dataDir: dataDir)
            )
        default:
            return errorJSON(403, "remote_mcp_scope_violation", "Remote MCP Bridge tokens are restricted to /v1/context/mcp and /v1/context/capabilities.")
        }
    }

    private static func mcpResponse(
        body: [UInt8], headerPurpose: String?, app: AgentApp, pc: PermissionCenter, snapshot: LocalContextSnapshot,
        allowedTools: Set<String>?, remoteLease: (leaseID: String, dataDir: String)?
    ) async -> HTTPResponse {
        guard let rpc = try? JSONSerialization.jsonObject(with: Data(body)) as? [String: Any], let method = rpc["method"] as? String else {
            return mcpError(id: NSNull(), code: -32700, message: "Invalid JSON-RPC 2.0 request.")
        }
        let id: Any = rpc["id"] ?? NSNull()
        let params = (rpc["params"] as? [String: Any]) ?? [:]
        switch method {
        case "initialize":
            return mcpResult(id: id, result: ["protocolVersion": "2024-11-05", "serverInfo": ["name": "cloak-context", "version": "1.0.0"], "capabilities": ["tools": [:] as [String: Any]]])
        case "notifications/initialized":
            return HTTPResponse(status: 202, body: Data())
        case "tools/list":
            let combined = allMcpToolDefinitions()
            let defs = allowedTools.map { allow in combined.filter { ($0["name"] as? String).map(allow.contains) ?? false } } ?? combined
            return mcpResult(id: id, result: ["tools": defs])
        case "tools/call":
            guard let name = params["name"] as? String else { return mcpError(id: id, code: -32602, message: "Missing tool name.") }
            if let allowedTools, !allowedTools.contains(name) {
                return mcpError(id: id, code: -32003, message: "Tool '\(name)' is not enabled on this Remote MCP Bridge lease.")
            }
            let args = (params["arguments"] as? [String: Any]) ?? [:]
            let purpose = (args["purpose"] as? String) ?? headerPurpose
            let endpoint = "mcp:\(name)"
            let outcome: Result<[String: Any], APIError>
            switch name {
            case "cloak_get_profile":
                let cats = (args["categories"] as? [String])?.joined(separator: ",") ?? (args["categories"] as? String)
                outcome = await profileData(app: app, endpoint: endpoint, purpose: purpose, requestedCategories: parseCategories(cats), pc: pc, snapshot: snapshot)
            case "cloak_search_library":
                outcome = await searchData(query: (args["query"] as? String) ?? "", maxHits: (args["max_hits"] as? Int) ?? 6, purpose: purpose, endpoint: endpoint, app: app, pc: pc, snapshot: snapshot)
            case "cloak_get_memory":
                outcome = await memoryData(app: app, endpoint: endpoint, purpose: purpose, pc: pc, snapshot: snapshot)
            case "cloak_get_projects":
                outcome = await projectsData(app: app, endpoint: endpoint, purpose: purpose, pc: pc, snapshot: snapshot)
            case "cloak_write_draft":
                outcome = await writeDraftData(title: (args["title"] as? String) ?? "", content: (args["content"] as? String) ?? "", folderName: args["folder_name"] as? String, purpose: purpose, endpoint: endpoint, app: app, pc: pc, snapshot: snapshot)
            case let tm where tm.hasPrefix("cloak_tm_"):
                outcome = await taskmarketToolData(name: tm, args: args, isRemote: remoteLease != nil, purpose: purpose, endpoint: endpoint, app: app, pc: pc, snapshot: snapshot)
            case "cloak_models_matrix", "cloak_models_adopt_scan", "cloak_sessions_import_scrub",
                 "cloak_kv_cache_inspect", "cloak_lora_plan_or_propose", "cloak_speculative_check", "cloak_routines_manage":
                do {
                    let argData = (try? JSONSerialization.data(withJSONObject: args)) ?? Data("{}".utf8)
                    let home = FileManager.default.homeDirectoryForCurrentUser.path
                    let resData = try CloakFFI.localAIMcpDispatch(dataDir: remoteLease?.dataDir, homeDir: home, name: name, argumentsJSON: argData, profile: "localOnly")
                    let obj = (try? JSONSerialization.jsonObject(with: resData) as? [String: Any]) ?? ["result": String(data: resData, encoding: .utf8) ?? "{}"]
                    outcome = .success(obj)
                } catch {
                    outcome = .failure(APIError(status: 400, code: "local_ai_mcp_error", message: error.localizedDescription))
                }
            default:
                return mcpError(id: id, code: -32601, message: "Unknown Cloak Context tool: \(name)")
            }
            switch outcome {
            case .success(let payload):
                var text = (try? JSONSerialization.data(withJSONObject: payload, options: [.prettyPrinted, .sortedKeys])).flatMap { String(data: $0, encoding: .utf8) } ?? "{}"
                if let remoteLease {
                    if let scrubbed = try? CloakFFI.scrubAndRecordHermesRemoteMCP(dataDir: remoteLease.dataDir, leaseID: remoteLease.leaseID, jsonUTF8: text) {
                        text = scrubbed.jsonUTF8
                    }
                    return mcpResult(id: id, result: ["content": [["type": "text", "text": text]], "isError": false])
                }
                return mcpResult(id: id, result: ["content": [["type": "text", "text": text]], "structuredContent": payload, "isError": false])
            case .failure(let err):
                if let remoteLease { _ = try? CloakFFI.scrubAndRecordHermesRemoteMCP(dataDir: remoteLease.dataDir, leaseID: remoteLease.leaseID, jsonUTF8: "{}") }
                return mcpError(id: id, code: err.status == 403 ? -32003 : -32602, message: err.message)
            }
        default:
            return mcpError(id: id, code: -32601, message: "Unsupported MCP method: \(method)")
        }
    }

    private static func mcpTool(_ name: String, _ desc: String, required: [String] = [], props: [String: Any] = [:]) -> [String: Any] {
        var allProps = props
        allProps["purpose"] = ["type": "string", "description": "Short plain-English reason shown to the user if Cloak asks for permission."]
        var schema: [String: Any] = ["type": "object", "properties": allProps]
        if !required.isEmpty { schema["required"] = required }
        return ["name": name, "description": desc, "inputSchema": schema]
    }

    private static func taskmarketToolData(name: String, args: [String: Any], isRemote: Bool, purpose: String?, endpoint: String, app: AgentApp, pc: PermissionCenter, snapshot: LocalContextSnapshot) async -> Result<[String: Any], APIError> {
        let scope: AgentPermissionScope = switch name {
        case "cloak_tm_stage_and_check": (isRemote && args["inlineContent"] != nil) ? .writeDrafts : .readLibraryFiles
        case "cloak_tm_abstract_task", "cloak_tm_draft_task_request", "cloak_tm_register_holdout_suite", "cloak_tm_deabstract_submission", "cloak_tm_propose_action", "cloak_tm_record_dead_end": .writeDrafts
        case "cloak_tm_get_task" where (args["createWorkspace"] as? Bool) == true: .writeDrafts
        default: .readProjects
        }
        switch await pc.authorize(appID: app.id, appName: app.name, scope: scope, endpoint: endpoint, purpose: purpose ?? "Taskmarket MCP tool \(name)") {
        case .denied(let c, let m): return .failure(APIError(status: 403, code: c, message: m))
        case .allowed:
            var payload: [String: Any] = ["name": name, "arguments": args, "callerLabel": app.name, "isRemote": isRemote]
            if let dir = snapshot.taskmarketDataDir, !dir.isEmpty { payload["dataDir"] = dir }
            if let prof = snapshot.taskmarketSecurityProfile, !prof.isEmpty { payload["securityProfile"] = prof }
            if let sock = snapshot.taskmarketTorSocketProvider?(), !sock.isEmpty { payload["torSocksUnixPath"] = sock }
            if name == "cloak_tm_abstract_task" || name == "cloak_tm_draft_task_request" || name == "cloak_tm_stage_and_check" {
                let probeText: String = {
                    if name == "cloak_tm_abstract_task" {
                        return (args["brief"] as? String) ?? ""
                    }
                    if name == "cloak_tm_draft_task_request" {
                        return "\((args["title"] as? String) ?? "") \((args["description"] as? String) ?? "")"
                    }
                    if let inline = args["inlineContent"] as? String { return String(inline.prefix(8_000)) }
                    if !isRemote, let p = args["sourcePath"] as? String,
                       let data = try? Data(contentsOf: URL(fileURLWithPath: p), options: [.mappedIfSafe]),
                       let txt = String(data: data.prefix(8_000), encoding: .utf8) { return txt }
                    return ""
                }()
                let corpus = await buildPrivateCorpus(probeText: probeText, snapshot: snapshot)
                if !corpus.isEmpty { payload["privateCorpus"] = corpus }
            }
            guard let reqData = try? JSONSerialization.data(withJSONObject: payload), let reqJSON = String(data: reqData, encoding: .utf8) else {
                return .failure(APIError(status: 400, code: "invalid_request", message: "Could not encode Taskmarket MCP arguments."))
            }
            let rawResult: Result<Data, CloakFFIError> = await Task.detached(priority: .userInitiated) {
                do { return .success(try CloakFFI.invokeRawJSONData("taskmarket.mcp_call", rawParamsJSON: reqJSON)) }
                catch let e as CloakFFIError { return .failure(e) }
                catch { return .failure(CloakFFIError(code: "taskmarket_error", message: error.localizedDescription)) }
            }.value
            switch rawResult {
            case .success(let data):
                let obj = (try? JSONSerialization.jsonObject(with: data) as? [String: Any]) ?? ["ok": true]
                pc.appendOutcomeAudit(appID: app.id, appName: app.name, endpoint: endpoint, scope: scope, purpose: purpose, detail: "Invoked \(name).")
                if name == "cloak_tm_propose_action", let op = obj["operation"] as? [String: Any] {
                    snapshot.onTaskmarketProposal?(op)
                } else if name == "cloak_tm_notify_match", (obj["notified"] as? Bool) == true, let alert = obj["alert"] as? [String: Any] {
                    snapshot.onTaskmarketProposal?(alert)
                }
                return .success(obj)
            case .failure(let err):
                let status = (err.code == "permission_forbidden" || err.code == "taskmarket_disabled" || err.code == "remote_host_path_forbidden" || err.code == "disclosure_blocked") ? 403 : 400
                return .failure(APIError(status: status, code: err.code, message: err.message))
            }
        }
    }

    private static func buildPrivateCorpus(probeText: String, snapshot: LocalContextSnapshot) async -> [[String]] {
        var docs: [[String]] = []
        let userMd = snapshot.memory.user.trimmingCharacters(in: .whitespacesAndNewlines)
        let memMd = snapshot.memory.memory.trimmingCharacters(in: .whitespacesAndNewlines)
        if !userMd.isEmpty { docs.append(["USER.md", userMd]) }
        if !memMd.isEmpty { docs.append(["MEMORY.md", memMd]) }
        if let proj = snapshot.scopedProject {
            let notes = proj.localNotes.trimmingCharacters(in: .whitespacesAndNewlines)
            if !notes.isEmpty { docs.append(["Project: \(proj.name)", notes]) }
        }
        let folders = snapshot.approvedFolders
        let words = probeText.split { !$0.isLetter && !$0.isNumber && $0 != "_" }.map { $0.lowercased() }.filter { $0.count >= 5 }
        let query = Array(NSOrderedSet(array: words).compactMap { $0 as? String }.prefix(14)).joined(separator: " ")
        if !folders.isEmpty && !query.isEmpty {
            let rag = snapshot.ragIndex
            let hits = await Task.detached(priority: .utility) {
                rag.search(query: query, folders: folders, limit: 12, refreshIndex: false, includeWikilinkNeighbors: false)
            }.value
            for h in hits { docs.append(["Library: \(h.relativePath)", h.passage]) }
        }
        return docs
    }

    private static func allMcpToolDefinitions() -> [[String: Any]] {
        var list = mcpToolDefinitions
        if let localAI = (try? CloakFFI.localAIMcpToolDefsJSON()).flatMap({ try? JSONSerialization.jsonObject(with: $0) as? [[String: Any]] }) {
            list.append(contentsOf: localAI)
        }
        if let data = try? CloakFFI.invokeRawJSONData("taskmarket.mcp_tools"),
           let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
           let tmTools = obj["tools"] as? [[String: Any]] {
            list.append(contentsOf: tmTools)
        }
        return list
    }

    private static let mcpToolDefinitions: [[String: Any]] = [
        mcpTool("cloak_get_profile", "Retrieve approved items from the user's Portable AI Profile (filtered by categories granted in Cloak Permission Center).", props: ["categories": ["type": "array", "items": ["type": "string"], "description": "Optional subset of categories: about_me, how_i_work, my_projects, what_ive_learned, my_instructions."]]),
        mcpTool("cloak_search_library", "Search user-approved local Library folders on this Mac and return verified cited passages.", required: ["query"], props: ["query": ["type": "string", "description": "Search terms or clause keywords."], "max_hits": ["type": "integer", "description": "Maximum verified passages to return (1–12)."]]),
        mcpTool("cloak_get_memory", "Read the user's local Hermes-compatible USER.md and MEMORY.md when granted in Cloak Permission Center."),
        mcpTool("cloak_get_projects", "Read the active or app-scoped Project Profile summary and notes when granted in Cloak Permission Center."),
        mcpTool("cloak_write_draft", "Save a new Markdown draft to Cloak Private Inbox (default) or a specifically granted approved Library folder without overwriting existing files.", required: ["title", "content"], props: [
            "title": ["type": "string", "description": "Short title for the draft (1–120 characters)."],
            "content": ["type": "string", "description": "Markdown body text (credentials are rejected automatically)."],
            "folder_name": ["type": "string", "description": "Optional approved Library folder name matching a folder-scoped write grant; omit to save safely in Private Inbox."],
        ]),
    ]

    private static func respond(_ result: Result<[String: Any], APIError>) -> HTTPResponse {
        switch result {
        case .success(let p): okJSON(p)
        case .failure(let e): errorJSON(e.status, e.code, e.message)
        }
    }

    private static func parseQueryItems(from target: String) -> [String: String] {
        Dictionary((URLComponents(string: "http://127.0.0.1" + target)?.queryItems ?? []).compactMap { item in item.value.map { (item.name, $0) } }, uniquingKeysWith: { _, b in b })
    }

    private static func parseCategories(_ raw: String?) -> Set<AIProfileCategory> {
        guard let raw, !raw.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return Set(AIProfileCategory.allCases) }
        return Set(raw.split(separator: ",").compactMap { AIProfileCategory.parse(String($0)) })
    }

    private static func okJSON(_ obj: [String: Any]) -> HTTPResponse {
        HTTPResponse(status: 200, body: (try? JSONSerialization.data(withJSONObject: obj, options: [.sortedKeys])) ?? Data("{}".utf8))
    }

    private static func errorJSON(_ status: Int, _ code: String, _ message: String) -> HTTPResponse {
        HTTPResponse(status: status, body: (try? JSONSerialization.data(withJSONObject: ["error": ["code": code, "message": message]], options: [.sortedKeys])) ?? Data("{}".utf8))
    }

    private static func mcpResult(id: Any, result: [String: Any]) -> HTTPResponse { okJSON(["jsonrpc": "2.0", "id": id, "result": result]) }
    private static func mcpError(id: Any, code: Int, message: String) -> HTTPResponse { okJSON(["jsonrpc": "2.0", "id": id, "error": ["code": code, "message": message]]) }
}
