import CloakFFI
import CloakSupervisor
import Foundation

/// Anthropic Messages API (`/v1/messages` and `/v1/messages/count_tokens`) compatibility layer
/// backed by the shared Rust `cloak_door::anthropic::AnthropicBridge` via `CloakFFI`.
public enum Anthropic {
    struct Translated: Sendable {
        let openAIBytes: [UInt8]
        let requestedModel: String
        let streaming: Bool
    }

    private struct BodyReq: Encodable { let bodyBase64: String }
    private struct TranslateRes: Decodable { let openaiBase64: String; let requestedModel: String; let streaming: Bool }
    private struct TokensRes: Decodable { let inputTokens: Int }
    private struct AnswerReq: Encodable { let completionBase64: String; let requestedModel: String; let streaming: Bool }
    private struct AnswerRes: Decodable { let contentType: String; let bodyBase64: String }

    static func translateRequest(_ bytes: [UInt8]) throws(Failure) -> Translated {
        do {
            let res: TranslateRes = try CloakFFI.invoke("anthropic.translate_request", params: BodyReq(bodyBase64: Data(bytes).base64EncodedString()))
            guard let data = Data(base64Encoded: res.openaiBase64) else {
                throw Failure.invalid("Could not decode translated request.")
            }
            return Translated(openAIBytes: [UInt8](data), requestedModel: res.requestedModel, streaming: res.streaming)
        } catch let failure as Failure {
            throw failure
        } catch let err as CloakFFIError {
            throw .invalid(err.message)
        } catch {
            throw .invalid(error.localizedDescription)
        }
    }

    static func countTokens(_ bytes: [UInt8]) throws(Failure) -> HTTPResponse {
        do {
            let res: TokensRes = try CloakFFI.invoke("anthropic.count_tokens", params: BodyReq(bodyBase64: Data(bytes).base64EncodedString()))
            return HTTPResponse(status: 200, body: Data(#"{"input_tokens":\#(res.inputTokens)}"#.utf8))
        } catch let err as CloakFFIError {
            throw .invalid(err.message)
        } catch {
            throw .invalid(error.localizedDescription)
        }
    }

    static func answer(_ completion: Data, requestedModel: String, streaming: Bool) throws(Failure) -> HTTPResponse {
        let unreadable = Failure(502, "invalid_upstream_response", "The provider's answer did not read.")
        do {
            let res: AnswerRes = try CloakFFI.invoke(
                "anthropic.translate_response",
                params: AnswerReq(completionBase64: completion.base64EncodedString(), requestedModel: requestedModel, streaming: streaming)
            )
            guard let body = Data(base64Encoded: res.bodyBase64) else { throw unreadable }
            return HTTPResponse(status: 200, type: res.contentType, body: body)
        } catch let failure as Failure {
            throw failure
        } catch {
            throw unreadable
        }
    }
}

/// OpenAI Responses API (`/v1/responses`) compatibility layer backed by `cloak_door::responses::ResponsesBridge`.
public enum Responses {
    private struct BodyReq: Encodable { let bodyBase64: String }
    private struct TranslateRes: Decodable { let openaiBase64: String; let requestedModel: String; let streaming: Bool }
    private struct AnswerReq: Encodable { let completionBase64: String; let requestedModel: String; let streaming: Bool }
    private struct AnswerRes: Decodable { let contentType: String; let bodyBase64: String }

    static func translateRequest(_ bytes: [UInt8]) throws(Failure) -> Anthropic.Translated {
        do {
            let res: TranslateRes = try CloakFFI.invoke("responses.translate_request", params: BodyReq(bodyBase64: Data(bytes).base64EncodedString()))
            guard let data = Data(base64Encoded: res.openaiBase64) else {
                throw Failure.invalid("Could not decode translated Responses API request.")
            }
            return Anthropic.Translated(openAIBytes: [UInt8](data), requestedModel: res.requestedModel, streaming: res.streaming)
        } catch let failure as Failure {
            throw failure
        } catch let err as CloakFFIError {
            throw .invalid(err.message)
        } catch {
            throw .invalid(error.localizedDescription)
        }
    }

    static func answer(_ completion: Data, requestedModel: String, streaming: Bool) throws(Failure) -> HTTPResponse {
        let unreadable = Failure(502, "invalid_upstream_response", "The provider's answer did not read.")
        do {
            let res: AnswerRes = try CloakFFI.invoke(
                "responses.translate_response",
                params: AnswerReq(completionBase64: completion.base64EncodedString(), requestedModel: requestedModel, streaming: streaming)
            )
            guard let body = Data(base64Encoded: res.bodyBase64) else { throw unreadable }
            return HTTPResponse(status: 200, type: res.contentType, body: body)
        } catch let failure as Failure {
            throw failure
        } catch {
            throw unreadable
        }
    }
}
