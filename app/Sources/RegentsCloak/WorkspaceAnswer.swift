import CloakChat
import CloakDoor
import CloakSupervisor
import Foundation
import Observation
import os

@MainActor
enum WorkspaceAnswer {
    static func helper() -> URL? {
        guard Bundle.main.bundleIdentifier == "sh.regents.cloak.dev" else { return nil }
        let url = Bundle.main.bundleURL.appending(path: "Contents/Helpers/cloak-workspace-agent")
        guard (try? url.resourceValues(forKeys: [.isSymbolicLinkKey]).isSymbolicLink) == false,
              FileManager.default.isExecutableFile(atPath: url.path) else { return nil }
        return url
    }

    /// Collection contents are only available to the bundled, sandboxed local worker.
    /// Remote drafting is a separate action with its own reviewed payload and route.
    static func cited(_ question: String, hits: [LocalFolderRAGHit], chat: Chat) async throws -> String {
        let settings = chat.settings
        guard let helper = helper() else { throw WorkspaceStop("Open the internal Cloak Dev build to use the local agent.") }
        guard settings.externalLocalSelection == nil else {
            throw WorkspaceStop("Select a bundled local model. Cloak cannot enforce the network policy of an independently running server.")
        }
        guard let download = chat.answerDownload, settings.answerModel == nil || settings.answerModel == download.model.name,
              download.state == .installed else { throw WorkspaceStop("The selected local model is unavailable. Open Local Models to install it.") }
        let model = download.model
        guard model.engine == .vmlx || model.engine == .nano else { throw WorkspaceStop("Choose an installed local model that supports tool calls.") }
        guard !hits.isEmpty else { return "No matching source passages." }
        let agent = LocalWorkspaceAgent()
        let invalid = OSAllocatedUnfairLock(initialState: false)
        func roots() -> [String] {
            ProjectProfileResolver.effectiveApprovedFolders(active: settings.activeProjectProfile, globalFolders: settings.localApprovedFolders)
        }
        let initial = withObservationTracking {
            (settings.securityProfile, settings.activeProjectProfileID, roots(), settings.answerModel,
             settings.externalLocalSelection?.modelID, chat.selected.map(chat.kind(of:)) ?? chat.kind, download.state)
        } onChange: {
            invalid.withLock { $0 = true }
            Task { @MainActor in agent.cancel() }
        }
        func check() throws {
            guard !invalid.withLock({ $0 }), settings.securityProfile == initial.0,
                  settings.activeProjectProfileID == initial.1, roots() == initial.2, settings.answerModel == initial.3,
                  settings.externalLocalSelection == nil, (chat.selected.map(chat.kind(of:)) ?? chat.kind) == initial.5, download.state == .installed else {
                throw WorkspaceStop("The mode, model or approved folders changed. Run the question again.")
            }
        }
        func sources() async throws -> Data {
            try check()
            let folders = initial.2
            let bytes = try await Task.detached(priority: .userInitiated) {
                for hit in hits {
                    guard LocalLibraryOriginal.read(hit, folders: folders) != nil else {
                        throw WorkspaceStop("A source changed or is no longer approved. Search again.")
                    }
                }
                return try JSONSerialization.data(withJSONObject: hits.enumerated().map {
                    ["source": $0.offset + 1, "passage": $0.element.passage] as [String: Any]
                })
            }.value
            try check()
            return bytes
        }
        let chosen = try await agent.select(question: question, model: model.name, count: hits.count, helper: helper,
                                             valid: check, passages: sources) { body in
            try check()
            let (_, messages, tools) = LocalOpenAIRequest.parse(from: body, supportsVision: false, supportsTools: true)
            let reply: LocalAnswer
            do throws(AnswerStop) {
                reply = try await chat.supervisor.answer(messages, with: model, reasoningEffort: .fast, toolsJSON: tools)
            } catch {
                throw WorkspaceStop(error.words ?? error.title)
            }
            try check()
            var msg: [String: Any] = ["role":"assistant", "content":reply.text]
            if let thinking = reply.thinking { msg["reasoning_content"] = thinking }
            if !reply.toolCalls.isEmpty {
                msg["tool_calls"] = reply.toolCalls.map {
                    ["id":$0.id, "type":"function", "function":["name":$0.name,"arguments":$0.argumentsJSON]] as [String: Any]
                }
            }
            return try JSONSerialization.data(withJSONObject: ["model":model.name, "id":"local", "choices":[["index":0,"message":msg,"finish_reason":reply.finishReason]]])
        }
        _ = try await sources()
        guard !chosen.isEmpty else { return "The model could not identify a passage that answers this question." }
        return chosen.map { index in
            let hit = hits[index - 1]
            return "\(hit.formattedHeader)\n\(hit.passage)"
        }.joined(separator: "\n\n")
    }
}
