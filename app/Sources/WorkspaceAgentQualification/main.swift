import CloakDoor
import CloakHost
import CloakSupervisor
import CryptoKit
import Foundation

@main enum Qualification {
    @MainActor static func main() async throws {
        let helper = URL(fileURLWithPath: CommandLine.arguments[1]).standardizedFileURL
        if CommandLine.arguments.count == 5, CommandLine.arguments[2] == "inkling" {
            try await runInkling(helper: helper, manifestFile: URL(fileURLWithPath: CommandLine.arguments[3]),
                                 appSupport: URL(fileURLWithPath: CommandLine.arguments[4]))
            return
        }
        let sample = "AG-19a‑7 / CL-20z-B"
        if CommandLine.arguments.count == 3, CommandLine.arguments[2] == "profile" {
            print(LocalWorkspaceAgent.confinement(port: 19549))
            return
        }
        for scenario in ["success","revoked","unavailable","invented"] {
            let agent = LocalWorkspaceAgent()
            var allowed = true, calls = 0, reads = 0
            let start = ContinuousClock.now
            do {
                let ids = try await agent.select(question: "Which source contains the references?", model: "synthetic-receiver", count: 1, helper: helper, valid: {
                    guard allowed else { throw WorkspaceStop("Policy changed") }
                }, passages: { reads += 1; return Data(sample.utf8) }) { data in
                    calls += 1
                    let body = String(decoding: data, as: UTF8.self)
                    if scenario == "unavailable" { throw WorkspaceStop("Selected worker stopped") }
                    if calls == 1 && body.contains(sample) { throw WorkspaceStop("Unrequested disclosure") }
                    if scenario == "revoked" { allowed = false }
                    let message: [String:Any]
                    if calls == 1, scenario != "invented" {
                        message = ["role":"assistant", "content":"", "tool_calls":[["id":"call-one","type":"function","function":["name":"exec","arguments":#"{"code":"return await tools.read_passages({})"}"#]]]]
                    } else {
                        if scenario == "success" && !body.contains(sample) { throw WorkspaceStop("Read failed") }
                        message = ["role":"assistant","content":"[1]"]
                    }
                    return try JSONSerialization.data(withJSONObject: ["id":"fixture","choices":[["index":0,"message":message,"finish_reason":message["tool_calls"] == nil ? "stop" : "tool_calls"]]])
                }
                guard scenario == "success", ids == [1], calls == 2, reads == 1 else { fatalError("Unexpected successful run \(scenario)") }
                print("PASS source callback selected original text \(sample)")
            } catch {
                guard scenario != "success", reads == 0, calls == 1 else { print("FAIL", scenario, error.localizedDescription, "calls", calls, "reads", reads); exit(1) }
                if scenario == "unavailable", start.duration(to:.now) > .seconds(5) { fatalError("Slow unavailable response") }
                print("PASS \(scenario): \(error.localizedDescription) in \(start.duration(to:.now))")
            }
        }
    }

    private static func checkPin(_ file: URL, expected: String) throws {
        let input = try FileHandle(forReadingFrom: file)
        defer { try? input.close() }
        var digest = SHA256()
        while let chunk = try input.read(upToCount: 1 << 22), !chunk.isEmpty { digest.update(data: chunk) }
        let actual = digest.finalize().map { String(format: "%02x", $0) }.joined()
        guard actual == expected else { throw WorkspaceStop("Pin mismatch for " + file.lastPathComponent) }
    }

    @MainActor private static func runInkling(helper: URL, manifestFile: URL, appSupport: URL) async throws {
        let modelName = "inkling-mini-jangh2"
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        let manifest = try decoder.decode(Manifest.self, from: Data(contentsOf: manifestFile))
        guard let model = manifest.answerModels.first(where: { $0.name == modelName && $0.engine == .vmlx }),
              let binary = manifest.pin(for: .vmlxWorker), let metal = manifest.pin(for: .vmlxMetallib) else {
            throw WorkspaceStop("Installed release does not contain the expected model or worker pins.")
        }
        let modelDir = appSupport.appending(path: "models").appending(path: modelName)
        let workerFile = appSupport.appending(path: binary.path)
        try checkPin(workerFile, expected: binary.sha256)
        try checkPin(appSupport.appending(path: metal.path), expected: metal.sha256)
        let verify = ContinuousClock.now
        for file in model.files { try checkPin(modelDir.appending(path: file.path), expected: file.sha256) }
        print("Pinned worker, Metal library and \(model.files.count) model files verified in \(verify.duration(to: .now)).")

        let started = ContinuousClock.now
        let worker = try await WorkerChannel.start(executable: workerFile, arguments: ["--name", modelName, "--dir", modelDir.path])
        let relay = Relay(worker: worker, afterLoss: { nil })
        print("Model loaded in \(started.duration(to: .now)).")
        do {
            let examples = [
                (question: "Which document says how far ahead I must write to prevent the subscription from rolling over?", expected: [2]),
                (question: "Which agreement tells the customer how to report a cracked screen?", expected: [1])
            ]
            let samples = [
                ["source": 1, "passage": "For a cracked screen under service plan SP-29z, file a repair ticket with the vendor."] as [String:Any],
                ["source": 2, "passage": "AG-71a‑B extends automatically unless written notice arrives 47 days before the anniversary."] as [String:Any]
            ]
            let sourceData = try JSONSerialization.data(withJSONObject: samples)
            for example in examples {
                let agent = LocalWorkspaceAgent()
                var calls = 0, reads = 0
                let start = ContinuousClock.now
                let selected = try await agent.select(question: example.question, model: modelName, count: samples.count, helper:helper, valid: {}, passages: {
                    reads += 1
                    return sourceData
                }) { data in
                    calls += 1
                    let (_,messages,tools) = LocalOpenAIRequest.parse(from:data,supportsVision:false,supportsTools:true)
                    guard let payload = LocalLlama.request(messages, reasoningEffort:.fast,toolsJSON:tools),
                          let frame = await relay.answer(to:payload,as:.conversation), frame.prefix(2) == Data([0,200]),
                          let answer = LocalLlama.answer(frame.dropFirst(2)) else { throw WorkspaceStop("Selected MLX worker failed.") }
                    var message: [String:Any] = ["role":"assistant","content":answer.text]
                    if let thinking = answer.thinking { message["reasoning_content"] = thinking }
                    if !answer.toolCalls.isEmpty {
                        message["tool_calls"] = answer.toolCalls.map {
                            ["id":$0.id,"type":"function","function":["name":$0.name,"arguments":$0.argumentsJSON]] as [String:Any]
                        }
                    }
                    print("model call \(calls): tools=\(answer.toolCalls.map(\.name)), output=\(answer.text.prefix(120))")
                    return try JSONSerialization.data(withJSONObject:["id":"local", "model":modelName, "choices":[["index":0,"message":message,"finish_reason":answer.finishReason]]])
                }
                guard selected == example.expected, reads > 0, calls >= 2 else {
                    throw WorkspaceStop("Wrong selection \(selected), source reads \(reads), model calls \(calls).")
                }
                print("PASS \(example.question) -> \(selected); \(calls) model calls, \(reads) source reads; \(start.duration(to:.now)).")
            }
        } catch {
            await relay.finish()
            throw error
        }
        await relay.finish()
    }
}
