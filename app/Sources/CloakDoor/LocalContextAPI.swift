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
    public let offlineSessionEnforced: Bool
    public let tokenTor: Bool
    public let privateTerms: [String]
    public let securityProfile: String
    public let pearlHasAPIKey: Bool
    public let pearlDataDir: String?
    public let blackthornHasAPIKey: Bool
    public let taskmarketTorSocketProvider: (@MainActor @Sendable () -> String?)?
    public let onTaskmarketProposal: (@MainActor @Sendable ([String: Any]) -> Void)?
    public let onDomainProposal: (@MainActor @Sendable (String) -> Void)?
    public let aztecStatusProvider: (@MainActor @Sendable (String?, String?, String?) -> [String: Any])?

    public init(
        approvedFolders: [String] = [], profile: PortableAIProfile = .empty,
        sharedProfileCategories: Set<AIProfileCategory> = Set(AIProfileCategory.allCases),
        memoryEnabled: Bool = false, memory: LocalMemoryStore.Contents = .init(),
        scopedProject: ProjectProfile? = nil, ragIndex: LocalFolderRAGIndex = .shared,
        inboxStore: PrivateInboxStore = .shared,
        taskmarketDataDir: String? = nil, taskmarketSecurityProfile: String? = nil,
        offlineSessionEnforced: Bool = false,
        tokenTor: Bool = true, privateTerms: [String] = [],
        securityProfile: String? = nil, pearlHasAPIKey: Bool = false, pearlDataDir: String? = nil,
        blackthornHasAPIKey: Bool = false,
        taskmarketTorSocketProvider: (@MainActor @Sendable () -> String?)? = nil,
        onTaskmarketProposal: (@MainActor @Sendable ([String: Any]) -> Void)? = nil,
        onDomainProposal: (@MainActor @Sendable (String) -> Void)? = nil,
        aztecStatusProvider: (@MainActor @Sendable (String?, String?, String?) -> [String: Any])? = nil
    ) {
        self.approvedFolders = approvedFolders.map(LocalFolderRAGIndex.canonicalPath).filter { !$0.isEmpty }
        self.profile = profile; self.sharedProfileCategories = sharedProfileCategories
        self.memoryEnabled = memoryEnabled; self.memory = memory; self.scopedProject = scopedProject
        self.ragIndex = ragIndex; self.inboxStore = inboxStore
        self.taskmarketDataDir = taskmarketDataDir; self.taskmarketSecurityProfile = taskmarketSecurityProfile
        self.offlineSessionEnforced = offlineSessionEnforced
        self.tokenTor = tokenTor; self.privateTerms = privateTerms
        let resolvedProfile = securityProfile?.trimmingCharacters(in: .whitespacesAndNewlines)
        let fallbackProfile = taskmarketSecurityProfile?.trimmingCharacters(in: .whitespacesAndNewlines)
        self.securityProfile = (resolvedProfile?.isEmpty == false ? resolvedProfile! : nil)
            ?? (fallbackProfile?.isEmpty == false ? fallbackProfile! : nil)
            ?? "localOnly"
        self.pearlHasAPIKey = pearlHasAPIKey
        self.pearlDataDir = pearlDataDir
        self.blackthornHasAPIKey = blackthornHasAPIKey
        self.taskmarketTorSocketProvider = taskmarketTorSocketProvider
        self.onTaskmarketProposal = onTaskmarketProposal
        self.onDomainProposal = onDomainProposal
        self.aztecStatusProvider = aztecStatusProvider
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
        case (_, "/v1/context/posture"):
            return await denyHardBlocked(.modifySecurityPosture, path: "/v1/context/posture", fallback: "Modifying security posture or policy is not permitted.", app: app, purpose: purpose, pc: permissionCenter)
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

    private static func writeDraftData(title: String, content: String, folderName: String?, privateInboxOnly: Bool = false, purpose: String?, endpoint: String, app: AgentApp, pc: PermissionCenter, snapshot: LocalContextSnapshot) async -> Result<[String: Any], APIError> {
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
                if privateInboxOnly {
                    return .failure(APIError(
                        status: 403,
                        code: "folder_not_approved",
                        message: "This tool may only write drafts to Private Inbox, not folder-scoped grants. "
                            + "Grant unscoped write_drafts (Private Inbox) in Cloak Permission Center to unblock."
                    ))
                }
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
        if snapshot.offlineSessionEnforced {
            return errorJSON(403, "offline_session_blocked", "Offline Session is active — Remote MCP Bridge is disabled.")
        }
        if snapshot.taskmarketSecurityProfile != "privateCloud" {
            return errorJSON(403, "security_profile_blocked", "Remote MCP Bridge requires Cloud allowed (Private Cloud) posture with zero clearnet exceptions under Local-only or Tor-only.")
        }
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
            let combined = allMcpToolDefinitions(includeLocalOnly: remoteLease == nil && allowedTools == nil)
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
            case "cloak_tacit_review" where remoteLease == nil && allowedTools == nil:
                struct Req: Encodable {
                    let path: String
                }
                struct Res: Decodable {
                    let title: String
                    let content: String
                }
                let path = (args["path"] as? String) ?? ""
                if let pair: Res = try? CloakFFI.invoke(
                    "starfish.review_checklist",
                    params: Req(path: path)
                ) {
                    outcome = await writeDraftData(
                        title: pair.title,
                        content: pair.content,
                        folderName: nil,
                        privateInboxOnly: true,
                        purpose: purpose ?? "Tacit review checklist",
                        endpoint: endpoint,
                        app: app,
                        pc: pc,
                        snapshot: snapshot
                    )
                } else {
                    outcome = .failure(APIError(
                        status: 400,
                        code: "invalid_path",
                        message: "Choose Pay, STARFISH, Prove, or PQ (case-insensitive)."
                    ))
                }
            case "cloak_aztec_status" where remoteLease == nil && allowedTools == nil:
                outcome = await runAuthorizedRead(
                    app: app, pc: pc, endpoint: endpoint, purpose: purpose,
                    defaultPurpose: "Read Aztec Private & zk.money action-graph readiness and optional offline link/quote check",
                    auditDetail: "Returned read-only Aztec Private & zk.money action-graph status."
                ) {
                    let inspectUrl = (args["inspectUrl"] as? String) ?? (args["inspect_url"] as? String)
                    let fundAsset = (args["fundingAsset"] as? String) ?? (args["funding_asset"] as? String)
                    let fundAmt = (args["fundingAmountDecimal"] as? String)
                        ?? (args["funding_amount_decimal"] as? String)
                    if let provider = snapshot.aztecStatusProvider {
                        return .success(provider(inspectUrl, fundAsset, fundAmt))
                    }
                    let online = !snapshot.offlineSessionEnforced && snapshot.securityProfile != "localOnly"
                    let fallbackInput = AztecActionGraphInput(
                        network: .testnet, online: online, offlineSessionEnforced: snapshot.offlineSessionEnforced
                    )
                    return .success(AztecActionGraph.evaluate(fallbackInput).toAgentJSON(
                        input: fallbackInput, inspectUrl: inspectUrl,
                        fundingAsset: fundAsset, fundingAmountDecimal: fundAmt
                    ))
                }
            case "cloak_tacit_registry" where remoteLease == nil && allowedTools == nil:
                outcome = await runAuthorizedRead(
                    app: app, pc: pc, endpoint: endpoint, purpose: purpose,
                    defaultPurpose: "Read Tacit/STARFISH registry and action-graph preconditions",
                    auditDetail: "Returned pinned Tacit/STARFISH registry and action-graph preconditions."
                ) {
                    guard let data = try? CloakFFI.invokeRawJSONData("starfish.registry"),
                          let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else {
                        return .failure(APIError(
                            status: 500, code: "registry_unavailable",
                            message: "Could not load pinned Tacit/STARFISH registry."
                        ))
                    }
                    return .success(obj)
                }
            case "cloak_starfish_verify_archive" where remoteLease == nil && allowedTools == nil:
                struct ArchiveReq: Encodable { let rawJson: String }
                let rawJson = (args["rawJson"] as? String) ?? (args["raw_json"] as? String) ?? ""
                outcome = await runAuthorizedRead(
                    app: app, pc: pc, endpoint: endpoint, purpose: purpose,
                    defaultPurpose: "Verify public STARFISH V2 migration archive offline",
                    auditDetail: "Verified public STARFISH archive offline."
                ) {
                    do {
                        let reqData = try JSONEncoder().encode(ArchiveReq(rawJson: rawJson))
                        let reqStr = String(decoding: reqData, as: UTF8.self)
                        let outData = try await Task.detached(priority: .userInitiated) {
                            try CloakFFI.invokeRawJSONData("starfish.verify_archive", rawParamsJSON: reqStr)
                        }.value
                        let reportObj = (try? JSONSerialization.jsonObject(with: outData)) ?? [:]
                        return .success([
                            "report": reportObj,
                            "zkProofsVerifiedOffline": false,
                            "note": "Verified SHA-256 tacit-v2-list commitments, state chain, and "
                                + "u128 totals offline. SP1/Ziren ZK proofs are NOT verified offline.",
                        ])
                    } catch {
                        return .failure(APIError(
                            status: 400, code: "invalid_archive",
                            message: "\(error.localizedDescription) Provide a complete public "
                                + "STARFISH JSON archive from genesis (<= 1 MiB) and do not retry "
                                + "an uncertain move."
                        ))
                    }
                }
            case let monTool where monTool.hasPrefix("cloak_monerium_")
                && remoteLease == nil && allowedTools == nil:
                outcome = await domainToolData(
                    op: "monerium.mcp_call",
                    name: monTool,
                    args: args,
                    isRemote: false,
                    purpose: purpose,
                    endpoint: endpoint,
                    app: app,
                    pc: pc,
                    snapshot: snapshot
                )
            case "cloak_tacit_journal_status" where remoteLease == nil && allowedTools == nil:
                outcome = await runAuthorizedRead(
                    app: app, pc: pc, endpoint: endpoint, purpose: purpose,
                    defaultPurpose: "Read recovered STARFISH bookmarks, live yield advisory, and staged operation journal",
                    auditDetail: "Returned read-only STARFISH recovery and operation journal status."
                ) {
                    struct DirReq: Encodable { let dataDir: String? }
                    let reqData = try? JSONEncoder().encode(DirReq(dataDir: snapshot.taskmarketDataDir))
                    let reqStr = reqData.map { String(decoding: $0, as: UTF8.self) } ?? "{}"
                    guard let data = try? CloakFFI.invokeRawJSONData(
                        "starfish.journal_snapshot",
                        rawParamsJSON: reqStr
                    ),
                        let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any]
                    else {
                        return .failure(APIError(
                            status: 500, code: "journal_unavailable",
                            message: "Could not read STARFISH recovery journal."
                        ))
                    }
                    return .success(obj)
                }
            case let zamaTool where (
                zamaTool == "cloak_zama_status"
                    || zamaTool == "cloak_zama_list_activity"
                    || zamaTool == "cloak_zama_propose_payment"
                    || zamaTool == "cloak_zama_read_balance_status"
            ) && remoteLease == nil && allowedTools == nil:
                outcome = await domainToolData(
                    op: "zama.mcp_call",
                    name: zamaTool,
                    args: args,
                    isRemote: false,
                    purpose: purpose,
                    endpoint: endpoint,
                    app: app,
                    pc: pc,
                    snapshot: snapshot
                )
            case let gvpnTool where gvpnTool.hasPrefix("cloak_gnosis_vpn_")
                && remoteLease == nil && allowedTools == nil:
                outcome = await domainToolData(
                    op: "gnosis_vpn.mcp_call",
                    name: gvpnTool,
                    args: args,
                    isRemote: false,
                    purpose: purpose,
                    endpoint: endpoint,
                    app: app,
                    pc: pc,
                    snapshot: snapshot
                )
            case let tm where tm.hasPrefix("cloak_tm_"):
                outcome = await taskmarketToolData(name: tm, args: args, isRemote: remoteLease != nil, purpose: purpose, endpoint: endpoint, app: app, pc: pc, snapshot: snapshot)
            case let sci where sci.hasPrefix("cloak_bio_")
                || sci.hasPrefix("cloak_mol_")
                || sci.hasPrefix("cloak_science_")
                || sci.hasPrefix("cloak_notebook_")
                || sci.hasPrefix("cloak_arkhai_")
                || sci.hasPrefix("cloak_malibu_")
                || sci.hasPrefix("cloak_gray_")
                || sci.hasPrefix("cloak_yukon_")
                || sci.hasPrefix("cloak_darkbloom_")
                || sci.hasPrefix("cloak_swarm_")
                || sci.hasPrefix("cloak_visa_")
                || sci.hasPrefix("cloak_siwa_")
                || sci.hasPrefix("cloak_wallet_"):
                outcome = await domainToolData(op: "app_platform.mcp_call", name: sci, args: args, isRemote: remoteLease != nil, purpose: purpose, endpoint: endpoint, app: app, pc: pc, snapshot: snapshot)
            case let pack where pack.hasPrefix("cloak_pack_"):
                outcome = await domainToolData(op: "agent_home.mcp_call", name: pack, args: args, isRemote: remoteLease != nil, purpose: purpose, endpoint: endpoint, app: app, pc: pc, snapshot: snapshot)
            case let imd where imd.hasPrefix("cloak_imd_"):
                outcome = await domainToolData(op: "imd.mcp_call", name: imd, args: args, isRemote: remoteLease != nil, purpose: purpose, endpoint: endpoint, app: app, pc: pc, snapshot: snapshot)
            case let poidh where poidh.hasPrefix("cloak_poidh_"):
                outcome = await domainToolData(op: "poidh.mcp_call", name: poidh, args: args, isRemote: remoteLease != nil, purpose: purpose, endpoint: endpoint, app: app, pc: pc, snapshot: snapshot)
            case let pearl where pearl.hasPrefix("cloak_pearl_"):
                outcome = await pearlToolData(name: pearl, args: args, isRemote: remoteLease != nil, purpose: purpose, endpoint: endpoint, app: app, pc: pc, snapshot: snapshot)
            case let bt where bt.hasPrefix("cloak_blackthorn_"):
                outcome = await blackthornToolData(
                    name: bt,
                    args: args,
                    isRemote: remoteLease != nil,
                    purpose: purpose,
                    endpoint: endpoint,
                    app: app,
                    pc: pc,
                    snapshot: snapshot
                )
            case "cloak_regents_describe", "cloak_regents_prepare", "cloak_regents_skill_check",
                 "cloak_models_matrix", "cloak_models_adopt_scan", "cloak_sessions_import_scrub",
                 "cloak_kv_cache_inspect", "cloak_lora_plan_or_propose", "cloak_speculative_check", "cloak_routines_manage":
                outcome = await localAIToolData(name: name, args: args, purpose: purpose, endpoint: endpoint, app: app, pc: pc, snapshot: snapshot, remoteLease: remoteLease)
            default:
                return mcpError(id: id, code: -32601, message: "Unknown Cloak Context tool: \(name)")
            }
            switch outcome {
            case .success(let payload):
                var text = (try? JSONSerialization.data(withJSONObject: payload, options: [.prettyPrinted, .sortedKeys])).flatMap { String(data: $0, encoding: .utf8) } ?? "{}"
                if let remoteLease {
                    do {
                        let scrubbed = try CloakFFI.scrubAndRecordHermesRemoteMCP(
                            dataDir: remoteLease.dataDir,
                            leaseID: remoteLease.leaseID,
                            jsonUTF8: text
                        )
                        if let blockReason = scrubbedRemoteMCPBlockReason(scrubbed.jsonUTF8) {
                            return mcpError(id: id, code: -32003, message: blockReason)
                        }
                        text = scrubbed.jsonUTF8
                    } catch {
                        return mcpError(
                            id: id,
                            code: -32003,
                            message: "Blocked Remote MCP response: secret redaction could not complete."
                        )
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

    static func scrubbedRemoteMCPBlockReason(_ jsonUTF8: String) -> String? {
        guard let data = jsonUTF8.data(using: .utf8),
              let parsed = try? JSONSerialization.jsonObject(with: data) else {
            return "Blocked Remote MCP response: redacted payload could not be verified."
        }
        if let obj = parsed as? [String: Any],
           (obj["error"] as? String) == "remote_mcp_redaction_failed" {
            return "Blocked Remote MCP response: unredactable secret pattern detected."
        }
        return nil
    }

    private static func mcpTool(_ name: String, _ desc: String, required: [String] = [], props: [String: Any] = [:]) -> [String: Any] {
        var allProps = props
        allProps["purpose"] = ["type": "string", "description": "Short plain-English reason shown to the user if Cloak asks for permission."]
        var schema: [String: Any] = ["type": "object", "properties": allProps]
        if !required.isEmpty { schema["required"] = required }
        return ["name": name, "description": desc, "inputSchema": schema]
    }

    private static let remoteSafeTaskmarketTools: Set<String> = [
        "cloak_tm_status", "cloak_tm_list_tasks", "cloak_tm_get_task", "cloak_tm_list_submissions",
        "cloak_tm_inspect_submission", "cloak_tm_abstract_task", "cloak_tm_draft_task_request",
        "cloak_tm_register_holdout_suite", "cloak_tm_deabstract_submission", "cloak_tm_stage_and_check",
        "cloak_tm_propose_action", "cloak_tm_list_ops", "cloak_tm_get_op", "cloak_tm_action_queue",
        "cloak_tm_poll_events", "cloak_tm_reconcile_op", "cloak_tm_search_playbooks",
        "cloak_tm_record_dead_end", "cloak_tm_notify_match",
    ]
    private actor TaskmarketMCPGate {
        func run<T: Sendable>(_ work: @Sendable () throws -> T) -> Result<T, CloakFFIError> {
            do { return .success(try work()) }
            catch let e as CloakFFIError { return .failure(e) }
            catch { return .failure(CloakFFIError(code: "taskmarket_error", message: error.localizedDescription)) }
        }
    }
    private static let taskmarketGate = TaskmarketMCPGate()

    private static func localAIToolData(name: String, args: [String: Any], purpose: String?, endpoint: String, app: AgentApp, pc: PermissionCenter, snapshot: LocalContextSnapshot, remoteLease: (leaseID: String, dataDir: String)?) async -> Result<[String: Any], APIError> {
        if remoteLease != nil {
            return .failure(APIError(status: 403, code: "remote_mcp_tool_forbidden", message: "Tool '\(name)' is not permitted over Remote MCP Bridge."))
        }
        let action = args["action"] as? String
        let scope: AgentPermissionScope? = switch name {
        case "cloak_regents_describe", "cloak_regents_prepare", "cloak_regents_skill_check": nil
        case "cloak_models_adopt_scan": (args["adoptPath"] is String) ? .writeDrafts : .readLibraryFiles
        case "cloak_sessions_import_scrub", "cloak_kv_cache_inspect": .readMemory
        case "cloak_lora_plan_or_propose": action == "propose" ? .writeDrafts : .readProjects
        case "cloak_routines_manage": (action == "upsert" || action == "remove") ? .writeDrafts : .readProjects
        case "cloak_speculative_check": (args["targetPath"] != nil || args["draftPath"] != nil || (args["baselineTps"] as? Double) == nil || (args["draftTps"] as? Double) == nil) ? .readLibraryFiles : .readProjects
        default: .readProjects
        }
        if let scope, case .denied(let c, let m) = await pc.authorize(appID: app.id, appName: app.name, scope: scope, endpoint: endpoint, purpose: purpose ?? "Local AI MCP tool \(name)") {
            return .failure(APIError(status: 403, code: c, message: m))
        }
        do {
            let argData = (try? JSONSerialization.data(withJSONObject: args)) ?? Data("{}".utf8)
            let home = FileManager.default.homeDirectoryForCurrentUser.path
            let dataDir = snapshot.taskmarketDataDir
            let profile = snapshot.offlineSessionEnforced ? "localOnly" : (snapshot.taskmarketSecurityProfile.flatMap { $0.isEmpty ? nil : $0 } ?? "localOnly")
            let resData = try await Task.detached(priority: .userInitiated) {
                try CloakFFI.localAIMcpDispatch(dataDir: dataDir, homeDir: home, name: name, argumentsJSON: argData, profile: profile)
            }.value
            let obj = (try? JSONSerialization.jsonObject(with: resData) as? [String: Any]) ?? ["result": String(data: resData, encoding: .utf8) ?? "{}"]
            if let scope {
                pc.appendOutcomeAudit(appID: app.id, appName: app.name, endpoint: endpoint, scope: scope, purpose: purpose, detail: "Invoked Local AI MCP tool \(name).")
            }
            return .success(obj)
        } catch {
            return .failure(APIError(status: 400, code: "local_ai_mcp_error", message: error.localizedDescription))
        }
    }

    private static let taskmarketForbiddenCodes: Set<String> = [
        "permission_forbidden", "taskmarket_disabled", "remote_host_path_forbidden",
        "disclosure_blocked", "network_gate_blocked", "remote_mcp_tool_forbidden", "tor_required",
    ]

    private static let domainForbiddenCodes: Set<String> = [
        "scientific_safety_boundary_violation", "network_gate_blocked", "tor_required", "unverified_contract",
        "unpinned_contract", "legal_non_delegable", "approval_required", "remote_host_path_forbidden",
        "unsafe_path", "disclosure_blocked", "disclosure_guard_blocked", "prompt_injection_blocked",
        "secret_detected", "handoff_secret_detected", "handoff_tampered_or_stale",
        "handoff_unreadable_or_symlink", "handoff_not_regular_file", "security_profile_blocked",
        "offline_session_blocked", "tor_only_clearnet_blocked", "remote_mcp_tool_forbidden",
        "permission_forbidden", "policy_epoch_drift", "state_snapshot_drift", "imd_blocked", "poidh_blocked",
        "yukon_path_forbidden", "yukon_duplicate_dispatch", "yukon_policy_blocked",
        "approval_expired", "approval_stage_mismatch", "artifact_digest_mismatch",
    ]

    private static func dispatchRawFFITool(
        name: String, encodeErr: String, defaultPurpose: String, endpoint: String, scope: AgentPermissionScope,
        purpose: String?, app: AgentApp, pc: PermissionCenter,
        buildPayload: () async -> [String: Any],
        invoke: @Sendable (String) async -> Result<Data, CloakFFIError>,
        statusForCode: (String) -> Int
    ) async -> Result<[String: Any], APIError> {
        if case .denied(let c, let m) = await pc.authorize(appID: app.id, appName: app.name, scope: scope, endpoint: endpoint, purpose: purpose ?? defaultPurpose) {
            return .failure(APIError(status: 403, code: c, message: m))
        }
        let payload = await buildPayload()
        guard let reqData = try? JSONSerialization.data(withJSONObject: payload),
              let reqJSON = String(data: reqData, encoding: .utf8) else {
            return .failure(APIError(status: 400, code: "invalid_request", message: encodeErr))
        }
        switch await invoke(reqJSON) {
        case .success(let data):
            let obj = (try? JSONSerialization.jsonObject(with: data) as? [String: Any]) ?? ["ok": true]
            pc.appendOutcomeAudit(appID: app.id, appName: app.name, endpoint: endpoint, scope: scope, purpose: purpose, detail: "Invoked \(name).")
            return .success(obj)
        case .failure(let err):
            return .failure(APIError(status: statusForCode(err.code), code: err.code, message: err.message))
        }
    }

    private static func invokeDetachedRawFFI(_ op: String, fallbackCode: String, rawParamsJSON: String) async -> Result<Data, CloakFFIError> {
        await Task.detached(priority: .userInitiated) {
            do { return .success(try CloakFFI.invokeRawJSONData(op, rawParamsJSON: rawParamsJSON)) }
            catch let e as CloakFFIError { return .failure(e) }
            catch { return .failure(CloakFFIError(code: fallbackCode, message: error.localizedDescription)) }
        }.value
    }

    private static func taskmarketToolData(name: String, args: [String: Any], isRemote: Bool, purpose: String?, endpoint: String, app: AgentApp, pc: PermissionCenter, snapshot: LocalContextSnapshot) async -> Result<[String: Any], APIError> {
        if isRemote && !remoteSafeTaskmarketTools.contains(name) {
            return .failure(APIError(status: 403, code: "remote_mcp_tool_forbidden", message: "Tool '\(name)' is not permitted over Remote MCP Bridge."))
        }
        let scope: AgentPermissionScope = switch name {
        case "cloak_tm_stage_and_check": (isRemote && args["inlineContent"] != nil) ? .writeDrafts : .readLibraryFiles
        case "cloak_tm_abstract_task", "cloak_tm_draft_task_request", "cloak_tm_register_holdout_suite", "cloak_tm_deabstract_submission", "cloak_tm_propose_action", "cloak_tm_record_dead_end": .writeDrafts
        case "cloak_tm_get_task" where (args["createWorkspace"] as? Bool) == true: .writeDrafts
        default: .readProjects
        }
        let result = await dispatchRawFFITool(
            name: name, encodeErr: "Could not encode Taskmarket MCP arguments.", defaultPurpose: "Taskmarket MCP tool \(name)",
            endpoint: endpoint, scope: scope, purpose: purpose, app: app, pc: pc,
            buildPayload: {
                var payload: [String: Any] = ["name": name, "arguments": args, "callerLabel": app.name, "isRemote": isRemote, "offlineSessionEnforced": snapshot.offlineSessionEnforced]
                if let dir = snapshot.taskmarketDataDir, !dir.isEmpty { payload["dataDir"] = dir }
                if let prof = snapshot.taskmarketSecurityProfile, !prof.isEmpty { payload["securityProfile"] = prof }
                if let sock = snapshot.taskmarketTorSocketProvider?(), !sock.isEmpty { payload["torSocksUnixPath"] = sock }
                if name == "cloak_tm_abstract_task" || name == "cloak_tm_draft_task_request" || name == "cloak_tm_stage_and_check" {
                    let probeText: String
                    if name == "cloak_tm_abstract_task" {
                        probeText = (args["brief"] as? String) ?? ""
                    } else if name == "cloak_tm_draft_task_request" {
                        probeText = "\((args["title"] as? String) ?? "") \((args["description"] as? String) ?? "")"
                    } else if let inline = args["inlineContent"] as? String {
                        probeText = String(inline.prefix(8_000))
                    } else if !isRemote, let p = args["sourcePath"] as? String {
                        probeText = await probeStagingText(dataDir: snapshot.taskmarketDataDir, sourcePath: p)
                    } else {
                        probeText = ""
                    }
                    let corpus = await buildPrivateCorpus(probeText: probeText, snapshot: snapshot)
                    if !corpus.isEmpty { payload["privateCorpus"] = corpus }
                }
                return payload
            },
            invoke: { reqJSON in await taskmarketGate.run { try CloakFFI.invokeRawJSONData("app_platform.mcp_call", rawParamsJSON: reqJSON) } },
            statusForCode: { taskmarketForbiddenCodes.contains($0) ? 403 : 400 }
        )
        if case .success(let obj) = result {
            if name == "cloak_tm_propose_action", let op = obj["operation"] as? [String: Any] {
                snapshot.onTaskmarketProposal?(op)
            } else if name == "cloak_tm_notify_match", (obj["notified"] as? Bool) == true, let alert = obj["alert"] as? [String: Any] {
                snapshot.onTaskmarketProposal?(alert)
            }
        }
        return result
    }

    private static func pearlToolData(
        name: String, args: [String: Any], isRemote: Bool, purpose: String?, endpoint: String,
        app: AgentApp, pc: PermissionCenter, snapshot: LocalContextSnapshot
    ) async -> Result<[String: Any], APIError> {
        let scope: AgentPermissionScope = (name == "cloak_pearl_propose_run") ? .writeDrafts : .readProjects
        let result = await dispatchRawFFITool(
            name: name, encodeErr: "Could not encode Pearl MCP arguments.", defaultPurpose: "Pearl MCP tool \(name)",
            endpoint: endpoint, scope: scope, purpose: purpose, app: app, pc: pc,
            buildPayload: {
                var payload: [String: Any] = [
                    "name": name, "arguments": args, "profile": snapshot.securityProfile,
                    "hasApiKey": snapshot.pearlHasAPIKey, "isRemoteLease": isRemote,
                    "offlineSessionEnforced": snapshot.offlineSessionEnforced,
                    "torRunning": (snapshot.taskmarketTorSocketProvider?() ?? "").isEmpty == false,
                ]
                if let dir = snapshot.pearlDataDir ?? snapshot.taskmarketDataDir, !dir.isEmpty { payload["dataDir"] = dir }
                return payload
            },
            invoke: { await invokeDetachedRawFFI("pearl.mcp_dispatch", fallbackCode: "pearl_error", rawParamsJSON: $0) },
            statusForCode: {
                switch $0 {
                case "pearl_profile_blocked", "pearl_residency_mismatch", "permission_forbidden", "network_gate_blocked": 403
                case "pearl_not_configured", "pearl_unauthorized": 401
                case "pearl_credit_exhausted", "pearl_spend_cap_exceeded": 402
                case "pearl_model_not_found": 404
                case "pearl_concurrency_limit", "pearl_rate_limited": 429
                case "pearl_tor_required": 503
                default: 400
                }
            }
        )
        if case .success = result, name == "cloak_pearl_propose_run" {
            snapshot.onDomainProposal?(name)
        }
        return result
    }

    private static func blackthornToolData(
        name: String,
        args: [String: Any],
        isRemote: Bool,
        purpose: String?,
        endpoint: String,
        app: AgentApp,
        pc: PermissionCenter,
        snapshot: LocalContextSnapshot
    ) async -> Result<[String: Any], APIError> {
        await dispatchRawFFITool(
            name: name,
            encodeErr: "Could not encode Blackthorn MCP arguments.",
            defaultPurpose: "Arcium Blackthorn MCP tool \(name)",
            endpoint: endpoint,
            scope: .readProjects,
            purpose: purpose,
            app: app,
            pc: pc,
            buildPayload: {
                var payload: [String: Any] = [
                    "name": name,
                    "arguments": args,
                    "securityProfile": snapshot.securityProfile,
                    "hasApiKey": snapshot.blackthornHasAPIKey,
                    "isRemoteLease": isRemote,
                    "offlineSessionEnforced": snapshot.offlineSessionEnforced,
                    "torRunning": (snapshot.taskmarketTorSocketProvider?() ?? "").isEmpty == false,
                ]
                if let dir = snapshot.pearlDataDir ?? snapshot.taskmarketDataDir, !dir.isEmpty {
                    payload["dataDir"] = dir
                }
                return payload
            },
            invoke: {
                await invokeDetachedRawFFI("blackthorn.mcp_dispatch", fallbackCode: "blackthorn_error", rawParamsJSON: $0)
            },
            statusForCode: {
                switch $0 {
                case "blackthorn_profile_blocked", "blackthorn_offline_blocked", "permission_forbidden":
                    403
                case "blackthorn_network_error":
                    503
                default:
                    400
                }
            }
        )
    }

    private static func runAuthorizedRead(
        app: AgentApp, pc: PermissionCenter, endpoint: String,
        purpose: String?, defaultPurpose: String, auditDetail: String,
        body: () async -> Result<[String: Any], APIError>
    ) async -> Result<[String: Any], APIError> {
        switch await pc.authorize(
            appID: app.id, appName: app.name, scope: .readProjects,
            endpoint: endpoint, purpose: purpose ?? defaultPurpose
        ) {
        case .denied(let c, let m):
            return .failure(APIError(status: 403, code: c, message: m))
        case .allowed:
            let result = await body()
            if case .success = result {
                pc.appendOutcomeAudit(
                    appID: app.id, appName: app.name, endpoint: endpoint,
                    scope: .readProjects, purpose: purpose, detail: auditDetail
                )
            }
            return result
        }
    }

    private struct ProbeRes: Decodable, Sendable {
        let text: String
    }

    private static func probeFFIText<P: Encodable & Sendable>(_ op: String, params: P) async -> String {
        let probed = await taskmarketGate.run { try CloakFFI.invoke(op, params: params) as ProbeRes }
        return (try? probed.get().text) ?? ""
    }

    private static func probeStagingText(dataDir: String?, sourcePath: String) async -> String {
        struct ProbeReq: Encodable, Sendable {
            let dataDir: String?
            let sourcePath: String
        }
        return await probeFFIText("taskmarket.safe_staging_probe", params: ProbeReq(dataDir: dataDir, sourcePath: sourcePath))
    }

    private static func probeNotebookSource(dataDir: String?, documentId: String) async -> String {
        struct ProbeReq: Encodable, Sendable {
            let dataDir: String?
            let documentId: String
        }
        return await probeFFIText("notebooks.safe_source_probe", params: ProbeReq(dataDir: dataDir, documentId: documentId))
    }

    /// Concatenates top-level `rationale`, `batchLabel`, and up to 16 `payments[].rationale`
    /// strings so batch items cannot bypass PII disclosure checks.
    static func zamaPaymentCorpusProbeText(from args: [String: Any]) -> String {
        var parts: [String] = []
        if let top = (args["rationale"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !top.isEmpty {
            parts.append(String(top.prefix(1_024)))
        }
        if let label = (args["batchLabel"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !label.isEmpty {
            parts.append(String(label.prefix(128)))
        }
        if let payments = args["payments"] as? [Any] {
            for entry in payments.prefix(16) {
                if let item = entry as? [String: Any],
                   let r = (item["rationale"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
                   !r.isEmpty {
                    parts.append(String(r.prefix(1_024)))
                }
            }
        }
        return parts.joined(separator: " ")
    }

    private static func buildPrivateCorpus(probeText: String, snapshot: LocalContextSnapshot) async -> [[String]] {
        let rag = snapshot.ragIndex, mem = snapshot.memory, proj = snapshot.scopedProject, folders = snapshot.approvedFolders
        return await Task.detached(priority: .utility) {
            rag.buildPrivateCorpus(probeText: probeText, userMarkdown: mem.user, memoryMarkdown: mem.memory,
                                   projectName: proj?.name, projectNotes: proj?.localNotes, folders: folders)
        }.value
    }

    private static func domainToolData(op: String, name: String, args: [String: Any], isRemote: Bool, purpose: String?, endpoint: String, app: AgentApp, pc: PermissionCenter, snapshot: LocalContextSnapshot) async -> Result<[String: Any], APIError> {
        if isRemote && (name == "cloak_pack_rehearse_handoff"
            || name == "cloak_poidh_propose_tx"
            || name.hasPrefix("cloak_darkbloom_")
            || name.hasPrefix("cloak_swarm_")
            || name.hasPrefix("cloak_visa_")
            || name.hasPrefix("cloak_siwa_")
            || name.hasPrefix("cloak_gnosis_vpn_")
            || name.hasPrefix("cloak_wallet_")) {
            return .failure(APIError(status: 403, code: "remote_mcp_tool_forbidden", message: "Tool '\(name)' is not permitted over Remote MCP Bridge."))
        }
        let scopes: [AgentPermissionScope] = switch name {
        case "cloak_mol_stage_upload": [(isRemote && args["inlineContent"] != nil) ? .writeDrafts : .readLibraryFiles]
        case "cloak_notebook_attach_file", "cloak_yukon_inspect_checkout", "cloak_swarm_dedupe_scan": [.readLibraryFiles]
        case "cloak_yukon_stage_candidate": [.readLibraryFiles, .writeDrafts]
        case "cloak_poidh_preflight_proof" where ((args["filePath"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty == false): [.readLibraryFiles]
        case "cloak_yukon_ledger" where (args["action"] as? String) != "list": [.writeDrafts]
        case "cloak_bio_stage_openlabs_post", "cloak_bio_propose_openlabs_post", "cloak_bio_propose_launch_action",
             "cloak_mol_propose_upload", "cloak_mol_propose_role_change", "cloak_mol_propose_tokenization",
             "cloak_science_reconcile_op", "cloak_pack_rehearse_handoff", "cloak_imd_draft_request",
             "cloak_imd_propose_request", "cloak_arkhai_propose_deal", "cloak_yukon_propose_submission",
             "cloak_poidh_propose_tx", "cloak_darkbloom_switch_model", "cloak_darkbloom_autopilot",
             "cloak_swarm_propose_download", "cloak_swarm_export_hf_cache",
             "cloak_visa_draft_save", "cloak_visa_propose_submission",
             "cloak_siwa_propose_grant": [.writeDrafts]
        case "cloak_zama_propose_payment", "cloak_monerium_draft_sepa_order",
             "cloak_gnosis_vpn_propose_switch", "cloak_wallet_propose_tx": [.writeDrafts]
        case let n where n.hasPrefix("cloak_notebook_") && !["cloak_notebook_list", "cloak_notebook_get", "cloak_notebook_get_cells", "cloak_notebook_get_outputs"].contains(n): [.writeDrafts]
        default: [.readProjects]
        }
        for preScope in scopes.dropLast() {
            if case .denied(let c, let m) = await pc.authorize(appID: app.id, appName: app.name, scope: preScope, endpoint: endpoint, purpose: purpose ?? "Cloak MCP tool \(name)") {
                return .failure(APIError(status: 403, code: c, message: m))
            }
        }
        let primaryScope = scopes.last ?? .readProjects
        let result = await dispatchRawFFITool(
            name: name, encodeErr: "Could not encode MCP arguments for \(name).", defaultPurpose: "Cloak MCP tool \(name)",
            endpoint: endpoint, scope: primaryScope, purpose: purpose, app: app, pc: pc,
            buildPayload: {
                var payload: [String: Any] = ["name": name, "arguments": args, "principalId": app.id.uuidString, "callerLabel": app.name, "isRemote": isRemote, "offlineSessionEnforced": snapshot.offlineSessionEnforced]
                if let dir = snapshot.taskmarketDataDir, !dir.isEmpty { payload["dataDir"] = dir }
                if let prof = snapshot.taskmarketSecurityProfile, !prof.isEmpty { payload["securityProfile"] = prof }
                let effectiveTerms: [String] = {
                    var seen = Set<String>()
                    var merged: [String] = []
                    for term in snapshot.privateTerms + (snapshot.scopedProject?.parsedPrivateTerms ?? []) {
                        let clean = term.trimmingCharacters(in: .whitespacesAndNewlines)
                        let key = clean.lowercased()
                        if !clean.isEmpty, seen.insert(key).inserted { merged.append(clean) }
                    }
                    return merged
                }()
                let torKey = op == "imd.mcp_call" ? "torSocksProxy" : "torSocksUnixPath"
                if op == "imd.mcp_call" { payload["viaTor"] = snapshot.tokenTor }
                else { payload["requireTor"] = snapshot.tokenTor }
                if let sock = snapshot.taskmarketTorSocketProvider?(), !sock.isEmpty { payload[torKey] = sock }
                let probe: String?
                if op == "imd.mcp_call",
                   name == "cloak_imd_draft_request" || name == "cloak_imd_propose_request" {
                    let terms = Array(
                        Set(snapshot.privateTerms + (snapshot.scopedProject?.parsedPrivateTerms ?? []))
                    ).sorted()
                    if !terms.isEmpty { payload["privateTerms"] = terms }
                    probe = "\((args["brief"] as? String) ?? "") \((args["publicSourceUrl"] as? String) ?? "")"
                } else if op != "imd.mcp_call",
                          name == "cloak_bio_research"
                          || name == "cloak_bio_stage_openlabs_post"
                          || name == "cloak_mol_stage_upload" {
                    if !effectiveTerms.isEmpty { payload["privateTerms"] = effectiveTerms }
                    if name == "cloak_mol_stage_upload",
                       (args["inlineContent"] as? String) == nil,
                       !isRemote,
                       let sp = (args["sourcePath"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
                       !sp.isEmpty {
                        probe = await probeStagingText(dataDir: snapshot.taskmarketDataDir, sourcePath: sp)
                    } else if name == "cloak_bio_research" {
                        probe = (args["question"] as? String) ?? ""
                    } else {
                        let title = (args["title"] as? String) ?? ""
                        let body = (args["body"] as? String) ?? (args["inlineContent"] as? String) ?? ""
                        probe = "\(title) \(body)".trimmingCharacters(in: .whitespacesAndNewlines)
                    }
                } else if op != "imd.mcp_call", name == "cloak_notebook_publish_proposal" {
                    let docId = (args["documentId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
                    let srcPart = docId.isEmpty ? "" : await probeNotebookSource(dataDir: snapshot.taskmarketDataDir, documentId: docId)
                    let projPart = (args["remoteProject"] as? String) ?? ""
                    probe = "\(srcPart)\n\(projPart)".trimmingCharacters(in: .whitespacesAndNewlines)
                    if !effectiveTerms.isEmpty { payload["privateTerms"] = effectiveTerms }
                    var mergedTerms = (args["privateTerms"] as? [String]) ?? []
                    for t in effectiveTerms where !mergedTerms.contains(where: { $0.caseInsensitiveCompare(t) == .orderedSame }) {
                        mergedTerms.append(t)
                    }
                    if !mergedTerms.isEmpty {
                        var updatedArgs = args
                        updatedArgs["privateTerms"] = mergedTerms
                        payload["arguments"] = updatedArgs
                    }
                } else if op != "imd.mcp_call", name == "cloak_arkhai_compare_quotes" || name == "cloak_arkhai_propose_deal" {
                    if !effectiveTerms.isEmpty { payload["privateTerms"] = effectiveTerms }
                    probe = (args["rawQuotes"] as? String) ?? "\((args["reference"] as? String) ?? "") \((args["rationale"] as? String) ?? "")"
                } else if op != "imd.mcp_call", name == "cloak_poidh_preflight_proof" || name == "cloak_poidh_propose_tx" {
                    if !effectiveTerms.isEmpty { payload["privateTerms"] = effectiveTerms }
                    if name == "cloak_poidh_preflight_proof" {
                        let urlPart = (args["proofUrl"] as? String) ?? ""
                        let fp = (args["filePath"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
                        let filePart = (!isRemote && !fp.isEmpty) ? await probeStagingText(dataDir: snapshot.taskmarketDataDir, sourcePath: fp) : ""
                        probe = "\(urlPart) \(filePart)".trimmingCharacters(in: .whitespacesAndNewlines)
                    } else {
                        let act = args["action"] as? [String: Any]
                        let parts = [
                            act?["name"] as? String,
                            act?["description"] as? String,
                            act?["proofUrl"] as? String,
                            args["rationale"] as? String,
                        ].compactMap { $0 }.joined(separator: " ")
                        probe = parts.trimmingCharacters(in: .whitespacesAndNewlines)
                    }
                } else if op != "imd.mcp_call", name == "cloak_yukon_propose_submission" || (name == "cloak_yukon_ledger" && (args["action"] as? String) != "list") {
                    if !effectiveTerms.isEmpty { payload["privateTerms"] = effectiveTerms }
                    probe = "\((args["publicNote"] as? String) ?? "") \((args["hypothesis"] as? String) ?? "") \((args["notes"] as? String) ?? "")"
                } else if name == "cloak_zama_propose_payment" {
                    if !effectiveTerms.isEmpty { payload["privateTerms"] = effectiveTerms }
                    probe = zamaPaymentCorpusProbeText(from: args)
                } else if name == "cloak_gnosis_vpn_propose_switch" {
                    if !effectiveTerms.isEmpty { payload["privateTerms"] = effectiveTerms }
                    probe = (args["rationale"] as? String) ?? ""
                } else if name == "cloak_visa_draft_save"
                    || name == "cloak_visa_propose_submission"
                    || name == "cloak_visa_review_draft" {
                    if !effectiveTerms.isEmpty { payload["privateTerms"] = effectiveTerms }
                    let textPart = (args["text"] as? String) ?? ""
                    let rationalePart = (args["rationale"] as? String) ?? ""
                    let titlePart = (args["title"] as? String) ?? ""
                    probe = "\(titlePart) \(textPart) \(rationalePart)"
                        .trimmingCharacters(in: .whitespacesAndNewlines)
                } else if name == "cloak_monerium_draft_sepa_order" {
                    if !effectiveTerms.isEmpty { payload["privateTerms"] = effectiveTerms }
                    let r = (args["rationale"] as? String) ?? ""
                    let m = (args["memo"] as? String) ?? ""
                    let n = (args["recipientName"] as? String) ?? ""
                    probe = "\(n) \(m) \(r)".trimmingCharacters(in: .whitespacesAndNewlines)
                } else {
                    probe = nil
                }
                if let probe {
                    let cap = name == "cloak_zama_propose_payment" ? 18_000 : 8_000
                    let corpus = await buildPrivateCorpus(probeText: String(probe.prefix(cap)), snapshot: snapshot)
                    if !corpus.isEmpty { payload["privateCorpus"] = corpus }
                }
                return payload
            },
            invoke: { await invokeDetachedRawFFI(op, fallbackCode: "mcp_error", rawParamsJSON: $0) },
            statusForCode: { domainForbiddenCodes.contains($0) ? 403 : 400 }
        )
        if case .success = result,
           name.contains("_propose_")
            || name == "cloak_monerium_draft_sepa_order"
            || name == "cloak_notebook_publish_proposal"
            || name == "cloak_pack_rehearse_handoff"
            || name == "cloak_imd_draft_request" {
            snapshot.onDomainProposal?(name)
        }
        return result
    }

    private static func allMcpToolDefinitions(includeLocalOnly: Bool = true) -> [[String: Any]] {
        var list = mcpToolDefinitions
        if includeLocalOnly {
            list.append(mcpTool(
                "cloak_aztec_status",
                "Read Aztec Private & zk.money workspace phase, structured human/agent actionGraph unblock preconditions, "
                    + "pinned Oxide/zk.money v6 contracts, and optionally decode a wallet.zk.money link or quote DAI/USDC/USDT funding caps offline. "
                    + "Zero wallet keys, zero decrypted balances, zero bearer secrets.",
                props: [
                    "inspectUrl": ["type": "string", "description": "Optional wallet.zk.money/request# or /paylink# URL to inspect offline."],
                    "fundingAsset": ["type": "string", "enum": ["DAI", "USDC", "USDT"]],
                    "fundingAmountDecimal": ["type": "string", "description": "Optional positive decimal amount to check against zk.money caps."],
                ]
            ))
            list.append(mcpTool(
                "cloak_tacit_review",
                "Save an offline Tacit/STARFISH/Prove/PQ review checklist in Private Inbox with draft permission. No wallet access.",
                required: ["path"],
                props: ["path": ["type": "string", "enum": ["Pay", "STARFISH", "Prove", "PQ"]]]
            ))
            list.append(mcpTool(
                "cloak_tacit_registry",
                "Read Cloak's pinned Tacit/STARFISH V2 + ERC-8810 mainnet contract registry, "
                    + "quantum status notice, and action-graph unblock preconditions. "
                    + "Offline, zero wallet access."
            ))
            list.append(mcpTool(
                "cloak_starfish_verify_archive",
                "Verify a public STARFISH V2 migration archive offline (SHA-256 tacit-v2-list, "
                    + "state chain, u128 totals). Does not verify SP1/Ziren ZK proofs; "
                    + "zero wallet access or network.",
                required: ["rawJson"],
                props: ["rawJson": [
                    "type": "string",
                    "description": "Complete public STARFISH JSON archive from genesis (up to 1 MiB).",
                ]]
            ))
            list.append(mcpTool(
                "cloak_tacit_journal_status",
                "Read recovered STARFISH V2 archive bookmarks, live share valuations, "
                    + "exodus/successor recovery advisory, and staged operation journal status. "
                    + "Read-only, zero private keys."
            ))
        }
        if let data = try? CloakFFI.invokeRawJSONData("app_platform.mcp_tools"),
           let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
           let tools = obj["tools"] as? [[String: Any]] {
            list.append(contentsOf: tools)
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
