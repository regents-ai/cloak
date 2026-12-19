import CloakChat
import CloakSupervisor
import Foundation

/// A request the door ends without the provider's answer, in OpenAI's error
/// shape, as the pinned daemon writes its own (`writeError` in
/// reference/src/zkapi/zkapi-clientd/internal/server/server.go): a plain
/// message, its code as both type and code, and the status that fits.
public struct Failure: LocalizedError, Sendable, Equatable {
    public let status: Int
    public let code: String
    public let message: String
    package var retryAfterSeconds: UInt64?
    public var errorDescription: String? { message }

    public init(_ status: Int, _ code: String, _ message: String) {
        self.status = status
        self.code = code
        self.message = message
    }

    private var retryHeaders: [(String, String)] {
        retryAfterSeconds.map { [("Retry-After", String($0))] } ?? []
    }

    var response: HTTPResponse {
        let error = #"{"error":{"message":"# + Rewrite.quote(message) + #","type":"# + Rewrite.quote(code) + #","code":"#
            + Rewrite.quote(code) + #","param":null}}"#
        let headers = status == 401 ? [("WWW-Authenticate", "Bearer")] : retryHeaders
        return HTTPResponse(status: status, headers: headers, body: Data(error.utf8))
    }

    /// Anthropic Messages API error envelope (`{"type":"error","error":{"type":...,"message":...}}`).
    var anthropicResponse: HTTPResponse {
        let errorType: String
        switch status {
        case 401: errorType = "authentication_error"
        case 403: errorType = "permission_error"
        case 404: errorType = "not_found_error"
        case 413: errorType = "request_too_large"
        case 429: errorType = "rate_limit_error"
        case 500...599: errorType = "api_error"
        default: errorType = "invalid_request_error"
        }
        let error = #"{"type":"error","error":{"type":"# + Rewrite.quote(errorType) + #","message":"# + Rewrite.quote(message) + #"}}"#
        return HTTPResponse(status: status, headers: retryHeaders, body: Data(error.utf8))
    }

    func response(anthropic: Bool) -> HTTPResponse {
        anthropic ? anthropicResponse : response
    }

    static let pass = Failure(401, "invalid_api_key", "Use the pass Cloak showed when this app was added, as Authorization: Bearer or x-api-key.")
    static let origin = Failure(403, "browser_origin_denied", "Cloak does not answer web pages. Connect from an app on this Mac.")
    static let stopped = Failure(503, "cloak_stopped", "Cloak was paused or stopped. Start it, then try again.")

    static func invalid(_ message: String) -> Failure {
        Failure(400, "invalid_request_error", message)
    }

    /// The daemon's own words for a message over decision 6's cap
    /// (`InputTooLongError` in guest/daemon/rewriter.patch).
    static func tooLong(_ characters: Int) -> Failure {
        Failure(413, "input_too_long", "This message is \(characters.formatted(.number.locale(Locale(identifier: "en_US")))) characters long, over the limit of 10,000 characters. Shorten it and try again.")
    }

    init(_ stop: RewriteStop) {
        switch stop {
        case .tooLong(let characters): self = .tooLong(characters)
        case .timedOut: self.init(504, "rewrite_timed_out", "Rewording on this Mac took too long, so nothing was sent.")
        case .refused: self.init(502, "rewrite_failed", "Rewording on this Mac gave no usable text, so nothing was sent.")
        case .cancelled, .stopped: self = .stopped
        }
    }

    init(_ stop: RemoteStop) {
        if stop.paymentUnconfirmed {
            self.init(409, "tempo_payment_unconfirmed", "Tempo payment unconfirmed. Check the deposit before retrying.")
            return
        }
        switch stop.code {
        case .noFunds: self.init(402, "insufficient_funds", "The wallet has no funds for this request. Add USDC.e on Tempo in Chat, under Wallet.")
        case .walletRefused: self.init(402, "wallet_refused", "The provider turned the wallet away.")
        case .rootKeyRetired: self.init(409, "root_key_retired", "This Tempo address was upgraded to a T14 configurable account and its original key was retired. Manage it with its active weighted owners or create a new Tempo wallet.")
        case .modelUnavailable: self.init(404, "model_not_found", "The provider can't use this model now. Pick another.")
        case .torDown: self.init(503, "tor_down", "Tor couldn't reach the provider (slow or blocked exit). Try again for a fresh Tor circuit.")
        case .torExitBlocked: self.init(503, "tor_exit_blocked", "The provider's firewall blocked this Tor exit node. Try again for a fresh Tor circuit.")
        case .answerRefused, .failed: self.init(502, "failed", "No response came back over Tor. Try again for a fresh Tor circuit.")
        case .unreachable: self = .stopped
        }
    }

    init(_ stop: PayStop) {
        switch stop.code {
        case .noDeposit: self.init(402, "no_deposit", "Anon Inference has no deposit to pay for this request. Make one in Cloak under Funds → Anon Inference.")
        case .withdrawing: self.init(409, "withdrawal_pending", "Your Anon Inference deposit is being withdrawn, so it can't pay for requests now.")
        case .busy: self.init(429, "busy", "Anon Inference is busy with another request. Try again in a moment.")
        case .modelUnavailable: self.init(404, "model_not_found", "The provider can't use this model now. Pick another.")
        case .depositTooLow: self.init(402, "model_budget_unavailable", "This model isn't available for your active Anon Inference deposit (balance may be below its temporary hold, or the model is no longer priced).")
        case .torDown: self.init(503, "tor_down", "Tor couldn't reach the Anon Inference service (slow or blocked exit). Try again for a fresh Tor circuit.")
        case .refused: self.init(400, "invalid_request_error", "The provider turned the request away as it was.")
        case .providerFailed, .answerRefused, .failed: self.init(502, "failed", "The provider or Tor exit failed. Try again for a fresh Tor circuit.")
        case .heldTooLong: self.init(504, "settling", "The last request is still settling, so nothing was sent. Try again in a minute.")
        case .timedOut, .ended: self.init(504, "timed_out", "The Tor circuit timed out or dropped before the answer finished. The request may have been paid for.")
        case .unreachable: self.init(503, "wallet_unreachable", "Couldn't reach the Anon Inference payment service. Pause and start Cloak, then try again.")
        case .cancelled: self = .stopped
        }
    }
}
