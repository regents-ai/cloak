import Foundation
import Nanocode

// This executable runs in a fresh, OS-confined directory per user action.
// Only the parent can supply passages or forward a model request.
struct Input: Decodable {
    let port: UInt16
    let pass: String
    let model: String
    let question: String
    let count: Int
}

struct TrialError: LocalizedError {
    let message: String
    var errorDescription: String? { message }
}

private final class NoRedirectDelegate: NSObject, URLSessionTaskDelegate, Sendable {
    func urlSession(_ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse, newRequest request: URLRequest) async -> URLRequest? { nil }
}

private func makeLoopbackSession() -> URLSession {
    let cfg = URLSessionConfiguration.ephemeral
    cfg.connectionProxyDictionary = [:]
    cfg.httpCookieStorage = nil
    cfg.httpShouldSetCookies = false
    cfg.urlCache = nil
    return URLSession(configuration: cfg, delegate: NoRedirectDelegate(), delegateQueue: nil)
}

@main
enum WorkspaceAgent {
    static func main() async {
        do {
            let input = try JSONDecoder().decode(Input.self, from: FileHandle.standardInput.readDataToEndOfFile())
            guard let origin = URL(string: "http://127.0.0.1:\(input.port)"),
                  origin.user == nil, origin.password == nil,
                  origin.host()?.lowercased() == "127.0.0.1" else {
                throw TrialError(message: "Invalid local workspace origin.")
            }
            guard let scratch = ProcessInfo.processInfo.environment["HOME"], scratch.hasPrefix("/") else {
                throw TrialError(message: "The local session folder is unavailable.")
            }
            let runtime = try NanocodeRuntime(dataDirectory: URL(filePath: scratch, directoryHint: .isDirectory))
            let tool = HostTool(name: "read_passages", description: "Read the numbered source passages selected in Cloak. Use before answering.",
                                parameters: ["type":"object", "properties":[:], "additionalProperties":false]) { _ in
                let passageURL = origin.appendingPathComponent("passages")
                guard passageURL.user == nil, passageURL.password == nil else {
                    throw TrialError(message: "Refused URL with embedded credentials.")
                }
                var request = URLRequest(url: passageURL)
                request.httpMethod = "POST"
                request.httpBody = Data("{}".utf8)
                request.setValue(input.pass, forHTTPHeaderField: "x-workspace-pass")
                let session = makeLoopbackSession()
                defer { session.invalidateAndCancel() }
                let (data, response) = try await session.data(for: request)
                guard (response as? HTTPURLResponse)?.statusCode == 200 else {
                    throw TrialError(message: "The source selection is no longer available.")
                }
                return .text(String(decoding: data, as: UTF8.self))
            }
            let instructions = "Read the passages with the read_passages tool. Select only those that answer the question. Return a JSON array of their integer source numbers, for example [2,1]. If none answer it, return []."
            let config = SessionConfiguration(provider: .claude, model: input.model,
                instructions: instructions, endpoint: origin.absoluteString + "/v1",
                authentication: .headers(["x-workspace-pass": input.pass]), maxTokens: 1024, subagents: false,
                workspaceTools: .none, tools: [tool], webSearch: false, paidTools: false,
                streamToolInput: false, environment: nil)
            let session = try await runtime.open(config)
            let events = session.events
            let request = Identifier.uuidv7()
            let submission = try await session.submit(input.question, requestID: request)
            func done(_ report: TurnReport?) throws -> Bool {
                guard let report else { return false }
                if report.status == "completed" { return true }
                if ["failed","canceled","cancelled"].contains(report.status) { throw TrialError(message: "The selected model could not complete the source lookup.") }
                return false
            }
            if try !done(submission.turn) {
                for await event in events {
                    if case .turn(let value) = event, try done(TurnReport(value)) { break }
                    if case .failure = event { throw TrialError(message: "The local session stopped.") }
                }
            }
            let messages = try await session.history().compactMap { item -> String? in
                guard let event = item.event["event"], event["type"]?.string == "assistant.message" else { return nil }
                return event["payload"]?["text"]?.string
            }
            var reply = messages.last?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            if reply.hasPrefix("\u{60}\u{60}\u{60}"), reply.hasSuffix("\u{60}\u{60}\u{60}") {
                reply = reply.components(separatedBy: .newlines).dropFirst().dropLast().joined(separator: "\n")
            }
            guard let ids = try? JSONDecoder().decode([Int].self, from: Data(reply.utf8)),
                  ids.count <= input.count, Set(ids).count == ids.count,
                  ids.allSatisfy({ (1...max(1,input.count)).contains($0) }) else {
                throw TrialError(message: "The model did not return valid source references.")
            }
            try await session.close()
            try FileHandle.standardOutput.write(contentsOf: JSONEncoder().encode(ids))
        } catch {
            FileHandle.standardError.write(Data(error.localizedDescription.prefix(500).utf8))
            exit(1)
        }
    }
}
