import CloakChat
import Foundation

/// Fresh snapshot of user-owned local knowledge resolved for one authenticated Connected App
/// at execution time. Never contains secrets, wallet keys, or unapproved folders.
public struct LocalContextSnapshot: Sendable {
    public let approvedFolders: [String]
    public let profile: PortableAIProfile
    public let sharedProfileCategories: Set<AIProfileCategory>
    public let memoryEnabled: Bool
    public let memory: LocalMemoryStore.Contents
    public let scopedProject: ProjectProfile?
    public let ragIndex: LocalFolderRAGIndex

    public init(
        approvedFolders: [String] = [],
        profile: PortableAIProfile = .empty,
        sharedProfileCategories: Set<AIProfileCategory> = Set(AIProfileCategory.allCases),
        memoryEnabled: Bool = false,
        memory: LocalMemoryStore.Contents = .init(),
        scopedProject: ProjectProfile? = nil,
        ragIndex: LocalFolderRAGIndex = .shared
    ) {
        self.approvedFolders = approvedFolders.map(LocalFolderRAGIndex.canonicalPath).filter { !$0.isEmpty }
        self.profile = profile
        self.sharedProfileCategories = sharedProfileCategories
        self.memoryEnabled = memoryEnabled
        self.memory = memory
        self.scopedProject = scopedProject
        self.ragIndex = ragIndex
    }

    public static let empty = LocalContextSnapshot()
}

/// Authenticated localhost Context API (REST + Streamable HTTP MCP JSON-RPC 2.0) served inside
/// `Door` on `127.0.0.1:<port>/v1/context/*` and enforced at the execution boundary by `PermissionCenter`.
@MainActor
enum LocalContextAPI {
    static let maxSearchHits = 12

    private struct APIError: Error {
        let status: Int
        let code: String
        let message: String
    }

    static func handle(
        _ request: HTTPRequest,
        body: [UInt8],
        app: AgentApp,
        permissionCenter: PermissionCenter,
        snapshot: LocalContextSnapshot
    ) async -> HTTPResponse {
        let queryParams = parseQueryItems(from: request.target)
        let headerPurpose = request.headers["x-cloak-purpose"]

        switch (request.method, request.path) {
        case ("GET", "/v1/context/capabilities"):
            return capabilitiesResponse(app: app, permissionCenter: permissionCenter, snapshot: snapshot)

        case ("GET", "/v1/context/profile"):
            let requested = parseCategories(queryParams["categories"])
            let purpose = queryParams["purpose"] ?? headerPurpose
            return await profileResponse(
                app: app,
                endpoint: "/v1/context/profile",
                purpose: purpose,
                requestedCategories: requested,
                permissionCenter: permissionCenter,
                snapshot: snapshot
            )

        case ("GET", "/v1/context/memory"):
            let purpose = queryParams["purpose"] ?? headerPurpose
            return await memoryResponse(
                app: app,
                endpoint: "/v1/context/memory",
                purpose: purpose,
                permissionCenter: permissionCenter,
                snapshot: snapshot
            )

        case ("GET", "/v1/context/projects"):
            let purpose = queryParams["purpose"] ?? headerPurpose
            return await projectsResponse(
                app: app,
                endpoint: "/v1/context/projects",
                purpose: purpose,
                permissionCenter: permissionCenter,
                snapshot: snapshot
            )

        case ("POST", "/v1/context/search"):
            return await searchResponse(
                body: body,
                headerPurpose: headerPurpose,
                app: app,
                permissionCenter: permissionCenter,
                snapshot: snapshot
            )

        case ("POST", "/v1/context/mcp"):
            return await mcpResponse(
                body: body,
                headerPurpose: headerPurpose,
                app: app,
                permissionCenter: permissionCenter,
                snapshot: snapshot
            )

        case (_, "/v1/context/financial"):
            let check = await permissionCenter.authorize(
                appID: app.id,
                appName: app.name,
                scope: .readFinancialInfo,
                endpoint: "/v1/context/financial",
                purpose: queryParams["purpose"] ?? headerPurpose
            )
            if case .denied(let code, let message) = check {
                return errorJSON(status: 403, code: code, message: message)
            }
            return errorJSON(status: 403, code: "permission_forbidden", message: "Private financial information is not permitted.")

        case (_, "/v1/context/publish"):
            let check = await permissionCenter.authorize(
                appID: app.id,
                appName: app.name,
                scope: .externalPublication,
                endpoint: "/v1/context/publish",
                purpose: queryParams["purpose"] ?? headerPurpose
            )
            if case .denied(let code, let message) = check {
                return errorJSON(status: 403, code: code, message: message)
            }
            return errorJSON(status: 403, code: "permission_forbidden", message: "External publication is not permitted.")

        case (_, "/v1/context/capabilities"),
             (_, "/v1/context/profile"),
             (_, "/v1/context/memory"),
             (_, "/v1/context/projects"),
             (_, "/v1/context/search"),
             (_, "/v1/context/mcp"):
            return errorJSON(status: 405, code: "method_not_allowed", message: "Method not allowed.")

        default:
            return errorJSON(
                status: 404,
                code: "not_found",
                message: "Cloak Context API serves /v1/context/capabilities, /v1/context/profile, /v1/context/memory, /v1/context/projects, /v1/context/search, and /v1/context/mcp."
            )
        }
    }

    // MARK: - REST Endpoints

    private static func capabilitiesResponse(
        app: AgentApp,
        permissionCenter: PermissionCenter,
        snapshot: LocalContextSnapshot
    ) -> HTTPResponse {
        let active = permissionCenter.activeGrants(for: app.id)
        let grantPayloads: [[String: Any]] = active.map { grant in
            [
                "id": grant.id.uuidString,
                "scopes": grant.scopes.map(\.rawValue).sorted(),
                "allowed_profile_categories": AIProfileCategory.allCases.filter { grant.allowedProfileCategories.contains($0) }.map(\.rawValue),
                "duration": grant.duration.rawValue,
                "expiry": grant.expirySummary(),
            ]
        }
        let payload: [String: Any] = [
            "app_id": app.id.uuidString,
            "app_name": app.name,
            "endpoints": [
                "capabilities": "/v1/context/capabilities",
                "profile": "/v1/context/profile",
                "memory": "/v1/context/memory",
                "projects": "/v1/context/projects",
                "search": "/v1/context/search",
                "mcp": "/v1/context/mcp",
            ],
            "active_grants": grantPayloads,
            "hard_blocked_scopes": AgentPermissionScope.hardBlockedScopes.map(\.rawValue),
            "approved_folder_names": snapshot.approvedFolders.map { URL(filePath: $0).lastPathComponent },
        ]
        return okJSON(payload)
    }

    private static func profileData(
        app: AgentApp,
        endpoint: String,
        purpose: String?,
        requestedCategories: Set<AIProfileCategory>,
        permissionCenter: PermissionCenter,
        snapshot: LocalContextSnapshot
    ) async -> Result<[String: Any], APIError> {
        let check = await permissionCenter.authorize(
            appID: app.id,
            appName: app.name,
            scope: .readAIProfile,
            endpoint: endpoint,
            purpose: purpose,
            requestedCategories: requestedCategories
        )
        switch check {
        case .denied(let code, let message):
            return .failure(APIError(status: 403, code: code, message: message))
        case .allowed(let grant):
            let effective = requestedCategories
                .intersection(grant.allowedProfileCategories)
                .intersection(snapshot.sharedProfileCategories)
            let orderedCategories = AIProfileCategory.allCases.filter { effective.contains($0) }
            let items = snapshot.profile.activeItems(categories: effective).map { item -> [String: Any] in
                [
                    "id": item.id.uuidString,
                    "category": item.category.rawValue,
                    "category_title": item.category.title,
                    "text": item.text,
                ]
            }
            let markdown = snapshot.profile.exportMarkdown(categories: effective)
            permissionCenter.appendOutcomeAudit(
                appID: app.id,
                appName: app.name,
                endpoint: endpoint,
                scope: .readAIProfile,
                purpose: purpose,
                detail: "Returned \(items.count) approved profile \(items.count == 1 ? "item" : "items") across \(orderedCategories.count) \(orderedCategories.count == 1 ? "category" : "categories")."
            )
            return .success([
                "categories": orderedCategories.map(\.rawValue),
                "item_count": items.count,
                "items": items,
                "markdown": markdown,
            ])
        }
    }

    private static func profileResponse(
        app: AgentApp,
        endpoint: String,
        purpose: String?,
        requestedCategories: Set<AIProfileCategory>,
        permissionCenter: PermissionCenter,
        snapshot: LocalContextSnapshot
    ) async -> HTTPResponse {
        switch await profileData(
            app: app,
            endpoint: endpoint,
            purpose: purpose,
            requestedCategories: requestedCategories,
            permissionCenter: permissionCenter,
            snapshot: snapshot
        ) {
        case .success(let payload):
            return okJSON(payload)
        case .failure(let err):
            return errorJSON(status: err.status, code: err.code, message: err.message)
        }
    }

    private static func memoryData(
        app: AgentApp,
        endpoint: String,
        purpose: String?,
        permissionCenter: PermissionCenter,
        snapshot: LocalContextSnapshot
    ) async -> Result<[String: Any], APIError> {
        let check = await permissionCenter.authorize(
            appID: app.id,
            appName: app.name,
            scope: .readMemory,
            endpoint: endpoint,
            purpose: purpose
        )
        switch check {
        case .denied(let code, let message):
            return .failure(APIError(status: 403, code: code, message: message))
        case .allowed:
            guard snapshot.memoryEnabled else {
                return .failure(APIError(status: 403, code: "memory_disabled", message: "Local Memory sharing is turned off in Cloak."))
            }
            permissionCenter.appendOutcomeAudit(
                appID: app.id,
                appName: app.name,
                endpoint: endpoint,
                scope: .readMemory,
                purpose: purpose,
                detail: "Returned USER.md (\(snapshot.memory.user.count) chars) and MEMORY.md (\(snapshot.memory.memory.count) chars)."
            )
            return .success([
                "user_md": snapshot.memory.user,
                "memory_md": snapshot.memory.memory,
            ])
        }
    }

    private static func memoryResponse(
        app: AgentApp,
        endpoint: String,
        purpose: String?,
        permissionCenter: PermissionCenter,
        snapshot: LocalContextSnapshot
    ) async -> HTTPResponse {
        switch await memoryData(
            app: app,
            endpoint: endpoint,
            purpose: purpose,
            permissionCenter: permissionCenter,
            snapshot: snapshot
        ) {
        case .success(let payload):
            return okJSON(payload)
        case .failure(let err):
            return errorJSON(status: err.status, code: err.code, message: err.message)
        }
    }

    private static func projectsData(
        app: AgentApp,
        endpoint: String,
        purpose: String?,
        permissionCenter: PermissionCenter,
        snapshot: LocalContextSnapshot
    ) async -> Result<[String: Any], APIError> {
        let check = await permissionCenter.authorize(
            appID: app.id,
            appName: app.name,
            scope: .readProjects,
            endpoint: endpoint,
            purpose: purpose
        )
        switch check {
        case .denied(let code, let message):
            return .failure(APIError(status: 403, code: code, message: message))
        case .allowed:
            if let project = snapshot.scopedProject {
                permissionCenter.appendOutcomeAudit(
                    appID: app.id,
                    appName: app.name,
                    endpoint: endpoint,
                    scope: .readProjects,
                    purpose: purpose,
                    detail: "Returned project summary for \(project.name)."
                )
                return .success([
                    "project": [
                        "id": project.id.uuidString,
                        "name": project.name,
                        "local_notes": project.localNotes,
                        "approved_folder_names": project.approvedFolders.map { URL(filePath: $0).lastPathComponent },
                        "route": project.route.rawValue,
                    ] as [String: Any],
                ])
            }
            permissionCenter.appendOutcomeAudit(
                appID: app.id,
                appName: app.name,
                endpoint: endpoint,
                scope: .readProjects,
                purpose: purpose,
                detail: "No active project assigned."
            )
            return .success(["project": NSNull()])
        }
    }

    private static func projectsResponse(
        app: AgentApp,
        endpoint: String,
        purpose: String?,
        permissionCenter: PermissionCenter,
        snapshot: LocalContextSnapshot
    ) async -> HTTPResponse {
        switch await projectsData(
            app: app,
            endpoint: endpoint,
            purpose: purpose,
            permissionCenter: permissionCenter,
            snapshot: snapshot
        ) {
        case .success(let payload):
            return okJSON(payload)
        case .failure(let err):
            return errorJSON(status: err.status, code: err.code, message: err.message)
        }
    }

    private static func searchData(
        query: String,
        maxHits: Int,
        purpose: String?,
        endpoint: String,
        app: AgentApp,
        permissionCenter: PermissionCenter,
        snapshot: LocalContextSnapshot
    ) async -> Result<[String: Any], APIError> {
        let trimmed = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, trimmed.count <= 1_000 else {
            return .failure(APIError(status: 400, code: "invalid_query", message: "Provide a search query of 1–1,000 characters."))
        }

        let folderNames = snapshot.approvedFolders.map { URL(filePath: $0).lastPathComponent }
        let check = await permissionCenter.authorize(
            appID: app.id,
            appName: app.name,
            scope: .readLibraryFiles,
            endpoint: endpoint,
            purpose: purpose ?? "Search approved Library files",
            folderNames: folderNames
        )
        switch check {
        case .denied(let code, let message):
            return .failure(APIError(status: 403, code: code, message: message))
        case .allowed(let grant):
            let effectiveFolders: [String]
            if grant.allowedFolders.isEmpty {
                effectiveFolders = snapshot.approvedFolders
            } else {
                let allowedSet = Set(grant.allowedFolders)
                effectiveFolders = snapshot.approvedFolders.filter { allowedSet.contains($0) }
            }
            guard !effectiveFolders.isEmpty else {
                permissionCenter.appendOutcomeAudit(
                    appID: app.id,
                    appName: app.name,
                    endpoint: endpoint,
                    scope: .readLibraryFiles,
                    purpose: purpose,
                    detail: "0 folders approved for this app."
                )
                return .success([
                    "query": trimmed,
                    "folder_count": 0,
                    "hit_count": 0,
                    "hits": [] as [[String: Any]],
                ])
            }

            let limit = max(1, min(maxHits, Self.maxSearchHits))
            let ragIndex = snapshot.ragIndex
            let verifiedHits = await Task.detached(priority: .userInitiated) {
                let raw = ragIndex.search(
                    query: trimmed,
                    folders: effectiveFolders,
                    limit: limit,
                    refreshIndex: true,
                    includeWikilinkNeighbors: false
                )
                return raw.filter { LocalLibraryOriginal.read($0, folders: effectiveFolders) != nil }
            }.value

            let hitPayloads: [[String: Any]] = verifiedHits.map { hit in
                [
                    "relative_path": hit.relativePath,
                    "citation": hit.citation,
                    "header": hit.formattedHeader,
                    "snippet": hit.snippet,
                    "passage": hit.passage,
                    "score": hit.score,
                ]
            }
            permissionCenter.appendOutcomeAudit(
                appID: app.id,
                appName: app.name,
                endpoint: endpoint,
                scope: .readLibraryFiles,
                purpose: purpose,
                detail: "Returned \(hitPayloads.count) verified \(hitPayloads.count == 1 ? "passage" : "passages") from \(effectiveFolders.count) \(effectiveFolders.count == 1 ? "folder" : "folders")."
            )
            return .success([
                "query": trimmed,
                "folder_count": effectiveFolders.count,
                "hit_count": hitPayloads.count,
                "hits": hitPayloads,
            ])
        }
    }

    private static func searchResponse(
        body: [UInt8],
        headerPurpose: String?,
        app: AgentApp,
        permissionCenter: PermissionCenter,
        snapshot: LocalContextSnapshot
    ) async -> HTTPResponse {
        guard let obj = try? JSONSerialization.jsonObject(with: Data(body)) as? [String: Any],
              let query = obj["query"] as? String
        else {
            return errorJSON(status: 400, code: "invalid_request", message: "Send JSON containing a \"query\" string.")
        }
        let maxHits = (obj["max_hits"] as? Int) ?? 6
        let purpose = (obj["purpose"] as? String) ?? headerPurpose
        switch await searchData(
            query: query,
            maxHits: maxHits,
            purpose: purpose,
            endpoint: "/v1/context/search",
            app: app,
            permissionCenter: permissionCenter,
            snapshot: snapshot
        ) {
        case .success(let payload):
            return okJSON(payload)
        case .failure(let err):
            return errorJSON(status: err.status, code: err.code, message: err.message)
        }
    }

    // MARK: - Streamable HTTP MCP JSON-RPC 2.0 Endpoint

    private static func mcpResponse(
        body: [UInt8],
        headerPurpose: String?,
        app: AgentApp,
        permissionCenter: PermissionCenter,
        snapshot: LocalContextSnapshot
    ) async -> HTTPResponse {
        guard let rpc = try? JSONSerialization.jsonObject(with: Data(body)) as? [String: Any],
              let method = rpc["method"] as? String
        else {
            return mcpError(id: NSNull(), code: -32700, message: "Invalid JSON-RPC 2.0 request.")
        }
        let id: Any = rpc["id"] ?? NSNull()
        let params = (rpc["params"] as? [String: Any]) ?? [:]

        switch method {
        case "initialize":
            return mcpResult(id: id, result: [
                "protocolVersion": "2024-11-05",
                "serverInfo": [
                    "name": "cloak-context",
                    "version": "1.0.0",
                ],
                "capabilities": [
                    "tools": [:] as [String: Any],
                ],
            ])

        case "notifications/initialized":
            return HTTPResponse(status: 202, body: Data())

        case "tools/list":
            return mcpResult(id: id, result: ["tools": Self.mcpToolDefinitions])

        case "tools/call":
            guard let toolName = params["name"] as? String else {
                return mcpError(id: id, code: -32602, message: "Missing tool name.")
            }
            let args = (params["arguments"] as? [String: Any]) ?? [:]
            let purpose = (args["purpose"] as? String) ?? headerPurpose
            let endpoint = "mcp:\(toolName)"

            let outcome: Result<[String: Any], APIError>
            switch toolName {
            case "cloak_get_profile":
                let rawCats: String?
                if let list = args["categories"] as? [String] {
                    rawCats = list.joined(separator: ",")
                } else {
                    rawCats = args["categories"] as? String
                }
                outcome = await profileData(
                    app: app,
                    endpoint: endpoint,
                    purpose: purpose,
                    requestedCategories: parseCategories(rawCats),
                    permissionCenter: permissionCenter,
                    snapshot: snapshot
                )
            case "cloak_search_library":
                let query = (args["query"] as? String) ?? ""
                let maxHits = (args["max_hits"] as? Int) ?? 6
                outcome = await searchData(
                    query: query,
                    maxHits: maxHits,
                    purpose: purpose,
                    endpoint: endpoint,
                    app: app,
                    permissionCenter: permissionCenter,
                    snapshot: snapshot
                )
            case "cloak_get_memory":
                outcome = await memoryData(
                    app: app,
                    endpoint: endpoint,
                    purpose: purpose,
                    permissionCenter: permissionCenter,
                    snapshot: snapshot
                )
            case "cloak_get_projects":
                outcome = await projectsData(
                    app: app,
                    endpoint: endpoint,
                    purpose: purpose,
                    permissionCenter: permissionCenter,
                    snapshot: snapshot
                )
            default:
                return mcpError(id: id, code: -32601, message: "Unknown Cloak Context tool: \(toolName)")
            }

            switch outcome {
            case .success(let payload):
                let text = (try? JSONSerialization.data(withJSONObject: payload, options: [.prettyPrinted, .sortedKeys]))
                    .flatMap { String(data: $0, encoding: .utf8) } ?? "{}"
                return mcpResult(id: id, result: [
                    "content": [["type": "text", "text": text]],
                    "isError": false,
                ])
            case .failure(let err):
                return mcpError(id: id, code: err.status == 403 ? -32003 : -32602, message: err.message)
            }

        default:
            return mcpError(id: id, code: -32601, message: "Unsupported MCP method: \(method)")
        }
    }

    private static let mcpToolDefinitions: [[String: Any]] = [
        [
            "name": "cloak_get_profile",
            "description": "Retrieve approved items from the user's Portable AI Profile (filtered by categories granted in Cloak Permission Center).",
            "inputSchema": [
                "type": "object",
                "properties": [
                    "categories": [
                        "type": "array",
                        "items": ["type": "string"],
                        "description": "Optional subset of categories: about_me, how_i_work, my_projects, what_ive_learned, my_instructions.",
                    ],
                    "purpose": [
                        "type": "string",
                        "description": "Short plain-English reason shown to the user if Cloak asks for permission.",
                    ],
                ],
            ],
        ],
        [
            "name": "cloak_search_library",
            "description": "Search user-approved local Library folders on this Mac and return verified cited passages.",
            "inputSchema": [
                "type": "object",
                "required": ["query"],
                "properties": [
                    "query": ["type": "string", "description": "Search terms or clause keywords."],
                    "max_hits": ["type": "integer", "description": "Maximum verified passages to return (1–12)."],
                    "purpose": ["type": "string", "description": "Short plain-English reason shown to the user if Cloak asks for permission."],
                ],
            ],
        ],
        [
            "name": "cloak_get_memory",
            "description": "Read the user's local Hermes-compatible USER.md and MEMORY.md when granted in Cloak Permission Center.",
            "inputSchema": [
                "type": "object",
                "properties": [
                    "purpose": ["type": "string", "description": "Short plain-English reason shown to the user if Cloak asks for permission."],
                ],
            ],
        ],
        [
            "name": "cloak_get_projects",
            "description": "Read the active or app-scoped Project Profile summary and notes when granted in Cloak Permission Center.",
            "inputSchema": [
                "type": "object",
                "properties": [
                    "purpose": ["type": "string", "description": "Short plain-English reason shown to the user if Cloak asks for permission."],
                ],
            ],
        ],
    ]

    // MARK: - Formatting & Query Helpers

    private static func parseQueryItems(from target: String) -> [String: String] {
        guard let components = URLComponents(string: "http://127.0.0.1" + target),
              let items = components.queryItems
        else { return [:] }
        var out: [String: String] = [:]
        for item in items {
            if let val = item.value {
                out[item.name] = val
            }
        }
        return out
    }

    private static func parseCategories(_ raw: String?) -> Set<AIProfileCategory> {
        guard let raw, !raw.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            return Set(AIProfileCategory.allCases)
        }
        let parsed = raw
            .split(separator: ",")
            .compactMap { AIProfileCategory.parse(String($0)) }
        return Set(parsed)
    }

    private static func okJSON(_ object: [String: Any]) -> HTTPResponse {
        let data = (try? JSONSerialization.data(withJSONObject: object, options: [.sortedKeys])) ?? Data("{}".utf8)
        return HTTPResponse(status: 200, body: data)
    }

    private static func errorJSON(status: Int, code: String, message: String) -> HTTPResponse {
        let payload: [String: Any] = [
            "error": [
                "code": code,
                "message": message,
            ],
        ]
        let data = (try? JSONSerialization.data(withJSONObject: payload, options: [.sortedKeys])) ?? Data("{}".utf8)
        return HTTPResponse(status: status, body: data)
    }

    private static func mcpResult(id: Any, result: [String: Any]) -> HTTPResponse {
        let payload: [String: Any] = [
            "jsonrpc": "2.0",
            "id": id,
            "result": result,
        ]
        return okJSON(payload)
    }

    private static func mcpError(id: Any, code: Int, message: String) -> HTTPResponse {
        let payload: [String: Any] = [
            "jsonrpc": "2.0",
            "id": id,
            "error": [
                "code": code,
                "message": message,
            ],
        ]
        return okJSON(payload)
    }
}
