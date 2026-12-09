import CloakFFI
import CloakSupervisor
import Foundation

private struct WireBodyReq: Encodable { let bodyBase64: String }
private struct WireTranslateRes: Decodable { let openaiBase64: String; let requestedModel: String; let streaming: Bool }
private struct WireAnswerReq: Encodable { let completionBase64: String; let requestedModel: String; let streaming: Bool }
private struct WireAnswerRes: Decodable { let contentType: String; let bodyBase64: String }

private func wireTranslate(_ op: String, _ bytes: [UInt8], decodeErr: String) throws(Failure) -> Anthropic.Translated {
    do {
        let res: WireTranslateRes = try CloakFFI.invoke(op, params: WireBodyReq(bodyBase64: Data(bytes).base64EncodedString()))
        guard let data = Data(base64Encoded: res.openaiBase64) else { throw Failure.invalid(decodeErr) }
        return Anthropic.Translated(openAIBytes: [UInt8](data), requestedModel: res.requestedModel, streaming: res.streaming)
    } catch let f as Failure { throw f }
    catch let err as CloakFFIError { throw .invalid(err.message) }
    catch { throw .invalid(error.localizedDescription) }
}

private func wireAnswer(_ op: String, completion: Data, requestedModel: String, streaming: Bool) throws(Failure) -> HTTPResponse {
    let unreadable = Failure(502, "invalid_upstream_response", "The provider's answer did not read.")
    do {
        let res: WireAnswerRes = try CloakFFI.invoke(op, params: WireAnswerReq(completionBase64: completion.base64EncodedString(), requestedModel: requestedModel, streaming: streaming))
        guard let body = Data(base64Encoded: res.bodyBase64) else { throw unreadable }
        return HTTPResponse(status: 200, type: res.contentType, body: body)
    } catch let f as Failure { throw f } catch { throw unreadable }
}

/// Anthropic Messages API (`/v1/messages` and `/v1/messages/count_tokens`) compatibility layer backed by `CloakFFI`.
public enum Anthropic {
    struct Translated: Sendable { let openAIBytes: [UInt8], requestedModel: String, streaming: Bool }
    private struct TokensRes: Decodable { let inputTokens: Int }

    static func translateRequest(_ bytes: [UInt8]) throws(Failure) -> Translated {
        try wireTranslate("anthropic.translate_request", bytes, decodeErr: "Could not decode translated request.")
    }
    static func countTokens(_ bytes: [UInt8]) throws(Failure) -> HTTPResponse {
        do {
            let res: TokensRes = try CloakFFI.invoke("anthropic.count_tokens", params: WireBodyReq(bodyBase64: Data(bytes).base64EncodedString()))
            return HTTPResponse(status: 200, body: Data(#"{"input_tokens":\#(res.inputTokens)}"#.utf8))
        } catch let err as CloakFFIError { throw .invalid(err.message) }
        catch { throw .invalid(error.localizedDescription) }
    }
    static func answer(_ completion: Data, requestedModel: String, streaming: Bool) throws(Failure) -> HTTPResponse {
        try wireAnswer("anthropic.translate_response", completion: completion, requestedModel: requestedModel, streaming: streaming)
    }
}

/// OpenAI Responses API (`/v1/responses`) compatibility layer backed by `CloakFFI`.
public enum Responses {
    static func translateRequest(_ bytes: [UInt8]) throws(Failure) -> Anthropic.Translated {
        try wireTranslate("responses.translate_request", bytes, decodeErr: "Could not decode translated Responses API request.")
    }
    static func answer(_ completion: Data, requestedModel: String, streaming: Bool) throws(Failure) -> HTTPResponse {
        try wireAnswer("responses.translate_response", completion: completion, requestedModel: requestedModel, streaming: streaming)
    }
}
